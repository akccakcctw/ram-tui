// 把 top／ps／sysctl 的文字輸出變成資料。全部是純函式，測試直接餵實際擷取的輸出。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::format::to_fixed;
use crate::types::{Pid, SessionMeta};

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
