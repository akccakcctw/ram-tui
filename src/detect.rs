// 可以釋放的項目。新的偵測規則：在這裡加一個函式，然後加進 detect_reclaimable。

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::config::Config;
use crate::format::{basename, fmt_age_short, short_path, truncate};
use crate::model::{AgentRoots, descendants};
use crate::types::{Action, AgentKind, AgentSession, Children, ColimaInfo, Group, Pid, Proc, ProcTable, ReclaimKind, Reclaimable};

#[allow(clippy::too_many_arguments)]
pub fn detect_reclaimable(
    procs: &ProcTable,
    children: &Children,
    groups: &[Group],
    sessions: &[AgentSession],
    colima: &ColimaInfo,
    now: i64,
    roots: &AgentRoots,
    config: &Config,
    uid: i64,
    services: &HashSet<Pid>,
    desktop_apps: &HashSet<Pid>,
) -> Vec<Reclaimable> {
    let vm_group = groups.iter().find(|g| g.name == "Docker VM");
    let mut found = Vec::new();
    found.extend(detect_idle_sessions(sessions, now, config));
    found.extend(detect_orphans(procs, children, roots, uid, config, services, desktop_apps));
    found.extend(detect_idle_colima(colima, vm_group, now, config));
    found.extend(detect_whisper(procs, children));
    found.sort_by(|a, b| a.advisory.cmp(&b.advisory).then(b.mem.total_cmp(&a.mem)));
    found
}

fn mem_of(pids: &[Pid], procs: &ProcTable) -> f64 {
    pids.iter().fold(0.0, |a, pid| a + procs.get(*pid).map_or(0.0, |p| p.mem))
}

/// 閒置超過門檻天數的 agent session。正在跑（busy）的不算；讀不到 updatedAt 的不判定
/// （Codex／agy 對不到 thread 時就是這樣）。Codex app-server 不是一個 session，停掉會影響 VS Code 擴充，不列。
pub fn detect_idle_sessions(sessions: &[AgentSession], now: i64, config: &Config) -> Vec<Reclaimable> {
    let threshold = config.idle_session_days * 86_400_000.0;
    sessions
        .iter()
        .filter(|s| !s.daemon)
        .filter_map(|s| {
            let updated_at = s.meta.as_ref()?.updated_at?;
            if s.status == "busy" {
                return None;
            }
            let idle_ms = now as f64 - updated_at;
            if idle_ms < threshold {
                return None;
            }
            Some(Reclaimable {
                id: format!("idle-session:{}", s.root_pid),
                kind: ReclaimKind::IdleSession,
                // 這份清單沒有分組脈絡，Claude 以外的標出是哪個 agent
                title: match s.agent {
                    AgentKind::Claude => s.label(),
                    AgentKind::Codex => format!("Codex {}", s.label()),
                    AgentKind::Antigravity => format!("agy {}", s.label()),
                },
                reason: format!("閒置 {}", fmt_age_short(idle_ms / 1000.0)),
                mem: s.mem,
                pids: s.pids.clone(),
                action: Action::Kill,
                advisory: false,
                session: Some(s.clone()),
            })
        })
        .collect()
}

/// 上層行程已經不在的 node／python／瀏覽器行程。macOS 上它們被 pid 1 收養；Linux 上常被最近的
/// subreaper 收養，多半是自己的 `systemd --user`，所以上層是同一個使用者的 systemd 也算。
/// Linux 上 cgroup 是 `app-*`、`snap.*.scope` 的（dock、桌面啟動的 app）不論上層是誰都不算：它們本來就掛在
/// systemd --user 底下，啟動器 double-fork 的 GUI app 上層還會是 pid 1。寧可漏列不要誤列：KDE konsole 裡的
/// shell 也在 app-*.scope，從 konsole 留下的孤兒因此會漏列，這是刻意的取捨。
/// 多半是某個 session 起的腳本，session 結束了它還在跑。
/// agent session 本身（背景 session 的 pty host、Codex app-server 也是 ppid = 1）不算；底下有 agent session 的也不算：
/// 那是啟動它的腳本，結束整棵樹會連 session 一起結束。
/// 刻意常駐的服務（launchd 的 LaunchAgent、systemd 的 service，例如用 `pnpm start` 常駐的）也不算。
pub fn detect_orphans(
    procs: &ProcTable,
    children: &Children,
    roots: &AgentRoots,
    uid: i64,
    config: &Config,
    services: &HashSet<Pid>,
    desktop_apps: &HashSet<Pid>,
) -> Vec<Reclaimable> {
    let mut out = Vec::new();
    for p in procs.iter() {
        let by_user_systemd = procs.get(p.ppid).is_some_and(|q| q.uid == uid && basename(&q.comm) == "systemd");
        if !(p.ppid == 1 || by_user_systemd) || p.uid != uid || desktop_apps.contains(&p.pid) {
            continue;
        }
        if roots.root_of(p.pid).is_some() || services.contains(&p.pid) {
            continue;
        }
        if !config.orphan_match.iter().any(|re| re.is_match(&p.comm)) {
            continue;
        }
        if config.orphan_ignore.iter().any(|re| re.is_match(&p.args)) {
            continue;
        }
        let mut pids = vec![p.pid];
        pids.extend(descendants(p.pid, children));
        if pids.iter().any(|pid| roots.root_of(*pid).is_some()) {
            continue;
        }
        let mem = mem_of(&pids, procs);
        if mem < config.orphan_min_mb {
            continue;
        }
        out.push(Reclaimable {
            id: format!("orphan:{}", p.pid),
            kind: ReclaimKind::Orphan,
            title: truncate(&command_label(p), 70),
            reason: format!("孤兒 {}", fmt_age_short(p.etime_sec as f64)),
            mem,
            pids,
            action: Action::Kill,
            advisory: false,
            session: None,
        });
    }
    out
}

/// `/很長/的/路徑/node /a/b/bench.cjs run05` → `node bench.cjs run05`：執行檔與腳本都只留檔名
fn command_label(p: &Proc) -> String {
    let exe = basename(&p.comm);
    let rest: String = match p.args.strip_prefix(p.comm.as_str()) {
        Some(r) => r.to_string(),
        None => p.args.split_whitespace().skip(1).collect::<Vec<_>>().join(" "),
    };
    let mut parts = vec![exe.to_string()];
    parts.extend(rest.split_whitespace().map(|a| if a.contains('/') && !a.starts_with('-') { basename(a).to_string() } else { a.to_string() }));
    short_path(parts.join(" ").trim())
}

/// colima 在跑，而 nginx 超過門檻時數沒被存取。量不到最後存取時間就不判定。
pub fn detect_idle_colima(colima: &ColimaInfo, vm_group: Option<&Group>, now: i64, config: &Config) -> Vec<Reclaimable> {
    let Some(last) = colima.last_access_ms.filter(|_| colima.running) else { return vec![] };
    let idle_ms = (now - last) as f64;
    if idle_ms < config.colima_idle_hours * 3_600_000.0 {
        return vec![];
    }
    vec![Reclaimable {
        id: "colima".into(),
        kind: ReclaimKind::Colima,
        title: "colima".into(),
        reason: format!("nginx {}未用", fmt_age_short(idle_ms / 1000.0)),
        mem: vm_group.map_or(0.0, |g| g.mem),
        pids: vm_group.map(|g| g.pids.clone()).unwrap_or_default(),
        action: Action::ColimaStop,
        advisory: false,
        session: None,
    }]
}

static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.(m?js|cjs|ts|py)$").unwrap());

/// whisper-server 在跑時列出來提醒。工具不知道你有沒有在開會，所以不判定可釋放。
pub fn detect_whisper(procs: &ProcTable, children: &Children) -> Vec<Reclaimable> {
    let mut out = Vec::new();
    for p in procs.iter() {
        if basename(&p.comm) != "whisper-server" {
            continue;
        }
        let launcher = match procs.get(p.ppid) {
            Some(parent) => truncate(&launcher_name(parent), 50),
            None => "未知".into(),
        };
        let mut pids = vec![p.pid];
        pids.extend(descendants(p.pid, children));
        out.push(Reclaimable {
            id: format!("whisper:{}", p.pid),
            kind: ReclaimKind::Whisper,
            title: format!("whisper-server（{launcher}）"),
            reason: "開會中？".into(),
            mem: mem_of(&pids, procs),
            pids,
            action: Action::Kill,
            advisory: true,
            session: None,
        });
    }
    out
}

/// `node /path/bridge.mjs …` → bridge.mjs；沒有參數就用執行檔名
fn launcher_name(p: &Proc) -> String {
    match p.args.split_whitespace().skip(1).find(|a| SCRIPT.is_match(a)) {
        Some(script) => basename(script).to_string(),
        None => basename(&p.comm).to_string(),
    }
}
