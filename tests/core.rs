// 純函式核心：parse、model、detect、guard、config、transcript。從 legacy/test/*.test.ts 搬過來，再加上 golden 比對。

mod common;

use std::collections::HashSet;

use common::*;
use pretty_assertions::assert_eq;
use ram_tui::config::{Config, config_path, merge_config};
use ram_tui::format::{fmt_age_short, fmt_mem, short_path_with};
use ram_tui::guard::{Skipped, plan_kill};
use ram_tui::json::snapshot_json;
use ram_tui::model::{CLAUDE_GROUP, OTHER_GROUP, RawInput, build_snapshot, descendants, is_claude_cli};
use ram_tui::parse::*;
use ram_tui::transcript::{last_messages, read_small, read_tail, session_title, transcript_path};
use ram_tui::types::{ColimaInfo, Snapshot};
use serde_json::{Value, json};

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

// ───────────── golden ─────────────

/// tests/fixtures 裡實際擷取的 top／ps 輸出
fn fixture_raw() -> RawInput {
    let text = MacText { top: fixture("top.txt"), ps_comm: fixture("ps-comm.txt"), swap: fixture("swap.txt"), ..Default::default() };
    let mut raw = RawInput { now: NOW, uid: 501, ..Default::default() };
    text.apply(&mut raw);
    raw
}

#[test]
fn golden_fixture_snapshot() {
    let snap = build_snapshot(&fixture_raw(), &Config::default());
    assert_eq!(snapshot_json(&snap), golden("fixture-snapshot.json"));
}

#[test]
fn golden_scenarios() {
    for s in golden("scenarios.json").as_array().unwrap() {
        let snap = build_snapshot(&raw_from_scenario(s).build(), &Config::default());
        assert_eq!(snapshot_json(&snap), s["expected"], "{}", s["name"]);
    }
}

#[test]
fn golden_format() {
    let g = golden("format.json");
    for c in g["fmtMem"].as_array().unwrap() {
        assert_eq!(fmt_mem(c[0].as_f64().unwrap()), c[1].as_str().unwrap(), "fmtMem {}", c[0]);
    }
    for c in g["fmtAgeShort"].as_array().unwrap() {
        assert_eq!(fmt_age_short(c[0].as_f64().unwrap()), c[1].as_str().unwrap());
    }
    for c in g["shortPath"].as_array().unwrap() {
        assert_eq!(short_path_with(c[0].as_str().unwrap(), c[1].as_str().unwrap()), c[2].as_str().unwrap());
    }
}

// ───────────── parse ─────────────

#[test]
fn parse_mem_units() {
    for (text, mb) in [
        ("645M", 645.0),
        ("1.5G", 1536.0),
        ("8754K", 8754.0 / 1024.0),
        ("512B", 512.0 / 1024.0 / 1024.0),
        ("2T", 2.0 * 1024.0 * 1024.0),
        ("123M+", 123.0),
        ("77M-", 77.0),
        ("4096", 4096.0 / 1024.0 / 1024.0),
    ] {
        assert!(close(parse_mem(text).unwrap(), mb), "{text}");
    }
    for text in ["", "MEM", "abc", "M", "12X"] {
        assert_eq!(parse_mem(text), None, "{text:?}");
    }
}

#[test]
fn parse_top_fixture() {
    let top = parse_top(&fixture("top.txt"));
    assert_eq!(top.phys_mem.as_deref(), Some("15G used (3200M wired, 6783M compressor), 152M unused."));
    assert_eq!(top.mem.len(), 709);
    assert_eq!(top.mem.iter().find(|(p, _)| *p == 59973).unwrap().1, 838.0);
    assert!(top.mem.iter().any(|(_, v)| *v < 1.0));
}

#[test]
fn parse_top_rosetta_marks() {
    // Rosetta 下的 top 在 pid 後面加 *
    let top = parse_top("PID    MEM   COMMAND\n72355* 2326M colima\n1261   1143M node\n");
    assert_eq!(top.mem, vec![(72355, 2326.0), (1261, 1143.0)]);
}

#[test]
fn parse_ps_comm_keeps_paths_with_spaces() {
    let rows = parse_ps_comm(&fixture("ps-comm.txt"));
    assert_eq!(rows.len(), 717);
    assert!(rows.iter().any(|r| r.comm.contains("Google Chrome Helper (Renderer)")));
}

#[test]
fn parse_etime_forms() {
    for (text, sec) in [("05:03", 303), ("01:02:03", 3723), ("7-01:02:03", 7 * 86400 + 3723), ("亂碼", 0)] {
        assert_eq!(parse_etime(text), sec, "{text}");
    }
}

#[test]
fn parse_swap_gb() {
    let s = parse_swap(&fixture("swap.txt")).unwrap();
    assert!(regex::Regex::new(r"^[\d.]+ / [\d.]+ GB$").unwrap().is_match(&s), "{s}");
    assert_eq!(parse_swap(""), None);
}

#[test]
fn parse_session_meta_cases() {
    let m = parse_session_meta(r#"{"pid":1,"status":"idle","updatedAt":5,"cwd":"/a"}"#).unwrap();
    assert_eq!((m.pid, m.status.as_deref(), m.updated_at, m.cwd.as_deref()), (1, Some("idle"), Some(5.0), Some("/a")));
    for text in ["{壞掉", "", r#"{"status":"idle"}"#, "[]"] {
        assert_eq!(parse_session_meta(text), None, "{text:?}");
    }
}

#[test]
fn parse_launchctl_only_running() {
    let pids = parse_launchctl_list("PID\tStatus\tLabel\n-\t0\tcom.apple.a\n812\t0\tcom.me.server\n1\t0\tx\n\n");
    assert_eq!(pids, HashSet::from([812]));
}

// ───────────── model ─────────────

fn group<'a>(snap: &'a Snapshot, name: &str) -> &'a ram_tui::types::Group {
    snap.groups.iter().find(|g| g.name == name).unwrap_or_else(|| panic!("沒有分組 {name}"))
}

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort();
    v
}

#[test]
fn fixture_totals_and_groups() {
    let top = fixture("top.txt");
    let snap = build_snapshot(&fixture_raw(), &Config::default());
    let top_sum: f64 = parse_top(&top).mem.iter().map(|(_, m)| m).sum();
    assert!((snap.total - top_sum).abs() < 1e-3);
    let groups_sum: f64 = snap.groups.iter().map(|g| g.mem).sum();
    assert!((groups_sum - snap.total).abs() < 1e-3);

    let names: Vec<&str> = snap.groups.iter().map(|g| g.name.as_str()).collect();
    for n in ["Google Chrome", "Slack", CLAUDE_GROUP, OTHER_GROUP] {
        assert!(names.contains(&n), "{n}");
    }
    let mems: Vec<f64> = snap.groups.iter().map(|g| g.mem).collect();
    assert!(mems.windows(2).all(|w| w[0] >= w[1]));

    let sessions = group(&snap, CLAUDE_GROUP).sessions.as_ref().unwrap();
    assert!(sessions.len() > 5);
    for s in sessions {
        assert!(is_claude_cli(&snap.procs.get(s.root_pid).unwrap().comm));
        let mut want = vec![s.root_pid];
        want.extend(descendants(s.root_pid, &snap.children));
        assert_eq!(s.pids.iter().copied().collect::<HashSet<_>>(), want.into_iter().collect::<HashSet<_>>());
    }
}

#[test]
fn grouping_rules() {
    let snap = snap_from(&[
        p(10, 1, CHROME, "500M"),
        p(11, 10, CHROME_HELPER, "300M"),
        p(20, 1, "/System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine", "2G"),
        p(21, 1, "/opt/homebrew/bin/limactl", "50M"),
        p(30, 11, "/Users/me/.local/bin/whisper-server", "2G"),
    ]);
    assert_eq!(sorted(group(&snap, "Google Chrome").pids.clone()), vec![10, 11]);
    assert_eq!(sorted(group(&snap, "Docker VM").pids.clone()), vec![20, 21]);
    assert_eq!(group(&snap, "whisper-server").pids, vec![30]);
}

#[test]
fn small_groups_merge_into_other_except_claude() {
    let snap = snap_from(&[
        p(10, 1, "/Applications/Tiny.app/Contents/MacOS/Tiny", "30M"),
        p(11, 1, "/Applications/Big.app/Contents/MacOS/Big", "200M"),
        p(12, 1, CLAUDE, "20M"),
    ]);
    let names: Vec<&str> = snap.groups.iter().map(|g| g.name.as_str()).collect();
    assert!(names.contains(&"Big") && names.contains(&OTHER_GROUP) && names.contains(&CLAUDE_GROUP));
    assert!(!names.contains(&"Tiny"));
    assert_eq!(group(&snap, OTHER_GROUP).pids, vec![10]);
}

#[test]
fn mcp_and_its_browser_belong_to_session() {
    let snap = snap_from(&[p(100, 50, CLAUDE, "300M").tty("ttys001"), p(101, 100, "node", "80M"), p(102, 101, CHROME, "200M")]);
    let claude = group(&snap, CLAUDE_GROUP);
    assert_eq!(claude.mem, 580.0);
    assert_eq!(sorted(claude.sessions.as_ref().unwrap()[0].pids.clone()), vec![100, 101, 102]);
    assert!(!snap.groups.iter().any(|g| g.name == "Google Chrome"));
}

#[test]
fn ghost_and_missing_top_rows() {
    let snap = snap_from(&[p(10, 1, CHROME, "100M"), p(11, 1, CHROME, "")]);
    assert_eq!(snap.total, 100.0);
    assert_eq!(snap.procs.get(11).unwrap().mem, 0.0);
    let ghost = snap_with(&[p(10, 1, CHROME, "100M")], |r| r.text.top = "PID MEM COMMAND\n10 100M Google Chrome\n999 1G gone".into(), &Config::default());
    assert_eq!(ghost.total, 1124.0);
    assert!(group(&ghost, OTHER_GROUP).pids.contains(&999));
}

fn session_procs() -> Vec<P> {
    vec![
        p(100, 50, CLAUDE, "300M").tty("ttys001"),
        // 背景 session：pty host 是根，json 記的是底下那個 claude
        p(200, 1, "/Users/me/.local/share/claude/ClaudeCode.app/Contents/MacOS/claude", "40M"),
        p(201, 200, CLAUDE, "300M"),
    ]
}

#[test]
fn session_meta_found_via_child_pid() {
    let mut busy = meta(100);
    busy.status = Some("busy".into());
    let mut bg = meta(201);
    bg.cwd = Some("/x/bg".into());
    let snap = snap_with(&session_procs(), |r| r.sessions = vec![busy, bg], &Config::default());
    let sessions = group(&snap, CLAUDE_GROUP).sessions.as_ref().unwrap();
    let s100 = sessions.iter().find(|s| s.root_pid == 100).unwrap();
    assert_eq!((s100.status.as_str(), s100.tty.as_str(), s100.background), ("busy", "ttys001", false));
    let s200 = sessions.iter().find(|s| s.root_pid == 200).unwrap();
    assert_eq!((s200.cwd.as_str(), s200.background), ("/x/bg", true));
}

#[test]
fn session_without_meta_is_unknown() {
    let snap = snap_with(&session_procs(), |r| r.sessions = vec![meta(99999)], &Config::default());
    let sessions = group(&snap, CLAUDE_GROUP).sessions.as_ref().unwrap();
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|s| s.status == "未知" && s.cwd == "?"));
}

#[test]
fn descendants_self_loop_terminates() {
    let children = [(0, vec![0, 5]), (5, vec![6])].into_iter().collect();
    assert_eq!(descendants(0, &children), vec![5, 6]);
}

// ───────────── detect ─────────────

fn ids(snap: &Snapshot) -> Vec<String> {
    snap.reclaimable.iter().map(|r| r.id.clone()).collect()
}

fn two_sessions() -> Vec<P> {
    vec![p(100, 50, CLAUDE, "300M").tty("ttys001").etime("11-00:00:00"), p(200, 50, CLAUDE, "300M").tty("ttys002").etime("11-00:00:00")]
}

#[test]
fn idle_sessions() {
    let cases: [(&str, Option<f64>, &str, bool); 5] = [
        ("閒置 3.1 天", Some(NOW as f64 - 3.1 * DAY), "idle", true),
        ("閒置 2.9 天", Some(NOW as f64 - 2.9 * DAY), "idle", false),
        ("閒置很久但正在跑", Some(NOW as f64 - 10.0 * DAY), "busy", false),
        ("閒置很久、在等回覆", Some(NOW as f64 - 10.0 * DAY), "waiting", true),
        ("沒有 updatedAt", None, "idle", false),
    ];
    for (label, updated, status, flagged) in cases {
        let mut m = meta(100);
        m.updated_at = updated;
        m.status = Some(status.into());
        let snap = snap_with(&two_sessions(), |r| r.sessions = vec![m], &Config::default());
        assert_eq!(ids(&snap).contains(&"idle-session:100".to_string()), flagged, "{label}");
        assert!(!ids(&snap).contains(&"idle-session:200".to_string()), "{label}");
    }
}

#[test]
fn idle_session_threshold_configurable() {
    let mut m = meta(100);
    m.updated_at = Some(NOW as f64 - 1.5 * DAY);
    let cfg = Config { idle_session_days: 1.0, ..Config::default() };
    let snap = snap_with(&two_sessions(), |r| r.sessions = vec![m], &cfg);
    assert!(ids(&snap).contains(&"idle-session:100".to_string()));
}

#[test]
fn idle_session_reason_and_session() {
    let mut m = meta(100);
    m.updated_at = Some(NOW as f64 - 4.0 * DAY);
    let snap = snap_with(&two_sessions(), |r| r.sessions = vec![m], &Config::default());
    let item = snap.reclaimable.iter().find(|r| r.id == "idle-session:100").unwrap();
    assert_eq!(item.reason, "閒置 4 天");
    assert_eq!(item.session.as_ref().unwrap().root_pid, 100);
}

#[test]
fn orphan_node_with_browser() {
    let snap = snap_from(&[
        p(300, 1, "/Users/me/.local/share/mise/installs/node/24/bin/node", "30M").args("node /Users/me/x/bench.cjs run05").etime("7-00:00:00"),
        p(301, 300, "/Users/me/Library/Caches/ms-playwright/chromium-1228/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing", "200M"),
    ]);
    let item = snap.reclaimable.iter().find(|r| r.id == "orphan:300").unwrap();
    assert_eq!(sorted(item.pids.clone()), vec![300, 301]);
    assert_eq!(item.mem, 230.0);
    assert_eq!(item.title, "node bench.cjs run05");
    assert_eq!(item.reason, "孤兒 7 天");
}

#[test]
fn orphan_pnpm_tree_listed_once() {
    let snap = snap_from(&[
        p(600, 1, "pnpm", "58M").args("pnpm exec nuxt dev --port 3282").etime("16-00:00:00"),
        p(601, 600, "/Users/me/Library/pnpm/.tools/@pnpm+macos-arm64/9.15.7/bin/pnpm", "51M"),
        p(602, 601, "node", "3G").args("node ./node_modules/.bin/../nuxt/bin/nuxt.mjs dev --port 3282"),
    ]);
    let item = snap.reclaimable.iter().find(|r| r.id == "orphan:600").unwrap();
    assert_eq!(sorted(item.pids.clone()), vec![600, 601, 602]);
    assert_eq!(item.title, "pnpm exec nuxt dev --port 3282");
    let orphans: Vec<String> = ids(&snap).into_iter().filter(|k| k.starts_with("orphan")).collect();
    assert_eq!(orphans, vec!["orphan:600"]);
}

#[test]
fn not_orphans() {
    let base = || p(300, 1, "node", "100M");
    let cases: Vec<(&str, P)> = vec![
        ("上層還在", P { ppid: 77, ..base() }),
        ("不是自己的行程", base().uid(0)),
        ("不是 node／python／瀏覽器", P { comm: "/usr/sbin/cfprefsd".into(), ..base() }),
        (
            "某個 app 刻意常駐的服務",
            P { comm: "/opt/py/Python".into(), ..base() }.args("/opt/py/Python /Applications/Some Tool.app/Contents/Resources/mcp-servers/kibana/run.py --host"),
        ),
        ("小於 20 MB", P { mem: Some("3M".into()), ..base() }),
    ];
    for (label, proc_) in cases {
        let snap = snap_from(&[p(77, 1, "/bin/zsh", "5M"), proc_]);
        assert!(!ids(&snap).contains(&"orphan:300".to_string()), "{label}");
    }
}

#[test]
fn script_running_an_agent_is_not_orphan() {
    let tree = |leaf: P| {
        ids(&snap_from(&[
            p(500, 1, "/opt/homebrew/bin/python3.13", "50M").args("python3 loop.py"),
            p(501, 500, "/bin/zsh", "5M"),
            leaf,
        ]))
    };
    assert_eq!(tree(p(502, 501, "node", "100M")), vec!["orphan:500"]);
    // 結束 python 會連正在工作的 session 一起結束
    assert!(tree(p(502, 501, CLAUDE, "300M")).is_empty());
}

#[test]
fn launch_agents_are_not_orphans() {
    let procs = [p(700, 1, "pnpm", "200M").args("pnpm start")];
    assert!(ids(&snap_from(&procs)).contains(&"orphan:700".to_string()));
    let snap = snap_with(&procs, |r| r.text.launchctl = "PID\tStatus\tLabel\n700\t0\tcom.me.my-server\n-\t0\tcom.apple.x\n".into(), &Config::default());
    assert!(!ids(&snap).contains(&"orphan:700".to_string()));
}

#[test]
fn background_claude_is_not_orphan() {
    let snap = snap_from(&[p(400, 1, CLAUDE, "300M")]);
    assert!(!ids(&snap).iter().any(|k| k.starts_with("orphan")));
}

#[test]
fn colima_idle() {
    let vm = [p(20, 1, "/opt/homebrew/bin/limactl", "1G")];
    let h = 3_600_000;
    let cases = [
        ("在跑、7 小時沒被存取", ColimaInfo { running: true, last_access_ms: Some(NOW - 7 * h), ..Default::default() }, true),
        ("在跑、5 小時前有存取", ColimaInfo { running: true, last_access_ms: Some(NOW - 5 * h), ..Default::default() }, false),
        ("在跑、量不到存取時間", colima_running(), false),
        ("沒在跑", ColimaInfo { running: false, last_access_ms: Some(NOW - 99 * h), ..Default::default() }, false),
    ];
    for (label, colima, flagged) in cases {
        let snap = snap_with(&vm, |r| r.colima = colima, &Config::default());
        assert_eq!(ids(&snap).contains(&"colima".to_string()), flagged, "{label}");
    }
    let colima = ColimaInfo { running: true, last_access_ms: Some(NOW - 7 * h), nginx_container: Some("web-nginx-1".into()) };
    let snap = snap_with(&vm, |r| r.colima = colima, &Config::default());
    let item = snap.reclaimable.iter().find(|r| r.id == "colima").unwrap();
    assert_eq!((item.action.as_str(), item.mem), ("colima-stop", 1024.0));
    assert_eq!(item.reason, "nginx 7 時未用");
}

#[test]
fn whisper_is_advisory() {
    let snap = snap_from(&[
        p(500, 1, "/Users/me/.local/share/mise/installs/node/24/bin/node", "50M").args("node /Users/me/transcriber/bridge.mjs chrome-extension://x/"),
        p(501, 500, "/Users/me/.local/bin/whisper-server", "2.5G").etime("01:30:00"),
    ]);
    let item = snap.reclaimable.iter().find(|r| r.kind.as_str() == "whisper").unwrap();
    assert!(item.advisory);
    assert!(item.title.contains("bridge.mjs"));
    assert_eq!(item.reason, "開會中？");
    assert_eq!(item.mem, 2560.0);
    assert_eq!(snap.reclaimable.last().unwrap().kind.as_str(), "whisper");
}

// ───────────── guard ─────────────

// 1 ─ 50 shell ─ 60 claude（外面那個 session）─ 70 ram-tui ─ 71 top
//   └ 100 claude（別的 session）─ 101 node ─ 102 chrome
//   └ 200 root 的行程
fn guard_snap() -> Snapshot {
    snap_from(&[
        p(50, 1, "/bin/zsh", "5M"),
        p(60, 50, CLAUDE, "300M"),
        p(70, 60, "node", "60M"),
        p(71, 70, "/usr/bin/top", "5M"),
        p(100, 1, CLAUDE, "300M"),
        p(101, 100, "node", "80M"),
        p(102, 101, "chrome", "200M"),
        p(200, 1, "/usr/sbin/systemstats", "10M").uid(0),
    ])
}

fn plan(pids: &[i64]) -> ram_tui::guard::KillPlan {
    let snap = guard_snap();
    plan_kill(pids, &snap.procs, &snap.children, ME, 70)
}

#[test]
fn plan_includes_tree_sorted() {
    let p = plan(&[100]);
    assert_eq!(p.targets.iter().map(|t| t.pid).collect::<Vec<_>>(), vec![100, 102, 101]);
    assert_eq!(p.mem, 580.0);
    assert!(p.skipped.is_empty());
}

#[test]
fn plan_skips_other_users() {
    let p = plan(&[200]);
    assert!(p.targets.is_empty());
    assert_eq!(p.skipped, vec![Skipped { pid: 200, reason: "不是你的行程" }]);
}

#[test]
fn plan_skips_self_and_ancestors() {
    let p = plan(&[50, 60, 70, 71]);
    assert!(p.targets.is_empty());
    assert_eq!(p.skipped.iter().map(|s| s.reason).collect::<Vec<_>>(), vec!["ram-tui 自己或它的上層"; 4]);
}

#[test]
fn plan_mixed() {
    assert_eq!(sorted(plan(&[60, 100, 200]).targets.iter().map(|t| t.pid).collect()), vec![100, 101, 102]);
}

#[test]
fn plan_gone() {
    assert_eq!(plan(&[12345]).skipped, vec![Skipped { pid: 12345, reason: "已不在" }]);
}

// ───────────── config ─────────────

#[test]
fn config_numbers_override() {
    let d = Config::default();
    let c = merge_config(&d, &json!({ "idleSessionDays": 1, "refreshSeconds": 0 })).unwrap();
    assert_eq!(c.idle_session_days, 1.0);
    assert_eq!(c.refresh_seconds, 0.0);
    assert_eq!(c.colima_idle_hours, d.colima_idle_hours);
}

#[test]
fn config_rules_append() {
    let d = Config::default();
    let c = merge_config(
        &d,
        &json!({
            "orphanMatch": ["(^|/)deno$"],
            "orphanIgnore": ["--keep-alive"],
            "appRules": [{ "name": "Postgres", "match": "(^|/)postgres$" }],
        }),
    )
    .unwrap();
    assert_eq!(c.orphan_match.len(), d.orphan_match.len() + 1);
    assert!(c.orphan_match.last().unwrap().is_match("/opt/homebrew/bin/deno"));
    assert!(c.orphan_ignore.last().unwrap().is_match("node server.js --keep-alive"));
    assert_eq!(c.app_rules[0].name, "Postgres");
    assert_eq!(c.app_rules.len(), d.app_rules.len() + 1);
}

#[test]
fn config_colima_container() {
    let c = merge_config(&Config::default(), &json!({ "colimaAccessContainer": "^web-caddy" })).unwrap();
    assert!(c.colima_access_container.is_match("web-caddy-1"));
    assert!(!c.colima_access_container.is_match("web-nginx-1"));
}

#[test]
fn config_errors_name_the_field() {
    let cases: [(&str, Value, &str); 9] = [
        ("不是物件", json!([]), "最外層要是物件"),
        ("拼錯欄位", json!({ "idleSessionDay": 1 }), "不認得的欄位 idleSessionDay"),
        ("數字給成字串", json!({ "idleSessionDays": "1" }), "idleSessionDays 要是 0 以上的數字"),
        ("負數", json!({ "bigKillMb": -1 }), "bigKillMb 要是 0 以上的數字"),
        ("regex 寫錯", json!({ "orphanMatch": ["("] }), "orphanMatch[0] 不是合法的 regex"),
        ("appRules 少了 name", json!({ "appRules": [{ "match": "x" }] }), "appRules[0].name 要是字串"),
        ("列數 0 會展不開", json!({ "maxProcsPerGroup": 0 }), "maxProcsPerGroup 要是 1 以上的整數"),
        ("個數給小數", json!({ "bigKillProcs": 2.5 }), "bigKillProcs 要是 1 以上的整數"),
        ("刷新太頻繁", json!({ "refreshSeconds": 0.01 }), "refreshSeconds 要是 0（關掉）或 1 以上"),
    ];
    for (label, user, message) in cases {
        let err = merge_config(&Config::default(), &user).expect_err(label);
        assert!(err.contains(message), "{label}: {err}");
    }
}

#[test]
fn config_path_precedence() {
    assert_eq!(config_path(Some("/a/b.json"), Some("/x"), "/h").to_str().unwrap(), "/a/b.json");
    assert_eq!(config_path(None, Some("/x"), "/h").to_str().unwrap(), "/x/ram-tui/config.json");
    assert_eq!(config_path(Some(""), None, "/h").to_str().unwrap(), "/h/.config/ram-tui/config.json");
}

// ───────────── transcript ─────────────

#[test]
fn transcript_path_replaces_slash_and_dot() {
    assert_eq!(
        transcript_path("/Users/me", "/Users/jane.doe/code/my-app", "abc").to_str().unwrap(),
        "/Users/me/.claude/projects/-Users-jane-doe-code-my-app/abc.jsonl"
    );
}

fn jsonl() -> String {
    [
        json!({ "type": "user", "timestamp": "2026-11-02T06:11:00Z", "message": { "content": "你怎麼判斷的？" } }),
        json!({ "type": "assistant", "timestamp": "2026-11-02T06:12:00Z", "message": { "content": [{ "type": "text", "text": "依據是 GSC" }, { "type": "tool_use", "input": {} }] } }),
        json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "content": "x" }] } }),
        json!({ "type": "user", "message": { "content": "<system-reminder>注入</system-reminder>" } }),
        json!({ "type": "user", "isMeta": true, "message": { "content": [{ "type": "text", "text": "Base directory for this skill: /x" }] } }),
        json!("{壞掉的一行"),
        json!({ "type": "summary", "summary": "不是對話" }),
        json!({ "type": "user", "timestamp": "2026-11-02T06:15:00Z", "message": { "content": [{ "type": "text", "text": "拿掉 10/24" }] } }),
    ]
    .iter()
    .map(|v| if let Value::String(s) = v { s.clone() } else { v.to_string() })
    .collect::<Vec<_>>()
    .join("\n")
}

#[test]
fn last_messages_only_human_and_claude_text() {
    let got: Vec<(&str, String, String)> = last_messages(&jsonl(), 10).into_iter().map(|m| (m.role, m.at, m.text)).collect();
    assert_eq!(
        got,
        vec![
            ("你", "2026-11-02 06:11".to_string(), "你怎麼判斷的？".to_string()),
            ("Claude", "2026-11-02 06:12".to_string(), "依據是 GSC".to_string()),
            ("你", "2026-11-02 06:15".to_string(), "拿掉 10/24".to_string()),
        ]
    );
    assert_eq!(last_messages(&jsonl(), 1).into_iter().map(|m| m.text).collect::<Vec<_>>(), vec!["拿掉 10/24"]);
}

#[test]
fn session_title_prefers_ai_title() {
    let with_title = format!("{}\n{}", jsonl(), json!({ "type": "ai-title", "aiTitle": " 修 GSC 報表 " }));
    assert_eq!(session_title(&with_title, 40).as_deref(), Some("修 GSC 報表"));
    assert_eq!(session_title(&jsonl(), 40).as_deref(), Some("拿掉 10/24"));
    assert_eq!(session_title(&jsonl(), 4).as_deref(), Some("拿掉 …"));
    assert_eq!(session_title("", 40), None);
}

#[test]
fn read_tail_drops_partial_first_line() {
    assert_eq!(read_tail(std::path::Path::new("/nonexistent/x.jsonl"), 100), None);
    let dir = std::env::temp_dir().join(format!("ram-tui-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.jsonl");
    std::fs::write(&path, "aaaaaaaaaa\nbbb\nccc\n").unwrap();
    assert_eq!(read_tail(&path, 9).as_deref(), Some("bbb\nccc\n"));
    assert_eq!(read_tail(&path, 4 * 1024 * 1024).as_deref(), Some("aaaaaaaaaa\nbbb\nccc\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_small_rejects_big_and_non_regular() {
    let dir = std::env::temp_dir().join(format!("ram-tui-small-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s.json");
    std::fs::write(&path, "12345").unwrap();
    assert_eq!(read_small(&path, 5).as_deref(), Some("12345"));
    assert_eq!(read_small(&path, 4), None);
    assert_eq!(read_small(&dir, 100), None);
    assert_eq!(read_tail(&dir, 100), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn read_tail_stays_within_bytes_while_file_grows() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = std::env::temp_dir().join(format!("ram-tui-grow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.jsonl");
    std::fs::write(&path, "x".repeat(4096)).unwrap();
    let done = AtomicBool::new(false);
    let longest = std::thread::scope(|s| {
        s.spawn(|| {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            // 有上限，不會寫滿磁碟
            for _ in 0..200_000 {
                if done.load(Ordering::Relaxed) {
                    break;
                }
                f.write_all(&[b'x'; 64]).unwrap();
            }
        });
        let longest = (0..2000).filter_map(|_| read_tail(&path, 1024)).map(|t| t.len()).max();
        done.store(true, Ordering::Relaxed);
        longest
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(longest, Some(1024));
}

#[test]
fn colima_profiles() {
    let list = "{\"name\":\"default\",\"status\":\"Stopped\"}\n{\"name\":\"work\",\"status\":\"Running\"}\n";
    assert!(!colima_profile_running(list, ""));
    assert!(!colima_profile_running(list, "default"));
    assert!(colima_profile_running(list, "work"));
    assert!(colima_profile_running(list, "colima-work"));
    assert!(!colima_profile_running("", ""));
    let contexts = ["", "default", "colima", "work", "colima-work"].map(colima_context);
    assert_eq!(contexts, ["colima", "colima", "colima", "colima-work", "colima-work"]);
}

#[test]
fn access_times_need_every_log_to_be_a_file() {
    assert_eq!(parse_access_times("100\n300\n200\n"), Some(300_000));
    for text in ["", "-\n", "100\n-\n", "0\n", "9223372036854775807\n"] {
        assert_eq!(parse_access_times(text), None, "{text:?}");
    }
}

#[test]
fn readme_says_refresh() {
    let readme = std::fs::read_to_string(root().join("README.md")).unwrap();
    assert!(regex::Regex::new(r"(?m)^\| r \| 刷新").unwrap().is_match(&readme));
    assert!(!readme.contains("重量"));
}
