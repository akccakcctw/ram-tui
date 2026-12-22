// 把 top／ps／sysctl 的文字輸出變成資料。全部是純函式，測試直接餵實際擷取的輸出。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::format::{to_fixed, truncate};
use crate::model::RawInput;
use crate::types::{AgentKind, AgentThread, Pid, Proc, ProcTable, SessionMeta};

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).unwrap());
    };
}

re!(MEM, r"^([0-9.]+)([BKMGT])?[+-]?$");
re!(TOP_ROW, r"^\s*([0-9]+)\*?\s+(\S+)");
re!(ETIME, r"^(?:([0-9]+)-)?(?:([0-9]+):)?([0-9]+):([0-9]+)$");
re!(PS_COMM, r"^\s*([0-9]+)\s+([0-9]+)\s+([0-9]+)\s+(\S+)\s+(\S+)\s+(.*?)\s*$");
re!(PS_ARGS, r"^\s*([0-9]+)\s+(.*?)\s*$");
re!(SWAP_TOTAL, r"total = ([0-9.]+)M");
re!(SWAP_USED, r"used = ([0-9.]+)M");

/// JS 的 parseFloat：取開頭最長、看得懂的那一段
fn parse_float_prefix(s: &str) -> Option<f64> {
    let mut end = 0;
    let mut dot = false;
    for (i, c) in s.char_indices() {
        match c {
            '0'..='9' => end = i + 1,
            '.' if !dot => dot = true,
            _ => break,
        }
    }
    if end == 0 {
        return None;
    }
    s[..end].parse().ok()
}

/// JS 的 Number()：整段要是數字，否則 NaN
fn js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    t.parse().unwrap_or(f64::NAN)
}

fn pid_of(s: &str) -> Pid {
    s.parse().unwrap_or(Pid::MAX)
}

/// "645M"、"8754K"、"1.5G"、"512B"、"123M+" → MB。認不得就回 None。
pub fn parse_mem(text: &str) -> Option<f64> {
    let m = MEM.captures(text.trim())?;
    let value = parse_float_prefix(&m[1])?;
    let unit = match m.get(2).map(|u| u.as_str()).unwrap_or("B") {
        "B" => 1.0 / (1024.0 * 1024.0),
        "K" => 1.0 / 1024.0,
        "M" => 1.0,
        "G" => 1024.0,
        _ => 1024.0 * 1024.0,
    };
    Some(value * unit)
}

#[derive(Debug, Default)]
pub struct TopResult {
    /// pid → MB，依 top 的順序
    pub mem: Vec<(Pid, f64)>,
    /// PhysMem 那一行冒號後面的文字
    pub phys_mem: Option<String>,
}

pub fn parse_top(text: &str) -> TopResult {
    let mut out = TopResult::default();
    let mut index: HashMap<Pid, usize> = HashMap::new();
    for line in text.split('\n') {
        if let Some(rest) = line.strip_prefix("PhysMem:") {
            out.phys_mem = Some(rest.trim().to_string());
            continue;
        }
        let Some(m) = TOP_ROW.captures(line) else { continue };
        let Some(value) = parse_mem(&m[2]) else { continue };
        let pid = pid_of(&m[1]);
        match index.get(&pid) {
            Some(&i) => out.mem[i].1 = value,
            None => {
                index.insert(pid, out.mem.len());
                out.mem.push((pid, value));
            }
        }
    }
    out
}

/// ps 的 etime：[[dd-]hh:]mm:ss → 秒
pub fn parse_etime(text: &str) -> i64 {
    let Some(m) = ETIME.captures(text.trim()) else { return 0 };
    let n = |i: usize| m.get(i).map(|x| x.as_str().parse::<i64>().unwrap_or(0)).unwrap_or(0);
    n(1) * 86400 + n(2) * 3600 + n(3) * 60 + n(4)
}

#[derive(Debug, Clone, PartialEq)]
pub struct PsRow {
    pub pid: Pid,
    pub ppid: Pid,
    pub uid: i64,
    pub etime_sec: i64,
    pub tty: String,
    pub comm: String,
}

/// `ps -axww -o pid=,ppid=,uid=,etime=,tty=,comm=`
pub fn parse_ps_comm(text: &str) -> Vec<PsRow> {
    text.split('\n')
        .filter_map(|line| {
            let m = PS_COMM.captures(line)?;
            Some(PsRow {
                pid: pid_of(&m[1]),
                ppid: pid_of(&m[2]),
                uid: m[3].parse().unwrap_or(i64::MAX),
                etime_sec: parse_etime(&m[4]),
                tty: m[5].to_string(),
                comm: m[6].to_string(),
            })
        })
        .collect()
}

/// `ps -axww -o pid=,args=`
pub fn parse_ps_args(text: &str) -> HashMap<Pid, String> {
    text.split('\n')
        .filter_map(|line| {
            let m = PS_ARGS.captures(line)?;
            Some((pid_of(&m[1]), m[2].to_string()))
        })
        .collect()
}

/// `sysctl vm.swapusage` → "10.3 / 11.0 GB"（已用 / 總量）
pub fn parse_swap(text: &str) -> Option<String> {
    let total = SWAP_TOTAL.captures(text)?;
    let used = SWAP_USED.captures(text)?;
    let gb = |mb: &str| to_fixed(js_number(mb) / 1024.0, 1);
    Some(format!("{} / {} GB", gb(&used[1]), gb(&total[1])))
}

/// macOS 量到的原始文字：top、兩次 ps、sysctl vm.swapusage、launchctl list
#[derive(Debug, Clone, Default)]
pub struct MacText {
    pub top: String,
    pub ps_comm: String,
    pub ps_args: String,
    pub swap: String,
    pub launchctl: String,
}

impl MacText {
    /// 解析成平台無關的行程列表、記憶體、常駐服務，填進 input
    pub fn apply(&self, input: &mut RawInput) {
        let top = parse_top(&self.top);
        let top_mem: HashMap<Pid, f64> = top.mem.iter().copied().collect();
        let mut args = parse_ps_args(&self.ps_args);
        // 同一個 pid 出現兩次：後面的取代前面的，位置不變
        let mut procs = ProcTable::default();
        for row in parse_ps_comm(&self.ps_comm) {
            procs.insert(Proc {
                args: args.remove(&row.pid).unwrap_or_default(),
                mem: top_mem.get(&row.pid).copied().unwrap_or(0.0),
                pid: row.pid,
                ppid: row.ppid,
                uid: row.uid,
                etime_sec: row.etime_sec,
                tty: row.tty,
                comm: row.comm,
                start: None,
            });
        }
        // top 有、ps 已經消失的行程：用量照算，歸「其他」，不讓畫面出錯。
        for &(pid, mem) in &top.mem {
            if !procs.contains(pid) {
                procs.insert(Proc {
                    pid,
                    ppid: 0,
                    uid: -1,
                    etime_sec: 0,
                    tty: "??".into(),
                    comm: format!("(pid {pid} 已結束)"),
                    args: String::new(),
                    mem,
                    start: None,
                });
            }
        }
        input.procs = procs.iter().cloned().collect();
        input.phys_mem = top.phys_mem;
        input.swap = parse_swap(&self.swap);
        input.services = parse_launchctl_list(&self.launchctl);
    }
}

/// 讀不懂就回 None
pub fn parse_session_meta(text: &str) -> Option<SessionMeta> {
    let v: Value = serde_json::from_str(text).ok()?;
    let o = v.as_object()?;
    let pid = o.get("pid")?.as_f64()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
    Some(SessionMeta {
        // 不是整數的 pid 不會對到任何行程
        pid: if pid.fract() == 0.0 { pid as Pid } else { Pid::MIN },
        session_id: s("sessionId"),
        cwd: s("cwd"),
        status: s("status"),
        updated_at: o.get("updatedAt").and_then(Value::as_f64),
        name: s("name"),
        transcript: None,
    })
}

/// `launchctl list` 的第一欄：launchd 以使用者身分常駐的服務（LaunchAgent）現在的 pid。沒在跑的是 `-`。
pub fn parse_launchctl_list(text: &str) -> HashSet<Pid> {
    text.split('\n')
        .filter_map(|line| {
            let n = js_number(line.split('\t').next().unwrap_or(""));
            (n.fract() == 0.0 && n > 1.0).then_some(n as Pid)
        })
        .collect()
}

/// colima 的 profile 簡稱：沒指定、`colima` 都是 default；`colima-x` 就是 `x`
fn colima_profile(name: &str) -> &str {
    match name {
        "" | "colima" => "default",
        n => n.strip_prefix("colima-").unwrap_or(n),
    }
}

/// `colima list -j`（一行一個 profile）裡，這個 profile 是不是在跑
pub fn colima_profile_running(list: &str, profile: &str) -> bool {
    list.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).any(|v| {
        v.get("status").and_then(Value::as_str) == Some("Running")
            && v.get("name").and_then(Value::as_str).is_some_and(|n| colima_profile(n) == colima_profile(profile))
    })
}

/// colima 替這個 profile 建的 docker context
pub fn colima_context(profile: &str) -> String {
    match colima_profile(profile) {
        "default" => "colima".into(),
        p => format!("colima-{p}"),
    }
}

/// 每個存取紀錄的修改時間（秒，一行一個）→ 最近的一個，ms。
/// 有任何一行不是時間（紀錄寫到 stdout、沒有紀錄檔）就不知道最後一次存取是什麼時候：None
pub fn parse_access_times(text: &str) -> Option<i64> {
    let times: Option<Vec<i64>> = text.lines().map(|l| l.trim().parse().ok().filter(|s| *s > 0)).collect();
    times?.into_iter().max()?.checked_mul(1000)
}

/// sqlite3 -json 的輸出 → 每一列。沒有資料時 sqlite3 什麼都不印，當作空的。
fn sqlite_rows(json: &str) -> Vec<serde_json::Map<String, Value>> {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Array(rows)) => rows.into_iter().filter_map(|r| match r {
            Value::Object(o) => Some(o),
            _ => None,
        }).collect(),
        _ => vec![],
    }
}

/// 標題放在一列裡：連續空白換成一個空格，截短
fn one_line_title(s: Option<&str>) -> Option<String> {
    let line = s?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| truncate(&line, 40))
}

/// 互動 TUI 開的 thread 才能對應到終端機裡的 codex 行程。依這台機器 threads 表的實際分佈（2026-12）：
/// - 舊版 TUI 是 source=cli；新版 TUI 走內建 app-server，source=vscode、originator=codex-tui。
/// - `codex exec` 是 source=exec；subagent 的 source 是 `{"subagent":…}` 的 JSON、thread_source=subagent，
///   originator 也可能是 codex-tui，所以要先排除。
/// - VS Code 擴充／codex app 的 thread（source=vscode、originator 不是 codex-tui）屬於 daemon，不配給行程。
pub fn is_tui_thread(source: &str, originator: &str, thread_source: &str) -> bool {
    if source == "exec" || source.starts_with('{') || thread_source == "subagent" {
        return false;
    }
    source == "cli" || originator == "codex-tui"
}

/// Codex `threads` 表（欄位：id, rollout_path, cwd, title, updated_at_ms, source, originator, thread_source）。
/// 只留互動 TUI 的 thread（見 is_tui_thread）。
pub fn parse_codex_threads(json: &str) -> Vec<AgentThread> {
    sqlite_rows(json)
        .iter()
        .filter_map(|o| {
            let s = |k: &str| o.get(k).and_then(Value::as_str);
            if !is_tui_thread(s("source").unwrap_or(""), s("originator").unwrap_or(""), s("thread_source").unwrap_or("")) {
                return None;
            }
            Some(AgentThread {
                agent: AgentKind::Codex,
                id: s("id")?.to_string(),
                cwds: s("cwd").map(|c| vec![c.to_string()]).unwrap_or_default(),
                title: one_line_title(s("title")),
                updated_at: o.get("updated_at_ms")?.as_f64()?,
                // threads 表沒有執行狀態
                status: None,
                transcript: s("rollout_path").filter(|p| !p.is_empty()).map(Into::into),
            })
        })
        .collect()
}

/// agy `conversation_summaries` 表（欄位：conversation_id, title, preview, workspace_uris, status, updated_ms）。
/// updated_ms 由 SQL 算好：last_modified_time 與 last_user_input_time 取較晚者。
pub fn parse_agy_conversations(json: &str) -> Vec<AgentThread> {
    sqlite_rows(json)
        .iter()
        .filter_map(|o| {
            let s = |k: &str| o.get(k).and_then(Value::as_str);
            let uris: Vec<String> = s("workspace_uris").and_then(|u| serde_json::from_str(u).ok()).unwrap_or_default();
            Some(AgentThread {
                agent: AgentKind::Antigravity,
                id: s("conversation_id")?.to_string(),
                cwds: uris.iter().filter_map(|u| file_uri_path(u)).collect(),
                // 還沒取標題的 conversation 用 preview（第一句話）
                title: one_line_title(s("title")).or_else(|| one_line_title(s("preview"))),
                updated_at: o.get("updated_ms")?.as_f64()?,
                status: s("status").filter(|st| !st.is_empty()).map(|st| {
                    // IDLE 以外（例如 RUNNING）都當作正在跑，不判定閒置
                    if st.ends_with("_IDLE") { "idle".to_string() } else { "busy".to_string() }
                }),
                transcript: None,
            })
        })
        .collect()
}

/// `file:///Users/x/my%20repo` → `/Users/x/my repo`；不是 file:// 回 None
pub fn file_uri_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = rest.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok().filter(|p| p.starts_with('/'))
}
