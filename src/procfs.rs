// Linux 的 /proc：解析每個檔案的純函式，和一個可以換根目錄的 reader（測試用 tests/fixtures/proc 的假目錄）。
// 不限平台編譯，macOS 上也能跑這些測試。讀不到的（行程剛結束、權限不足）跳過或退回，不報錯。

use std::collections::HashSet;
use std::path::PathBuf;

use crate::format::{basename, js_round, to_fixed};
use crate::types::{Pid, Proc};

/// /proc/<pid>/stat 用得到的欄位
#[derive(Debug, Clone, PartialEq)]
pub struct Stat {
    pub pid: Pid,
    /// 括號裡的短名（最多 15 bytes，多位元組字元可能被切掉一半）
    pub comm: String,
    /// R、S、Z（zombie）…
    pub state: char,
    pub ppid: Pid,
    pub tty_nr: i64,
    pub flags: u64,
    /// 開機後第幾個 clock tick 啟動
    pub starttime: u64,
}

/// stat flags 的 PF_KTHREAD
const PF_KTHREAD: u64 = 0x0020_0000;

impl Stat {
    /// kernel thread。看 flags 而不是 pid 2：PID namespace（container）裡 pid 2 可能是一般行程
    pub fn is_kernel_thread(&self) -> bool {
        self.flags & PF_KTHREAD != 0
    }
}

/// comm 可能含空白與括號（`(my )proc)`），所以以最後一個 `)` 切開
pub fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let pid = text[..open].trim().parse().ok()?;
    // ) 之後依序是第 3 欄（state）開始
    let f: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let field = |n: usize| f.get(n - 3).copied();
    Some(Stat {
        pid,
        comm: text[open + 1..close].to_string(),
        state: field(3)?.chars().next()?,
        ppid: field(4)?.parse().ok()?,
        tty_nr: field(7)?.parse().ok()?,
        flags: field(9)?.parse().ok()?,
        starttime: field(22)?.parse().ok()?,
    })
}

/// `VmRSS:\t  1234 kB` 這種一行一個欄位的檔案（status、smaps_rollup、meminfo）取某個欄位的 kB
pub fn kb_field(text: &str, key: &str) -> Option<f64> {
    text.lines().find_map(|line| {
        let rest = line.strip_prefix(key)?.strip_prefix(':')?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

/// status 的 `Uid:` 第二欄（effective uid，跟 macOS ps 的 uid 一樣）
pub fn parse_status_uid(text: &str) -> Option<i64> {
    let line = text.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

/// smaps_rollup 的 Pss + SwapPss，MB。共享頁依共用的行程數分攤，最接近 macOS 的 footprint
pub fn smaps_mem_mb(text: &str) -> Option<f64> {
    let pss = kb_field(text, "Pss")?;
    Some((pss + kb_field(text, "SwapPss").unwrap_or(0.0)) / 1024.0)
}

/// 讀不到 smaps_rollup 時的退路：status 的 VmRSS + VmSwap，MB
pub fn status_mem_mb(text: &str) -> Option<f64> {
    let rss = kb_field(text, "VmRSS")?;
    Some((rss + kb_field(text, "VmSwap").unwrap_or(0.0)) / 1024.0)
}

/// top 的寫法：1024 MB 以上寫成整數 G，以下寫 M
fn top_size(mb: f64) -> String {
    if mb >= 1024.0 { format!("{}G", js_round(mb / 1024.0)) } else { format!("{}M", js_round(mb)) }
}

/// /proc/meminfo → (實體記憶體的說明, swap "已用 / 總量 GB")。swap 的格式跟 macOS 的一樣
pub fn parse_meminfo(text: &str) -> (Option<String>, Option<String>) {
    let mb = |key: &str| kb_field(text, key).map(|kb| kb / 1024.0);
    let phys = match (mb("MemTotal"), mb("MemAvailable")) {
        (Some(total), Some(avail)) => Some(format!("{} used, {} available.", top_size(total - avail), top_size(avail))),
        _ => None,
    };
    let swap = match (mb("SwapTotal"), mb("SwapFree")) {
        (Some(total), Some(free)) => Some(format!("{} / {} GB", to_fixed((total - free) / 1024.0, 1), to_fixed(total / 1024.0, 1))),
        _ => None,
    };
    (phys, swap)
}

/// systemd 管的 service（cgroup 路徑最後一段是 `*.service`）：刻意常駐的，不算孤兒。
/// 終端機裡的 shell 在 `*.scope`，不受影響
pub fn is_systemd_service(cgroup: &str) -> bool {
    systemd_unit(cgroup).is_some_and(|unit| unit.ends_with(".service"))
}

/// 桌面環境啟動的 app：`app-*.scope`／`app-*.service`，snap 的 `snap.*.scope`
pub fn is_desktop_app(cgroup: &str) -> bool {
    systemd_unit(cgroup).is_some_and(|unit| unit.starts_with("app-") || (unit.starts_with("snap.") && unit.ends_with(".scope")))
}

/// systemd 放這個行程的 unit（cgroup 路徑最後一段）。cgroup v2 看 `0::` 那行；
/// v1／hybrid 沒有的話看 `name=systemd` 那行；其他 controller（memory、cpu…）的階層跟 unit 無關，不看
fn systemd_unit(cgroup: &str) -> Option<&str> {
    let path = |prefix: &str| cgroup.lines().find_map(|l| l.split_once(prefix).filter(|(head, _)| !head.contains('/')).map(|(_, p)| p));
    let line = cgroup.lines().find_map(|l| l.strip_prefix("0::")).or_else(|| path(":name=systemd:"))?;
    line.trim_end().rsplit('/').next()
}

/// stat 的 tty_nr → 名稱：0 是沒有終端機（`??`，跟 macOS 一樣）；major 136–143 是 pts；4 是 tty
pub fn tty_name(tty_nr: i64) -> String {
    let major = (tty_nr >> 8) & 0xfff;
    let minor = (tty_nr & 0xff) | ((tty_nr >> 12) & 0xfff00);
    match major {
        136..=143 => format!("pts/{}", (major - 136) * 256 + minor),
        // minor 64 起是序列埠
        4 if minor >= 64 => format!("ttyS{}", minor - 64),
        4 if tty_nr != 0 => format!("tty{minor}"),
        _ => "??".into(),
    }
}

/// cmdline 的 NUL 換成空白
pub fn cmdline_args(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.trim_end_matches('\0').replace('\0', " ")
}

/// 執行檔路徑：readlink exe（去掉被刪掉時的 ` (deleted)`）；讀不到（別人的行程、kernel thread）退回 argv[0]，再退回短名。
/// npm 裝的 claude 這類 exe 是 node／bun，但短名是 claude：用短名，agent 的規則才認得
pub fn resolve_comm(exe: Option<&str>, argv0: Option<&str>, short: &str) -> String {
    let comm = exe
        .map(|e| e.strip_suffix(" (deleted)").unwrap_or(e))
        .or(argv0)
        .filter(|c| !c.is_empty())
        .unwrap_or(short)
        .to_string();
    if matches!(short, "claude" | "codex" | "agy") && matches!(basename(&comm), "node" | "bun") {
        return short.to_string();
    }
    comm
}

/// ProcFs::read_all 的結果
#[derive(Debug, Clone, Default)]
pub struct ProcScan {
    pub procs: Vec<Proc>,
    /// cgroup 是 `*.service` 的：刻意常駐
    pub services: HashSet<Pid>,
    /// cgroup 是 `app-*`、`snap.*.scope` 的：桌面環境啟動的 app
    pub desktop_apps: HashSet<Pid>,
}

/// RSS 小於這個的行程直接用 VmRSS＋VmSwap，不讀 smaps_rollup（kernel 要走過每個 VMA，幾百個行程時很花時間）。
/// 小行程的 PSS 與 RSS 差不到這麼多，對分組合計幾乎沒影響；選固定值而不是 orphanMinMb，因為那是孤兒門檻、可以設成 0
const SMALL_RSS_KB: f64 = 10.0 * 1024.0;

/// 送訊號前重新確認用的身分：執行檔路徑、uid、啟動時間（clock ticks）
pub type Identity = (String, i64, u64);

/// 讀一個行程用得到的檔案
struct Entry {
    stat: Stat,
    comm: String,
    args: String,
    uid: i64,
    status: Option<String>,
}

/// /proc/uptime 讀不到時的退路：開機後的秒數（含睡眠）
#[cfg(target_os = "linux")]
fn boot_seconds() -> Option<f64> {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: 給的是有效的 timespec
    (unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } == 0).then(|| ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9)
}

#[cfg(not(target_os = "linux"))]
fn boot_seconds() -> Option<f64> {
    None
}

/// 讀一個 /proc 目錄。root 預設 `/proc`，測試換成假的
pub struct ProcFs {
    root: PathBuf,
}

impl ProcFs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        ProcFs { root: root.into() }
    }

    fn path(&self, pid: Pid, name: &str) -> PathBuf {
        self.root.join(pid.to_string()).join(name)
    }

    /// 一律讀 bytes：comm 被 kernel 截在 15 bytes 時會把多位元組字元切一半，當成 UTF-8 讀會整個失敗
    fn read_file(path: PathBuf) -> Option<String> {
        std::fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn read(&self, pid: Pid, name: &str) -> Option<String> {
        Self::read_file(self.path(pid, name))
    }

    fn link(&self, pid: Pid, name: &str) -> Option<String> {
        std::fs::read_link(self.path(pid, name)).ok().map(|p| p.to_string_lossy().into_owned())
    }

    /// 開機後幾秒
    pub fn uptime(&self) -> Option<f64> {
        Self::read_file(self.root.join("uptime"))?.split_whitespace().next()?.parse().ok()
    }

    pub fn meminfo(&self) -> (Option<String>, Option<String>) {
        Self::read_file(self.root.join("meminfo")).map(|t| parse_meminfo(&t)).unwrap_or((None, None))
    }

    pub fn cwd(&self, pid: Pid) -> Option<String> {
        self.link(pid, "cwd").filter(|c| !c.is_empty())
    }

    /// kernel thread 與已經結束的回 None
    fn entry(&self, pid: Pid) -> Option<Entry> {
        let stat = parse_stat(&self.read(pid, "stat")?)?;
        if stat.is_kernel_thread() {
            return None;
        }
        let cmdline = std::fs::read(self.path(pid, "cmdline")).unwrap_or_default();
        let argv0 = cmdline.split(|&b| b == 0).next().map(|a| String::from_utf8_lossy(a).into_owned());
        let comm = resolve_comm(self.link(pid, "exe").as_deref(), argv0.as_deref(), &stat.comm);
        let status = self.read(pid, "status");
        let uid = status.as_deref().and_then(parse_status_uid).unwrap_or(-1);
        Some(Entry { stat, comm, args: cmdline_args(&cmdline), uid, status })
    }

    /// 送訊號前重新確認用，跟 read_all 同一個來源。zombie 已經結束、只等上層收屍，當作不在
    pub fn identity(&self, pid: Pid) -> Option<Identity> {
        self.entry(pid).filter(|e| e.stat.state != 'Z').map(|e| (e.comm, e.uid, e.stat.starttime))
    }

    /// 所有行程（依 pid 排序），與依 cgroup 分出來的 service、桌面 app。clk_tck 是 sysconf(_SC_CLK_TCK)
    pub fn read_all(&self, clk_tck: f64) -> ProcScan {
        let uptime = self.uptime().or_else(boot_seconds).unwrap_or(0.0);
        let mut pids: Vec<Pid> = std::fs::read_dir(&self.root)
            .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
            .unwrap_or_default();
        pids.sort();
        let mut procs = Vec::new();
        let mut services = HashSet::new();
        let mut desktop_apps = HashSet::new();
        for pid in pids {
            let Some(Entry { stat, comm, args, uid, status }) = self.entry(pid) else { continue };
            let from_status = status.as_deref().and_then(status_mem_mb);
            let small = status.as_deref().and_then(|t| kb_field(t, "VmRSS")).is_some_and(|kb| kb < SMALL_RSS_KB);
            let mem = if small { from_status } else { self.read(pid, "smaps_rollup").and_then(|t| smaps_mem_mb(&t)).or(from_status) };
            if let Some(cgroup) = self.read(pid, "cgroup") {
                if is_systemd_service(&cgroup) {
                    services.insert(pid);
                }
                if is_desktop_app(&cgroup) {
                    desktop_apps.insert(pid);
                }
            }
            let started = stat.starttime as f64 / clk_tck.max(1.0);
            procs.push(Proc {
                pid,
                ppid: stat.ppid,
                uid,
                etime_sec: (uptime - started).max(0.0) as i64,
                tty: tty_name(stat.tty_nr),
                args,
                comm,
                mem: mem.unwrap_or(0.0),
                start: Some(stat.starttime),
            });
        }
        ProcScan { procs, services, desktop_apps }
    }
}
