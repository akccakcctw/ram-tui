use std::collections::HashMap;

pub type Pid = i64;

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: Pid,
    pub ppid: Pid,
    /// 已結束、只在 top 出現的行程是 -1
    pub uid: i64,
    pub etime_sec: i64,
    /// ps 的 tty；背景行程是 ??
    pub tty: String,
    /// 執行檔完整路徑
    pub comm: String,
    /// 完整命令列，拿不到時是空字串
    pub args: String,
    /// footprint，MB（含壓縮與 swap）
    pub mem: f64,
}

/// ~/.claude/sessions/{pid}.json 裡用得到的欄位
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionMeta {
    pub pid: Pid,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub status: Option<String>,
    pub updated_at: Option<f64>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeSession {
    pub root_pid: Pid,
    pub pids: Vec<Pid>,
    pub mem: f64,
    pub tty: String,
    pub background: bool,
    pub etime_sec: i64,
    pub meta: Option<SessionMeta>,
    /// idle／busy／waiting…，讀不到是「未知」
    pub status: String,
    pub cwd: String,
    /// 對話紀錄裡最新的 ai-title，或最後一則使用者的話
    pub title: Option<String>,
}

impl ClaudeSession {
    /// 「ttys001 標題」或「背景 標題」
    pub fn label(&self) -> String {
        let where_ = if self.background { "背景" } else { self.tty.as_str() };
        let title = self.title.clone().unwrap_or_else(|| crate::format::basename(&self.cwd).to_string());
        format!("{where_} {title}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub mem: f64,
    pub pids: Vec<Pid>,
    /// 依用量由大到小
    pub procs: Vec<Proc>,
    pub sessions: Option<Vec<ClaudeSession>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimKind {
    IdleSession,
    Orphan,
    Colima,
    Whisper,
}

impl ReclaimKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReclaimKind::IdleSession => "idle-session",
            ReclaimKind::Orphan => "orphan",
            ReclaimKind::Colima => "colima",
            ReclaimKind::Whisper => "whisper",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Kill,
    ColimaStop,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Kill => "kill",
            Action::ColimaStop => "colima-stop",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reclaimable {
    pub id: String,
    pub kind: ReclaimKind,
    pub title: String,
    pub reason: String,
    pub mem: f64,
    pub pids: Vec<Pid>,
    pub action: Action,
    /// 只提醒，不判定可釋放（例如 whisper-server：工具不知道你有沒有在開會）
    pub advisory: bool,
    /// idle-session 帶著它，s 可以看對話
    pub session: Option<ClaudeSession>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColimaInfo {
    pub running: bool,
    pub nginx_container: Option<String>,
    /// 最新的 nginx access log 修改時間（ms）；量不到是 None
    pub last_access_ms: Option<i64>,
}

/// 依 ps 的順序存行程，也能用 pid 查
#[derive(Debug, Clone, Default)]
pub struct ProcTable {
    list: Vec<Proc>,
    index: HashMap<Pid, usize>,
}

impl ProcTable {
    pub fn get(&self, pid: Pid) -> Option<&Proc> {
        self.index.get(&pid).map(|&i| &self.list[i])
    }
    pub fn contains(&self, pid: Pid) -> bool {
        self.index.contains_key(&pid)
    }
    /// 已經有同一個 pid 就取代，位置不變（跟 JS 的 Map.set 一樣）
    pub fn insert(&mut self, p: Proc) {
        match self.index.get(&p.pid) {
            Some(&i) => self.list[i] = p,
            None => {
                self.index.insert(p.pid, self.list.len());
                self.list.push(p);
            }
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &Proc> {
        self.list.iter()
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

pub type Children = HashMap<Pid, Vec<Pid>>;

#[derive(Debug, Clone)]
pub struct Snapshot {
    /// ms
    pub at: i64,
    pub procs: ProcTable,
    pub children: Children,
    pub groups: Vec<Group>,
    /// 全部行程 footprint 加總，MB
    pub total: f64,
    pub phys_mem: Option<String>,
    pub swap: Option<String>,
    pub reclaimable: Vec<Reclaimable>,
    pub colima: ColimaInfo,
}

impl Snapshot {
    pub fn sessions(&self) -> impl Iterator<Item = &ClaudeSession> {
        self.groups.iter().flat_map(|g| g.sessions.iter().flatten())
    }
}
