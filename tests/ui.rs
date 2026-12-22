// 互動畫面：從 legacy/test/app.test.tsx、v2～v12 搬過來。
// 用假的 System 同步驅動 App：按鍵 → 執行 Task → 用 TestBackend 畫一幀 → 看文字。

mod common;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::*;
use pretty_assertions::assert_eq;
use ram_tui::config::Config;
use ram_tui::format::fmt_mem;
use ram_tui::guard::KillPlan;
use ram_tui::model::build_snapshot;
use ram_tui::system::{Failed, System, Transcript};
use ram_tui::transcript::Message;
use ram_tui::types::{AgentSession, Proc, Snapshot};
use ram_tui::ui::app::{App, Task, execute};
use ram_tui::ui::bar::{bar_of, bar_width, baseline_of, delta_label, pct_of};
use ram_tui::ui::rows::{Tone, build_rows, describe};
use ram_tui::ui::view::{KEYS_HINT, draw};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use regex::Regex;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

/// 說明畫面講用量怎麼算的關鍵字，兩個平台不同
#[cfg(target_os = "macos")]
const USAGE_WORD: &str = "footprint";
#[cfg(not(target_os = "macos"))]
const USAGE_WORD: &str = "PSS";

// ───────────── 測試用的 System 與驅動 ─────────────

struct Fake {
    snaps: Vec<Snapshot>,
    collects: Mutex<usize>,
    terminated: Mutex<Vec<Vec<i64>>>,
    colima_stops: Mutex<usize>,
    transcripts: Mutex<Vec<i64>>,
    transcript: Transcript,
    self_pid: i64,
}

impl Fake {
    fn new(snaps: Vec<Snapshot>) -> Fake {
        Fake {
            snaps,
            collects: Mutex::new(0),
            terminated: Mutex::new(vec![]),
            colima_stops: Mutex::new(0),
            transcripts: Mutex::new(vec![]),
            transcript: Ok(vec![Message { role: "你", at: "2026-11-02 06:15".into(), text: "拿掉 10/24".into() }]),
            self_pid: 9999,
        }
    }
}

impl System for Fake {
    fn collect(&self) -> Result<Snapshot, String> {
        let mut n = self.collects.lock().unwrap();
        let s = self.snaps[(*n).min(self.snaps.len() - 1)].clone();
        *n += 1;
        Ok(s)
    }
    fn terminate(&self, targets: &[Proc]) -> Vec<Failed> {
        self.terminated.lock().unwrap().push(targets.iter().map(|p| p.pid).collect());
        vec![]
    }
    fn colima_stop(&self) -> Result<String, String> {
        *self.colima_stops.lock().unwrap() += 1;
        Ok("done".into())
    }
    fn read_transcript(&self, s: &AgentSession) -> Transcript {
        self.transcripts.lock().unwrap().push(s.root_pid);
        self.transcript.clone()
    }
    fn uid(&self) -> i64 {
        ME
    }
    fn self_pid(&self) -> i64 {
        self.self_pid
    }
}

struct H {
    app: App,
    sys: Fake,
    /// false：Task 先排著，等 finish() 才執行（模擬量測中、送訊號中）
    auto: bool,
    pending: VecDeque<Task>,
    now: Instant,
}

impl H {
    fn new(sys: Fake, config: Config) -> H {
        H::sized(sys, config, 100, 24)
    }

    fn sized(sys: Fake, config: Config, cols: u16, rows: u16) -> H {
        let (mut app, first) = App::new(config, sys.uid(), sys.self_pid());
        app.size = (cols, rows);
        let mut h = H { app, sys, auto: true, pending: VecDeque::new(), now: Instant::now() };
        h.run(first);
        h
    }

    fn run(&mut self, task: Task) {
        if !self.auto {
            self.pending.push_back(task);
            return;
        }
        let done = execute(&self.sys, task);
        if let Some(next) = self.app.apply(done) {
            self.run(next);
        }
        self.tick();
    }

    fn tick(&mut self) {
        if let Some(t) = self.app.tick(self.now) {
            self.run(t);
        }
    }

    /// 把排著的 Task 做完
    fn finish(&mut self) {
        self.auto = true;
        while let Some(t) = self.pending.pop_front() {
            self.run(t);
        }
    }

    fn press(&mut self, keys: &[K]) {
        for k in keys {
            if let Some(t) = self.app.handle_key(k.event()) {
                self.run(t);
            }
            self.tick();
        }
    }

    fn keys(&mut self, s: &str) {
        let keys: Vec<K> = s.chars().map(K::Ch).collect();
        self.press(&keys);
    }

    /// 時間往前，每 10 ms 跑一次主迴圈
    fn advance(&mut self, ms: u64) {
        for _ in 0..ms / 10 {
            self.now += Duration::from_millis(10);
            self.tick();
        }
    }

    fn frame(&self) -> String {
        let (cols, rows) = self.app.size;
        let mut term = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        term.draw(|f| draw(&self.app, f)).unwrap();
        let buf = term.backend().buffer();
        let mut lines = Vec::new();
        for y in 0..rows {
            let mut line = String::new();
            let mut skip = 0;
            for x in 0..cols {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                let sym = buf[(x, y)].symbol();
                line.push_str(sym);
                skip = sym.width().saturating_sub(1);
            }
            lines.push(line.trim_end().to_string());
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    fn lines(&self) -> Vec<String> {
        self.frame().lines().map(str::to_string).collect()
    }

    fn selected(&self) -> String {
        self.lines().into_iter().find(|l| l.starts_with('›')).unwrap_or_default()
    }

    fn status(&self) -> String {
        let l = self.lines();
        l[l.len() - 2].clone()
    }

    fn collects(&self) -> usize {
        *self.sys.collects.lock().unwrap()
    }

    fn terminated(&self) -> Vec<Vec<i64>> {
        self.sys.terminated.lock().unwrap().clone()
    }

    fn goto(&mut self, needle: &str) {
        self.keys("gg");
        for _ in 0..150 {
            if self.selected().contains(needle) {
                return;
            }
            self.keys("j");
        }
        panic!("找不到 {needle}\n{}", self.frame());
    }
}

#[derive(Clone, Copy)]
enum K {
    Ch(char),
    Down,
    Enter,
    PgDn,
    Ctrl(char),
    Esc,
    Bs,
}
use K::*;

impl K {
    fn event(self) -> KeyEvent {
        match self {
            Ch(c) => KeyEvent::from(KeyCode::Char(c)),
            Down => KeyEvent::from(KeyCode::Down),
            Enter => KeyEvent::from(KeyCode::Enter),
            PgDn => KeyEvent::from(KeyCode::PageDown),
            Ctrl(c) => KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL),
            Esc => KeyEvent::from(KeyCode::Esc),
            Bs => KeyEvent::from(KeyCode::Backspace),
        }
    }
}

fn cfg(f: impl FnOnce(&mut Config)) -> Config {
    let mut c = Config { refresh_seconds: 0.0, ..Config::default() };
    f(&mut c);
    c
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

fn titles(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn idle(pid: i64, days: f64) -> ram_tui::types::SessionMeta {
    let mut m = meta(pid);
    m.updated_at = Some(NOW as f64 - days * DAY);
    m
}

/// 終端上的欄位：needle 前面佔幾格
fn col_of(line: &str, needle: &str) -> usize {
    line[..line.find(needle).unwrap_or_else(|| panic!("{needle} 不在 {line}"))].width()
}

// ───────────── golden：畫面的列、長條、變化量 ─────────────

#[test]
fn golden_rows() {
    let g = golden("rows.json");
    let snap = build_snapshot(&raw_from_scenario(&g["scenario"]).build(), &Config::default());
    for c in g["cases"].as_array().unwrap() {
        let expanded: HashSet<String> = c["expanded"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().into()).collect();
        let pages = c["pages"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap() as usize)).collect();
        let rows = build_rows(&snap, &expanded, &pages, 15);
        let got: Vec<Value> = rows
            .iter()
            .map(|r| match describe(r) {
                None => serde_json::json!({ "id": r.id, "kind": "spacer" }),
                Some(d) => {
                    let mut o = serde_json::json!({ "id": r.id, "name": d.name, "mem": d.mem, "extra": d.extra });
                    o["mem"] = serde_json::json!(d.mem);
                    match d.tone {
                        Tone::Dim => o["tone"] = "dim".into(),
                        Tone::Warn => o["tone"] = "warn".into(),
                        Tone::Normal => {}
                    }
                    o
                }
            })
            .collect();
        let want: Vec<Value> = c["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let mut r = r.clone();
                let o = r.as_object_mut().unwrap();
                if let Some(m) = o.get("mem").and_then(Value::as_f64) {
                    o.insert("mem".into(), serde_json::json!(m));
                }
                o.remove("kind").filter(|k| k == "spacer").map(|k| o.insert("kind".into(), k));
                o.remove("tone").filter(|t| !t.is_null()).map(|t| o.insert("tone".into(), t));
                r
            })
            .collect();
        assert_eq!(got, want, "{}", c["expanded"]);
    }
    let base: HashMap<String, f64> = g["baseline"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect();
    assert_eq!(baseline_of(&snap), base);
}

#[test]
fn golden_bars_and_deltas() {
    let g = golden("format.json");
    for c in g["barOf"].as_array().unwrap() {
        assert_eq!(bar_of(c[0].as_f64().unwrap(), c[1].as_f64().unwrap(), c[2].as_u64().unwrap() as usize), c[3].as_str().unwrap(), "{c}");
    }
    for c in g["pctOf"].as_array().unwrap() {
        assert_eq!(pct_of(c[0].as_f64().unwrap(), c[1].as_f64().unwrap()), c[2].as_str().unwrap(), "{c}");
    }
    for c in g["barWidth"].as_array().unwrap() {
        assert_eq!(bar_width(c[0].as_u64().unwrap() as usize) as u64, c[1].as_u64().unwrap(), "{c}");
    }
    for c in g["deltaLabel"].as_array().unwrap() {
        let base = c[2].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect();
        assert_eq!(delta_label(c[0].as_str().unwrap(), c[1].as_f64().unwrap(), &base, c[3].as_f64().unwrap()), c[4].as_str().unwrap(), "{c}");
    }
}

// ───────────── app.test.tsx ─────────────

// 分組：Claude Code 2.1 GB（session 100）> Docker VM 1 GB > Google Chrome 500 MB > 其他
fn basic() -> Snapshot {
    snap_with(
        &[
            p(100, 1, CLAUDE, "1.5G").tty("ttys001").etime("11-00:00:00"),
            p(101, 100, "node", "600M"),
            p(20, 1, "/opt/homebrew/bin/limactl", "1G"),
            p(10, 1, CHROME, "500M"),
            p(50, 1, "/bin/zsh", "5M"),
        ],
        |r| {
            r.sessions = vec![idle(100, 5.0)];
            r.colima = ram_tui::types::ColimaInfo { running: true, last_access_ms: Some(NOW), ..Default::default() };
        },
        &Config::default(),
    )
}

/// 門檻放寬、自動重量關掉
fn loose() -> Config {
    cfg(|c| {
        c.big_kill_procs = 1000.0;
        c.big_kill_mb = 1e9;
    })
}

#[test]
fn reclaimable_on_top_then_groups_by_size() {
    let h = H::new(Fake::new(vec![basic()]), loose());
    let frame = h.frame();
    let order: Vec<usize> = ["Claude Code", "Docker VM", "Google Chrome", "其他"].iter().map(|n| frame.find(n).unwrap()).collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{frame}");
    let lines = h.lines();
    let at = lines.iter().position(|l| l.contains("閒置 5 天")).unwrap();
    assert_eq!(at, 1);
    assert_eq!(lines[at + 1].trim(), "");
    assert!(lines[at + 2].contains("Claude Code"));
}

#[test]
fn kill_lists_first_and_cancels_on_other_keys() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("x");
    assert!(h.frame().contains("結束 ttys001 work　2 個行程 · 2.09 GB"), "{}", h.frame());
    h.keys("n");
    assert!(h.terminated().is_empty());
    assert!(h.frame().contains("已取消"));
}

#[test]
fn kill_sends_whole_tree_on_y() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("xy");
    let sent = h.terminated();
    assert_eq!(sent.len(), 1);
    let mut pids = sent[0].clone();
    pids.sort();
    assert_eq!(pids, vec![100, 101]);
    assert!(h.frame().contains("已結束 2 個行程"));
}

#[test]
fn own_session_is_protected() {
    let mut sys = Fake::new(vec![basic()]);
    sys.self_pid = 101;
    let mut h = H::new(sys, loose());
    h.keys("x");
    assert!(h.frame().contains("不能結束：ram-tui 自己或它的上層"));
    h.keys("y");
    assert!(h.terminated().is_empty());
}

#[test]
fn other_group_cannot_be_killed_whole() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.press(&[Down, Down, Down, Down, Ch('x')]);
    assert!(h.frame().contains("「其他」要展開後選單一行程"), "{}", h.frame());
    assert!(h.terminated().is_empty());
}

#[test]
fn enter_expands_and_s_shows_transcript() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.press(&[Down, Enter]);
    assert!(h.frame().contains("ttys001 work"));
    h.press(&[Down, Ch('s')]);
    assert_eq!(*h.sys.transcripts.lock().unwrap(), vec![100]);
    assert!(h.frame().contains("拿掉 10/24"));
    assert!(h.frame().contains("ttys001 work　任意鍵返回"));
    h.keys("x");
    assert!(h.frame().contains("閒置 5 天"));
}

#[test]
fn missing_transcript_is_explained() {
    let mut sys = Fake::new(vec![basic()]);
    sys.transcript = Err("找不到對話紀錄：/x.jsonl".into());
    let mut h = H::new(sys, loose());
    h.press(&[Down, Enter, Down, Ch('s')]);
    assert!(h.frame().contains("找不到對話紀錄：/x.jsonl"));
}

#[test]
fn r_keeps_expansion() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.press(&[Down, Enter, Ch('r')]);
    assert_eq!(h.collects(), 2);
    assert!(h.frame().contains("ttys001 work"));
}

#[test]
fn colima_stop_needs_y() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("c");
    assert!(h.frame().contains("colima stop？y 確定，其他鍵取消"));
    h.keys("n");
    assert_eq!(*h.sys.colima_stops.lock().unwrap(), 0);
    h.keys("cy");
    assert_eq!(*h.sys.colima_stops.lock().unwrap(), 1);
    assert!(h.frame().contains("colima 已停"));
}

// ───────────── v2：大範圍、自動重量、變化量、標題 ─────────────

fn big(session_mem: &str, extra: &[P]) -> Snapshot {
    let mut procs = vec![p(100, 1, CLAUDE, session_mem).tty("ttys001").etime("11-00:00:00"), p(101, 100, "node", "600M"), p(10, 1, CHROME, "500M")];
    procs.extend(extra.iter().cloned());
    snap_with(
        &procs,
        |r| {
            r.sessions = vec![idle(100, 5.0)];
            r.titles = titles(&[("s-100", "Claude Artifact 最新數據")]);
        },
        &Config::default(),
    )
}

fn plan_of(n: usize, mb_each: f64) -> KillPlan {
    let targets = (0..n).map(|i| Proc { pid: 1000 + i as i64, ppid: 1, uid: ME, etime_sec: 0, tty: "??".into(), comm: "x".into(), args: String::new(), mem: mb_each, start: None }).collect();
    KillPlan { targets, skipped: vec![], mem: n as f64 * mb_each }
}

#[test]
fn strong_confirm_thresholds() {
    use ram_tui::guard::needs_strong_confirm;
    for (label, plan, strong) in [
        ("剛好 10 個、剛好 1024 MB", plan_of(10, 102.4), false),
        ("11 個、很小", plan_of(11, 1.0), true),
        ("1 個、1025 MB", plan_of(1, 1025.0), true),
        ("兩個都超過", plan_of(20, 100.0), true),
        ("兩個都沒超過", plan_of(2, 100.0), false),
    ] {
        assert_eq!(needs_strong_confirm(&plan, 10.0, 1024.0), strong, "{label}");
    }
}

#[test]
fn big_kill_needs_capital_y() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|_| {}));
    h.keys("x");
    assert!(h.frame().contains("大範圍：Y 確定"));
    h.keys("y");
    assert!(h.terminated().is_empty());
    assert!(h.frame().contains("要按大寫 Y"));
    h.keys("Y");
    assert_eq!(h.terminated().len(), 1);
}

#[test]
fn big_kill_other_key_cancels() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|_| {}));
    h.keys("xn");
    assert!(h.terminated().is_empty());
    assert!(h.frame().contains("已取消"));
}

#[test]
fn small_kill_lowercase_y() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|c| c.big_kill_mb = 99999.0));
    h.keys("x");
    assert!(!h.frame().contains("大範圍"));
    h.keys("y");
    assert_eq!(h.terminated().len(), 1);
}

#[test]
fn auto_refresh_keeps_expansion_and_cursor() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|c| c.refresh_seconds = 1.0));
    h.press(&[Down, Enter]);
    h.advance(3500);
    assert!(h.collects() >= 3, "{}", h.collects());
    let frame = h.frame();
    assert!(frame.contains("ttys001 Claude Artifact 最新數據"));
    assert!(frame.contains("›▾ Claude Code"), "{frame}");
}

#[test]
fn refresh_zero_disables_auto() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|_| {}));
    h.advance(5000);
    assert_eq!(h.collects(), 1);
}

#[test]
fn confirm_box_pauses_auto_refresh() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|c| {
        c.refresh_seconds = 1.0;
        c.big_kill_mb = 99999.0;
    }));
    h.keys("x");
    let during = h.collects();
    let boxed = h.frame();
    h.advance(3000);
    assert_eq!(h.collects(), during);
    assert_eq!(h.frame(), boxed);
    h.keys("n");
    h.advance(3000);
    assert!(h.collects() > during);
}

#[test]
fn no_overlapping_measurements() {
    let mut h = H::new(Fake::new(vec![big("1.5G", &[])]), cfg(|c| c.refresh_seconds = 1.0));
    h.auto = false;
    h.advance(1500);
    assert_eq!(h.pending.len(), 1, "時間到了排一次");
    h.advance(5000);
    assert_eq!(h.pending.len(), 1, "上一次還沒量完不開始下一次");
    h.finish();
    h.advance(1100);
    assert_eq!(h.collects(), 3);
}

#[test]
fn delta_labels() {
    let base: HashMap<String, f64> = [("group:A".to_string(), 1000.0)].into();
    assert_eq!(delta_label("group:A", 1280.0, &base, 50.0), "↑ 280 MB");
    assert_eq!(delta_label("group:A", 1000.0 - 1229.0, &base, 50.0), "↓ 1.20 GB");
    assert_eq!(delta_label("group:A", 1049.0, &base, 50.0), "");
    assert_eq!(delta_label("group:A", 951.0, &base, 50.0), "");
    assert_eq!(delta_label("group:B", 10.0, &base, 50.0), "新");
}

#[test]
fn baseline_covers_groups_sessions_reclaimable() {
    let ids: HashSet<String> = baseline_of(&big("1.5G", &[])).into_keys().collect();
    for id in ["group:Claude Code", "group:Google Chrome", "session:100", "reclaim:idle-session:100"] {
        assert!(ids.contains(id), "{id}");
    }
}

#[test]
fn deltas_on_screen() {
    let snaps = vec![
        big("1.5G", &[p(30, 1, "/Applications/Gone.app/Contents/MacOS/Gone", "300M")]),
        big("1.8G", &[p(40, 1, "/Applications/Fresh.app/Contents/MacOS/Fresh", "400M")]),
    ];
    let mut h = H::new(Fake::new(snaps), cfg(|c| c.refresh_seconds = 1.0));
    h.advance(1100);
    let frame = h.frame();
    assert!(re(r"Claude Code\s+2\.39 GB\s+↑ 307 MB").is_match(&frame), "{frame}");
    assert!(re(r"Fresh\s+400 MB\s+新").is_match(&frame));
    assert!(!frame.contains("Gone"));
    assert!(re(r"Google Chrome\s+500 MB\s+[█▏▎▍▌▋▊▉]").is_match(&frame), "沒變的那一列直接接長條");
}

#[test]
fn titles_in_rows_and_reclaim() {
    assert_eq!(big("1.5G", &[]).reclaimable[0].title, "ttys001 Claude Artifact 最新數據");
    let without = snap_with(&[p(100, 1, CLAUDE, "1G").tty("ttys001").etime("11-00:00:00")], |r| r.sessions = vec![idle(100, 5.0)], &Config::default());
    assert_eq!(without.reclaimable[0].title, "ttys001 work");
}

// ───────────── v3：版面收斂 ─────────────

fn with_reclaim() -> Snapshot {
    snap_with(
        &[
            p(100, 1, CLAUDE, "1.5G").tty("ttys001").etime("11-00:00:00"),
            p(101, 100, "node", "600M"),
            p(300, 1, "node", "200M").args("node /x/bench.cjs run05").etime("7-00:00:00"),
            p(10, 1, CHROME, "500M"),
            p(50, 1, "/bin/zsh", "5M"),
        ],
        |r| {
            r.sessions = vec![idle(100, 5.0)];
            r.titles = titles(&[("s-100", "新增語系經驗圖表")]);
        },
        &Config::default(),
    )
}

#[test]
fn header_is_one_line() {
    let h = H::new(Fake::new(vec![with_reclaim()]), cfg(|_| {}));
    let frame = h.frame();
    let header = frame.lines().next().unwrap();
    assert!(re(r"^[\d.]+ (GB|MB) {3}swap [\d.]+ / [\d.]+ GB {3}\d\d:\d\d → \d\d:\d\d:\d\d$").is_match(header), "{header}");
    for gone in ["含壓縮", "開啟時相比", "自動重量", "PhysMem", "wired", "compressor", "量測", "實體記憶體"] {
        assert!(!frame.contains(gone), "{gone}");
    }
}

#[test]
fn sections_without_titles() {
    let h = H::new(Fake::new(vec![with_reclaim()]), cfg(|_| {}));
    let lines = h.lines();
    assert!(lines[1].contains("閒置 5 天"));
    assert!(lines[2].contains("孤兒 7 天"));
    assert_eq!(lines[3].trim(), "");
    assert!(lines[4].contains("Claude Code"));
    for gone in ["可以釋放的", "依 app 分組", "──"] {
        assert!(!h.frame().contains(gone));
    }
    let quiet = H::new(Fake::new(vec![snap_from(&[p(10, 1, CHROME, "500M")])]), cfg(|_| {}));
    assert!(quiet.lines()[1].contains("Google Chrome"));
}

#[test]
fn rows_only_values() {
    let mut h = H::new(Fake::new(vec![with_reclaim()]), cfg(|_| {}));
    h.press(&[Down, Down, Enter, Down, Enter]);
    let frame = h.frame();
    assert!(re(r"ttys001 新增語系經驗圖表\s+2\.09 GB").is_match(&frame), "{frame}");
    assert!(re(r"node\s+600 MB\s+.*\b101\b").is_match(&frame));
    assert!(re(r"(?m)Claude Code\s+2\.09 GB\s+█+\s+\d+%\s*$").is_match(&frame), "{frame}");
    for gone in ["個行程", "個 session", "pid", "idle", "Claude session", "上層行程已不在", "已跑"] {
        assert!(!frame.contains(gone), "{gone}");
    }
}

#[test]
fn session_tone_by_status() {
    let tone = |status: &str| {
        let mut m = meta(100);
        m.status = Some(status.into());
        let snap = snap_with(&[p(100, 1, CLAUDE, "1G").tty("ttys001")], |r| r.sessions = vec![m], &Config::default());
        let rows = build_rows(&snap, &HashSet::from(["group:Claude Code".to_string()]), &HashMap::new(), 15);
        let d = describe(rows.iter().find(|r| r.id.starts_with("session:")).unwrap()).unwrap();
        assert!(!d.extra.contains(status));
        d.tone
    };
    assert_eq!(tone("idle"), Tone::Dim);
    assert_eq!(tone("waiting"), Tone::Warn);
    assert_eq!(tone("busy"), Tone::Normal);
}

#[test]
fn bottom_keys_line() {
    let h = H::new(Fake::new(vec![with_reclaim()]), cfg(|_| {}));
    assert_eq!(h.lines().last().unwrap(), KEYS_HINT);
    assert!(!h.frame().contains("↑↓"));
}

#[test]
fn confirm_box_contents() {
    let mut h = H::new(Fake::new(vec![with_reclaim()]), cfg(|_| {}));
    h.keys("x");
    let frame = h.frame();
    assert!(frame.contains("結束 ttys001 新增語系經驗圖表　2 個行程 · 2.09 GB"), "{frame}");
    assert!(frame.contains("大範圍：Y 確定，其他鍵取消"));
    assert!(!frame.contains("SIGTERM"));
    h.keys("n");
    assert_eq!(h.status(), "已取消");
}

#[test]
fn deltas_and_titles_together() {
    let second = snap_with(
        &[p(100, 1, CLAUDE, "1.8G").tty("ttys001").etime("11-00:00:00"), p(101, 100, "node", "600M"), p(10, 1, CHROME, "500M")],
        |r| {
            r.sessions = vec![idle(100, 5.0)];
            r.titles = titles(&[("s-100", "新增語系經驗圖表")]);
        },
        &Config::default(),
    );
    let mut h = H::new(Fake::new(vec![with_reclaim(), second]), cfg(|c| c.refresh_seconds = 1.0));
    h.advance(1100);
    let frame = h.frame();
    assert!(re(r"ttys001 新增語系經驗圖表\s+2\.39 GB\s+↑ 307 MB\s+[█▏▎▍▌▋▊▉]+\s+(<1|\d+)%\s+閒置 5 天").is_match(&frame), "{frame}");
}

#[test]
fn columns_stay_aligned_with_long_args() {
    let args = format!("{CHROME_HELPER} --type=renderer {}", "--flag ".repeat(40));
    let snap = snap_from(&[p(10, 1, CHROME, "500M"), p(11, 10, CHROME_HELPER, "744M").args(&args)]);
    let mut h = H::new(Fake::new(vec![snap]), cfg(|_| {}));
    h.press(&[Enter]);
    let lines = h.lines();
    let rows = &lines[1..];
    let end = |needle: &str| {
        let line = rows.iter().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}"));
        col_of(line, needle) + needle.width()
    };
    assert_eq!(end("744 MB"), end("500 MB"));
    assert_eq!(end("1.21 GB"), end("744 MB"));
    assert!(!lines.iter().any(|l| l.trim() == "MB"));
}

// ───────────── v4：長條 ─────────────

fn cells(bar: &str) -> f64 {
    bar.chars().map(|c| if c == '█' { 8 } else { "▏▎▍▌▋▊▉".chars().position(|x| x == c).map_or(0, |i| i + 1) }).sum::<usize>() as f64 / 8.0
}

#[test]
fn bar_proportional() {
    for (label, mem, max, width, expected) in
        [("最大的佔滿", 8000.0, 8000.0, 20, 20.0), ("一半", 4000.0, 8000.0, 20, 10.0), ("6/8 字元", 300.0, 8000.0, 20, 0.75), ("超過最大值也不超出欄寬", 9000.0, 8000.0, 20, 20.0)]
    {
        assert!((cells(&bar_of(mem, max, width)) - expected).abs() < 1e-3, "{label}");
    }
    assert_eq!(bar_of(24.0, 64.0, 1), "▍");
    assert_eq!(bar_of(60.0, 64.0, 2), "█▉");
    assert_eq!(bar_of(64.0, 64.0, 2), "██");
    assert_eq!(bar_of(0.0, 8000.0, 20), "");
    assert_eq!(bar_of(0.5, 8000.0, 20), "▏");
    assert_eq!(bar_of(100.0, 8000.0, 0), "");
    assert_eq!(bar_of(100.0, 0.0, 20), "");
    assert_eq!([79, 80, 120, 200].map(bar_width), [0, 10, 20, 30]);
}

fn bars_snap() -> Snapshot {
    snap_with(
        &[
            p(100, 1, CLAUDE, "1G").tty("ttys001").etime("11-00:00:00"),
            p(300, 1, "node", "200M").args("node /x/bench.cjs").etime("7-00:00:00"),
            p(10, 1, CHROME, "4G"),
            p(11, 10, "/Applications/Google Chrome.app/Contents/Frameworks/x/Google Chrome Helper", "4G"),
            p(20, 1, "/Applications/Slack.app/Contents/MacOS/Slack", "2G"),
        ],
        |r| r.sessions = vec![idle(100, 5.0)],
        &Config::default(),
    )
}

#[test]
fn bars_share_one_scale_and_column() {
    let mut h = H::new(Fake::new(vec![bars_snap()]), cfg(|_| {}));
    h.press(&[Down, Down, Enter]);
    let lines = h.lines();
    let blocks = re("[█▏▎▍▌▋▊▉]+");
    let bar_line = |needle: &str| lines.iter().find(|l| l.contains(needle) && blocks.is_match(l)).unwrap_or_else(|| panic!("{needle}\n{}", lines.join("\n")));
    let bar = |l: &str| blocks.find(l).unwrap().as_str().to_string();
    let width = bar_width(100) as f64;
    let (chrome, slack, claude, proc_) = (bar_line("▾ Google Chrome"), bar_line("Slack"), bar_line("Claude Code"), bar_line("Google Chrome Helper"));
    bar_line("孤兒");
    assert_eq!(cells(&bar(chrome)), width);
    assert!((cells(&bar(slack)) - width / 4.0).abs() < 0.5);
    assert!((cells(&bar(proc_)) - width / 2.0).abs() < 0.5);
    let start = |l: &str| col_of(l, &bar(l));
    assert_eq!(start(slack), start(proc_));
    assert_eq!(start(claude), start(slack));
}

#[test]
fn no_legend() {
    let h = H::new(Fake::new(vec![bars_snap()]), cfg(|_| {}));
    let frame = h.frame();
    for gone in ["圖例", "比例", "scale", " 0%", "100%", "|"] {
        assert!(!frame.contains(gone), "{gone}");
    }
}

// ───────────── v5：基準 ─────────────

fn local_ms(h: i8, m: i8, s: i8) -> i64 {
    jiff::civil::date(2026, 11, 5).at(h, m, s, 0).to_zoned_datetime(jiff::tz::TimeZone::system()).unwrap().timestamp().as_millisecond()
}

fn chrome_at(mem: &str, extra: bool, at: i64) -> Snapshot {
    let mut procs = vec![p(10, 1, CHROME, mem)];
    if extra {
        procs.push(p(40, 1, "/Applications/Fresh.app/Contents/MacOS/Fresh", "400M"));
    }
    let mut s = snap_from(&procs);
    s.at = at;
    s
}

#[test]
fn header_shows_baseline() {
    let t0 = local_ms(11, 15, 0);
    let h = H::new(Fake::new(vec![chrome_at("1G", false, t0)]), cfg(|_| {}));
    assert!(h.lines()[0].ends_with("   11:15 → 11:15:00"), "{}", h.lines()[0]);
    let mut h = H::new(Fake::new(vec![chrome_at("1G", false, t0), chrome_at("1.2G", false, local_ms(11, 20, 0))]), cfg(|c| c.refresh_seconds = 1.0));
    h.advance(1100);
    assert!(h.lines()[0].ends_with("   11:15 → 11:20:00"), "{}", h.lines()[0]);
}

#[test]
fn r_resets_baseline() {
    let snaps = vec![
        chrome_at("1G", false, local_ms(11, 15, 0)),
        chrome_at("1.2G", true, local_ms(11, 20, 0)),
        chrome_at("1.2G", true, local_ms(11, 21, 0)),
    ];
    let mut h = H::new(Fake::new(snaps), cfg(|_| {}));
    let no_delta = |h: &H| {
        let lines = h.lines();
        let body = lines[..lines.len() - 1].join("\n");
        !re("[↑↓]|新").is_match(&body)
    };
    h.keys("r");
    assert!(h.lines()[0].ends_with("11:20 → 11:20:00"));
    assert!(no_delta(&h), "{}", h.frame());
    h.keys("r");
    assert!(h.lines()[0].ends_with("11:21 → 11:21:00"));
    assert!(no_delta(&h));
}

#[test]
fn deltas_compare_to_new_baseline() {
    let snaps = vec![chrome_at("1G", false, local_ms(11, 15, 0)), chrome_at("1.2G", false, local_ms(11, 20, 0)), chrome_at("1.5G", false, local_ms(11, 22, 0))];
    let mut h = H::new(Fake::new(snaps), cfg(|c| c.refresh_seconds = 1.0));
    h.keys("r");
    h.advance(1100);
    assert!(re(r"Google Chrome\s+1\.50 GB\s+↑ 307 MB").is_match(&h.frame()), "{}", h.frame());
}

#[test]
fn auto_refresh_keeps_baseline() {
    let snaps = vec![chrome_at("1G", false, local_ms(11, 15, 0)), chrome_at("1.2G", false, local_ms(11, 16, 0)), chrome_at("1.5G", false, local_ms(11, 17, 0))];
    let mut h = H::new(Fake::new(snaps), cfg(|c| c.refresh_seconds = 1.0));
    h.advance(2500);
    assert!(h.collects() >= 3);
    assert!(re(r"Google Chrome\s+1\.50 GB\s+↑ 512 MB").is_match(&h.frame()), "{}", h.frame());
    assert!(h.lines()[0].ends_with("11:15 → 11:17:00"));
    for word in ["基準", "變化", "開啟", "自", "since"] {
        assert!(!h.lines()[0].contains(word));
    }
}

// ───────────── v6：說明 ─────────────

fn help_snap() -> Snapshot {
    snap_from(&[p(10, 1, CHROME, "1G"), p(11, 10, CHROME, "500M"), p(40, 1, "/Applications/Fresh.app/Contents/MacOS/Fresh", "400M")])
}

#[test]
fn help_lists_keys_and_sections() {
    let mut h = H::sized(Fake::new(vec![help_snap()]), cfg(|_| {}), 100, 40);
    h.keys("?");
    let frame = h.frame();
    for k in ["↑ ↓", "PgUp PgDn", "enter", "k", "s", "c", "r", "q", "?", "hjkl", "gg", "G", "Ctrl-d", "Ctrl-u", "x"] {
        assert!(frame.contains(k), "{k}");
    }
    for w in ["可以釋放", "變化量", "↑", "↓", "新", "基準", USAGE_WORD, "其他"] {
        assert!(frame.contains(w), "{w}");
    }
    assert!(!frame.contains("Chrome"));
    assert!(re(r"(?m)^r +刷新").is_match(&frame));
    assert!(!frame.contains("重量"));
    assert!(re(r"另外 N 個.*l.*h").is_match(&frame));
}

#[test]
fn help_any_key_returns_and_q_does_not_quit() {
    let mut h = H::new(Fake::new(vec![help_snap()]), cfg(|_| {}));
    h.press(&[Down, Enter]);
    let before = h.frame();
    h.keys("?");
    assert_ne!(h.frame(), before);
    h.keys("x");
    assert_eq!(h.frame(), before);
    h.keys("?q");
    assert_eq!(h.frame(), before);
    assert!(!h.app.quit);
}

#[test]
fn help_pauses_auto_refresh() {
    let mut h = H::new(Fake::new(vec![help_snap()]), cfg(|c| c.refresh_seconds = 1.0));
    h.keys("?");
    let n = h.collects();
    h.advance(3000);
    assert_eq!(h.collects(), n);
    h.keys("x");
    h.advance(1100);
    assert!(h.collects() > n);
}

#[test]
fn help_shows_refresh_seconds() {
    let mut h = H::sized(Fake::new(vec![help_snap()]), cfg(|c| c.refresh_seconds = 10.0), 100, 40);
    assert!(h.lines().last().unwrap().contains("r 刷新"));
    h.keys("?");
    assert!(h.frame().contains("每 10 秒自動刷新"));
}

// ───────────── v7：vim 按鍵 ─────────────

fn many_apps() -> Snapshot {
    let mut procs = vec![p(10, 1, CHROME, "3G"), p(11, 10, CHROME, "500M")];
    for i in 0..30 {
        procs.push(p(100 + i, 1, &format!("/Applications/App{i}.app/Contents/MacOS/App{i}"), &format!("{}M", 2000 - i * 10)));
    }
    snap_from(&procs)
}

#[test]
fn j_k_move() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    let first = h.selected();
    h.keys("k");
    assert_eq!(h.selected(), first);
    h.keys("j");
    let second = h.selected();
    assert_ne!(second, first);
    h.keys("k");
    assert_eq!(h.selected(), first);
    h.press(&[Down]);
    assert_eq!(h.selected(), second);
    h.keys("Gj");
    assert!(h.selected().contains("App29"));
}

#[test]
fn h_l_expand_collapse() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    let collapsed = h.frame();
    h.keys("l");
    let expanded = h.frame();
    assert_ne!(expanded, collapsed);
    h.keys("l");
    assert_eq!(h.frame(), expanded);
    h.keys("h");
    assert_eq!(h.frame(), collapsed);
    h.keys("h");
    assert_eq!(h.frame(), collapsed);
}

#[test]
fn h_on_child_goes_up_and_collapses() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    let collapsed = h.frame();
    let group_line = h.selected();
    h.keys("lj");
    let on_child = h.frame();
    assert_ne!(h.selected(), group_line);
    h.keys("l");
    assert_eq!(h.frame(), on_child);
    h.keys("h");
    assert_eq!(h.frame(), collapsed);
}

#[test]
fn gg_and_g() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    let first = h.selected();
    h.keys("G");
    assert!(h.selected().contains("App29"));
    h.keys("gk");
    assert!(h.selected().contains("App28"));
    h.keys("gg");
    assert_eq!(h.selected(), first);
}

#[test]
fn ctrl_d_u_half_page() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    let first = h.selected();
    let visible = h.lines().len() - 3;
    let half = visible / 2;
    h.press(&[Ctrl('d')]);
    assert!(h.selected().contains(&format!("App{}", half - 1)), "{}", h.selected());
    h.press(&[Ctrl('u')]);
    assert_eq!(h.selected(), first);
    h.press(&[Ctrl('u')]);
    assert_eq!(h.selected(), first);
    h.press(&[Ctrl('d'); 10]);
    assert!(h.selected().contains("App29"));
}

#[test]
fn x_kills_k_does_not() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    h.keys("Gx");
    assert!(re("結束 .*App29").is_match(&h.frame()));
    h.keys("Y");
    assert_eq!(h.terminated(), vec![vec![129]]);
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    h.keys("Gk");
    assert!(!h.frame().contains("確定，其他鍵取消"));
    assert!(h.lines().last().unwrap().contains("x 結束"));
    assert!(!h.lines().last().unwrap().contains("k 結束"));
}

#[test]
fn keys_in_overlays_do_not_move_list() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    h.keys("j");
    let at = h.selected();
    h.keys("xj");
    assert!(h.frame().contains("已取消"));
    assert_eq!(h.selected(), at);
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    let first = h.selected();
    h.keys("?G");
    assert_eq!(h.selected(), first);
}

// ───────────── v9／v10：百分比與窄終端 ─────────────

fn pct_snap() -> Snapshot {
    snap_from(&[
        p(10, 1, CHROME, "4G"),
        p(11, 10, CHROME, "1G"),
        p(20, 1, "/Applications/Slack.app/Contents/MacOS/Slack", "3G"),
        p(30, 1, "/Applications/Fresh.app/Contents/MacOS/Fresh", "1946M"),
        p(40, 1, "/Applications/Tiny.app/Contents/MacOS/Tiny", "30M"),
    ])
}

fn pct(line: &str) -> String {
    re(r"(<1|\d+)%").find(line).map(|m| m.as_str().to_string()).unwrap_or_default()
}

#[test]
fn every_row_has_percent() {
    let mut h = H::new(Fake::new(vec![pct_snap()]), cfg(|_| {}));
    h.press(&[Enter]);
    let lines = h.lines();
    let line = |needle: &str| lines.iter().find(|l| l.contains(needle)).unwrap().clone();
    assert_eq!(pct(&line("▾ Google Chrome")), "50%");
    assert_eq!(pct(&line("Slack")), "30%");
    assert_eq!(pct(&line("Fresh")), "19%");
    let mut procs: Vec<String> = lines.iter().filter(|l| re(r"^[\s›]+Google Chrome$|^\s+Google Chrome\s").is_match(l)).map(|l| pct(l)).collect();
    procs.sort();
    assert_eq!(procs, vec!["10%", "40%"]);
    assert_eq!(pct_of(30.0, 10_000.0), "<1%");
    assert_eq!(pct_of(0.0, 10_000.0), "0%");
    assert_eq!(pct_of(10_000.0, 10_000.0), "100%");
}

#[test]
fn percents_end_in_same_column() {
    let h = H::new(Fake::new(vec![pct_snap()]), cfg(|_| {}));
    let ends: HashSet<usize> = h.lines().iter().filter(|l| re(r"(<1|\d+)%").is_match(l)).map(|l| col_of(l, "%")).collect();
    assert_eq!(ends.len(), 1, "{}", h.frame());
}

#[test]
fn narrow_terminal_keeps_percent_without_bar() {
    let h = H::sized(Fake::new(vec![pct_snap()]), cfg(|_| {}), 70, 24);
    let frame = h.frame();
    assert!(!re("[█▏▎▍▌▋▊▉]").is_match(&frame));
    let line = h.lines().into_iter().find(|l| l.contains("Google Chrome")).unwrap();
    assert_eq!(pct(&line), "50%");
    assert!(h.lines().iter().all(|l| l.width() <= 70));
}

// ───────────── v10／v11：「… 另外 N 個」 ─────────────

const HELPER: &str = "/Applications/Google Chrome.app/Contents/Frameworks/x/Google Chrome Helper";

fn capped(varied: bool) -> Snapshot {
    let n_helpers = if varied { 40 } else { 20 };
    let n_nodes = if varied { 20 } else { 18 };
    let mut procs = vec![p(10, 1, CHROME, "2G")];
    for i in 0..n_helpers {
        procs.push(p(1000 + i, 10, HELPER, &if varied { format!("{}M", 100 - i) } else { "100M".into() }));
    }
    procs.push(p(100, 1, CLAUDE, "1G").tty("ttys001"));
    for i in 0..n_nodes {
        procs.push(p(2000 + i, 100, "node", &if varied { format!("{}M", 60 - i) } else { "50M".into() }));
    }
    if !varied {
        procs.push(p(20, 1, "/Applications/Slack.app/Contents/MacOS/Slack", "1G"));
        procs.push(p(21, 20, "/Applications/Slack.app/Contents/MacOS/Slack Helper", "200M"));
    }
    snap_with(&procs, |r| r.sessions = vec![meta(100)], &Config::default())
}

fn helper_mems(h: &H) -> Vec<f64> {
    let m = re(r"(\d+) MB");
    h.lines().iter().filter(|l| re(r"^[›\s]+Google Chrome Helper").is_match(l)).map(|l| m.captures(l).unwrap()[1].parse().unwrap()).collect()
}

fn more_line(h: &H) -> Option<String> {
    h.lines().into_iter().find(|l| l.contains("… 另外"))
}

#[test]
fn more_row_after_cap() {
    let mut h = H::sized(Fake::new(vec![capped(false)]), cfg(|_| {}), 100, 200);
    h.goto("Google Chrome");
    h.keys("l");
    let lines = h.lines();
    let helpers: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| re(r"^\s+Google Chrome Helper").is_match(l)).map(|(i, _)| i).collect();
    assert_eq!(helpers.len(), 14);
    let more = more_line(&h).unwrap();
    assert!(re(r"… 另外 6 個\s+600 MB\s").is_match(&more), "{more}");
    assert!(re(r"\d+%").is_match(&more));
    assert_eq!(lines.iter().position(|l| *l == more).unwrap(), helpers.last().unwrap() + 1);

    let mut h = H::sized(Fake::new(vec![capped(false)]), cfg(|_| {}), 100, 200);
    h.goto("Claude Code");
    h.keys("ljl");
    assert!(re(r"… 另外 4 個\s+200 MB\s").is_match(&more_line(&h).unwrap()), "{}", h.frame());

    let mut h = H::sized(Fake::new(vec![capped(false)]), cfg(|_| {}), 100, 200);
    h.goto("Slack");
    h.keys("l");
    assert!(!h.frame().contains("… 另外"));
}

#[test]
fn more_row_pages() {
    let mut h = H::sized(Fake::new(vec![capped(true)]), cfg(|_| {}), 100, 300);
    h.goto("Google Chrome");
    h.keys("l");
    assert_eq!(helper_mems(&h).len(), 14);
    h.goto("… 另外");
    assert!(h.selected().contains("… 另外 26 個"));
    h.keys("kj");
    assert!(h.selected().contains("… 另外 26 個"));
    h.keys("l");
    let mems = helper_mems(&h);
    assert_eq!(mems.len(), 29);
    assert!(mems.windows(2).all(|w| w[0] >= w[1]));
    assert!(h.selected().contains("… 另外 11 個"));
    h.press(&[Enter]);
    assert_eq!(helper_mems(&h).len(), 40);
    assert!(more_line(&h).is_none());
    assert!(re(r"Google Chrome Helper\s+61 MB").is_match(&h.selected()), "{}", h.selected());
}

#[test]
fn more_row_h_resets() {
    let mut h = H::sized(Fake::new(vec![capped(true)]), cfg(|_| {}), 100, 300);
    h.goto("Google Chrome");
    h.keys("l");
    h.goto("… 另外");
    h.keys("lh");
    assert_eq!(helper_mems(&h).len(), 14);
    assert!(h.selected().contains("… 另外 26 個"));
    h.keys("l");
    h.goto("Google Chrome");
    h.keys("hl");
    assert_eq!(helper_mems(&h).len(), 14);
}

#[test]
fn more_row_in_session_and_after_refresh() {
    let mut h = H::sized(Fake::new(vec![capped(true)]), cfg(|_| {}), 100, 300);
    h.goto("Claude Code");
    h.keys("ljl");
    h.goto("… 另外");
    assert!(h.selected().contains("… 另外 6 個"));
    h.keys("l");
    assert!(more_line(&h).is_none());
    assert_eq!(h.lines().iter().filter(|l| re(r"^[›\s]+node\s").is_match(l)).count(), 20);

    let mut h = H::sized(Fake::new(vec![capped(true)]), cfg(|_| {}), 100, 300);
    h.goto("Google Chrome");
    h.keys("l");
    h.goto("… 另外");
    h.keys("lr");
    assert_eq!(helper_mems(&h).len(), 29);
}

#[test]
fn x_on_more_row_does_nothing() {
    let mut h = H::sized(Fake::new(vec![capped(true)]), cfg(|_| {}), 100, 300);
    h.goto("Google Chrome");
    h.keys("l");
    h.goto("… 另外");
    h.keys("xYy");
    assert!(!h.frame().contains("確定，其他鍵取消"));
    assert!(h.terminated().is_empty());
}

// ───────────── v12：忙碌時 ─────────────

fn busy_snap() -> Snapshot {
    let mut procs = vec![p(10, 1, CHROME, "3G")];
    for i in 0..20 {
        procs.push(p(1000 + i, 10, HELPER, &format!("{}M", 100 - i)));
    }
    procs.push(p(100, 1, CLAUDE, "2G").tty("ttys001"));
    for i in 0..12 {
        procs.push(p(200 + i, 1, &format!("/Applications/App{i}.app/Contents/MacOS/App{i}"), &format!("{}M", 900 - i * 10)));
    }
    snap_with(&procs, |r| {
        r.sessions = vec![meta(100)];
        r.colima = colima_running();
    }, &Config::default())
}

fn busy_h() -> H {
    let mut h = H::sized(Fake::new(vec![busy_snap()]), cfg(|_| {}), 100, 200);
    h.auto = false;
    h
}

#[test]
fn can_move_while_measuring() {
    let mut h = busy_h();
    h.keys("r");
    assert!(h.status().contains("量測中"));
    let first = h.selected();
    h.keys("j");
    let second = h.selected();
    assert_ne!(second, first);
    h.keys("k");
    assert_eq!(h.selected(), first);
    h.press(&[Down]);
    assert_eq!(h.selected(), second);
    h.keys("G");
    assert!(h.selected().contains("App11"));
    h.keys("gg");
    assert_eq!(h.selected(), first);
    h.press(&[Ctrl('d')]);
    assert_ne!(h.selected(), first);
    h.press(&[Ctrl('u')]);
    assert_eq!(h.selected(), first);
    h.press(&[PgDn]);
    assert_ne!(h.selected(), first);
    assert!(h.status().contains("量測中"));
}

#[test]
fn can_expand_and_open_help_while_measuring() {
    let mut h = busy_h();
    h.keys("rl");
    assert!(h.frame().contains("… 另外 6 個"));
    for _ in 0..40 {
        if h.selected().contains("… 另外") {
            break;
        }
        h.keys("j");
    }
    h.keys("l");
    assert!(!h.frame().contains("… 另外"));
    h.keys("ggh");
    assert!(!h.frame().contains("Google Chrome Helper"));
    h.keys("?");
    assert!(h.frame().contains(USAGE_WORD));
}

#[test]
fn cursor_survives_measurement() {
    let mut h = busy_h();
    let first = h.selected();
    h.keys("rjjj");
    let at = h.selected();
    assert_ne!(at, first);
    h.finish();
    assert!(!h.status().contains("量測中"));
    assert_eq!(h.selected(), at);
}

#[test]
fn can_move_while_other_tasks_run() {
    let mut h = busy_h();
    h.keys("Gxy");
    assert!(h.status().contains("SIGTERM"));
    let at = h.selected();
    h.keys("k");
    assert_ne!(h.selected(), at);

    let mut h = busy_h();
    h.keys("cy");
    assert!(h.status().contains("colima stop"));
    let at = h.selected();
    h.keys("j");
    assert_ne!(h.selected(), at);

    let mut h = busy_h();
    h.goto("Claude Code");
    h.keys("ljs");
    assert!(h.status().contains("讀對話紀錄"));
    let at = h.selected();
    h.keys("j");
    assert_ne!(h.selected(), at);
}

#[test]
fn list_actions_ignored_while_busy() {
    let mut h = busy_h();
    h.goto("Claude Code");
    h.keys("ljr");
    let pending = h.pending.len();
    h.keys("x");
    assert!(!h.frame().contains("確定，其他鍵取消"));
    h.keys("scyrY");
    assert!(!h.frame().contains("確定，其他鍵取消"));
    assert_eq!(h.pending.len(), pending, "沒有新的 Task");
    h.finish();
    assert!(h.sys.transcripts.lock().unwrap().is_empty());
    assert_eq!(*h.sys.colima_stops.lock().unwrap(), 0);
    assert!(h.terminated().is_empty());
}

#[test]
fn q_quits_while_busy() {
    let mut h = busy_h();
    h.keys("rq");
    assert!(h.app.quit);
}

#[test]
fn fmt_mem_in_frame_matches() {
    // 標頭的合計跟 fmt_mem 一樣
    let h = H::new(Fake::new(vec![basic()]), loose());
    assert!(h.lines()[0].starts_with(&fmt_mem(basic().total)));
}

#[test]
fn fit_never_exceeds_width_with_emoji_vs16() {
    use ram_tui::ui::view::fit;
    let text = format!("{}❤\u{FE0F}xyz", "a".repeat(42));
    assert!(fit(&text, 44).width() <= 44);
    // 名稱欄有這種標題也不會 panic
    let snap = snap_with(&[p(100, 1, CLAUDE, "1G").tty("ttys001")], |r| {
        r.sessions = vec![meta(100)];
        r.titles = titles(&[("s-100", &text)]);
    }, &Config::default());
    let mut h = H::new(Fake::new(vec![snap]), cfg(|_| {}));
    h.keys("jl");
    h.frame();
}

#[test]
fn huge_refresh_seconds_does_not_panic() {
    let mut h = H::new(Fake::new(vec![help_snap()]), cfg(|c| c.refresh_seconds = 1e20));
    h.advance(1000);
    assert_eq!(h.collects(), 1);
}

// ───────────── / 搜尋 ─────────────

fn last_line(h: &H) -> String {
    h.lines().last().unwrap().clone()
}

#[test]
fn slash_filters_as_you_type() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/no");
    assert!(h.app.typing);
    h.keys("de");
    let frame = h.frame();
    // 只留命中的 node 101 與它所屬的分組、session（自動展開）、可以釋放的裡含它的那一項
    for want in ["● ttys001 work", "▾ Claude Code", "▾ ttys001 work", "node"] {
        assert!(frame.contains(want), "{want}\n{frame}");
    }
    for gone in ["Google Chrome", "Docker VM", "其他", "zsh"] {
        assert!(!frame.contains(gone), "{gone}\n{frame}");
    }
    // 分組與 session 的用量是命中行程的合計
    let group = h.lines().into_iter().find(|l| l.contains("▾ Claude Code")).unwrap();
    assert!(group.contains("600 MB"), "{group}");
    assert_eq!(last_line(&h), "/node   1 · 600 MB");
}

#[test]
fn typing_takes_command_keys_as_text() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/qxsc?rgG");
    assert!(!h.app.quit);
    assert_eq!(h.app.query, "qxsc?rgG");
    assert!(h.terminated().is_empty() && h.sys.transcripts.lock().unwrap().is_empty());
    assert_eq!(h.collects(), 1);
    assert!(!h.frame().contains("說明　任意鍵返回"));
    // enter 之後 q 又是離開
    h.press(&[Enter]);
    h.keys("q");
    assert!(h.app.quit);
}

#[test]
fn esc_while_typing_cancels_and_clears() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/node");
    h.press(&[Esc]);
    assert!(!h.app.typing && h.app.query.is_empty());
    assert!(h.frame().contains("Google Chrome"));
    assert_eq!(last_line(&h), KEYS_HINT);
}

#[test]
fn enter_keeps_filter_and_esc_clears() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/node");
    h.press(&[Enter]);
    assert!(!h.app.typing);
    assert!(!h.frame().contains("Google Chrome"));
    assert_eq!(last_line(&h), "/node  1 · 600 MB");
    // j／k 照常
    h.keys("k");
    assert_eq!(h.app.current_id().as_deref(), Some("session:100"));
    h.press(&[Esc]);
    assert!(h.app.query.is_empty());
    assert!(h.frame().contains("Google Chrome"));
}

#[test]
fn backspace_to_empty_is_no_filter() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/zz");
    assert!(h.frame().contains("沒有符合的行程"));
    assert_eq!(last_line(&h), "/zz   0 · 0 MB");
    h.press(&[Bs, Bs]);
    assert!(h.app.typing);
    assert!(h.frame().contains("Google Chrome"));
    h.press(&[Bs]);
    h.keys("node");
    h.press(&[Ctrl('u')]);
    assert!(h.app.query.is_empty());
}

fn nodes() -> Snapshot {
    snap_with(
        &[
            p(100, 1, CLAUDE, "1G").tty("ttys001"),
            p(101, 100, "/opt/homebrew/bin/node", "300M"),
            p(30, 1, "/opt/homebrew/bin/node", "400M"),
            p(31, 1, "/opt/homebrew/bin/node", "350M"),
            p(10, 1, CHROME, "500M"),
        ],
        |r| r.sessions = vec![meta(100)],
        &Config::default(),
    )
}

#[test]
fn n_and_shift_n_cycle_through_matches() {
    let mut h = H::new(Fake::new(vec![nodes()]), loose());
    h.keys("/node");
    h.press(&[Enter]);
    let at = |h: &H| h.app.current_id().unwrap();
    // 其他（node 30、31，750 MB）排在 Claude Code（node 101）前面；游標在第一個命中的行程
    assert_eq!(at(&h), "proc:30");
    let mut seen = vec![];
    for _ in 0..3 {
        h.keys("n");
        seen.push(at(&h));
    }
    assert_eq!(seen, vec!["proc:31", "proc:101", "proc:30"]);
    h.keys("N");
    assert_eq!(at(&h), "proc:101");
    h.keys("N");
    assert_eq!(at(&h), "proc:31");
}

#[test]
fn filter_lists_every_match_beyond_max_procs() {
    let mut procs = vec![p(50, 1, "/bin/zsh", "5M")];
    for i in 0..20 {
        procs.push(p(200 + i, 50, "/opt/homebrew/bin/node", "10M"));
    }
    let mut h = H::new(Fake::new(vec![snap_from(&procs)]), loose());
    h.keys("/node");
    let rows = h.app.rows();
    assert_eq!(rows.iter().filter(|r| r.id.starts_with("proc:")).count(), 20);
    assert!(!rows.iter().any(|r| r.id.starts_with("more:")));
}

#[test]
fn refresh_keeps_filter() {
    let mut h = H::new(Fake::new(vec![basic()]), cfg(|c| c.refresh_seconds = 1.0));
    h.keys("/node");
    h.press(&[Enter]);
    h.advance(1500);
    h.keys("r");
    assert!(h.collects() >= 3, "{}", h.collects());
    assert_eq!(h.app.query, "node");
    assert!(!h.frame().contains("Google Chrome"));
    assert!(last_line(&h).starts_with("/node"));
}

#[test]
fn kill_in_filter_takes_whole_tree() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/node");
    h.press(&[Enter]);
    h.keys("k");
    h.keys("x");
    assert!(h.frame().contains("結束 ttys001 work　2 個行程 · 2.09 GB"), "{}", h.frame());
    h.keys("n");
    h.keys("k");
    h.keys("x");
    assert!(h.frame().contains("結束 整個 Claude Code　2 個行程"), "{}", h.frame());
    h.keys("y");
    let mut sent = h.terminated()[0].clone();
    sent.sort();
    assert_eq!(sent, vec![100, 101]);
    // 結束後的刷新也保留篩選
    assert_eq!(h.app.query, "node");
}

#[test]
fn h_and_l_collapse_in_filter() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/node");
    h.press(&[Enter]);
    h.keys("h");
    assert_eq!(h.app.current_id().as_deref(), Some("session:100"));
    assert!(!h.app.rows().iter().any(|r| r.id == "proc:101"));
    h.keys("l");
    assert!(h.app.rows().iter().any(|r| r.id == "proc:101"));
}

#[test]
fn help_lists_search_keys() {
    let mut h = H::sized(Fake::new(vec![help_snap()]), cfg(|_| {}), 100, 40);
    h.keys("?");
    let frame = h.frame();
    assert!(re(r"(?m)^/ +搜尋").is_match(&frame), "{frame}");
    assert!(re(r"(?m)^n  N +跳到").is_match(&frame));
    assert!(re(r"(?m)^esc +清除搜尋").is_match(&frame));
}

#[test]
fn pages_from_unfiltered_view_do_not_overflow_filter() {
    let mut procs = vec![p(50, 1, "/bin/zsh", "5M")];
    for i in 0..20 {
        procs.push(p(200 + i, 50, "/opt/homebrew/bin/node", &format!("{}M", 20 - i)));
    }
    let mut h = H::new(Fake::new(vec![snap_from(&procs)]), loose());
    // 沒篩選時在「… 另外 N 個」上按 l 多列一批
    h.press(&[Enter]);
    h.keys("G");
    assert!(h.selected().contains("另外 6 個"), "{}", h.frame());
    h.keys("l");
    h.keys("/node");
    assert_eq!(h.app.rows().iter().filter(|r| r.id.starts_with("proc:")).count(), 20);
}

#[test]
fn early_returns_clear_pending_g() {
    for keys in [&[Ch('g'), Ch('/'), Esc, Ch('g')][..], &[Ch('g'), Esc, Ch('g')], &[Ch('g'), Ch('n'), Ch('g')]] {
        let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
        h.keys("G");
        let bottom = h.selected();
        h.press(keys);
        assert_eq!(h.selected(), bottom, "單一個 g 不該跳到頂");
    }
}

#[test]
fn n_does_nothing_without_filter() {
    let mut h = H::new(Fake::new(vec![many_apps()]), cfg(|_| {}));
    h.keys("j");
    let at = h.selected();
    h.keys("nN");
    assert_eq!(h.selected(), at);
}

#[test]
fn refresh_moves_cursor_to_nearest_match_when_its_row_is_gone() {
    let gone = snap_with(
        &[
            p(100, 1, CLAUDE, "1G").tty("ttys001"),
            p(101, 100, "/opt/homebrew/bin/node", "300M"),
            p(30, 1, "/opt/homebrew/bin/node", "400M"),
            p(10, 1, CHROME, "500M"),
        ],
        |r| r.sessions = vec![meta(100)],
        &Config::default(),
    );
    let mut h = H::new(Fake::new(vec![nodes(), gone]), loose());
    h.keys("/node");
    h.press(&[Enter]);
    h.keys("n");
    assert_eq!(h.app.current_id().as_deref(), Some("proc:31"));
    h.keys("r");
    let at = h.app.current_id().unwrap();
    assert!(at == "proc:30" || at == "proc:101", "{at}");
}

#[test]
fn esc_keeps_cursor_on_the_process() {
    let mut h = H::new(Fake::new(vec![basic()]), loose());
    h.keys("/node");
    h.press(&[Enter, Esc]);
    assert!(h.app.query.is_empty());
    assert_eq!(h.app.current_id().as_deref(), Some("proc:101"));
    assert!(h.frame().contains("Google Chrome"));
    // 收在「… 另外 N 個」裡面的也一樣
    let mut procs = vec![p(50, 1, "/bin/zsh", "5M")];
    for i in 0..40 {
        procs.push(p(200 + i, 50, "/opt/homebrew/bin/node", &format!("{}M", 50 - i)));
    }
    let mut h = H::new(Fake::new(vec![snap_from(&procs)]), loose());
    h.keys("/node");
    h.press(&[Enter, Ch('N'), Esc]);
    assert_eq!(h.app.current_id().as_deref(), Some("proc:239"));
    h.keys("/zz");
    h.press(&[Bs, Bs]);
    assert!(h.app.query.is_empty());
}
