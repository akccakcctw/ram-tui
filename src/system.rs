// 所有碰到這台機器的動作都在這裡：量測、結束行程、停 colima、讀對話紀錄。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::config::Config;
use crate::model::{RawInput, agent_of, build_snapshot};
use crate::parse::{parse_agy_conversations, parse_codex_threads, parse_ps_comm, parse_session_meta};
use crate::transcript::{
    DEFAULT_TAIL_BYTES, Message, agy_messages, codex_messages, last_messages, read_tail, session_title, transcript_path,
};
use crate::types::{AgentKind, AgentSession, AgentThread, ColimaInfo, Pid, Proc, SessionMeta, Snapshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub pid: Pid,
    pub error: String,
}

/// 對話紀錄：讀到的訊息，或一句說明為什麼讀不到
pub type Transcript = Result<Vec<Message>, String>;

/// 碰到機器的地方全部經過它，測試換成假的。
pub trait System: Send + Sync {
    fn collect(&self) -> Result<Snapshot, String>;
    fn terminate(&self, targets: &[Proc]) -> Vec<Failed>;
    fn colima_stop(&self) -> Result<String, String>;
    fn read_transcript(&self, session: &AgentSession) -> Transcript;
    fn uid(&self) -> i64;
    fn self_pid(&self) -> Pid;
}

struct Output {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// 跑一個指令，超過 timeout 就砍掉
fn run(cmd: &str, args: &[&str], timeout: Duration) -> Result<Output, String> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{cmd}：{e}"))?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let out_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let err_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{cmd} 超過 {} 秒沒結束", timeout.as_secs()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("{cmd}：{e}")),
        }
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    Ok(Output { ok: status.success(), stdout, stderr })
}

/// 跑一個指令，非零結束碼算失敗
fn sh(cmd: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let out = run(cmd, args, timeout)?;
    if out.ok {
        Ok(out.stdout)
    } else {
        let detail = out.stderr.trim();
        Err(format!("{cmd} {} 失敗{}", args.join(" "), if detail.is_empty() { String::new() } else { format!("：{detail}") }))
    }
}

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn read_sessions() -> Vec<SessionMeta> {
    let dir = PathBuf::from(home()).join(".claude").join("sessions");
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| parse_session_meta(&std::fs::read_to_string(e.path()).unwrap_or_default()))
        .collect()
}

/// 行程的工作目錄（proc_pidinfo 的 PROC_PIDVNODEPATHINFO，不另外跑 lsof）。別人的行程、已經結束：None
fn proc_cwd(pid: Pid) -> Option<String> {
    let pid = libc::c_int::try_from(pid).ok()?;
    // SAFETY: proc_vnodepathinfo 是純資料的 C struct，全零是合法的值
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: 給的 buffer 就是 size 那麼大，proc_pidinfo 不會寫超過
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) };
    if n != size {
        return None;
    }
    let bytes: Vec<u8> = info.pvi_cdir.vip_path.as_flattened().iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8(bytes).ok().filter(|p| !p.is_empty())
}

/// Codex／agy 行程的工作目錄：它們不寫「pid → session」的檔案，要靠 cwd 對應 thread
fn agent_cwds(ps_comm: &str) -> HashMap<Pid, String> {
    parse_ps_comm(ps_comm)
        .into_iter()
        .filter(|r| matches!(agent_of(&r.comm), Some(AgentKind::Codex | AgentKind::Antigravity)))
        .filter_map(|r| Some((r.pid, proc_cwd(r.pid)?)))
        .collect()
}

/// sqlite 的 URI 檔名裡 % ? # 有特別意思
fn sqlite_uri(path: &Path) -> String {
    let mut out = String::from("file:");
    for c in path.display().to_string().chars() {
        match c {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3f"),
            '#' => out.push_str("%23"),
            c => out.push(c),
        }
    }
    out.push_str("?immutable=1");
    out
}

/// 用 macOS 內建的 sqlite3 唯讀查詢，回傳 -json 的輸出。沒裝、逾時、查詢失敗回 Err，由呼叫端沿用上一次的結果。
fn sqlite_json(db: &Path, sql: &str) -> Result<String, String> {
    // WAL 模式的 db 在沒有任何連線時沒有 -shm，-readonly 開不起來（unable to open database file）。
    // 沒有 -shm、-wal 也是空的：沒有人在寫，資料都在主檔，用 immutable 直接讀。
    // 有 -shm 時照常唯讀開，才讀得到 -wal 裡最新的資料。
    // 沒有 -shm 卻有非空的 -wal：主檔不是最新的，immutable 會讀到舊資料，當作沒資料（不判定閒置）。
    let side = |suffix: &str| std::fs::metadata(format!("{}{suffix}", db.display())).ok();
    let target = if side("-shm").is_some() {
        db.display().to_string()
    } else if side("-wal").is_none_or(|m| m.len() == 0) {
        sqlite_uri(db)
    } else {
        return Ok(String::new());
    };
    // 別人正在寫時等它一下，不要馬上回 database is locked
    sh("/usr/bin/sqlite3", &["-readonly", "-json", "-cmd", ".timeout 2000", &target, sql], secs(5))
}

/// 指紋沒變就用 slot 裡的；變了就重新取，取失敗時沿用舊的值（不把失敗當成「沒有資料」寫進去）。
/// 沒有舊的值又失敗：None。
pub fn refresh_cached<K: PartialEq, V: Clone>(slot: &mut Option<(K, V)>, key: K, fetch: impl FnOnce() -> Result<V, String>) -> Option<V> {
    if !slot.as_ref().is_some_and(|(k, _)| *k == key)
        && let Ok(v) = fetch()
    {
        *slot = Some((key, v));
    }
    slot.as_ref().map(|(_, v)| v.clone())
}

/// ~/.codex/state_N.sqlite：N 是 schema 版本，會變，取最大的
fn codex_state_db(home: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(home).join(".codex");
    std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n: u64 = name.strip_prefix("state_")?.strip_suffix(".sqlite")?.parse().ok()?;
            Some((n, e.path()))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

fn agy_dir(home: &str) -> PathBuf {
    PathBuf::from(home).join(".gemini").join("antigravity-cli")
}

/// db 與它的 -wal 的 (mtime, size)
type Fingerprint = Vec<Option<(std::time::SystemTime, u64)>>;

/// sqlite3 -json 的輸出 → thread
type ParseThreads = fn(&str) -> Vec<AgentThread>;

/// 對話紀錄的文字 → 最後幾則
type ParseMessages = Box<dyn Fn(&str) -> Vec<Message>>;

/// 都沒變就不重查
fn db_fingerprint(db: &Path) -> Fingerprint {
    ["", "-wal"]
        .iter()
        .map(|suffix| {
            let m = std::fs::metadata(format!("{}{suffix}", db.display())).ok()?;
            Some((m.modified().ok()?, m.len()))
        })
        .collect()
}

static RUNNING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""status"\s*:\s*"Running""#).unwrap());

fn read_colima(config: &Config) -> ColimaInfo {
    // 沒裝 colima／docker、VM 正在開關：當作量不到，不判定。
    let try_read = || -> Result<ColimaInfo, String> {
        let list = sh("colima", &["list", "-j"], secs(5))?;
        if !list.split('\n').any(|l| RUNNING.is_match(l)) {
            return Ok(ColimaInfo::default());
        }
        let names = sh("docker", &["ps", "--format", "{{.Names}}"], secs(5))?;
        let Some(nginx) = names.split('\n').find(|n| config.colima_access_container.is_match(n)) else {
            return Ok(ColimaInfo { running: true, ..Default::default() });
        };
        let out = sh(
            "docker",
            &["exec", nginx, "sh", "-c", "stat -c %Y $(ls -t /var/log/nginx/*access*.log 2>/dev/null | head -1)"],
            secs(5),
        )?;
        let sec: f64 = out.trim().parse().unwrap_or(f64::NAN);
        Ok(ColimaInfo {
            running: true,
            nginx_container: Some(nginx.to_string()),
            last_access_ms: (sec.is_finite() && sec > 0.0).then_some((sec * 1000.0) as i64),
        })
    };
    try_read().unwrap_or_default()
}

/// 只送 SIGTERM。送之前重新問一次 ps：從量測到按下 y 之間，pid 可能已經被別的行程重用，
/// 執行檔對不上的一律不送。回傳沒送出去的 pid 與原因。
pub fn terminate(targets: &[Proc], wait: Duration) -> Vec<Failed> {
    let mut failed = Vec::new();
    if targets.is_empty() {
        return failed;
    }
    let list = targets.iter().map(|t| t.pid.to_string()).collect::<Vec<_>>().join(",");
    // 其中任何一個 pid 已經不在，ps 就回非零，但其餘的照樣印在 stdout。
    let ps = match run("ps", &["-ww", "-o", "pid=,ppid=,uid=,etime=,tty=,comm=", "-p", &list], secs(15)) {
        Ok(o) => o.stdout,
        // 確認不了 pid 還是不是同一個執行檔：一個都不送，而且要說出來，不能當成「都已經結束」
        Err(e) => return targets.iter().map(|t| Failed { pid: t.pid, error: format!("沒送：無法重新確認（{e}）") }).collect(),
    };
    let now: HashMap<Pid, _> = parse_ps_comm(&ps).into_iter().map(|r| (r.pid, r)).collect();
    let mut sent = Vec::new();
    for t in targets {
        let Some(cur) = now.get(&t.pid) else { continue }; // 已經結束了
        if cur.comm != t.comm || cur.uid != t.uid {
            failed.push(Failed { pid: t.pid, error: "pid 已被別的行程使用，沒送".into() });
            continue;
        }
        let Ok(pid) = libc::pid_t::try_from(t.pid) else {
            failed.push(Failed { pid: t.pid, error: "pid 超出範圍，沒送".into() });
            continue;
        };
        // SAFETY: kill 只讀參數，沒有記憶體上的副作用
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            sent.push(pid);
            continue;
        }
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if errno != libc::ESRCH {
            failed.push(Failed { pid: t.pid, error: errno_name(errno) });
        }
    }
    // 等送到的行程真的退出再回去，接著的刷新才不會量到還在收尾的舊行程。最多等 wait。
    let until = Instant::now() + wait;
    while sent.iter().any(|&p| alive(p)) && Instant::now() < until {
        thread::sleep(Duration::from_millis(100));
    }
    failed
}

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: 訊號 0 只檢查行程在不在
    let ok = unsafe { libc::kill(pid, 0) } == 0;
    ok || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn errno_name(errno: i32) -> String {
    match errno {
        libc::EPERM => "EPERM".into(),
        libc::ESRCH => "ESRCH".into(),
        libc::EINVAL => "EINVAL".into(),
        n => std::io::Error::from_raw_os_error(n).to_string(),
    }
}

/// Codex／agy 對不到 thread 時（同一個目錄開了好幾個、或還沒對話）
const UNMATCHED: &str = "對不到這個行程在用哪個對話，不知道對話紀錄在哪";

/// 正式版：macOS 上的 top、ps、kill
pub struct MacSystem {
    config: Config,
    /// 對話紀錄沒變大就不重讀：自動重量每 10 秒一次，十幾個 session 不需要每次都讀。
    title_cache: Mutex<HashMap<PathBuf, (u64, Option<String>)>>,
    /// Codex／agy 的 sqlite 同理：db 與 -wal 沒變就用上次查到的
    thread_cache: Mutex<HashMap<PathBuf, (Fingerprint, Vec<AgentThread>)>>,
}

impl MacSystem {
    pub fn new(config: Config) -> Self {
        MacSystem { config, title_cache: Mutex::new(HashMap::new()), thread_cache: Mutex::new(HashMap::new()) }
    }

    /// 最近 idleSessionDays + 30 天內更新過、沒有封存的 Codex thread 與 agy conversation
    fn read_threads(&self, now: i64) -> Vec<AgentThread> {
        let home = home();
        let since = now - ((self.config.idle_session_days + 30.0) * 86_400_000.0) as i64;
        let mut queries: Vec<(PathBuf, String, ParseThreads)> = Vec::new();
        if let Some(db) = codex_state_db(&home) {
            let sql = format!(
                "select id, rollout_path, cwd, title, updated_at_ms, source, originator, thread_source from threads \
                 where archived = 0 and updated_at_ms >= {since} order by updated_at_ms desc limit 500"
            );
            queries.push((db, sql, parse_codex_threads));
        }
        // 時間是 '2026-11-30 08:18:49.13917+00:00' 這種字串，在 SQL 裡換成 ms
        let sql = format!(
            "select * from (select conversation_id, title, preview, workspace_uris, status, \
             cast((max(julianday(last_modified_time), julianday(last_user_input_time)) - 2440587.5) * 86400000 as integer) as updated_ms \
             from conversation_summaries) where updated_ms >= {since} order by updated_ms desc limit 500"
        );
        queries.push((agy_dir(&home).join("conversation_summaries.db"), sql, parse_agy_conversations));

        let mut cache = self.thread_cache.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        for (db, sql, parse) in queries {
            let key = db_fingerprint(&db);
            if key[0].is_none() {
                continue;
            }
            let mut slot = cache.remove(&db);
            if let Some(threads) = refresh_cached(&mut slot, key, || sqlite_json(&db, &sql).map(|json| parse(&json))) {
                out.extend(threads);
            }
            if let Some(v) = slot {
                cache.insert(db, v);
            }
        }
        out
    }

    fn read_titles(&self, sessions: &[SessionMeta]) -> HashMap<String, String> {
        let home = home();
        let mut titles = HashMap::new();
        let mut cache = self.title_cache.lock().unwrap_or_else(|e| e.into_inner());
        for m in sessions {
            let (Some(id), Some(cwd)) = (&m.session_id, &m.cwd) else { continue };
            let path = transcript_path(&home, cwd, id);
            let Ok(size) = std::fs::metadata(&path).map(|m| m.len()) else { continue };
            let fresh = cache.get(&path).is_some_and(|(s, _)| *s == size);
            if !fresh {
                let tail = read_tail(&path, self.config.title_tail_bytes as u64);
                cache.insert(path.clone(), (size, tail.and_then(|t| session_title(&t, 40))));
            }
            if let Some((_, Some(title))) = cache.get(&path) {
                titles.insert(id.clone(), title.clone());
            }
        }
        titles
    }
}

impl System for MacSystem {
    fn collect(&self) -> Result<Snapshot, String> {
        let now = jiff::Timestamp::now().as_millisecond();
        let (top, ps_comm, ps_args, swap, sessions, colima, launchctl, threads) = thread::scope(|s| {
            let top = s.spawn(|| sh("top", &["-l", "1", "-o", "mem", "-n", "2000", "-stats", "pid,mem,command"], secs(15)));
            let ps_comm = s.spawn(|| sh("ps", &["-axww", "-o", "pid=,ppid=,uid=,etime=,tty=,comm="], secs(15)));
            let ps_args = s.spawn(|| sh("ps", &["-axww", "-o", "pid=,args="], secs(15)));
            let swap = s.spawn(|| sh("sysctl", &["vm.swapusage"], secs(15)).unwrap_or_default());
            let sessions = s.spawn(read_sessions);
            let colima = s.spawn(|| read_colima(&self.config));
            let launchctl = s.spawn(|| sh("launchctl", &["list"], secs(5)).unwrap_or_default());
            let threads = s.spawn(|| self.read_threads(now));
            fn j<T>(h: thread::ScopedJoinHandle<'_, T>) -> T {
                h.join().expect("量測的 thread 不會 panic")
            }
            (j(top), j(ps_comm), j(ps_args), j(swap), j(sessions), j(colima), j(launchctl), j(threads))
        });
        let sessions: Vec<SessionMeta> = sessions;
        let titles = self.read_titles(&sessions);
        let ps_comm = ps_comm?;
        let input = RawInput {
            top: top?,
            cwds: agent_cwds(&ps_comm),
            ps_comm,
            ps_args: ps_args?,
            swap,
            sessions,
            colima,
            launchctl,
            titles,
            threads,
            now,
            uid: self.uid(),
        };
        Ok(build_snapshot(&input, &self.config))
    }

    fn terminate(&self, targets: &[Proc]) -> Vec<Failed> {
        terminate(targets, Duration::from_millis(3000))
    }

    fn colima_stop(&self) -> Result<String, String> {
        let out = run("colima", &["stop"], secs(180))?;
        let text = format!("{}{}", out.stdout, out.stderr);
        if !out.ok {
            return Err(text.trim().lines().last().unwrap_or("colima stop 失敗").to_string());
        }
        Ok(text.trim().split('\n').next_back().unwrap_or("").to_string())
    }

    fn read_transcript(&self, session: &AgentSession) -> Transcript {
        let n = self.config.transcript_messages as usize;
        let meta = session.meta.as_ref();
        let id = meta.and_then(|m| m.session_id.as_ref());
        let (path, parse): (PathBuf, ParseMessages) = match session.agent {
            AgentKind::Claude => {
                let (Some(id), Some(cwd)) = (id, meta.and_then(|m| m.cwd.as_ref())) else {
                    return Err("找不到這個 session 的 session 檔，不知道對話紀錄在哪".into());
                };
                (transcript_path(&home(), cwd, id), Box::new(move |t| last_messages(t, n)))
            }
            _ if session.daemon => return Err("app-server 同時服務好幾個對話，沒有單一的對話紀錄".into()),
            AgentKind::Codex => {
                let Some(path) = meta.and_then(|m| m.transcript.clone()) else { return Err(UNMATCHED.into()) };
                (path, Box::new(move |t| codex_messages(t, n)))
            }
            AgentKind::Antigravity => {
                let Some(id) = id.cloned() else { return Err(UNMATCHED.into()) };
                (agy_dir(&home()).join("history.jsonl"), Box::new(move |t| agy_messages(t, &id, n)))
            }
        };
        let Some(text) = read_tail(&path, DEFAULT_TAIL_BYTES) else {
            return Err(format!("找不到對話紀錄：{}", path.display()));
        };
        let messages = parse(&text);
        if messages.is_empty() {
            return Err(format!("對話紀錄裡沒有文字訊息：{}", path.display()));
        }
        Ok(messages)
    }

    fn uid(&self) -> i64 {
        // SAFETY: getuid 不會失敗
        i64::from(unsafe { libc::getuid() })
    }

    fn self_pid(&self) -> Pid {
        Pid::from(std::process::id())
    }
}
