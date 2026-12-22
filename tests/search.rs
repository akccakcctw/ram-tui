// 關鍵字搜尋的純函式：命中規則、合計、可以釋放的清單、snapshot --grep。

mod common;

use common::*;
use pretty_assertions::assert_eq;
use ram_tui::config::Config;
use ram_tui::json::{grep_json, snapshot_json};
use ram_tui::search::{MatchSummary, filter_snapshot, matched_pids};
use ram_tui::types::Snapshot;
use serde_json::json;

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort();
    v
}

fn idle(pid: i64, days: f64) -> ram_tui::types::SessionMeta {
    let mut m = meta(pid);
    m.updated_at = Some(NOW as f64 - days * DAY);
    m
}

// Claude session 100（cwd /Users/me/work，標題「修 GSC 報表」）底下有 node 101；
// Chrome 10、11；孤兒 node 30（跑 bench.cjs）；zsh 40
fn snap() -> Snapshot {
    snap_with(
        &[
            p(100, 1, CLAUDE, "1G").tty("ttys001").etime("11-00:00:00"),
            p(101, 100, "/opt/homebrew/bin/node", "300M").args("/opt/homebrew/bin/node /Users/me/mcp/Server.mjs"),
            p(10, 1, CHROME, "500M"),
            p(11, 10, CHROME_HELPER, "200M"),
            p(30, 1, "/opt/homebrew/bin/node", "400M").args("/opt/homebrew/bin/node /tmp/bench.cjs"),
            p(40, 1, "/bin/zsh", "5M"),
        ],
        |r| {
            r.sessions = vec![idle(100, 5.0)];
            r.titles = [("s-100".to_string(), "修 GSC 報表".to_string())].into();
        },
        &Config::default(),
    )
}

fn names(v: &Snapshot) -> Vec<String> {
    v.groups.iter().map(|g| g.name.clone()).collect()
}

#[test]
fn comm_and_args_match_case_insensitively() {
    let s = snap();
    assert_eq!(sorted(matched_pids(&s, "NODE", 9999).into_iter().collect()), vec![30, 101]);
    assert_eq!(sorted(matched_pids(&s, "server.MJS", 9999).into_iter().collect()), vec![101]);
    assert_eq!(sorted(matched_pids(&s, "renderer", 9999).into_iter().collect()), vec![11]);
}

#[test]
fn session_title_or_cwd_matches_whole_session() {
    let s = snap();
    assert_eq!(sorted(matched_pids(&s, "gsc", 9999).into_iter().collect()), vec![100, 101]);
    assert_eq!(sorted(matched_pids(&s, "/users/me/work", 9999).into_iter().collect()), vec![100, 101]);
}

#[test]
fn groups_and_sessions_show_matched_sum() {
    let (view, summary) = filter_snapshot(&snap(), "node", 9999).unwrap();
    // 依命中的合計重新排序：其他（node 30，400 MB）> Claude Code（node 101，300 MB）
    assert_eq!(names(&view), vec!["其他", "Claude Code"]);
    let claude = view.groups.iter().find(|g| g.name == "Claude Code").unwrap();
    assert_eq!((claude.mem, claude.pids.clone()), (300.0, vec![101]));
    let s = &claude.sessions.as_ref().unwrap()[0];
    assert_eq!((s.mem, s.pids.clone()), (300.0, vec![101]));
    assert_eq!(view.groups[0].procs.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![30]);
    assert_eq!(summary, MatchSummary { procs: 2, mem: 700.0 });
    // 標頭的總量不變
    assert_eq!(view.total, snap().total);
}

#[test]
fn summary_counts_each_pid_once() {
    // /Users/me 出現在 claude 的路徑、node 101 的 args、session 的 cwd：100 與 101 各算一次
    let (_, summary) = filter_snapshot(&snap(), "users/me", 9999).unwrap();
    assert_eq!(summary, MatchSummary { procs: 2, mem: 1324.0 });
}

#[test]
fn reclaimable_keeps_items_matched_by_pid_or_title() {
    let s = snap();
    let ids = |q: &str| filter_snapshot(&s, q, 9999).unwrap().0.reclaimable.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    assert_eq!(sorted_ids(ids("node")), vec!["idle-session:100", "orphan:30"]);
    assert_eq!(ids("bench"), vec!["orphan:30"]);
    // 標題命中（「ttys001 修 GSC 報表」）
    assert_eq!(ids("ttys001"), vec!["idle-session:100"]);
    assert_eq!(ids("chrome"), Vec::<String>::new());
    // 內容不動：結束的範圍還是整棵樹
    let (view, _) = filter_snapshot(&s, "server.mjs", 9999).unwrap();
    assert_eq!(sorted(view.reclaimable[0].pids.clone()), vec![100, 101]);
}

fn sorted_ids(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[test]
fn empty_query_means_no_filter() {
    assert!(filter_snapshot(&snap(), "", 9999).is_none());
}

#[test]
fn no_match_leaves_nothing() {
    let (view, summary) = filter_snapshot(&snap(), "沒有這個", 9999).unwrap();
    assert!(view.groups.is_empty() && view.reclaimable.is_empty());
    assert_eq!(summary, MatchSummary { procs: 0, mem: 0.0 });
}

#[test]
fn grep_json_adds_match_and_filters() {
    let s = snap();
    let (view, summary) = filter_snapshot(&s, "node", 9999).unwrap();
    let v = grep_json(&view, "node", &summary);
    assert_eq!(v["match"], json!({ "query": "node", "procs": 2, "memMb": 700 }));
    assert_eq!(v["groups"][1]["memMb"], json!(300));
    assert_eq!(v["groups"][1]["sessions"][0]["memMb"], json!(300));
    assert_eq!(v["groups"][1]["sessions"][0]["pids"], json!([101]));
    // 沒有 --grep 的輸出沒有 match
    assert!(snapshot_json(&s).get("match").is_none());
}

#[test]
fn reclaimable_title_hit_counts_its_pids() {
    // 「ttys001」只出現在可以釋放的那一項的標題（ttys001 修 GSC 報表）：它的行程要算進合計與分組
    let (view, summary) = filter_snapshot(&snap(), "ttys001", 9999).unwrap();
    assert_eq!(summary, MatchSummary { procs: 2, mem: 1324.0 });
    assert_eq!(names(&view), vec!["Claude Code"]);
    assert_eq!(view.reclaimable.len(), 1);
}

// zsh 60 跑 `ram-tui snapshot --grep node`，ram-tui 是 61
fn self_snap() -> Snapshot {
    snap_from(&[
        p(60, 1, "/bin/zsh", "5M").args("/bin/zsh -c ram-tui snapshot --grep node"),
        p(61, 60, "/usr/local/bin/ram-tui", "8M").args("ram-tui snapshot --grep node"),
        p(30, 1, "/opt/homebrew/bin/node", "400M"),
    ])
}

#[test]
fn self_and_ancestors_args_are_not_searched() {
    let s = self_snap();
    assert_eq!(sorted(matched_pids(&s, "node", 61).into_iter().collect()), vec![30]);
    // 上層照樣比 comm；自己連 comm 也不比
    assert_eq!(sorted(matched_pids(&s, "zsh", 61).into_iter().collect()), vec![60]);
    assert!(matched_pids(&s, "ram-tui", 61).is_empty());
    // 不是自己的時候照常比 args
    assert_eq!(sorted(matched_pids(&s, "node", 9999).into_iter().collect()), vec![30, 60, 61]);
}
