// 關鍵字搜尋：snapshot + 關鍵字 → 只留命中的部分。純函式，畫面與 snapshot --grep 共用。

use std::collections::HashSet;

use crate::types::{AgentSession, Pid, Proc, Snapshot};

/// 命中幾個行程、合計多少（同一個 pid 只算一次）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchSummary {
    pub procs: usize,
    pub mem: f64,
}

/// 不分大小寫的子字串比對；needle 已經是小寫
fn has(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(needle)
}

pub fn proc_matches(p: &Proc, needle: &str) -> bool {
    has(&p.comm, needle) || has(&p.args, needle)
}

/// session 的標題或工作目錄命中：整個 session 算命中
pub fn session_matches(s: &AgentSession, needle: &str) -> bool {
    s.title.as_deref().is_some_and(|t| has(t, needle)) || has(&s.cwd, needle)
}

/// self_pid 的上層（呼叫 ram-tui 的 shell、所在的 session…）
fn ancestors(snap: &Snapshot, self_pid: Pid) -> HashSet<Pid> {
    let mut out = HashSet::new();
    let mut cur = snap.procs.get(self_pid).and_then(|p| snap.procs.get(p.ppid));
    while let Some(p) = cur {
        if p.pid <= 1 || !out.insert(p.pid) {
            break;
        }
        cur = snap.procs.get(p.ppid);
    }
    out
}

/// 命中的 pid：comm、args 命中的行程；標題或 cwd 命中的 session 裡所有行程；
/// 標題命中的可釋放項目裡所有行程（合計才跟列出來的一致）。
/// ram-tui 自己（self_pid）不算；它的上層（shell、agent）只比 comm 不比 args：
/// `snapshot --grep x` 時它們的命令列裡就有 x，比 args 一定搜到自己。
pub fn matched_pids(snap: &Snapshot, query: &str, self_pid: Pid) -> HashSet<Pid> {
    let needle = query.to_lowercase();
    let up = ancestors(snap, self_pid);
    let mut out: HashSet<Pid> = snap
        .procs
        .iter()
        .filter(|p| if up.contains(&p.pid) { has(&p.comm, &needle) } else { proc_matches(p, &needle) })
        .map(|p| p.pid)
        .collect();
    for s in snap.sessions().filter(|s| session_matches(s, &needle)) {
        out.extend(&s.pids);
    }
    for r in snap.reclaimable.iter().filter(|r| has(&r.title, &needle)) {
        out.extend(&r.pids);
    }
    out.remove(&self_pid);
    out
}

/// 只留命中的部分（self_pid 見 matched_pids）。分組與 session 的 pids、mem 換成命中行程的；沒有命中的分組與 session 拿掉，
/// 分組依命中的合計重新排序。可以釋放的清單留任一 pid 命中或標題命中的項目，內容不動（結束的範圍不變）。
/// 空字串等於不篩，回 None。
pub fn filter_snapshot(snap: &Snapshot, query: &str, self_pid: Pid) -> Option<(Snapshot, MatchSummary)> {
    if query.is_empty() {
        return None;
    }
    let needle = query.to_lowercase();
    let hit = matched_pids(snap, query, self_pid);
    let mem_of = |pids: &[Pid]| pids.iter().filter_map(|pid| snap.procs.get(*pid)).fold(0.0, |a, p| a + p.mem);

    let mut view = snap.clone();
    view.groups = snap
        .groups
        .iter()
        .filter_map(|g| {
            let mut g = g.clone();
            g.procs.retain(|p| hit.contains(&p.pid));
            if g.procs.is_empty() {
                return None;
            }
            g.pids.retain(|pid| hit.contains(pid));
            g.mem = mem_of(&g.pids);
            if let Some(sessions) = &mut g.sessions {
                sessions.retain_mut(|s| {
                    s.pids.retain(|pid| hit.contains(pid));
                    s.mem = mem_of(&s.pids);
                    !s.pids.is_empty()
                });
                sessions.sort_by(|a, b| b.mem.total_cmp(&a.mem));
            }
            Some(g)
        })
        .collect();
    view.groups.sort_by(|a, b| b.mem.total_cmp(&a.mem));
    view.reclaimable.retain(|r| r.pids.iter().any(|pid| hit.contains(pid)) || has(&r.title, &needle));

    let pids: Vec<Pid> = hit.iter().copied().filter(|pid| snap.procs.contains(*pid)).collect();
    let summary = MatchSummary { procs: pids.len(), mem: mem_of(&pids) };
    Some((view, summary))
}
