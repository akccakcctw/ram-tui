// 所有碰到這台機器的動作都在這裡：量測、結束行程、停 colima、讀對話紀錄。
// 平台不同的部分（行程與記憶體怎麼量、工作目錄、送訊號前怎麼重新確認）在 macos.rs／linux.rs，其餘共用。

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("ram-tui 只支援 macOS 與 Linux");

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;

pub use platform::identify;

/// 送訊號前重新確認用：pid → (執行檔路徑, uid, 啟動時間)。啟動時間只有 Linux 有
pub type Identities = std::collections::HashMap<Pid, (String, i64, Option<u64>)>;

use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::model::{agent_of, build_snapshot};
use crate::parse::{colima_context, colima_profile_running, parse_access_times, parse_agy_conversations, parse_codex_threads, parse_session_meta};
use crate::transcript::{
    DEFAULT_TAIL_BYTES, Message, agy_messages, codex_messages, last_messages, read_small, read_tail, session_title, transcript_path,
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

/// 一條讀指令輸出的 pipe。讀到 EOF 就關掉
struct Pipe {
    file: Option<File>,
    buf: Vec<u8>,
}

impl Pipe {
    fn new(fd: OwnedFd) -> std::io::Result<Pipe> {
        // SAFETY: fd 是我們自己的、還開著；這兩個 fcntl 只讀寫它的旗標
        let ok = unsafe {
            let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            flags >= 0 && libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0
        };
        if !ok {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Pipe { file: Some(File::from(fd)), buf: Vec::new() })
    }

    /// 讀一塊現在就有的資料，不等。有讀到東西回 true
    fn read_ready(&mut self) -> bool {
        let Some(f) = &mut self.file else { return false };
        let mut chunk = [0; 64 * 1024];
        match f.read(&mut chunk) {
            Ok(n) if n > 0 => {
                self.buf.extend_from_slice(&chunk[..n]);
                true
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => false,
            _ => {
                self.file = None;
                false
            }
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.buf).into_owned()
    }
}

/// 等到任何一條 pipe 有動靜，最多 10 ms
fn wait_ready(pipes: &[Pipe; 2]) {
    // fd 是 -1 的 poll 會略過
    let mut fds = pipes.each_ref().map(|p| libc::pollfd { fd: p.file.as_ref().map_or(-1, |f| f.as_raw_fd()), events: libc::POLLIN, revents: 0 });
    // SAFETY: fds 是有效的陣列，長度相符
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 10) };
}

/// 指令結束後，還有別的行程握著它的輸出時，再等多久
const PIPE_GRACE: Duration = Duration::from_millis(300);

/// 跑一個指令，超過 timeout 就砍掉。指令自己結束了、但它留下的背景行程還握著 stdout／stderr 時 EOF 不會來：
/// 指令寫的東西這時都已經在 pipe 裡，讀完就回去，不等那個背景行程。
fn run(cmd: &str, args: &[&str], timeout: Duration) -> Result<Output, String> {
    let fail = |e: std::io::Error| format!("{cmd}：{e}");
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(fail)?;
    let deadline = Instant::now() + timeout;
    let mut pipes = [
        Pipe::new(child.stdout.take().expect("piped").into()).map_err(fail)?,
        Pipe::new(child.stderr.take().expect("piped").into()).map_err(fail)?,
    ];
    let mut exited = None;
    loop {
        // 兩條都要讀，不能短路
        let got = pipes.iter_mut().fold(false, |got, p| p.read_ready() | got);
        if let Some((status, at)) = exited {
            let closed = pipes.iter().all(|p| p.file.is_none());
            if closed || (!got && Instant::now() >= deadline.min(at + PIPE_GRACE)) {
                let status: ExitStatus = status;
                return Ok(Output { ok: status.success(), stdout: pipes[0].text(), stderr: pipes[1].text() });
            }
        } else if let Some(status) = child.try_wait().map_err(fail)? {
            // 結束前寫的可能還沒讀到，再讀一輪
            exited = Some((status, Instant::now()));
            continue;
        }
        if Instant::now() >= deadline && (exited.is_none() || got) {
            if exited.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(format!("{cmd} 超過 {} 秒沒結束", timeout.as_secs()));
        }
        wait_ready(&pipes);
    }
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

/// session 檔只有幾百 bytes，超過這個大小的不是它
const MAX_SESSION_BYTES: u64 = 1024 * 1024;

fn read_sessions() -> Vec<SessionMeta> {
    let dir = PathBuf::from(home()).join(".claude").join("sessions");
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| parse_session_meta(&read_small(&e.path(), MAX_SESSION_BYTES)?))
        .collect()
}

/// Codex／agy 行程的工作目錄：它們不寫「pid → session」的檔案，要靠 cwd 對應 thread
fn agent_cwds(procs: &[Proc]) -> HashMap<Pid, String> {
    procs
        .iter()
        .filter(|p| matches!(agent_of(&p.comm), Some(AgentKind::Codex | AgentKind::Antigravity)))
        .filter_map(|p| Some((p.pid, platform::proc_cwd(p.pid)?)))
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
    sh(platform::SQLITE3, &["-readonly", "-json", "-cmd", ".timeout 2000", &target, sql], secs(5))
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

/// nginx 正開著的存取紀錄最後修改的時間，一行一個；不是一般檔案的印 `-`。
/// 官方 nginx image 的 access.log 連到 /dev/stdout：它的時間不代表最後存取。
/// 沒有行程開著的不算：設定直接寫 /dev/stdout 時，目錄裡可能留著以前的紀錄檔。
const ACCESS_TIMES: &str = r#"for f in /var/log/nginx/*access*.log; do
  if [ ! -f "$f" ]; then echo -; continue; fi
  for d in /proc/[0-9]*/fd/*; do
    if [ "$d" -ef "$f" ]; then stat -L -c %Y "$f"; break; fi
  done
done 2>/dev/null
exit 0"#;

fn read_colima(config: &Config) -> ColimaInfo {
    // 沒裝 colima／docker、VM 正在開關：當作量不到，不判定。
    let try_read = || -> Result<ColimaInfo, String> {
        let list = sh("colima", &["list", "-j"], secs(5))?;
        // `colima stop` 停的是這個 profile，所以也只看它
        let profile = std::env::var("COLIMA_PROFILE").unwrap_or_default();
        if !colima_profile_running(&list, &profile) {
            return Ok(ColimaInfo::default());
        }
        // 指定 context：使用者目前的 context（或 DOCKER_HOST）可能是別台機器
        let context = colima_context(&profile);
        let names = sh("docker", &["--context", &context, "ps", "--format", "{{.Names}}"], secs(5))?;
        // 有好幾個時取最近的一次；任何一個不知道，就不知道 colima 有沒有人在用
        let mut last: Option<(i64, &str)> = None;
        for name in names.lines().filter(|n| config.colima_access_container.is_match(n)) {
            let out = sh("docker", &["--context", &context, "exec", name, "sh", "-c", ACCESS_TIMES], secs(5));
            let Some(at) = out.ok().and_then(|t| parse_access_times(&t)) else {
                return Ok(ColimaInfo { running: true, nginx_container: Some(name.to_string()), last_access_ms: None });
            };
            last = last.max(Some((at, name)));
        }
        Ok(ColimaInfo { running: true, nginx_container: last.map(|(_, n)| n.to_string()), last_access_ms: last.map(|(at, _)| at) })
    };
    try_read().unwrap_or_default()
}

/// 只送 SIGTERM。送之前重新確認一次（identify，跟量測時同一個執行檔來源）：從量測到按下 y 之間，
/// pid 可能已經被別的行程重用，執行檔對不上的一律不送。回傳沒送出去的 pid 與原因。
pub fn terminate(targets: &[Proc], wait: Duration) -> Vec<Failed> {
    let mut failed = Vec::new();
    if targets.is_empty() {
        return failed;
    }
    let pids: Vec<Pid> = targets.iter().map(|t| t.pid).collect();
    let now = match identify(&pids) {
        Ok(m) => m,
        // 確認不了 pid 還是不是同一個執行檔：一個都不送，而且要說出來，不能當成「都已經結束」
        Err(e) => return targets.iter().map(|t| Failed { pid: t.pid, error: format!("沒送：無法重新確認（{e}）") }).collect(),
    };
    let mut sent = Vec::new();
    for t in targets {
        let Some((comm, uid, start)) = now.get(&t.pid) else { continue }; // 已經結束了
        // 啟動時間不同：同一個執行檔重新開過，pid 剛好又是這個
        let restarted = matches!((start, t.start), (Some(a), Some(b)) if *a != b);
        if *comm != t.comm || *uid != t.uid || restarted {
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

/// 正式版：這台機器（macOS 或 Linux）
pub struct LocalSystem {
    config: Config,
    /// 對話紀錄沒變大就不重讀：自動重量每 10 秒一次，十幾個 session 不需要每次都讀。
    title_cache: Mutex<HashMap<PathBuf, (u64, Option<String>)>>,
    /// Codex／agy 的 sqlite 同理：db 與 -wal 沒變就用上次查到的
    thread_cache: Mutex<HashMap<PathBuf, (Fingerprint, Vec<AgentThread>)>>,
}

#[cfg(target_os = "macos")]
pub type MacSystem = LocalSystem;
#[cfg(target_os = "linux")]
pub type LinuxSystem = LocalSystem;

impl LocalSystem {
    pub fn new(config: Config) -> Self {
        LocalSystem { config, title_cache: Mutex::new(HashMap::new()), thread_cache: Mutex::new(HashMap::new()) }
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

impl System for LocalSystem {
    fn collect(&self) -> Result<Snapshot, String> {
        let now = jiff::Timestamp::now().as_millisecond();
        let (measured, sessions, colima, threads) = thread::scope(|s| {
            let measured = s.spawn(platform::measure);
            let sessions = s.spawn(read_sessions);
            let colima = s.spawn(|| read_colima(&self.config));
            let threads = s.spawn(|| self.read_threads(now));
            fn j<T>(h: thread::ScopedJoinHandle<'_, T>) -> T {
                h.join().expect("量測的 thread 不會 panic")
            }
            (j(measured), j(sessions), j(colima), j(threads))
        });
        let mut input = measured?;
        input.titles = self.read_titles(&sessions);
        input.cwds = agent_cwds(&input.procs);
        input.sessions = sessions;
        input.colima = colima;
        input.threads = threads;
        input.now = now;
        input.uid = self.uid();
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
