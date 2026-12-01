// agent 介面：stdout、stderr、結束碼都要跟 TS 版（tests/golden/agent.json）一樣。

mod common;

use std::sync::Mutex;

use common::*;
use pretty_assertions::assert_eq;
use ram_tui::agent::run_agent;
use ram_tui::config::Config;
use ram_tui::model::build_snapshot;
use ram_tui::system::{Failed, System, Transcript};
use ram_tui::transcript::Message;
use ram_tui::types::{AgentSession, Proc, Snapshot};
use serde_json::Value;

struct Fake {
    snap: Snapshot,
    self_pid: i64,
    terminate_result: Vec<Failed>,
    transcript: Option<String>,
    calls: Mutex<Vec<&'static str>>,
}

impl System for Fake {
    fn collect(&self) -> Result<Snapshot, String> {
        self.calls.lock().unwrap().push("collect");
        Ok(self.snap.clone())
    }
    fn terminate(&self, _: &[Proc]) -> Vec<Failed> {
        self.calls.lock().unwrap().push("terminate");
        self.terminate_result.clone()
    }
    fn colima_stop(&self) -> Result<String, String> {
        self.calls.lock().unwrap().push("colima_stop");
        Ok("done".into())
    }
    fn read_transcript(&self, _: &AgentSession) -> Transcript {
        match &self.transcript {
            Some(msg) => Err(msg.clone()),
            None => Ok(vec![Message { role: "你", at: "2026-11-02 06:15".into(), text: "hi".into() }]),
        }
    }
    fn uid(&self) -> i64 {
        ME
    }
    fn self_pid(&self) -> i64 {
        self.self_pid
    }
}

fn fake(g: &Value, c: &Value) -> Fake {
    Fake {
        snap: build_snapshot(&raw_from_scenario(&g["scenario"]).build(), &Config::default()),
        self_pid: c.get("selfPid").and_then(Value::as_i64).unwrap_or(9999),
        terminate_result: c
            .get("terminate")
            .and_then(Value::as_array)
            .map(|l| l.iter().map(|f| Failed { pid: f["pid"].as_i64().unwrap(), error: f["error"].as_str().unwrap().into() }).collect())
            .unwrap_or_default(),
        transcript: c.get("transcript").and_then(Value::as_str).map(str::to_string),
        calls: Mutex::new(vec![]),
    }
}

fn argv(c: &Value) -> Vec<String> {
    c["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect()
}

#[test]
fn golden_agent() {
    let g = golden("agent.json");
    for c in g["cases"].as_array().unwrap() {
        let sys = fake(&g, c);
        let out = run_agent(&argv(c), &sys, &Config::default());
        let label = c["argv"].to_string();
        assert_eq!(out.code as i64, c["code"].as_i64().unwrap(), "{label} 結束碼");
        assert_eq!(out.stderr, c["stderr"].as_str().unwrap(), "{label} stderr");
        let want = c["stdout"].as_str().unwrap();
        if want.starts_with('{') {
            // 欄位順序以外都要一樣（colima 的欄位順序 TS 版本身就不固定）
            let got: Value = serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("{label} 不是 JSON：{e}"));
            assert_eq!(got, serde_json::from_str::<Value>(want).unwrap(), "{label} stdout");
            assert!(out.stdout.ends_with("}\n") && out.stdout.contains("\n  \""), "{label} 要是兩格縮排的 JSON");
        } else {
            assert_eq!(out.stdout, want, "{label} stdout");
        }
    }
}

fn run(args: &[&str]) -> (i32, Vec<&'static str>) {
    let g = golden("agent.json");
    let sys = fake(&g, &Value::Null);
    let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let out = run_agent(&argv, &sys, &Config::default());
    let calls = sys.calls.lock().unwrap().clone();
    (out.code, calls)
}

#[test]
fn pid_0_and_1_rejected_before_measuring() {
    for pid in ["0", "1"] {
        let (code, calls) = run(&["kill", pid, "--yes", "--force"]);
        assert_eq!(code, 2);
        assert!(calls.is_empty(), "{calls:?}");
    }
}

#[test]
fn typos_never_send() {
    for args in [&["kill", "30", "--yse"][..], &["kill", "30", "-y"], &["kill", "--yes=1", "30"], &["snapshot", "--bogus"], &["colima-stop", "--yes", "--force"]] {
        let (code, calls) = run(args);
        assert_eq!(code, 2, "{args:?}");
        assert!(!calls.contains(&"terminate") && !calls.contains(&"colima_stop"), "{args:?}");
    }
}

#[test]
fn force_without_yes_only_plans() {
    let (code, calls) = run(&["kill", "100", "--force"]);
    assert_eq!(code, 0);
    assert!(!calls.contains(&"terminate"));
}

#[test]
fn yes_sends() {
    let (code, calls) = run(&["kill", "orphan:30", "--yes"]);
    assert_eq!(code, 0);
    assert!(calls.contains(&"terminate"));
}

#[test]
fn version_flag() {
    let g = golden("agent.json");
    let sys = fake(&g, &Value::Null);
    for flag in ["--version", "-V"] {
        let out = run_agent(&[flag.to_string()], &sys, &Config::default());
        assert_eq!((out.code, out.stdout.as_str(), out.stderr.as_str()), (0, concat!("ram-tui ", env!("CARGO_PKG_VERSION"), "\n"), ""));
    }
    assert!(sys.calls.lock().unwrap().is_empty(), "--version 不該量測或送訊號");
}

fn out(args: &[&str]) -> ram_tui::agent::Outcome {
    let g = golden("agent.json");
    let sys = fake(&g, &Value::Null);
    let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    run_agent(&argv, &sys, &Config::default())
}

#[test]
fn snapshot_grep_filters_and_adds_match() {
    // golden 的情境：Claude session 100（node 101）、Chrome 10／11、孤兒 node 30、zsh 40
    for args in [&["snapshot", "--grep", "NODE"][..], &["snapshot", "--grep=NODE"], &["--grep", "NODE", "snapshot"]] {
        let o = out(args);
        assert_eq!((o.code, o.stderr.as_str()), (0, ""), "{args:?}");
        let v: Value = serde_json::from_str(&o.stdout).unwrap();
        assert_eq!(v["match"]["query"], "NODE");
        assert_eq!(v["match"]["procs"], 2);
        let groups: Vec<&str> = v["groups"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect();
        assert!(!groups.contains(&"Google Chrome"), "{groups:?}");
        let ids: Vec<&str> = v["reclaimable"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"orphan:30") && ids.contains(&"idle-session:100"), "{ids:?}");
    }
    // 沒有 --grep：跟 golden 一樣（golden_agent 已經比對），而且沒有 match
    let plain: Value = serde_json::from_str(&out(&["snapshot"]).stdout).unwrap();
    assert!(plain.get("match").is_none());
}

#[test]
fn grep_needs_value_and_only_for_snapshot() {
    for args in [&["snapshot", "--grep"][..], &["snapshot", "--grep="], &["kill", "30", "--grep", "node"], &["transcript", "101", "--grep", "x"]] {
        assert_eq!(out(args).code, 2, "{args:?}");
    }
    assert_eq!(out(&["snapshot", "--grep"]).stderr, "--grep 要給關鍵字\n用 ram-tui --help 看用法\n");
}

#[test]
fn kill_never_touches_systemd() {
    // 使用者自己的 systemd --user（800）：ssh／tmux 裡它不是 ram-tui 的上層，結束它等於登出
    let snap = snap_from(&[p(800, 1, "/usr/lib/systemd/systemd", "10M"), p(801, 800, "/usr/bin/node", "300M"), p(900, 1, "/usr/bin/bash", "5M")]);
    let sys = Fake { snap, self_pid: 900, terminate_result: vec![], transcript: None, calls: Mutex::new(vec![]) };
    let argv: Vec<String> = ["kill", "800", "--yes", "--force"].iter().map(|s| s.to_string()).collect();
    let o = run_agent(&argv, &sys, &Config::default());
    assert_eq!((o.code, o.stderr.as_str()), (2, "沒有可以結束的行程（見 skipped）\n"));
    let v: Value = serde_json::from_str(&o.stdout).unwrap();
    assert_eq!(v["skipped"], serde_json::json!([{ "pid": 800, "reason": "系統行程" }]));
    assert!(!sys.calls.lock().unwrap().contains(&"terminate"));
}
