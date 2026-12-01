// 給 agent 的 JSON 輸出。欄位名稱與順序跟 TS 版一樣。

use serde_json::{Map, Value, json};

use crate::format::{iso_utc, js_round};
use crate::guard::Skipped;
use crate::search::MatchSummary;
use crate::transcript::Message;
use crate::types::{AgentSession, ColimaInfo, Snapshot};

/// MB 取整數
pub fn mb(n: f64) -> Value {
    json!(js_round(n) as i64)
}

fn opt(s: &Option<String>) -> Value {
    s.as_ref().map_or(Value::Null, |s| json!(s))
}

pub fn session_json(s: &AgentSession) -> Value {
    let mut v = json!({
        "agent": s.agent.as_str(),
        "rootPid": s.root_pid,
        "pids": s.pids,
        "memMb": mb(s.mem),
        "status": s.status,
        "cwd": s.cwd,
        "title": opt(&s.title),
        "sessionId": opt(&s.meta.as_ref().and_then(|m| m.session_id.clone())),
        "background": s.background,
        "tty": s.tty,
        "etimeSec": s.etime_sec,
    });
    // 只有 Codex app-server 帶：它不是一個 session，不會出現在 reclaimable
    if s.daemon {
        v["daemon"] = json!(true);
    }
    v
}

pub fn colima_json(c: &ColimaInfo) -> Value {
    let mut o = Map::new();
    o.insert("running".into(), json!(c.running));
    if let Some(n) = &c.nginx_container {
        o.insert("nginxContainer".into(), json!(n));
    }
    if let Some(t) = c.last_access_ms {
        o.insert("lastAccessMs".into(), json!(t));
    }
    Value::Object(o)
}

pub fn snapshot_json(snap: &Snapshot) -> Value {
    let reclaimable: Vec<Value> = snap
        .reclaimable
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "kind": r.kind.as_str(),
                "title": r.title,
                "reason": r.reason,
                "memMb": mb(r.mem),
                "pids": r.pids,
                "action": r.action.as_str(),
                "advisory": r.advisory,
            })
        })
        .collect();
    let groups: Vec<Value> = snap
        .groups
        .iter()
        .map(|g| {
            let mut o = Map::new();
            o.insert("name".into(), json!(g.name));
            o.insert("memMb".into(), mb(g.mem));
            if let Some(sessions) = &g.sessions {
                o.insert("sessions".into(), Value::Array(sessions.iter().map(session_json).collect()));
            }
            let procs: Vec<Value> = g
                .procs
                .iter()
                .map(|p| json!({ "pid": p.pid, "ppid": p.ppid, "comm": p.comm, "memMb": mb(p.mem), "etimeSec": p.etime_sec }))
                .collect();
            o.insert("procs".into(), Value::Array(procs));
            Value::Object(o)
        })
        .collect();
    json!({
        "at": iso_utc(snap.at),
        "totalMb": mb(snap.total),
        "physMem": opt(&snap.phys_mem),
        "swap": opt(&snap.swap),
        "reclaimable": reclaimable,
        "groups": groups,
        "colima": colima_json(&snap.colima),
    })
}

/// snapshot --grep：篩過的 snapshot 加上最上層的 match
pub fn grep_json(view: &Snapshot, query: &str, summary: &MatchSummary) -> Value {
    let mut v = snapshot_json(view);
    v["match"] = json!({ "query": query, "procs": summary.procs, "memMb": mb(summary.mem) });
    v
}

pub fn skipped_json(s: &Skipped) -> Value {
    json!({ "pid": s.pid, "reason": s.reason })
}

pub fn message_json(m: &Message) -> Value {
    json!({ "role": m.role, "at": m.at, "text": m.text })
}

/// JSON.stringify(v, null, 2) 加換行
pub fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).expect("Value 一定能序列化");
    s.push('\n');
    s
}
