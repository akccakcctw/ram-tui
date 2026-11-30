// 把量到的原始資料整理成畫面要的樣子：行程樹、依 app 分組、Claude 依 session 分組。純函式。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::config::{AppRule, Config};
use crate::detect::detect_reclaimable;
use crate::parse::{parse_launchctl_list, parse_ps_args, parse_ps_comm, parse_swap, parse_top};
use crate::types::{Children, ClaudeSession, ColimaInfo, Group, Pid, Proc, ProcTable, SessionMeta, Snapshot};

pub const CLAUDE_GROUP: &str = "Claude Code";
pub const OTHER_GROUP: &str = "其他";

#[derive(Debug, Clone, Default)]
pub struct RawInput {
    pub top: String,
    pub ps_comm: String,
    pub ps_args: String,
    pub swap: String,
    pub sessions: Vec<SessionMeta>,
    pub colima: ColimaInfo,
    pub now: i64,
    /// 目前使用者的 uid，判定孤兒只看自己的行程
    pub uid: i64,
    /// sessionId → 標題
    pub titles: HashMap<String, String>,
    /// `launchctl list` 的原始輸出；這些 pid 是刻意常駐的服務，不算孤兒
    pub launchctl: String,
}

/// pid 底下所有子孫（不含自己）
pub fn descendants(pid: Pid, children: &Children) -> Vec<Pid> {
    let mut out = Vec::new();
    // 記走過的：top 有、ps 沒有的 pid 0 會被記成自己的子行程，不擋會繞不完。
    let mut seen = HashSet::from([pid]);
    let mut stack: Vec<Pid> = children.get(&pid).cloned().unwrap_or_default();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) {
            continue;
        }
        out.push(p);
        if let Some(c) = children.get(&p) {
            stack.extend(c);
        }
    }
    out
}

/// Claude Code CLI 本體：`claude`、~/.local/share/claude/versions/x、ClaudeCode.app 的 claude
pub fn is_claude_cli(comm: &str) -> bool {
    comm == "claude" || comm.ends_with("/claude") || comm.contains("/.local/share/claude/")
}

/// 不靠 Claude 規則的分組名稱
pub fn app_of(comm: &str, rules: &[AppRule]) -> String {
    if let Some(rule) = rules.iter().find(|r| r.pattern.is_match(comm)) {
        return rule.name.clone();
    }
    if let Some(name) = app_bundle(comm) {
        return name.to_string();
    }
    OTHER_GROUP.to_string()
}

/// 路徑裡第一個 `/X.app/` 的 X
fn app_bundle(comm: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(i) = comm[from..].find(".app/") {
        let end = from + i;
        if let Some(start) = comm[..end].rfind('/') {
            if start + 1 < end {
                return Some(&comm[start + 1..end]);
            }
        }
        from = end + 1;
    }
    None
}

/// 回傳最上層的 claude 祖先（session 的根），不在任何 session 底下就是 None
pub struct ClaudeRoots<'a> {
    procs: &'a ProcTable,
    cache: RefCell<HashMap<Pid, Option<Pid>>>,
}

impl<'a> ClaudeRoots<'a> {
    pub fn new(procs: &'a ProcTable) -> Self {
        ClaudeRoots { procs, cache: RefCell::new(HashMap::new()) }
    }

    pub fn root_of(&self, pid: Pid) -> Option<Pid> {
        if let Some(&r) = self.cache.borrow().get(&pid) {
            return r;
        }
        let mut root = None;
        let mut seen = HashSet::new();
        let mut cur = self.procs.get(pid);
        while let Some(p) = cur {
            if p.pid <= 1 || !seen.insert(p.pid) {
                break;
            }
            if is_claude_cli(&p.comm) {
                root = Some(p.pid);
            }
            cur = self.procs.get(p.ppid);
        }
        self.cache.borrow_mut().insert(pid, root);
        root
    }
}

/// 保留插入順序的 map，刪掉再加會排到最後（跟 JS 的 Map 一樣）
struct Ordered<K, V> {
    list: Vec<(K, V)>,
}

impl<K: PartialEq + Clone, V> Ordered<K, V> {
    fn new() -> Self {
        Ordered { list: Vec::new() }
    }
    fn entry(&mut self, k: &K, init: impl FnOnce() -> V) -> &mut V {
        let i = match self.list.iter().position(|(key, _)| key == k) {
            Some(i) => i,
            None => {
                self.list.push((k.clone(), init()));
                self.list.len() - 1
            }
        };
        &mut self.list[i].1
    }
    fn remove(&mut self, k: &K) -> Option<V> {
        let i = self.list.iter().position(|(key, _)| key == k)?;
        Some(self.list.remove(i).1)
    }
}

fn sum(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(0.0, |a, b| a + b)
}

pub fn build_snapshot(input: &RawInput, config: &Config) -> Snapshot {
    let top = parse_top(&input.top);
    let top_mem: HashMap<Pid, f64> = top.mem.iter().copied().collect();
    let mut args = parse_ps_args(&input.ps_args);
    let mut procs = ProcTable::default();

    for row in parse_ps_comm(&input.ps_comm) {
        procs.insert(Proc {
            args: args.remove(&row.pid).unwrap_or_default(),
            mem: top_mem.get(&row.pid).copied().unwrap_or(0.0),
            pid: row.pid,
            ppid: row.ppid,
            uid: row.uid,
            etime_sec: row.etime_sec,
            tty: row.tty,
            comm: row.comm,
        });
    }
    // top 有、ps 已經消失的行程：用量照算，歸「其他」，不讓畫面出錯。
    for &(pid, mem) in &top.mem {
        if !procs.contains(pid) {
            procs.insert(Proc {
                pid,
                ppid: 0,
                uid: -1,
                etime_sec: 0,
                tty: "??".into(),
                comm: format!("(pid {pid} 已結束)"),
                args: String::new(),
                mem,
            });
        }
    }

    let mut children: Children = HashMap::new();
    for p in procs.iter() {
        if procs.contains(p.ppid) {
            children.entry(p.ppid).or_default().push(p.pid);
        }
    }

    let roots = ClaudeRoots::new(&procs);
    let mut by_group: Ordered<String, Vec<Proc>> = Ordered::new();
    let mut by_session: Ordered<Pid, Vec<Proc>> = Ordered::new();
    for p in procs.iter() {
        let root = roots.root_of(p.pid);
        let name = match root {
            Some(_) => CLAUDE_GROUP.to_string(),
            None => app_of(&p.comm, &config.app_rules),
        };
        if let Some(r) = root {
            by_session.entry(&r, Vec::new).push(p.clone());
        }
        by_group.entry(&name, Vec::new).push(p.clone());
    }

    // 小分組併進「其他」。Claude Code 例外：它是依行程樹判定的，併進去就看不到 session 了。
    let names: Vec<String> = by_group.list.iter().map(|(k, _)| k.clone()).collect();
    for name in names {
        if name == OTHER_GROUP || name == CLAUDE_GROUP {
            continue;
        }
        let mem = sum(by_group.entry(&name, Vec::new).iter().map(|p| p.mem));
        if mem >= config.min_group_mb {
            continue;
        }
        let list = by_group.remove(&name).unwrap_or_default();
        by_group.entry(&OTHER_GROUP.to_string(), Vec::new).extend(list);
    }

    let meta_by_pid: HashMap<Pid, &SessionMeta> = input.sessions.iter().map(|m| (m.pid, m)).collect();
    let mut sessions: Vec<ClaudeSession> = by_session
        .list
        .iter()
        .map(|(root_pid, list)| {
            let root = procs.get(*root_pid).expect("session 的根一定在 procs 裡");
            // 背景 session 的 json 記的是子行程那個 claude 的 pid，所以整棵樹都找一遍。
            let meta = list.iter().find_map(|p| meta_by_pid.get(&p.pid)).map(|m| (*m).clone());
            ClaudeSession {
                root_pid: *root_pid,
                pids: list.iter().map(|p| p.pid).collect(),
                mem: sum(list.iter().map(|p| p.mem)),
                tty: root.tty.clone(),
                background: root.tty == "??",
                etime_sec: root.etime_sec,
                status: meta.as_ref().and_then(|m| m.status.clone()).unwrap_or_else(|| "未知".into()),
                cwd: meta.as_ref().and_then(|m| m.cwd.clone()).unwrap_or_else(|| "?".into()),
                title: meta.as_ref().and_then(|m| m.session_id.as_ref()).and_then(|id| input.titles.get(id).cloned()),
                meta,
            }
        })
        .collect();
    sessions.sort_by(|a, b| b.mem.total_cmp(&a.mem));

    let mut groups: Vec<Group> = by_group
        .list
        .into_iter()
        .map(|(name, list)| {
            let mut sorted = list.clone();
            sorted.sort_by(|a, b| b.mem.total_cmp(&a.mem));
            Group {
                mem: sum(list.iter().map(|p| p.mem)),
                pids: list.iter().map(|p| p.pid).collect(),
                procs: sorted,
                sessions: (name == CLAUDE_GROUP).then(|| sessions.clone()),
                name,
            }
        })
        .collect();
    groups.sort_by(|a, b| b.mem.total_cmp(&a.mem));

    let total = sum(procs.iter().map(|p| p.mem));
    let reclaimable = detect_reclaimable(
        &procs,
        &children,
        &groups,
        &sessions,
        &input.colima,
        input.now,
        &roots,
        config,
        input.uid,
        &parse_launchctl_list(&input.launchctl),
    );
    drop(roots);

    Snapshot {
        at: input.now,
        procs,
        children,
        groups,
        total,
        phys_mem: top.phys_mem,
        swap: parse_swap(&input.swap),
        reclaimable,
        colima: input.colima.clone(),
    }
}
