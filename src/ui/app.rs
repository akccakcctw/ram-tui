// 互動畫面的狀態與按鍵邏輯。不碰終端：要量測、送訊號、讀對話紀錄時回傳 Task，
// 由主迴圈丟到背景執行，結果用 apply 送回來。測試因此可以同步地「按鍵 → 執行 → 看畫面」。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::Config;
use crate::format::basename;
use crate::guard::{KillPlan, needs_strong_confirm, plan_kill, skip_reasons};
use crate::model::OTHER_GROUP;
use crate::search::{MatchSummary, filter_snapshot};
use crate::system::{Failed, System, Transcript};
use crate::types::{Action, AgentSession, Pid, Proc, Snapshot};
use crate::ui::bar::baseline_of;
use crate::ui::rows::{Pages, Row, RowKind, build_rows};

#[derive(Debug, Clone)]
pub enum Mode {
    List,
    ConfirmKill { title: String, plan: KillPlan, strong: bool, hint: Option<String> },
    ConfirmColima,
    Transcript { title: String, content: Transcript },
    Help,
}

impl Mode {
    fn kind(&self) -> u8 {
        match self {
            Mode::List => 0,
            Mode::ConfirmKill { .. } => 1,
            Mode::ConfirmColima => 2,
            Mode::Transcript { .. } => 3,
            Mode::Help => 4,
        }
    }
}

/// 要在背景做的事
#[derive(Debug, Clone)]
pub enum Task {
    Collect { reset_baseline: bool },
    Terminate(Vec<Proc>),
    ColimaStop,
    ReadTranscript { session: Box<AgentSession>, title: String },
}

/// 背景做完的結果
#[derive(Debug)]
pub enum Done {
    Collected { reset_baseline: bool, result: Result<Box<Snapshot>, String> },
    Terminated { count: usize, failed: Vec<Failed> },
    ColimaStopped(Result<String, String>),
    Transcript { title: String, content: Transcript },
    /// 背景執行到一半 panic 了
    Crashed(String),
}

/// 在目前的 thread 執行。主迴圈在背景 thread 呼叫它，測試直接呼叫。
pub fn execute(sys: &dyn System, task: Task) -> Done {
    match task {
        Task::Collect { reset_baseline } => Done::Collected { reset_baseline, result: sys.collect().map(Box::new) },
        Task::Terminate(targets) => Done::Terminated { count: targets.len(), failed: sys.terminate(&targets) },
        Task::ColimaStop => Done::ColimaStopped(sys.colima_stop()),
        Task::ReadTranscript { session, title } => Done::Transcript { title, content: sys.read_transcript(&session) },
    }
}

/// 秒數 → Duration；大到放不進 Duration 的（例如 1e20 當「幾乎不刷新」）當作 100 年
fn refresh_duration(secs: f64) -> Duration {
    Duration::try_from_secs_f64(secs).unwrap_or(Duration::from_secs(100 * 365 * 86400))
}

pub struct Baseline {
    pub at: i64,
    pub mem: HashMap<String, f64>,
}

pub struct App {
    pub config: Config,
    uid: i64,
    self_pid: Pid,
    pub snap: Option<Snapshot>,
    pub busy: Option<String>,
    pub notice: Option<String>,
    expanded: HashSet<String>,
    /// 「… 另外 N 個」多列出了幾批，以分組或 session 的 id 為鍵。刷新不清掉，收合才清。
    pages: Pages,
    cursor_id: Option<String>,
    pub mode: Mode,
    /// 變化量的基準：開啟後第一次量到的值；按 r 時換成那一次。自動重量不動它。
    pub baseline: Option<Baseline>,
    /// vim 的 gg：記住上一個鍵是不是 g。
    pending_g: bool,
    /// 終端大小（欄、列）
    pub size: (u16, u16),
    pub quit: bool,
    /// 自動重量的計時：狀態（忙不忙、哪個畫面、哪一次量測）一變就重新計時
    timer: Option<((bool, u8, u64), Instant)>,
    generation: u64,
    /// 搜尋的關鍵字；空字串是沒在篩
    pub query: String,
    /// 正在輸入關鍵字（按 / 之後、enter 或 esc 之前），單鍵指令都當成文字
    pub typing: bool,
    /// 篩過的 snapshot 與命中的合計；關鍵字或量測一變就重算
    view: Option<(Snapshot, MatchSummary)>,
    /// 篩選時分組與 session 預設全展開，這裡記使用者收起來的
    collapsed: HashSet<String>,
}

impl App {
    /// 回傳 App 與第一次量測
    pub fn new(config: Config, uid: i64, self_pid: Pid) -> (App, Task) {
        let app = App {
            config,
            uid,
            self_pid,
            snap: None,
            busy: Some("量測中…".into()),
            notice: None,
            expanded: HashSet::new(),
            pages: HashMap::new(),
            cursor_id: None,
            mode: Mode::List,
            baseline: None,
            pending_g: false,
            size: (100, 24),
            quit: false,
            timer: None,
            generation: 0,
            query: String::new(),
            typing: false,
            view: None,
            collapsed: HashSet::new(),
        };
        (app, Task::Collect { reset_baseline: false })
    }

    fn refresh(&mut self, reset_baseline: bool) -> Option<Task> {
        self.busy = Some("量測中…".into());
        Some(Task::Collect { reset_baseline })
    }

    /// 清單的高度（不算標頭與底部）；Ctrl-d／Ctrl-u 移動它的一半
    pub fn height(&self) -> usize {
        (self.size.1 as usize).saturating_sub(7).max(5)
    }

    /// 畫面上的 snapshot：篩選中是篩過的那份
    pub fn displayed(&self) -> Option<&Snapshot> {
        self.view.as_ref().map(|(v, _)| v).or(self.snap.as_ref())
    }

    /// 篩選中：命中的行程數與合計
    pub fn matches(&self) -> Option<&MatchSummary> {
        self.view.as_ref().map(|(_, m)| m)
    }

    pub fn rows(&self) -> Vec<Row<'_>> {
        let Some(snap) = self.displayed() else { return vec![] };
        if self.view.is_none() {
            return build_rows(snap, &self.expanded, &self.pages, self.config.max_procs_per_group());
        }
        // 篩選中：命中的都要看得到，全部展開（使用者收起來的除外），也不限制列幾個
        let open: HashSet<String> = snap
            .groups
            .iter()
            .flat_map(|g| {
                std::iter::once(format!("group:{}", g.name)).chain(g.sessions.iter().flatten().map(|s| format!("session:{}", s.root_pid)))
            })
            .filter(|id| !self.collapsed.contains(id))
            .collect();
        // 「… 另外 N 個」多列的批數是沒篩選時的，這裡用不到
        build_rows(snap, &open, &Pages::new(), usize::MAX)
    }

    fn is_open(&self, id: &str) -> bool {
        if self.view.is_some() { !self.collapsed.contains(id) } else { self.expanded.contains(id) }
    }

    fn refilter(&mut self) {
        self.view = self.snap.as_ref().and_then(|s| filter_snapshot(s, &self.query, self.self_pid));
    }

    /// 清掉篩選時游標在某個行程上：展開它所屬的分組與 session（必要時多列幾批），游標留在它身上
    fn reveal(&mut self, pid: Pid) {
        let Some(snap) = &self.snap else { return };
        let Some(group) = snap.groups.iter().find(|g| g.pids.contains(&pid)) else { return };
        let mut open = vec![format!("group:{}", group.name)];
        let (owner, index) = match group.sessions.iter().flatten().find(|s| s.pids.contains(&pid)) {
            Some(session) => {
                let mut procs: Vec<&Proc> = session.pids.iter().filter_map(|p| snap.procs.get(*p)).collect();
                procs.sort_by(|a, b| b.mem.total_cmp(&a.mem));
                let sid = format!("session:{}", session.root_pid);
                open.push(sid.clone());
                (sid, procs.iter().position(|p| p.pid == pid))
            }
            None => (format!("group:{}", group.name), group.procs.iter().position(|p| p.pid == pid)),
        };
        let page = index.unwrap_or(0) / self.config.max_procs_per_group().max(1);
        for id in open {
            self.set_open(&id, true);
        }
        if page > self.pages.get(&owner).copied().unwrap_or(0) {
            self.set_page(&owner, page);
        }
    }

    /// 換關鍵字：重新篩，游標移到第一個命中的行程。清掉篩選時游標留在原本那個行程上
    fn set_query(&mut self, query: String) {
        let was_filtering = self.view.is_some();
        self.query = query;
        self.collapsed.clear();
        self.refilter();
        if self.view.is_some() {
            let first = self.rows().into_iter().find(|r| matches!(r.kind, RowKind::Proc { .. })).map(|r| r.id);
            if first.is_some() {
                self.cursor_id = first;
            }
        } else if was_filtering
            && let Some(pid) = self.cursor_id.as_deref().and_then(|id| id.strip_prefix("proc:")).and_then(|p| p.parse().ok())
        {
            self.reveal(pid);
        }
    }

    /// 篩選中刷新後游標那一列不見了：跳到離原本位置最近的命中行程，不要退回第一列
    /// （第一列常是分組，按 x 會結束整組）
    fn keep_cursor_on_match(&mut self, old_index: Option<usize>) {
        if self.view.is_none() {
            return;
        }
        let rows = self.rows();
        if rows.iter().any(|r| Some(&r.id) == self.cursor_id.as_ref()) {
            return;
        }
        let near = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r.kind, RowKind::Proc { .. }))
            .min_by_key(|(i, _)| old_index.map_or(*i, |o| i.abs_diff(o)))
            .map(|(_, r)| r.id.clone());
        drop(rows);
        if near.is_some() {
            self.cursor_id = near;
        }
    }

    /// n／N：在命中的行程列之間跳，到底再從頭（篩選中列出來的行程都是命中的）
    fn jump_match(&mut self, forward: bool) {
        let rows = self.rows();
        let procs: Vec<(usize, String)> =
            rows.iter().enumerate().filter(|(_, r)| matches!(r.kind, RowKind::Proc { .. })).map(|(i, r)| (i, r.id.clone())).collect();
        let cur = rows.iter().position(|r| Some(&r.id) == self.cursor_id.as_ref());
        drop(rows);
        let next = match (forward, cur) {
            (true, Some(c)) => procs.iter().find(|(i, _)| *i > c).or(procs.first()),
            (true, None) => procs.first(),
            (false, Some(c)) => procs.iter().rev().find(|(i, _)| *i < c).or(procs.last()),
            (false, None) => procs.last(),
        };
        if let Some((_, id)) = next {
            self.cursor_id = Some(id.clone());
        }
    }

    /// 選中的那一列在 choices（可選的列）裡的位置
    fn cursor_index(&self, choices: &[&Row]) -> usize {
        choices.iter().position(|r| Some(&r.id) == self.cursor_id.as_ref()).unwrap_or(0)
    }

    /// 選中的那一列的 id
    pub fn current_id(&self) -> Option<String> {
        let rows = self.rows();
        let choices: Vec<&Row> = rows.iter().filter(|r| r.selectable()).collect();
        choices.get(self.cursor_index(&choices)).map(|r| r.id.clone())
    }

    /// 背景做完的結果。可能接著要做下一件事。
    pub fn apply(&mut self, done: Done) -> Option<Task> {
        match done {
            Done::Collected { reset_baseline, result } => {
                match result {
                    Ok(next) => {
                        if self.baseline.is_none() || reset_baseline {
                            self.baseline = Some(Baseline { at: next.at, mem: baseline_of(&next) });
                        }
                        let old_index = self.rows().iter().position(|r| Some(&r.id) == self.cursor_id.as_ref());
                        self.snap = Some(*next);
                        self.generation += 1;
                        self.refilter();
                        self.keep_cursor_on_match(old_index);
                    }
                    Err(e) => self.notice = Some(format!("量測失敗：{e}")),
                }
                self.busy = None;
                None
            }
            Done::Terminated { count, failed } => {
                let mut msg = format!("已結束 {} 個行程", count - failed.len());
                if !failed.is_empty() {
                    let list: Vec<String> = failed.iter().map(|f| format!("{} {}", f.pid, f.error)).collect();
                    msg.push_str(&format!("；{} 個沒送出：{}", failed.len(), list.join("、")));
                }
                self.notice = Some(msg);
                self.refresh(false)
            }
            Done::ColimaStopped(result) => {
                self.notice = Some(match result {
                    Ok(_) => "colima 已停".into(),
                    Err(e) => format!("colima stop 失敗：{e}"),
                });
                self.refresh(false)
            }
            Done::Crashed(msg) => {
                self.notice = Some(format!("內部錯誤：{msg}"));
                self.busy = None;
                None
            }
            Done::Transcript { title, content } => {
                self.mode = Mode::Transcript { title, content };
                self.busy = None;
                None
            }
        }
    }

    /// 自動重量：上一次量完、而且畫面停在清單上才計時。確認框或對話畫面開著時不排，
    /// 所以框裡那一批要結束的行程不會被換掉，也不會有兩次量測疊在一起。
    pub fn tick(&mut self, now: Instant) -> Option<Task> {
        let key = (self.busy.is_some(), self.mode.kind(), self.generation);
        let start = match self.timer {
            Some((k, start)) if k == key => start,
            _ => {
                self.timer = Some((key, now));
                now
            }
        };
        let refresh = self.config.refresh_seconds;
        if refresh <= 0.0 || self.busy.is_some() || !matches!(self.mode, Mode::List) {
            return None;
        }
        if now.duration_since(start) >= refresh_duration(refresh) {
            return self.refresh(false);
        }
        None
    }

    /// 離下一次自動重量還有多久；不會自動重量時是 None
    pub fn until_refresh(&self, now: Instant) -> Option<Duration> {
        let refresh = self.config.refresh_seconds;
        if refresh <= 0.0 || self.busy.is_some() || !matches!(self.mode, Mode::List) {
            return None;
        }
        let start = self.timer.map_or(now, |(_, s)| s);
        Some(refresh_duration(refresh).saturating_sub(now.duration_since(start)))
    }

    fn set_page(&mut self, owner: &str, n: usize) {
        if n > 0 {
            self.pages.insert(owner.to_string(), n);
        } else {
            self.pages.remove(owner);
        }
    }

    fn set_open(&mut self, id: &str, open: bool) {
        if self.view.is_some() {
            if open {
                self.collapsed.remove(id);
            } else {
                self.collapsed.insert(id.to_string());
            }
            return;
        }
        if self.expanded.contains(id) == open {
            return;
        }
        if open {
            self.expanded.insert(id.to_string());
        } else {
            self.expanded.remove(id);
            self.set_page(id, 0);
        }
    }

    fn start_kill(&mut self, row_id: &str) {
        let Some(snap) = &self.snap else { return };
        let rows = self.rows();
        let Some(row) = rows.iter().find(|r| r.id == row_id) else { return };
        // 篩選中的分組與 session 只含命中的行程；結束的範圍照原本整棵樹，從原本的 snapshot 拿
        let picked: Result<(Vec<Pid>, String), Mode> = match &row.kind {
            RowKind::Group { group, .. } if group.name == OTHER_GROUP => {
                drop(rows);
                self.notice = Some("「其他」要展開後選單一行程".into());
                return;
            }
            RowKind::Group { group, .. } => {
                let full = snap.groups.iter().find(|g| g.name == group.name).unwrap_or(group);
                Ok((full.pids.clone(), format!("整個 {}", group.name)))
            }
            RowKind::Session { session, .. } => {
                let full = snap.sessions().find(|s| s.root_pid == session.root_pid).unwrap_or(session);
                Ok((full.pids.clone(), full.label()))
            }
            RowKind::Proc { proc_, .. } => Ok((vec![proc_.pid], format!("{} {}", basename(&proc_.comm), proc_.pid))),
            RowKind::Reclaim { item } if item.action == Action::ColimaStop => Err(Mode::ConfirmColima),
            RowKind::Reclaim { item } => Ok((item.pids.clone(), item.title.clone())),
            _ => return,
        };
        drop(rows);
        let (pids, title) = match picked {
            Ok(p) => p,
            Err(mode) => {
                self.mode = mode;
                return;
            }
        };
        let plan = plan_kill(&pids, &snap.procs, &snap.children, self.uid, self.self_pid);
        if plan.targets.is_empty() {
            let reasons = skip_reasons(&plan.skipped).join("、");
            self.notice = Some(format!("不能結束：{}", if reasons.is_empty() { "都已經不在".into() } else { reasons }));
            return;
        }
        let strong = needs_strong_confirm(&plan, self.config.big_kill_procs, self.config.big_kill_mb);
        self.mode = Mode::ConfirmKill { title, plan, strong, hint: None };
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Task> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let ch = match key.code {
            KeyCode::Char(c) => Some(c),
            _ => None,
        };
        let input = |c: char| ch == Some(c) && !ctrl;
        let quit_key = input('q') || (ctrl && ch == Some('c'));
        // gg 只認連續兩個 g：任何別的鍵（包括下面提早 return 的）都要清掉前一個 g
        let after_g = std::mem::take(&mut self.pending_g);

        // 輸入關鍵字中：字元都是關鍵字的一部分，q、x 之類的單鍵指令不作用
        if self.typing && matches!(self.mode, Mode::List) {
            match key.code {
                KeyCode::Char('c') if ctrl => self.quit = true,
                KeyCode::Esc => {
                    self.typing = false;
                    self.set_query(String::new());
                }
                KeyCode::Enter => self.typing = false,
                KeyCode::Backspace => {
                    let mut q = self.query.clone();
                    q.pop();
                    self.set_query(q);
                }
                KeyCode::Char('u') if ctrl => self.set_query(String::new()),
                KeyCode::Char(c) if !ctrl => {
                    let q = format!("{}{c}", self.query);
                    self.set_query(q);
                }
                _ => {}
            }
            return None;
        }

        // 忙碌時（量測中、送 SIGTERM、colima stop、讀對話紀錄）照樣可以移動、展開、看說明；
        // 作用在清單上的動作不收：清單即將被換掉，r 也會讓兩次量測疊在一起。
        if self.busy.is_some() {
            if quit_key {
                self.quit = true;
                return None;
            }
            if ['x', 's', 'c', 'r'].into_iter().any(input) {
                return None;
            }
        }

        match std::mem::replace(&mut self.mode, Mode::List) {
            Mode::ConfirmKill { title, plan, strong, .. } if strong && input('y') => {
                self.mode = Mode::ConfirmKill { title, plan, strong, hint: Some("要按大寫 Y".into()) };
                return None;
            }
            Mode::ConfirmKill { plan, strong, .. } => {
                let confirmed = if strong { input('Y') } else { input('y') || input('Y') };
                if !confirmed {
                    self.notice = Some("已取消".into());
                    return None;
                }
                self.busy = Some("送出 SIGTERM…".into());
                return Some(Task::Terminate(plan.targets));
            }
            Mode::ConfirmColima => {
                if !input('y') {
                    self.notice = Some("已取消".into());
                    return None;
                }
                self.busy = Some("colima stop…（大約 10 秒）".into());
                return Some(Task::ColimaStop);
            }
            Mode::Transcript { .. } | Mode::Help => return None,
            Mode::List => {}
        }

        if quit_key {
            self.quit = true;
            return None;
        }
        self.notice = None;
        if input('/') {
            self.typing = true;
            return None;
        }
        if key.code == KeyCode::Esc {
            if !self.query.is_empty() {
                self.set_query(String::new());
            }
            return None;
        }
        if (input('n') || input('N')) && self.view.is_some() {
            self.jump_match(input('n'));
            return None;
        }

        let rows = self.rows();
        let choices: Vec<&Row> = rows.iter().filter(|r| r.selectable()).collect();
        let cursor = self.cursor_index(&choices);
        let half = (self.height() / 2).max(1) as isize;
        let target = |delta: isize| -> Option<String> {
            let last = choices.len() as isize - 1;
            let i = (cursor as isize + delta).max(0).min(last);
            choices.get(i.max(0) as usize).map(|r| r.id.clone())
        };
        let n = choices.len() as isize;
        let moved = match key.code {
            KeyCode::Char('d') if ctrl => target(half),
            KeyCode::Char('u') if ctrl => target(-half),
            KeyCode::Up => target(-1),
            KeyCode::Down => target(1),
            KeyCode::PageUp => target(-10),
            KeyCode::PageDown => target(10),
            KeyCode::Char('k') if !ctrl => target(-1),
            KeyCode::Char('j') if !ctrl => target(1),
            KeyCode::Char('G') if !ctrl => target(n),
            KeyCode::Char('g') if !ctrl && after_g => target(-n),
            KeyCode::Char('g') if !ctrl => {
                drop(rows);
                self.pending_g = true;
                return None;
            }
            _ => None,
        };
        if let Some(id) = moved {
            drop(rows);
            self.cursor_id = Some(id);
            return None;
        }
        let is_move = matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown)
            || (ctrl && matches!(ch, Some('d' | 'u')))
            || ['k', 'j', 'G', 'g'].into_iter().any(input);
        if is_move {
            return None;
        }
        if input('r') {
            drop(rows);
            return self.refresh(true);
        }
        if input('?') {
            drop(rows);
            self.mode = Mode::Help;
            return None;
        }
        let current = choices.get(cursor).copied()?;
        let enter = key.code == KeyCode::Enter;

        // 從這裡起要改狀態：先把要用的資料從借用的列裡取出來
        let current_id = current.id.clone();
        let expandable = current.expandable();
        let depth = current.depth().unwrap_or(0);
        let index = rows.iter().position(|r| r.id == current_id).unwrap_or(0);
        let parent = rows[..index].iter().rev().find(|r| r.depth().is_some_and(|d| d < depth)).map(|r| r.id.clone());
        let more = match &current.kind {
            RowKind::More { owner, count, last_pid, .. } => Some((owner.clone(), *count, *last_pid)),
            _ => None,
        };
        let session = match &current.kind {
            RowKind::Session { session, .. } => Some((*session).clone()),
            RowKind::Reclaim { item } => item.session.clone(),
            _ => None,
        };
        let colima_running = self.snap.as_ref().is_some_and(|s| s.colima.running);
        drop(choices);
        drop(rows);

        if let Some((owner, count, last_pid)) = more {
            if enter || input('l') {
                let n = self.pages.get(&owner).copied().unwrap_or(0) + 1;
                self.set_page(&owner, n);
                // 這一批就是最後一批：那一列會消失，游標移到最後一個列出的行程
                if count <= self.config.max_procs_per_group() {
                    self.cursor_id = Some(format!("proc:{last_pid}"));
                }
                return None;
            }
            if input('h') {
                self.set_page(&owner, 0);
                return None;
            }
            if input('x') {
                self.notice = Some("要先按 l 列出來，再選單一行程".into());
                return None;
            }
        }
        if enter && expandable {
            let open = !self.is_open(&current_id);
            self.set_open(&current_id, open);
            return None;
        }
        if input('l') {
            if expandable {
                self.set_open(&current_id, true);
            }
            return None;
        }
        if input('h') {
            if expandable && self.is_open(&current_id) {
                self.set_open(&current_id, false);
                return None;
            }
            // 子列：回到上層（前面最近一個比它淺的列）並收合。
            if depth == 0 {
                return None;
            }
            if let Some(parent) = parent {
                self.cursor_id = Some(parent.clone());
                self.set_open(&parent, false);
            }
            return None;
        }
        if input('x') {
            self.start_kill(&current_id);
            return None;
        }
        if input('c') {
            if !colima_running {
                self.notice = Some("colima 沒有在跑".into());
                return None;
            }
            self.mode = Mode::ConfirmColima;
            return None;
        }
        if input('s') {
            let Some(session) = session else {
                self.notice = Some("s 只用於 session".into());
                return None;
            };
            self.busy = Some("讀對話紀錄…".into());
            let title = session.label();
            return Some(Task::ReadTranscript { session: Box::new(session), title });
        }
        None
    }
}
