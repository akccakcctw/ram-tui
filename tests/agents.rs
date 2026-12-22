// Codex、Antigravity（agy）：分組、行程 → thread 的對應、閒置判定、對話紀錄。fixture 的內容都是造的。

mod common;

use std::collections::{HashMap, HashSet};

use common::*;
use pretty_assertions::assert_eq;
use ram_tui::config::Config;
use ram_tui::json::session_json;
use ram_tui::model::{CLAUDE_GROUP, agent_of, is_codex_daemon, match_threads};
use ram_tui::parse::{file_uri_path, is_tui_thread, parse_agy_conversations, parse_codex_threads};
use ram_tui::system::refresh_cached;
use ram_tui::transcript::{agy_messages, codex_messages};
use ram_tui::types::{AgentKind, AgentSession, AgentThread, Group, Snapshot};
use ram_tui::ui::rows::build_rows;
use serde_json::json;

const CODEX: &str = "/Users/me/Library/pnpm/global/5/node_modules/@openai/codex/vendor/aarch64-apple-darwin/bin/codex";
const CODEX_DAEMON: &str = "/Users/me/.codex/packages/app-server-daemon/releases/0.172.0-aarch64-apple-darwin/bin/codex";
const CODEX_HOST: &str = "/Users/me/.codex/packages/app-server-daemon/releases/0.172.0-aarch64-apple-darwin/bin/codex-code-mode-host";
const AGY: &str = "/Users/me/.local/bin/agy";
const PYTHON: &str = "/opt/homebrew/bin/python3.13";

fn group<'a>(snap: &'a Snapshot, name: &str) -> &'a Group {
    snap.groups.iter().find(|g| g.name == name).unwrap_or_else(|| panic!("沒有 {name} 分組"))
}

fn sessions<'a>(snap: &'a Snapshot, name: &str) -> &'a [AgentSession] {
    group(snap, name).sessions.as_deref().unwrap_or_else(|| panic!("{name} 沒有 session"))
}

fn thread(agent: AgentKind, id: &str, cwd: &str, ago_ms: f64) -> AgentThread {
    AgentThread {
        agent,
        id: id.into(),
        cwds: vec![cwd.into()],
        title: Some(format!("標題 {id}")),
        updated_at: NOW as f64 - ago_ms,
        status: None,
        transcript: Some(format!("/Users/me/.codex/sessions/{id}.jsonl").into()),
    }
}

fn cwds(list: &[(i64, &str)]) -> HashMap<i64, String> {
    list.iter().map(|(pid, c)| (*pid, c.to_string())).collect()
}

// ───────────── 分組 ─────────────

#[test]
fn agent_of_rules() {
    assert_eq!(agent_of(CLAUDE), Some(AgentKind::Claude));
    assert_eq!(agent_of(CODEX), Some(AgentKind::Codex));
    assert_eq!(agent_of(CODEX_DAEMON), Some(AgentKind::Codex));
    assert_eq!(agent_of("codex"), Some(AgentKind::Codex));
    assert_eq!(agent_of(CODEX_HOST), None);
    assert_eq!(agent_of(AGY), Some(AgentKind::Antigravity));
    assert_eq!(agent_of("/Users/me/.gemini/antigravity-cli/bin/agentapi"), None);
    assert_eq!(agent_of("/Users/me/.gemini/antigravity-cli/bin/webm_encoder"), None);
    assert_eq!(agent_of("/Applications/Antigravity.app/Contents/MacOS/Electron"), None);
    assert_eq!(agent_of("/usr/bin/codexx"), None);
}

#[test]
fn codex_tui_is_a_session() {
    let snap = snap_from(&[p(100, 50, CODEX, "200M").tty("ttys003"), p(101, 100, "/opt/homebrew/bin/node", "80M"), p(50, 1, "/bin/zsh", "5M")]);
    let list = sessions(&snap, "Codex");
    assert_eq!(list.len(), 1);
    let s = &list[0];
    assert_eq!((s.agent, s.daemon, s.root_pid, s.mem, s.tty.as_str()), (AgentKind::Codex, false, 100, 280.0, "ttys003"));
    assert_eq!(group(&snap, "Codex").mem, 280.0);
}

#[test]
fn codex_daemon_with_children_is_one_daemon_session() {
    let snap = snap_from(&[
        p(200, 1, CODEX_DAEMON, "15M").args(&format!("{CODEX_DAEMON} app-server daemon pid-update-loop")),
        p(201, 200, CODEX_DAEMON, "50M").args(&format!("{CODEX_DAEMON} app-server --listen unix:// --managed-daemon")),
        p(202, 201, CODEX_HOST, "10M"),
    ]);
    let list = sessions(&snap, "Codex");
    assert_eq!(list.len(), 1);
    let s = &list[0];
    assert!(s.daemon && s.background);
    assert_eq!(sorted(s.pids.clone()), vec![200, 201, 202]);
    assert_eq!(s.title.as_deref(), Some("app-server"));
    // ppid = 1 也不算孤兒
    assert!(snap.reclaimable.is_empty());
}

#[test]
fn codex_app_server_under_vscode_is_daemon_by_args() {
    let vscode = "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin)";
    let ext = "/Users/me/.vscode/extensions/openai.chatgpt-1.0.0/bin/macos-aarch64/codex";
    let snap = snap_from(&[p(10, 1, vscode, "300M"), p(11, 10, ext, "60M").args(&format!("{ext} app-server --analytics-default-enabled"))]);
    assert!(sessions(&snap, "Codex")[0].daemon);
}

#[test]
fn daemon_is_not_fooled_by_prompt_text() {
    let snap = snap_from(&[p(100, 50, CODEX, "200M").tty("ttys003").args(&format!("{CODEX} fix the app-server crash"))]);
    let s = &sessions(&snap, "Codex")[0];
    assert!(!s.daemon);
    assert!(!is_codex_daemon(snap.procs.get(100).unwrap()));
}

#[test]
fn non_interactive_codex_and_agy_tools_are_not_session_roots() {
    let tool = "/Users/me/.gemini/antigravity-cli/bin/webm_encoder";
    let snap = snap_from(&[
        // 沒有 tty 的 mcp-server（例如給 Claude 用、上層已經不在）
        p(100, 1, CODEX, "200M").args(&format!("{CODEX} mcp-server")),
        // 有 tty 但是 exec
        p(101, 50, CODEX, "100M").tty("ttys003").args(&format!("{CODEX} exec 跑測試")),
        // 沒有 tty 的 agy
        p(102, 1, AGY, "100M"),
        p(103, 1, tool, "120M"),
    ]);
    assert!(!snap.groups.iter().any(|g| g.name == "Codex" || g.name == "Antigravity"));
    assert!(snap.groups.iter().all(|g| g.sessions.is_none()));
}

#[test]
fn agy_with_mcp_child() {
    let snap = snap_from(&[p(300, 50, AGY, "150M").tty("ttys004"), p(301, 300, PYTHON, "90M").args(&format!("{PYTHON} -m some_mcp"))]);
    let list = sessions(&snap, "Antigravity");
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].agent, list[0].mem), (AgentKind::Antigravity, 240.0));
    assert!(!snap.groups.iter().any(|g| g.name == "Python"));
}

#[test]
fn codex_inside_claude_belongs_to_claude_session() {
    let snap = snap_from(&[p(100, 50, CLAUDE, "300M").tty("ttys001"), p(101, 100, "/bin/zsh", "5M"), p(102, 101, CODEX, "100M")]);
    assert!(!snap.groups.iter().any(|g| g.name == "Codex"));
    let list = sessions(&snap, CLAUDE_GROUP);
    assert_eq!(list.len(), 1);
    assert_eq!(sorted(list[0].pids.clone()), vec![100, 101, 102]);
}

#[test]
fn small_agent_groups_are_not_merged_into_other() {
    let snap = snap_from(&[p(100, 50, CODEX, "5M").tty("ttys003"), p(300, 50, AGY, "5M").tty("ttys004")]);
    assert_eq!(sessions(&snap, "Codex").len(), 1);
    assert_eq!(sessions(&snap, "Antigravity").len(), 1);
}

#[test]
fn app_bundle_with_agent_group_name_stays_separate() {
    let editor = "/Applications/Antigravity.app/Contents/MacOS/Electron";
    let snap = snap_from(&[p(10, 1, editor, "500M"), p(300, 50, AGY, "150M").tty("ttys004")]);
    assert_eq!(group(&snap, "Antigravity.app").pids, vec![10]);
    assert!(group(&snap, "Antigravity.app").sessions.is_none());
    assert_eq!(group(&snap, "Antigravity").pids, vec![300]);
}

#[test]
fn rows_list_sessions_of_every_agent_group() {
    let snap = snap_from(&[p(100, 50, CODEX, "200M").tty("ttys003")]);
    let expanded: HashSet<String> = ["group:Codex".to_string()].into();
    let ids: Vec<String> = build_rows(&snap, &expanded, &HashMap::new(), 15).into_iter().map(|r| r.id).collect();
    let at = ids.iter().position(|i| i == "group:Codex").unwrap();
    assert_eq!(ids[at + 1], "session:100");
}

// ───────────── 行程 → thread ─────────────

#[test]
fn match_takes_newest_thread_in_same_cwd() {
    let threads = vec![
        thread(AgentKind::Codex, "old", "/w/api", 50_000.0),
        thread(AgentKind::Codex, "new", "/w/api", 10_000.0),
        thread(AgentKind::Codex, "other-dir", "/w/web", 1_000.0),
        thread(AgentKind::Antigravity, "other-agent", "/w/api", 1_000.0),
    ];
    let got = match_threads(&[(100, AgentKind::Codex, 3600)], &threads, &cwds(&[(100, "/w/api")]), NOW);
    assert_eq!(got.get(&100).map(|t| t.id.as_str()), Some("new"));
}

#[test]
fn thread_older_than_process_is_not_matched() {
    // 剛開、還沒對話：最近的 thread 在啟動前
    let threads = vec![thread(AgentKind::Codex, "before", "/w/api", 120_000.0)];
    let got = match_threads(&[(100, AgentKind::Codex, 60)], &threads, &cwds(&[(100, "/w/api")]), NOW);
    assert!(got.is_empty());
}

#[test]
fn two_processes_in_same_cwd_are_not_matched() {
    let threads = vec![thread(AgentKind::Codex, "t", "/w/api", 1_000.0), thread(AgentKind::Antigravity, "a", "/w/api", 1_000.0)];
    let roots = [(100, AgentKind::Codex, 3600), (101, AgentKind::Codex, 3600), (300, AgentKind::Antigravity, 3600)];
    let got = match_threads(&roots, &threads, &cwds(&[(100, "/w/api"), (101, "/w/api"), (300, "/w/api")]), NOW);
    // 同 cwd 的兩個 Codex 都不對應；agy 只有一個，照樣對應
    assert_eq!(got.keys().copied().collect::<Vec<_>>(), vec![300]);
}

#[test]
fn thread_picked_by_two_processes_is_dropped() {
    // agy 的 conversation 有兩個 workspace，兩個行程各在其中一個目錄
    let mut t = thread(AgentKind::Antigravity, "a", "/w/one", 1_000.0);
    t.cwds.push("/w/two".into());
    let other = thread(AgentKind::Antigravity, "b", "/w/three", 1_000.0);
    let roots = [(300, AgentKind::Antigravity, 3600), (301, AgentKind::Antigravity, 3600), (302, AgentKind::Antigravity, 3600)];
    let threads = [t, other];
    let got = match_threads(&roots, &threads, &cwds(&[(300, "/w/one"), (301, "/w/two"), (302, "/w/three")]), NOW);
    assert_eq!(got.keys().copied().collect::<Vec<_>>(), vec![302]);
}

#[test]
fn exec_subagent_and_extension_threads_are_not_matched() {
    // fixture 裡 /Users/me/work/api 最新的是 VS Code 擴充、subagent、exec 的 thread，都比 TUI 那個新
    let threads = parse_codex_threads(&fixture("codex-threads.json"));
    let got = match_threads(&[(100, AgentKind::Codex, 2 * 86_400)], &threads, &cwds(&[(100, "/Users/me/work/api")]), NOW);
    assert_eq!(got[&100].id, "019a0000-0000-7000-8000-00000000c0d1");
}

#[test]
fn tui_thread_rules() {
    assert!(is_tui_thread("cli", "", ""));
    assert!(is_tui_thread("vscode", "codex-tui", "user"));
    assert!(!is_tui_thread("vscode", "codex_vscode", "user"));
    assert!(!is_tui_thread("exec", "codex_exec", "user"));
    assert!(!is_tui_thread(r#"{"subagent":"review"}"#, "", ""));
    assert!(!is_tui_thread("cli", "codex-tui", "subagent"));
}

#[test]
fn no_cwd_no_match() {
    let threads = vec![thread(AgentKind::Codex, "t", "/w/api", 1_000.0)];
    assert!(match_threads(&[(100, AgentKind::Codex, 3600)], &threads, &HashMap::new(), NOW).is_empty());
}

#[test]
fn agy_matches_any_workspace() {
    let threads = parse_agy_conversations(&fixture("agy-conversations.json"));
    let got = match_threads(&[(300, AgentKind::Antigravity, 86_400)], &threads, &cwds(&[(300, "/Users/me/my docs")]), NOW);
    assert_eq!(got[&300].id, "a9e00000-0000-4000-8000-0000000000a1");
}

#[test]
fn matched_session_carries_thread_meta() {
    let snap = snap_with(
        &[p(100, 50, CODEX, "200M").tty("ttys003").etime("2-00:00:00")],
        |r| {
            r.threads = parse_codex_threads(&fixture("codex-threads.json"));
            r.cwds = cwds(&[(100, "/Users/me/work/api")]);
        },
        &Config::default(),
    );
    let s = &sessions(&snap, "Codex")[0];
    assert_eq!(s.title.as_deref(), Some("修 API 的 分頁 參數"));
    assert_eq!(s.cwd, "/Users/me/work/api");
    let meta = s.meta.as_ref().unwrap();
    assert_eq!(meta.session_id.as_deref(), Some("019a0000-0000-7000-8000-00000000c0d1"));
    assert_eq!(meta.updated_at, Some(1_793_790_000_000.0));
    assert!(meta.transcript.as_ref().unwrap().ends_with("rollout-2026-11-04T10-00-00-019a0000-0000-7000-8000-00000000c0d1.jsonl"));
    assert_eq!(s.label(), "ttys003 修 API 的 分頁 參數");
}

#[test]
fn unmatched_session_uses_cwd_basename() {
    let snap = snap_with(&[p(100, 50, CODEX, "200M").tty("ttys003")], |r| r.cwds = cwds(&[(100, "/Users/me/work/api")]), &Config::default());
    let s = &sessions(&snap, "Codex")[0];
    assert_eq!((s.status.as_str(), s.label().as_str(), s.meta.is_none()), ("未知", "ttys003 api", true));
}

// ───────────── 閒置 ─────────────

fn idle_snap(procs: &[P], threads: Vec<AgentThread>, dirs: &[(i64, &str)]) -> Snapshot {
    snap_with(
        procs,
        |r| {
            r.threads = threads;
            r.cwds = cwds(dirs);
        },
        &Config::default(),
    )
}

#[test]
fn idle_codex_and_agy_are_reclaimable() {
    let mut agy = thread(AgentKind::Antigravity, "a", "/w/notes", 5.0 * DAY);
    agy.status = Some("idle".into());
    let snap = idle_snap(
        &[p(100, 50, CODEX, "200M").tty("ttys003").etime("10-00:00:00"), p(300, 50, AGY, "150M").tty("ttys004").etime("10-00:00:00")],
        vec![thread(AgentKind::Codex, "c", "/w/api", 4.0 * DAY), agy],
        &[(100, "/w/api"), (300, "/w/notes")],
    );
    let got: Vec<(String, String, String)> = snap.reclaimable.iter().map(|r| (r.id.clone(), r.title.clone(), r.reason.clone())).collect();
    assert_eq!(
        got,
        vec![
            ("idle-session:100".into(), "Codex ttys003 標題 c".into(), "閒置 4 天".into()),
            ("idle-session:300".into(), "agy ttys004 標題 a".into(), "閒置 5 天".into()),
        ]
    );
}

#[test]
fn recent_busy_unmatched_and_daemon_are_not_reclaimable() {
    let mut running = thread(AgentKind::Antigravity, "a", "/w/notes", 10.0 * DAY);
    running.status = Some("busy".into());
    let snap = idle_snap(
        &[
            // 最近才更新
            p(100, 50, CODEX, "200M").tty("ttys003").etime("10-00:00:00"),
            // agy 正在跑
            p(300, 50, AGY, "150M").tty("ttys004").etime("20-00:00:00"),
            // 對不到 thread（沒有 cwd）
            p(400, 50, CODEX, "200M").tty("ttys005").etime("20-00:00:00"),
            // daemon
            p(500, 1, CODEX_DAEMON, "50M").etime("20-00:00:00").args(&format!("{CODEX_DAEMON} app-server")),
        ],
        vec![thread(AgentKind::Codex, "c", "/w/api", 1.0 * DAY), running, thread(AgentKind::Codex, "old", "/w/x", 10.0 * DAY)],
        &[(100, "/w/api"), (300, "/w/notes"), (500, "/w/x")],
    );
    assert_eq!(snap.reclaimable, vec![]);
    let daemon = sessions(&snap, "Codex").iter().find(|s| s.root_pid == 500).unwrap();
    assert!(daemon.meta.is_none(), "daemon 不對應任何 thread");
}

#[test]
fn nested_claude_keeps_outer_session_from_idle() {
    let procs = [p(100, 50, CODEX, "200M").tty("ttys003").etime("12-00:00:00"), p(101, 100, CLAUDE, "300M").etime("11-00:00:00")];
    let threads = vec![thread(AgentKind::Codex, "c", "/w/api", 5.0 * DAY)];
    let with_claude = |status: &str, ago: f64| {
        let mut m = meta(101);
        m.status = Some(status.into());
        m.updated_at = Some(NOW as f64 - ago);
        let threads = threads.clone();
        snap_with(
            &procs,
            move |r| {
                r.threads = threads;
                r.cwds = cwds(&[(100, "/w/api")]);
                r.sessions = vec![m];
            },
            &Config::default(),
        )
    };
    // 裡面的 Claude 正在跑
    let busy = with_claude("busy", 10.0 * DAY);
    assert_eq!(busy.reclaimable, vec![]);
    assert_eq!(sessions(&busy, "Codex")[0].status, "busy");
    // 裡面的 Claude 比 thread 新
    let fresh = with_claude("idle", 1.0 * DAY);
    assert_eq!(fresh.reclaimable, vec![]);
    // 兩個都舊：照樣判定，閒置時間以較新的為準
    let old = with_claude("idle", 4.0 * DAY);
    assert_eq!(old.reclaimable.iter().map(|r| r.reason.as_str()).collect::<Vec<_>>(), vec!["閒置 4 天"]);
}

fn claude_meta(pid: i64, status: &str, ago: f64) -> ram_tui::types::SessionMeta {
    let mut m = meta(pid);
    m.status = Some(status.into());
    m.updated_at = Some(NOW as f64 - ago);
    m
}

#[test]
fn stale_claude_session_file_is_ignored() {
    // 檔案是 5 天前的，行程 10 秒前才啟動：pid 被重用，檔案是上一個 session 留下的
    let run = |etime: &str, ago: f64| {
        snap_with(&[p(100, 50, CLAUDE, "300M").tty("ttys001").etime(etime)], |r| r.sessions = vec![claude_meta(100, "idle", ago)], &Config::default())
    };
    let snap = run("00:10", 5.0 * DAY);
    assert_eq!(snap.reclaimable, vec![]);
    assert!(sessions(&snap, "Claude Code")[0].meta.is_none());
    // etime 只到秒：剛啟動時寫的檔差個一兩秒，還是它的
    assert!(sessions(&run("00:10", 12_000.0), "Claude Code")[0].meta.is_some());
    // 行程真的開了那麼久：照樣判定
    assert_eq!(run("6-00:00:00", 5.0 * DAY).reclaimable.len(), 1);
}

#[test]
fn inner_claude_does_not_override_outer() {
    // ps 不保證上層先出現：裡面那個 claude 排在前面
    let snap = snap_with(
        &[p(90, 95, CLAUDE, "100M").etime("9-00:00:00"), p(95, 100, "/bin/zsh", "5M").etime("9-00:00:00"), p(100, 50, CLAUDE, "300M").tty("ttys001").etime("10-00:00:00")],
        |r| r.sessions = vec![claude_meta(90, "idle", 8.0 * DAY), claude_meta(100, "busy", 0.0)],
        &Config::default(),
    );
    assert_eq!(snap.reclaimable, vec![]);
    let s = &sessions(&snap, "Claude Code")[0];
    assert_eq!((s.root_pid, s.status.as_str()), (100, "busy"));
}

#[test]
fn any_busy_claude_in_the_tree_keeps_it() {
    // 根（背景 session 的 host）沒有檔，底下兩個 claude
    let run = |a, b| {
        snap_with(
            &[p(100, 1, CLAUDE, "50M").etime("10-00:00:00"), p(101, 100, CLAUDE, "300M").etime("9-00:00:00"), p(102, 100, CLAUDE, "300M").etime("9-00:00:00")],
            |r| r.sessions = vec![a, b],
            &Config::default(),
        )
    };
    let busy = run(claude_meta(101, "idle", 8.0 * DAY), claude_meta(102, "busy", 8.0 * DAY));
    assert_eq!(busy.reclaimable, vec![]);
    assert_eq!(sessions(&busy, "Claude Code")[0].status, "busy");
    // 都閒置：以較新的為準
    let idle = run(claude_meta(101, "idle", 8.0 * DAY), claude_meta(102, "idle", 5.0 * DAY));
    assert_eq!(idle.reclaimable.iter().map(|r| r.reason.as_str()).collect::<Vec<_>>(), vec!["閒置 5 天"]);
    assert_eq!(run(claude_meta(101, "idle", 8.0 * DAY), claude_meta(102, "idle", 1.0 * DAY)).reclaimable, vec![]);
    // 有一個不知道時間：不判定
    let unknown = ram_tui::types::SessionMeta { updated_at: None, ..claude_meta(102, "idle", 0.0) };
    assert_eq!(run(claude_meta(101, "idle", 8.0 * DAY), unknown).reclaimable, vec![]);
}

#[test]
fn outer_claude_without_its_own_file_is_not_judged() {
    let snap = snap_with(
        &[p(100, 50, CLAUDE, "300M").tty("ttys001").etime("10-00:00:00"), p(101, 100, CLAUDE, "300M").tty("ttys001").etime("9-00:00:00")],
        |r| r.sessions = vec![claude_meta(101, "idle", 8.0 * DAY)],
        &Config::default(),
    );
    assert_eq!(snap.reclaimable, vec![]);
}

// ───────────── sqlite 的 cache ─────────────

#[test]
fn failed_query_keeps_previous_result() {
    let mut slot: Option<(u32, Vec<&str>)> = None;
    assert_eq!(refresh_cached(&mut slot, 1, || Err("locked".into())), None);
    assert_eq!(slot, None, "失敗不寫進 cache");
    assert_eq!(refresh_cached(&mut slot, 1, || Ok(vec!["a"])), Some(vec!["a"]));
    // 指紋沒變：不重查
    assert_eq!(refresh_cached(&mut slot, 1, || panic!("不該重查")), Some(vec!["a"]));
    // 指紋變了但查詢失敗：沿用上次的，下次還會再查
    assert_eq!(refresh_cached(&mut slot, 2, || Err("timeout".into())), Some(vec!["a"]));
    assert_eq!(slot, Some((1, vec!["a"])));
    assert_eq!(refresh_cached(&mut slot, 2, || Ok(vec![])), Some(vec![]));
}

// ───────────── JSON ─────────────

#[test]
fn session_json_agent_and_daemon() {
    let snap = snap_from(&[p(100, 50, CODEX, "200M").tty("ttys003"), p(500, 1, CODEX_DAEMON, "50M")]);
    let list = sessions(&snap, "Codex");
    let tui = session_json(list.iter().find(|s| s.root_pid == 100).unwrap());
    assert_eq!((tui["agent"].clone(), tui.get("daemon")), (json!("codex"), None));
    let daemon = session_json(list.iter().find(|s| s.root_pid == 500).unwrap());
    assert_eq!(daemon["daemon"], json!(true));
    let agy = snap_from(&[p(300, 50, AGY, "150M").tty("ttys004")]);
    assert_eq!(session_json(&sessions(&agy, "Antigravity")[0])["agent"], json!("antigravity"));
}

// ───────────── sqlite 的輸出 ─────────────

#[test]
fn parse_codex_threads_fixture() {
    let got = parse_codex_threads(&fixture("codex-threads.json"));
    // exec、subagent、VS Code 擴充的 thread 與缺欄位的列略過
    assert_eq!(got.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["019a0000-0000-7000-8000-00000000c0d1", "019a0000-0000-7000-8000-00000000c0d2"]);
    assert_eq!(got[0].cwds, vec!["/Users/me/work/api"]);
    assert_eq!((got[1].title.clone(), got[1].transcript.clone()), (None, None));
    assert_eq!(parse_codex_threads(""), vec![]);
}

#[test]
fn parse_agy_conversations_fixture() {
    let got = parse_agy_conversations(&fixture("agy-conversations.json"));
    let row = |i: usize| (got[i].title.clone(), got[i].status.clone(), got[i].cwds.clone());
    assert_eq!(row(0), (Some("整理站會筆記".into()), Some("idle".into()), vec!["/Users/me/notes".to_string(), "/Users/me/my docs".to_string()]));
    // 沒標題用 preview；IDLE 以外當作正在跑
    assert_eq!(row(1), (Some("還沒有標題的對話".into()), Some("busy".into()), vec!["/Users/me/scratch".to_string()]));
    assert_eq!(row(2), (Some("沒有 workspace".into()), None, vec![]));
}

#[test]
fn file_uri_to_path() {
    assert_eq!(file_uri_path("file:///Users/me/my%20docs").as_deref(), Some("/Users/me/my docs"));
    assert_eq!(file_uri_path("file:///Users/me/%E4%B8%AD").as_deref(), Some("/Users/me/中"));
    assert_eq!(file_uri_path("https://x/y"), None);
}

// ───────────── 對話紀錄 ─────────────

#[test]
fn codex_rollout_skips_injected_and_developer() {
    let got: Vec<(&str, String, String)> =
        codex_messages(&fixture("codex-rollout.jsonl"), 10).into_iter().map(|m| (m.role, m.at, m.text)).collect();
    assert_eq!(
        got,
        vec![
            ("你", "2026-11-04 10:00".to_string(), "分頁參數為什麼沒生效？".to_string()),
            ("Codex", "2026-11-04 10:02".to_string(), "query 的 page 被轉成字串了。".to_string()),
            ("你", "2026-11-04 10:05".to_string(), "改成數字".to_string()),
        ]
    );
    assert_eq!(codex_messages(&fixture("codex-rollout.jsonl"), 1).len(), 1);
}

#[test]
fn agy_history_only_this_conversation_without_slash_commands() {
    let got: Vec<(&str, String, String)> = agy_messages(&fixture("agy-history.jsonl"), "a9e00000-0000-4000-8000-0000000000a1", 10)
        .into_iter()
        .map(|m| (m.role, m.at, m.text))
        .collect();
    assert_eq!(
        got,
        vec![
            ("你", "2026-11-04 11:00".to_string(), "幫我整理站會筆記".to_string()),
            ("你", "2026-11-04 11:03".to_string(), "只留決議".to_string()),
        ]
    );
}

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort();
    v
}
