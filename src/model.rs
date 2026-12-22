// 把量到的原始資料整理成畫面要的樣子：行程樹、依 app 分組、agent（Claude Code、Codex、agy）依 session 分組。純函式。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::config::{AppRule, Config};
use crate::detect::detect_reclaimable;
use crate::format::basename;
use crate::types::{AgentKind, AgentSession, AgentThread, Children, ColimaInfo, Group, Pid, Proc, ProcTable, SessionMeta, Snapshot};

pub const CLAUDE_GROUP: &str = "Claude Code";
pub const OTHER_GROUP: &str = "其他";

/// build_snapshot 吃的量測結果，跟平台無關。macOS 的 top／ps 文字由 parse::MacText 轉成這個，Linux 讀 /proc。
#[derive(Debug, Clone, Default)]
pub struct RawInput {
    /// 所有行程（mem 已經填好），依這個順序列
    pub procs: Vec<Proc>,
    /// 實體記憶體的說明字串（macOS 是 top 的 PhysMem 那一行）
    pub phys_mem: Option<String>,
    /// "已用 / 總量 GB"
    pub swap: Option<String>,
    /// 刻意常駐的服務（macOS 的 LaunchAgent、Linux 的 systemd service）：不算孤兒
    pub services: HashSet<Pid>,
    /// Linux：桌面環境啟動的 app（cgroup 是 `app-*`、`snap.*.scope`）：不算孤兒
    pub desktop_apps: HashSet<Pid>,
    pub sessions: Vec<SessionMeta>,
    pub colima: ColimaInfo,
    pub now: i64,
    /// 目前使用者的 uid，判定孤兒只看自己的行程
    pub uid: i64,
    /// sessionId → 標題
    pub titles: HashMap<String, String>,
    /// 最近更新過的 Codex thread 與 agy conversation
    pub threads: Vec<AgentThread>,
    /// Codex／agy 行程的工作目錄，拿不到的不在裡面
    pub cwds: HashMap<Pid, String>,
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

/// 看執行檔是哪個 agent CLI。Codex 的 vendor 執行檔與 app-server daemon 都叫 codex；
/// codex-code-mode-host 之類是它的子行程，不算。agy 的 ~/.gemini/antigravity-cli/bin 底下的工具也不算。
/// 是不是 session 的根還要看 agent_root。
pub fn agent_of(comm: &str) -> Option<AgentKind> {
    if is_claude_cli(comm) {
        return Some(AgentKind::Claude);
    }
    match basename(comm) {
        "codex" => Some(AgentKind::Codex),
        "agy" => Some(AgentKind::Antigravity),
        _ => None,
    }
}

/// 執行檔後面的第一個參數（子指令）。comm 可能含空白，所以先去掉 comm 再切
fn subcommand(p: &Proc) -> Option<&str> {
    match p.args.strip_prefix(p.comm.as_str()) {
        Some(rest) => rest.split_whitespace().next(),
        None => p.args.split_whitespace().nth(1),
    }
}

/// Codex app-server：VS Code 擴充與 codex app 共用的常駐行程，一個行程服務好幾個 thread。
/// 只看安裝路徑與子指令，不看整串參數（`codex "fix the app-server crash"` 不是 daemon）。
pub fn is_codex_daemon(p: &Proc) -> bool {
    p.comm.contains("/app-server-daemon/") || subcommand(p) == Some("app-server")
}

/// 這個行程是不是一個 agent session 的本體。Codex／agy 要是互動中的：有 tty，而且不是 `mcp-server`、`exec`
/// 這種給別的程式用的子指令（那些照一般規則分組，也照樣會被孤兒偵測看到）。Codex daemon 例外，背景也算。
pub fn agent_root(p: &Proc) -> Option<AgentKind> {
    let agent = agent_of(&p.comm)?;
    if agent == AgentKind::Claude || (agent == AgentKind::Codex && is_codex_daemon(p)) {
        return Some(agent);
    }
    let interactive = p.tty != "??" && !matches!(subcommand(p), Some("mcp-server" | "exec"));
    interactive.then_some(agent)
}

/// 不靠 agent 規則的分組名稱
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
        if let Some(start) = comm[..end].rfind('/')
            && start + 1 < end {
                return Some(&comm[start + 1..end]);
            }
        from = end + 1;
    }
    None
}

/// 回傳最上層的 agent 祖先（session 的根）與它是哪個 agent，不在任何 session 底下就是 None。
/// 巢狀（Claude 裡跑 codex）算外層那個 session，跟「子行程算在 session 身上」一致。
pub struct AgentRoots<'a> {
    procs: &'a ProcTable,
    cache: RefCell<HashMap<Pid, Option<(Pid, AgentKind)>>>,
}

impl<'a> AgentRoots<'a> {
    pub fn new(procs: &'a ProcTable) -> Self {
        AgentRoots { procs, cache: RefCell::new(HashMap::new()) }
    }

    pub fn root_of(&self, pid: Pid) -> Option<(Pid, AgentKind)> {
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
            if let Some(agent) = agent_root(p) {
                root = Some((p.pid, agent));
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

/// Codex／agy 的行程 → 它正在用的 thread。它們不寫「pid → session」的檔案，只能用工作目錄與時間推：
/// 同一個 agent、cwd 相同、行程啟動後更新過的，取最新一個。
/// 同一個 cwd 有兩個以上同 agent 的行程時分不出誰是誰，全部不對應（不猜）；
/// 同一個 thread 被兩個以上行程選中（agy 的 workspace 有好幾個路徑時會發生）也一樣，全部取消。
/// roots：(根 pid, agent, 已執行秒數)。Claude 有自己的 session 檔，不在這裡對應。
pub fn match_threads<'a>(
    roots: &[(Pid, AgentKind, i64)],
    threads: &'a [AgentThread],
    cwds: &HashMap<Pid, String>,
    now: i64,
) -> HashMap<Pid, &'a AgentThread> {
    let keyed: Vec<(Pid, AgentKind, i64, &String)> = roots
        .iter()
        .filter(|(_, agent, _)| *agent != AgentKind::Claude)
        .filter_map(|&(pid, agent, etime)| Some((pid, agent, etime, cwds.get(&pid)?)))
        .collect();
    let mut out = HashMap::new();
    for &(pid, agent, etime, cwd) in &keyed {
        if keyed.iter().filter(|(_, a, _, c)| *a == agent && *c == cwd).count() > 1 {
            continue;
        }
        // 剛開、還沒對話的行程：最近的 thread 早於啟動時間，不對應
        let started = (now - etime * 1000) as f64;
        let best = threads
            .iter()
            .filter(|t| t.agent == agent && t.updated_at >= started && t.cwds.iter().any(|c| c == cwd))
            .max_by(|a, b| a.updated_at.total_cmp(&b.updated_at));
        if let Some(t) = best {
            out.insert(pid, t);
        }
    }
    let mut picked: HashMap<(AgentKind, &str), usize> = HashMap::new();
    for t in out.values() {
        *picked.entry((t.agent, t.id.as_str())).or_default() += 1;
    }
    out.retain(|_, t| picked[&(t.agent, t.id.as_str())] == 1);
    out
}

/// etime 只到秒、量測本身也要時間：session 檔最多早這麼多還算是同一個行程寫的
const START_SLACK_MS: f64 = 5_000.0;

/// session 檔是不是這個行程寫的。最後更新早於行程啟動：上一個用這個 pid 的 session 留下來的，不能拿來判定閒置
fn meta_is_current(m: &SessionMeta, p: &Proc, now: i64) -> bool {
    let started = now as f64 - p.etime_sec as f64 * 1000.0;
    m.updated_at.is_none_or(|t| t >= started - START_SLACK_MS)
}

/// pid 在 root 底下第幾層（root 是 0）
fn depth_below(pid: Pid, root: Pid, procs: &ProcTable) -> usize {
    let mut seen = HashSet::new();
    let mut cur = pid;
    while cur != root && seen.insert(cur) {
        let Some(p) = procs.get(cur) else { break };
        cur = p.ppid;
    }
    seen.len()
}

/// 一棵樹裡有好幾個 session 檔時，整棵樹的 (status, updated_at)：任何一個正在跑就是 busy，
/// 時間取最新的；有任何一個不知道時間就是不知道，不判定閒置
fn merge_activity(status: Option<String>, updated_at: Option<f64>, metas: &[&SessionMeta]) -> (Option<String>, Option<f64>) {
    let busy = metas.iter().any(|m| m.status.as_deref() == Some("busy"));
    let latest = metas.iter().try_fold(updated_at, |a, m| Some(Some(a?.max(m.updated_at?)))).flatten();
    (if busy { Some("busy".into()) } else { status }, latest)
}

fn sum(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(0.0, |a, b| a + b)
}

pub fn build_snapshot(input: &RawInput, config: &Config) -> Snapshot {
    let mut procs = ProcTable::default();
    for p in &input.procs {
        procs.insert(p.clone());
    }

    let mut children: Children = HashMap::new();
    for p in procs.iter() {
        if procs.contains(p.ppid) {
            children.entry(p.ppid).or_default().push(p.pid);
        }
    }

    let roots = AgentRoots::new(&procs);
    let agent_group = |name: &str| AgentKind::ALL.into_iter().find(|a| a.group_name() == name);
    let mut by_group: Ordered<String, Vec<Proc>> = Ordered::new();
    let mut by_session: Ordered<Pid, Vec<Proc>> = Ordered::new();
    for p in procs.iter() {
        let root = roots.root_of(p.pid);
        let name = match root {
            Some((_, agent)) => agent.group_name().to_string(),
            None => match app_of(&p.comm, &config.app_rules) {
                // Antigravity.app（編輯器）、Codex.app 跟 agent 的分組同名：分開，不然它們的行程會被當成 session 的分組而看不到
                name if agent_group(&name).is_some() => format!("{name}.app"),
                name => name,
            },
        };
        if let Some((r, _)) = root {
            by_session.entry(&r, Vec::new).push(p.clone());
        }
        by_group.entry(&name, Vec::new).push(p.clone());
    }

    // 小分組併進「其他」。agent 的分組例外：它們是依行程樹判定的，併進去就看不到 session 了。
    let names: Vec<String> = by_group.list.iter().map(|(k, _)| k.clone()).collect();
    for name in names {
        if name == OTHER_GROUP || agent_group(&name).is_some() {
            continue;
        }
        let mem = sum(by_group.entry(&name, Vec::new).iter().map(|p| p.mem));
        if mem >= config.min_group_mb {
            continue;
        }
        let list = by_group.remove(&name).unwrap_or_default();
        by_group.entry(&OTHER_GROUP.to_string(), Vec::new).extend(list);
    }

    let meta_by_pid: HashMap<Pid, &SessionMeta> = input
        .sessions
        .iter()
        .filter(|m| procs.get(m.pid).is_some_and(|p| meta_is_current(m, p, input.now)))
        .map(|m| (m.pid, m))
        .collect();
    let session_root = |pid: &Pid| {
        let root = procs.get(*pid).expect("session 的根一定在 procs 裡");
        let (_, agent) = roots.root_of(*pid).expect("session 的根一定是 agent");
        (root, agent, agent == AgentKind::Codex && is_codex_daemon(root))
    };
    // daemon 服務好幾個 thread，對應到哪一個都不對
    let matchable: Vec<(Pid, AgentKind, i64)> = by_session
        .list
        .iter()
        .map(|(pid, _)| session_root(pid))
        .filter(|(_, _, daemon)| !daemon)
        .map(|(root, agent, _)| (root.pid, agent, root.etime_sec))
        .collect();
    let matched = match_threads(&matchable, &input.threads, &input.cwds, input.now);
    let mut sessions: Vec<AgentSession> = by_session
        .list
        .iter()
        .map(|(root_pid, list)| {
            let (root, agent, daemon) = session_root(root_pid);
            let metas: Vec<&SessionMeta> = list.iter().filter_map(|p| meta_by_pid.get(&p.pid).copied()).collect();
            let (meta, title) = match agent {
                AgentKind::Claude => {
                    // 背景 session 的 json 記的是子行程那個 claude 的 pid，所以整棵樹都找一遍。
                    // 是哪個 session 看離根最近的：裡面再開的 claude 也有自己的檔，不能蓋過外層的。
                    let meta = metas.iter().min_by_key(|m| depth_below(m.pid, *root_pid, &procs)).map(|m| {
                        let (status, updated_at) = merge_activity(m.status.clone(), m.updated_at, &metas);
                        // 終端機裡的 claude 自己沒有檔：找到的是裡面另外開的，外層多久沒動不知道
                        let own = root.tty == "??" || m.pid == *root_pid;
                        SessionMeta { status, updated_at: updated_at.filter(|_| own), ..(*m).clone() }
                    });
                    let title = meta.as_ref().and_then(|m| m.session_id.as_ref()).and_then(|id| input.titles.get(id).cloned());
                    (meta, title)
                }
                _ if daemon => (None, Some("app-server".to_string())),
                _ => match matched.get(root_pid) {
                    Some(t) => {
                        // 底下巢狀的 Claude session 正在跑、或比 thread 更新：整棵樹以它為準，免得外層被判閒置
                        let (status, updated_at) = merge_activity(t.status.clone(), Some(t.updated_at), &metas);
                        (
                            Some(SessionMeta {
                                pid: *root_pid,
                                session_id: Some(t.id.clone()),
                                cwd: input.cwds.get(root_pid).cloned(),
                                status,
                                updated_at,
                                name: None,
                                transcript: t.transcript.clone(),
                            }),
                            t.title.clone(),
                        )
                    }
                    None => (None, None),
                },
            };
            AgentSession {
                agent,
                daemon,
                root_pid: *root_pid,
                pids: list.iter().map(|p| p.pid).collect(),
                mem: sum(list.iter().map(|p| p.mem)),
                tty: root.tty.clone(),
                background: root.tty == "??",
                etime_sec: root.etime_sec,
                status: meta.as_ref().and_then(|m| m.status.clone()).unwrap_or_else(|| "未知".into()),
                // 對不到 thread 的 Codex／agy 用行程的工作目錄，標題才有 basename 可用
                cwd: meta.as_ref().and_then(|m| m.cwd.clone()).or_else(|| input.cwds.get(root_pid).cloned()).unwrap_or_else(|| "?".into()),
                title,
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
                sessions: agent_group(&name).map(|a| sessions.iter().filter(|s| s.agent == a).cloned().collect()),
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
        &input.services,
        &input.desktop_apps,
    );
    drop(roots);

    Snapshot {
        at: input.now,
        procs,
        children,
        groups,
        total,
        phys_mem: input.phys_mem.clone(),
        swap: input.swap.clone(),
        reclaimable,
        colima: input.colima.clone(),
    }
}
