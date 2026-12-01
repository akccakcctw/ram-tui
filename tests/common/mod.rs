// 測試共用：用幾個行程拼出 top／ps 的文字輸出，走跟真機一樣的解析路徑（同 legacy/test/helpers.ts）。
#![allow(dead_code)]

use std::ops::{Deref, DerefMut};
use std::path::PathBuf;

use ram_tui::config::Config;
use ram_tui::model::{RawInput, build_snapshot};
use ram_tui::parse::MacText;
use ram_tui::types::{ColimaInfo, SessionMeta, Snapshot};
use serde_json::Value;

pub const ME: i64 = 501;
/// 2026-11-05T00:00:00Z
pub const NOW: i64 = 1_793_836_800_000;
pub const DAY: f64 = 86_400_000.0;

pub const CLAUDE: &str = "/Users/me/.local/share/claude/versions/2.1.314";
pub const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
pub const CHROME_HELPER: &str = "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)";

#[derive(Debug, Clone, Default)]
pub struct P {
    pub pid: i64,
    pub ppid: i64,
    pub comm: String,
    pub mem: Option<String>,
    pub uid: Option<i64>,
    pub etime: Option<String>,
    pub tty: Option<String>,
    pub args: Option<String>,
}

/// p(pid, ppid, comm, mem)
pub fn p(pid: i64, ppid: i64, comm: &str, mem: &str) -> P {
    P { pid, ppid, comm: comm.into(), mem: (!mem.is_empty()).then(|| mem.into()), ..Default::default() }
}

impl P {
    pub fn tty(mut self, t: &str) -> Self {
        self.tty = Some(t.into());
        self
    }
    pub fn uid(mut self, u: i64) -> Self {
        self.uid = Some(u);
        self
    }
    pub fn etime(mut self, e: &str) -> Self {
        self.etime = Some(e.into());
        self
    }
    pub fn args(mut self, a: &str) -> Self {
        self.args = Some(a.into());
        self
    }
    pub fn from_json(v: &Value) -> P {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        P {
            pid: v["pid"].as_i64().unwrap(),
            ppid: v["ppid"].as_i64().unwrap(),
            comm: s("comm").unwrap(),
            mem: s("mem"),
            uid: v.get("uid").and_then(Value::as_i64),
            etime: s("etime"),
            tty: s("tty"),
            args: s("args"),
        }
    }
}

/// macOS 的文字輸出加上其他輸入。測試可以改文字（top、launchctl）或其他欄位（透過 Deref），build() 再解析
#[derive(Debug, Clone, Default)]
pub struct MacRaw {
    pub text: MacText,
    pub input: RawInput,
}

impl Deref for MacRaw {
    type Target = RawInput;
    fn deref(&self) -> &RawInput {
        &self.input
    }
}

impl DerefMut for MacRaw {
    fn deref_mut(&mut self) -> &mut RawInput {
        &mut self.input
    }
}

impl MacRaw {
    pub fn build(&self) -> RawInput {
        let mut input = self.input.clone();
        self.text.apply(&mut input);
        input
    }
}

pub fn raw_from(procs: &[P]) -> MacRaw {
    let mut top = vec![
        "PhysMem: 15G used (3000M wired, 5000M compressor), 100M unused.".to_string(),
        String::new(),
        "PID    MEM   COMMAND".to_string(),
    ];
    for p in procs.iter().filter(|p| p.mem.is_some()) {
        let short: String = p.comm.chars().take(16).collect();
        top.push(format!("{}  {}  {}", p.pid, p.mem.as_ref().unwrap(), short));
    }
    let ps_comm: Vec<String> = procs
        .iter()
        .map(|p| {
            format!(
                "{} {} {} {} {} {}",
                p.pid,
                p.ppid,
                p.uid.unwrap_or(ME),
                p.etime.as_deref().unwrap_or("01:00"),
                p.tty.as_deref().unwrap_or("??"),
                p.comm
            )
        })
        .collect();
    let ps_args: Vec<String> = procs.iter().map(|p| format!("{} {}", p.pid, p.args.as_deref().unwrap_or(&p.comm))).collect();
    MacRaw {
        text: MacText {
            top: top.join("\n"),
            ps_comm: ps_comm.join("\n"),
            ps_args: ps_args.join("\n"),
            swap: "vm.swapusage: total = 8192.00M  used = 4096.00M  free = 4096.00M  (encrypted)".into(),
            launchctl: String::new(),
        },
        input: RawInput { now: NOW, uid: ME, ..Default::default() },
    }
}

pub fn snap_from(procs: &[P]) -> Snapshot {
    build_snapshot(&raw_from(procs).build(), &Config::default())
}

pub fn snap_with(procs: &[P], f: impl FnOnce(&mut MacRaw), config: &Config) -> Snapshot {
    let mut raw = raw_from(procs);
    f(&mut raw);
    build_snapshot(&raw.build(), config)
}

pub fn meta(pid: i64) -> SessionMeta {
    SessionMeta {
        pid,
        session_id: Some(format!("s-{pid}")),
        cwd: Some("/Users/me/work".into()),
        status: Some("idle".into()),
        updated_at: Some(NOW as f64),
        name: None,
        transcript: None,
    }
}

pub fn meta_from_json(v: &Value) -> SessionMeta {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    SessionMeta {
        pid: v["pid"].as_i64().unwrap(),
        session_id: s("sessionId"),
        cwd: s("cwd"),
        status: s("status"),
        updated_at: v.get("updatedAt").and_then(Value::as_f64),
        name: s("name"),
        transcript: None,
    }
}

pub fn colima_from_json(v: &Value) -> ColimaInfo {
    ColimaInfo {
        running: v["running"].as_bool().unwrap(),
        nginx_container: v.get("nginxContainer").and_then(Value::as_str).map(str::to_string),
        last_access_ms: v.get("lastAccessMs").and_then(Value::as_i64),
    }
}

/// golden 情境的輸入（procs ＋ extra）
pub fn raw_from_scenario(s: &Value) -> MacRaw {
    let procs: Vec<P> = s["procs"].as_array().unwrap().iter().map(P::from_json).collect();
    let mut raw = raw_from(&procs);
    if let Some(extra) = s.get("extra") {
        if let Some(list) = extra.get("sessions").and_then(Value::as_array) {
            raw.sessions = list.iter().map(meta_from_json).collect();
        }
        if let Some(c) = extra.get("colima") {
            raw.colima = colima_from_json(c);
        }
        if let Some(l) = extra.get("launchctl").and_then(Value::as_str) {
            raw.text.launchctl = l.into();
        }
        if let Some(t) = extra.get("top").and_then(Value::as_str) {
            raw.text.top = t.into();
        }
    }
    raw
}

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn fixture(name: &str) -> String {
    std::fs::read_to_string(root().join("tests/fixtures").join(name)).unwrap()
}

pub fn golden(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(root().join("tests/golden").join(name)).unwrap()).unwrap()
}

pub fn colima_running() -> ColimaInfo {
    ColimaInfo { running: true, ..Default::default() }
}
