// 給 AI agent 或腳本用的非互動介面：量測、結束、看對話都印 JSON 到 stdout，不開畫面。
// 跟 TUI 走同一套 collect／plan_kill／terminate，保護規則一樣（不碰別人的行程、自己與上層）。

use serde_json::{Value, json};

use crate::config::Config;
use crate::guard::{needs_strong_confirm, plan_kill};
use crate::json::{grep_json, mb, message_json, pretty, session_json, skipped_json, snapshot_json};
use crate::search::filter_snapshot;
use crate::system::System;
use crate::types::{Action, Pid};

pub fn help(config: &Config) -> String {
    format!(
        "ram-tui — 依 app 分組看 RAM 用量、標出可釋放的行程

用法
  ram-tui                          開互動畫面（按 ? 看按鍵）
  ram-tui snapshot                 量一次，印 JSON：總量、可釋放清單、各分組與 agent session
  ram-tui snapshot --grep <關鍵字> 只留命中的行程（comm、命令列、session 標題與 cwd，不分大小寫）
  ram-tui kill <目標>...           印出會結束哪些行程（JSON），不送訊號
  ram-tui kill <目標>... --yes     真的送 SIGTERM（整棵行程樹）
  ram-tui transcript <pid>         agent session 最後幾則對話（JSON）；pid 是 session 裡任一行程
  ram-tui colima-stop --yes        colima stop
  ram-tui --help                   這個說明
  ram-tui --version                版本

給 AI agent
  除了不帶參數的互動畫面，其他指令都不開畫面，結果以 JSON 印到 stdout，錯誤印到 stderr。
  建議流程：snapshot → 挑 reclaimable 裡的 id 或 pid → kill（先不加 --yes 看計畫）→ kill --yes。
  advisory: true 的項目只是提醒，不代表能關，先問使用者。

  <目標> 可以是 pid，或 snapshot 裡 reclaimable[].id（例如 orphan:123、idle-session:456）。
  pid 0、1 不接受（結束碼 2）。結束一個目標會連它的子孫一起結束。下列行程一律跳過，列在 skipped：
  別的使用者的、ram-tui 自己與它的上層（呼叫它的 shell、agent 所在的 session）。
  一次超過 {} 個行程或 {} MB 時，--yes 之外還要加 --force。

  --grep 時 groups、sessions、reclaimable 只留命中的，groups／sessions 的 memMb 是命中行程的合計，
  最上層多一個 match：{{ query, procs（命中的行程數）, memMb（合計，同一個 pid 只算一次） }}。

  名稱以 Mb 結尾的欄位單位是 MB：macOS 是 top 的 footprint（含壓縮與 swap），Linux 是 /proc 的 PSS＋SwapPss。
  physMem 是平台的原始字串（macOS 的 top、Linux 的 /proc/meminfo）；swap 是「已用 / 總量 GB」（sysctl、/proc/meminfo）。
  agent session 是 Claude Code、Codex、Antigravity（agy），sessions[].agent 是 claude、codex、antigravity。
  Codex app-server（daemon: true）同時服務好幾個對話，不列進 reclaimable。
  Codex／agy 靠工作目錄對應對話：同一個目錄開了好幾個、或還沒對話時對不到，sessionId 是 null，也不判定閒置。

  只認得上面列出的參數，其他的（包括拼錯的）一律回結束碼 2。

結束碼
  0  成功（kill 不加 --yes 時只印計畫，也是 0）
  1  執行失敗（量測失敗、有行程沒送出去…）
  2  參數錯誤、找不到目標
  3  需要確認：kill／colima-stop 少了 --yes 或 --force
",
        config.big_kill_procs, config.big_kill_mb
    )
}

/// agent 指令的輸出：stdout、stderr 與結束碼
#[derive(Debug, Default)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

impl Outcome {
    fn usage(mut self, msg: &str) -> Outcome {
        self.stderr.push_str(&format!("{msg}\n用 ram-tui --help 看用法\n"));
        self.code = 2;
        self
    }
    fn json(mut self, v: &Value) -> Outcome {
        self.stdout.push_str(&pretty(v));
        self
    }
    fn err(mut self, msg: &str, code: i32) -> Outcome {
        self.stderr.push_str(msg);
        self.stderr.push('\n');
        self.code = code;
        self
    }
}

/// 只由 0-9 組成
fn is_decimal(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn decimal_pid(s: &str) -> Pid {
    s.parse().unwrap_or(Pid::MAX)
}

/// argv 不含程式名稱。
pub fn run_agent(argv: &[String], sys: &dyn System, config: &Config) -> Outcome {
    let out = Outcome::default();
    // --grep 帶一個值，先拿出來，剩下的照原本的規則看
    let mut grep: Option<String> = None;
    let mut rest_argv: Vec<String> = Vec::new();
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if a == "--grep" {
            let Some(v) = it.next() else { return out.usage("--grep 要給關鍵字") };
            grep = Some(v.clone());
        } else if let Some(v) = a.strip_prefix("--grep=") {
            grep = Some(v.to_string());
        } else {
            rest_argv.push(a.clone());
        }
    }
    let argv = rest_argv.as_slice();
    let flags: Vec<&str> = {
        let mut seen = Vec::new();
        for a in argv.iter().filter(|a| a.starts_with('-')) {
            if !seen.contains(&a.as_str()) {
                seen.push(a.as_str());
            }
        }
        seen
    };
    let positional: Vec<&str> = argv.iter().filter(|a| !a.starts_with('-')).map(String::as_str).collect();
    let cmd = positional.first().copied();
    let rest = positional.get(1..).unwrap_or(&[]);
    let has = |f: &str| flags.contains(&f);

    if has("--help") || has("-h") || cmd == Some("help") {
        return Outcome { stdout: help(config), ..out };
    }
    if has("--version") || has("-V") {
        return Outcome { stdout: format!("ram-tui {}\n", env!("CARGO_PKG_VERSION")), ..out };
    }
    // 拼錯的 --yes 不能悄悄變成只印計畫：只看結束碼的 agent 會以為已經送了。
    let allowed: &[&str] = match cmd {
        Some("kill") => &["--yes", "--force"],
        Some("colima-stop") => &["--yes"],
        _ => &[],
    };
    let unknown: Vec<&str> = flags.iter().copied().filter(|f| !allowed.contains(f)).collect();
    if let Some(c) = cmd.filter(|c| !c.is_empty()) {
        if grep.is_some() && c != "snapshot" {
            return out.usage(&format!("{c} 不認得的參數：--grep"));
        }
        if grep.as_deref() == Some("") {
            return out.usage("--grep 要給關鍵字");
        }
        if !unknown.is_empty() {
            return out.usage(&format!("{c} 不認得的參數：{}", unknown.join(" ")));
        }
        let max_args = match c {
            "snapshot" | "colima-stop" => Some(0),
            "transcript" => Some(1),
            _ => None,
        };
        if let Some(max) = max_args.filter(|&m| rest.len() > m) {
            return out.usage(&format!("{c} 多了參數：{}", rest[max..].join(" ")));
        }
    }

    match cmd {
        Some("snapshot") => match sys.collect() {
            Ok(snap) => match grep.as_deref().and_then(|q| Some((q, filter_snapshot(&snap, q, sys.self_pid())?))) {
                Some((q, (view, summary))) => out.json(&grep_json(&view, q, &summary)),
                None => out.json(&snapshot_json(&snap)),
            },
            Err(e) => out.err(&e, 1),
        },

        Some("kill") => {
            if rest.is_empty() {
                return out.usage("kill 要給至少一個 pid 或 reclaimable id");
            }
            // pid 1 是 launchd／systemd：它本身會被跳過，但子孫就是你所有的行程。
            let low: Vec<&str> = rest.iter().copied().filter(|t| is_decimal(t) && decimal_pid(t) <= 1).collect();
            if !low.is_empty() {
                return out.usage(&format!("不接受 pid {}：它底下是整台機器的行程", low.join("、")));
            }
            let snap = match sys.collect() {
                Ok(s) => s,
                Err(e) => return out.err(&e, 1),
            };
            let mut pids: Vec<Pid> = Vec::new();
            for t in rest {
                if is_decimal(t) {
                    pids.push(decimal_pid(t));
                    continue;
                }
                let Some(item) = snap.reclaimable.iter().find(|r| r.id == *t) else {
                    return out.usage(&format!("找不到 {t}：不是 pid，也不在這次 snapshot 的 reclaimable 裡"));
                };
                if item.action == Action::ColimaStop {
                    return out.usage(&format!("{t} 要用 ram-tui colima-stop --yes"));
                }
                pids.extend(&item.pids);
            }
            let plan = plan_kill(&pids, &snap.procs, &snap.children, sys.uid(), sys.self_pid());
            let needs_force = needs_strong_confirm(&plan, config.big_kill_procs, config.big_kill_mb);
            let report = |sent: bool, failed: Vec<Value>| {
                json!({
                    "targets": plan.targets.iter().map(|p| json!({ "pid": p.pid, "comm": p.comm, "memMb": mb(p.mem) })).collect::<Vec<_>>(),
                    "skipped": plan.skipped.iter().map(skipped_json).collect::<Vec<_>>(),
                    "memMb": mb(plan.mem),
                    "needsForce": needs_force,
                    "sent": sent,
                    "failed": failed,
                })
            };
            if plan.targets.is_empty() {
                return out.json(&report(false, vec![])).err("沒有可以結束的行程（見 skipped）", 2);
            }
            if !has("--yes") || (needs_force && !has("--force")) {
                let out = out.json(&report(false, vec![]));
                if has("--yes") {
                    return out.err(&format!("超過 {} 個行程或 {} MB，要加 --force", config.big_kill_procs, config.big_kill_mb), 3);
                }
                return out;
            }
            let failed = sys.terminate(&plan.targets);
            let code = if failed.is_empty() { 0 } else { 1 };
            let failed_json = failed.iter().map(|f| json!({ "pid": f.pid, "error": f.error })).collect();
            Outcome { code, ..out.json(&report(true, failed_json)) }
        }

        Some("transcript") => {
            let arg = rest.first().copied().unwrap_or("");
            if !is_decimal(arg) {
                return out.usage("transcript 要給 session 裡任一行程的 pid");
            }
            let pid = decimal_pid(arg);
            let snap = match sys.collect() {
                Ok(s) => s,
                Err(e) => return out.err(&e, 1),
            };
            let Some(session) = snap.sessions().find(|s| s.root_pid == pid || s.pids.contains(&pid)) else {
                return out.usage(&format!("pid {pid} 不在任何 agent session 裡"));
            };
            match sys.read_transcript(session) {
                Err(msg) => out.err(&msg, 1),
                Ok(messages) => out.json(&json!({
                    "session": session_json(session),
                    "messages": messages.iter().map(message_json).collect::<Vec<_>>(),
                })),
            }
        }

        Some("colima-stop") => {
            if !has("--yes") {
                return out.err("colima stop 要加 --yes", 3);
            }
            match sys.colima_stop() {
                Ok(result) => out.json(&json!({ "result": result })),
                Err(e) => out.err(&e, 1),
            }
        }

        other => out.usage(&format!("不認得的指令：{}", other.unwrap_or("undefined"))),
    }
}
