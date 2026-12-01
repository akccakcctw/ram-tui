// 決定一次「結束」實際會送訊號給誰。所有 kill 都要先經過這裡。

use std::collections::HashSet;

use crate::format::basename;
use crate::model::descendants;
use crate::types::{Children, Pid, Proc, ProcTable};

#[derive(Debug, Clone, PartialEq)]
pub struct Skipped {
    pub pid: Pid,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KillPlan {
    pub targets: Vec<Proc>,
    pub skipped: Vec<Skipped>,
    pub mem: f64,
}

/// self_pid 與它所有上層（ram-tui 自己、啟動它的 shell、外面那個 Claude session…）
pub fn protected_pids(self_pid: Pid, procs: &ProcTable) -> HashSet<Pid> {
    let mut out = HashSet::new();
    let mut cur = Some(self_pid);
    while let Some(pid) = cur {
        if pid <= 0 || !out.insert(pid) {
            break;
        }
        cur = procs.get(pid).map(|p| p.ppid);
    }
    out
}

/// 系統行程：pid ≤ 1（launchd、systemd），和任何一個 systemd（包括使用者自己的 `systemd --user`：
/// 在 SSH／tmux 裡它不是 ram-tui 的上層，結束它等於結束整個使用者 session）
pub fn is_system(pid: Pid, procs: &ProcTable) -> bool {
    pid <= 1 || procs.get(pid).is_some_and(|p| basename(&p.comm) == "systemd")
}

/// 跟 descendants 一樣的順序，但不往系統行程底下走
fn subtree(pid: Pid, children: &Children, procs: &ProcTable) -> Vec<Pid> {
    let mut out = Vec::new();
    if is_system(pid, procs) {
        return out;
    }
    let mut seen = HashSet::from([pid]);
    let mut stack: Vec<Pid> = children.get(&pid).cloned().unwrap_or_default();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) {
            continue;
        }
        out.push(p);
        if !is_system(p, procs)
            && let Some(c) = children.get(&p)
        {
            stack.extend(c);
        }
    }
    out
}

/// pids 加上它們的整棵子孫，再濾掉不能碰的：
/// 不是目前使用者的、ram-tui 自己與上層、系統行程（is_system，它們的子孫也不展開）、已經不在的。
pub fn plan_kill(pids: &[Pid], procs: &ProcTable, children: &Children, uid: i64, self_pid: Pid) -> KillPlan {
    let mut guard = protected_pids(self_pid, procs);
    let mut all: Vec<Pid> = Vec::new();
    let mut seen = HashSet::new();
    for &pid in pids {
        for p in std::iter::once(pid).chain(subtree(pid, children, procs)) {
            if seen.insert(p) {
                all.push(p);
            }
        }
    }
    // 自己的子孫（例如 ram-tui 起的 top）也不碰。
    guard.extend(descendants(self_pid, children));

    let mut targets = Vec::new();
    let mut skipped = Vec::new();
    for pid in all {
        let reason = match procs.get(pid) {
            None => Some("已不在"),
            Some(p) if p.uid < 0 => Some("已不在"),
            Some(_) if is_system(pid, procs) => Some("系統行程"),
            Some(p) if p.uid != uid => Some("不是你的行程"),
            Some(_) if guard.contains(&pid) => Some("ram-tui 自己或它的上層"),
            Some(p) => {
                targets.push(p.clone());
                None
            }
        };
        if let Some(reason) = reason {
            skipped.push(Skipped { pid, reason });
        }
    }
    targets.sort_by(|a, b| b.mem.total_cmp(&a.mem));
    let mem = targets.iter().fold(0.0, |a, p| a + p.mem);
    KillPlan { targets, skipped, mem }
}

/// 超過任一個門檻（剛好等於不算）就要按大寫 Y
pub fn needs_strong_confirm(plan: &KillPlan, big_kill_procs: f64, big_kill_mb: f64) -> bool {
    plan.targets.len() as f64 > big_kill_procs || plan.mem > big_kill_mb
}

/// 不重複的略過原因，依出現順序
pub fn skip_reasons(skipped: &[Skipped]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in skipped {
        if !out.contains(&s.reason) {
            out.push(s.reason);
        }
    }
    out
}
