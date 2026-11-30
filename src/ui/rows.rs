// 把 snapshot 攤平成畫面上一列一列（依目前的展開狀態）。純函式。

use std::collections::{HashMap, HashSet};

use crate::format::{basename, fmt_age_short, short_path};
use crate::model::CLAUDE_GROUP;
use crate::types::{ClaudeSession, Group, Proc, Reclaimable, Snapshot};

#[derive(Debug, Clone)]
pub enum RowKind<'a> {
    Spacer,
    Group { group: &'a Group, expanded: bool },
    Session { session: &'a ClaudeSession, expanded: bool },
    Proc { proc_: &'a Proc, depth: u8 },
    Reclaim { item: &'a Reclaimable },
    /// 超過上限沒列出的行程，收成一列。owner 是它所屬的分組或 session，last_pid 是全部列出時的最後一個
    More { depth: u8, owner: String, count: usize, mem: f64, last_pid: i64 },
}

#[derive(Debug, Clone)]
pub struct Row<'a> {
    pub id: String,
    pub kind: RowKind<'a>,
}

impl Row<'_> {
    pub fn selectable(&self) -> bool {
        !matches!(self.kind, RowKind::Spacer)
    }

    pub fn depth(&self) -> Option<u8> {
        match &self.kind {
            RowKind::Spacer => None,
            RowKind::Group { .. } | RowKind::Reclaim { .. } => Some(0),
            RowKind::Session { .. } => Some(1),
            RowKind::Proc { depth, .. } | RowKind::More { depth, .. } => Some(*depth),
        }
    }

    pub fn expandable(&self) -> bool {
        matches!(self.kind, RowKind::Group { .. } | RowKind::Session { .. })
    }
}

/// 每個分組或 session 多列出了幾批（第一批不算）。沒有記錄就是 0
pub type Pages = HashMap<String, usize>;

/// 列出 (1＋多列的批數) × max 個，其餘收成一列「… 另外 N 個」
fn push_procs<'a>(rows: &mut Vec<Row<'a>>, procs: Vec<&'a Proc>, depth: u8, owner: &str, pages: &Pages, max: usize) {
    let shown = procs.len().min(max * (1 + pages.get(owner).copied().unwrap_or(0)));
    for p in &procs[..shown] {
        rows.push(Row { id: format!("proc:{}", p.pid), kind: RowKind::Proc { proc_: p, depth } });
    }
    let rest = &procs[shown..];
    if let Some(last) = rest.last() {
        rows.push(Row {
            id: format!("more:{owner}"),
            kind: RowKind::More {
                depth,
                owner: owner.to_string(),
                count: rest.len(),
                mem: rest.iter().fold(0.0, |a, p| a + p.mem),
                last_pid: last.pid,
            },
        });
    }
}

pub fn build_rows<'a>(snap: &'a Snapshot, expanded: &HashSet<String>, pages: &Pages, max_procs: usize) -> Vec<Row<'a>> {
    // 可以釋放的放最上面，跟分組之間隔一行空白；版面自己說明分段，不加標題。
    let mut rows: Vec<Row<'a>> =
        snap.reclaimable.iter().map(|item| Row { id: format!("reclaim:{}", item.id), kind: RowKind::Reclaim { item } }).collect();
    if !rows.is_empty() {
        rows.push(Row { id: "spacer".into(), kind: RowKind::Spacer });
    }
    for group in &snap.groups {
        let id = format!("group:{}", group.name);
        let open = expanded.contains(&id);
        rows.push(Row { id: id.clone(), kind: RowKind::Group { group, expanded: open } });
        if !open {
            continue;
        }
        match (&group.sessions, group.name == CLAUDE_GROUP) {
            (Some(sessions), true) => {
                for session in sessions {
                    let sid = format!("session:{}", session.root_pid);
                    let s_open = expanded.contains(&sid);
                    rows.push(Row { id: sid.clone(), kind: RowKind::Session { session, expanded: s_open } });
                    if !s_open {
                        continue;
                    }
                    let mut procs: Vec<&Proc> = session.pids.iter().filter_map(|pid| snap.procs.get(*pid)).collect();
                    procs.sort_by(|a, b| b.mem.total_cmp(&a.mem));
                    push_procs(&mut rows, procs, 2, &sid, pages, max_procs);
                }
            }
            _ => push_procs(&mut rows, group.procs.iter().collect(), 1, &id, pages, max_procs),
        }
    }
    rows
}

/// dim／warn：session 狀態用顏色說，不寫成字（閒置淡色、等回覆黃色、執行中正常色）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Dim,
    Warn,
}

/// 一列的三欄：名稱、用量、補充說明
#[derive(Debug, Clone, PartialEq)]
pub struct Described {
    pub name: String,
    pub mem: f64,
    pub extra: String,
    pub tone: Tone,
}

/// spacer 回 None
pub fn describe(row: &Row) -> Option<Described> {
    let indent = |depth: u8| "  ".repeat(depth as usize);
    Some(match &row.kind {
        RowKind::Spacer => return None,
        RowKind::Group { group, expanded } => Described {
            name: format!("{} {}", if *expanded { '▾' } else { '▸' }, group.name),
            mem: group.mem,
            extra: String::new(), // 佔比由長條表達
            tone: Tone::Normal,
        },
        RowKind::Session { session: s, expanded } => Described {
            name: format!("  {} {}", if *expanded { '▾' } else { '▸' }, s.label()),
            mem: s.mem,
            extra: fmt_age_short(s.etime_sec as f64),
            tone: match s.status.as_str() {
                "busy" => Tone::Normal,
                "waiting" => Tone::Warn,
                _ => Tone::Dim,
            },
        },
        RowKind::Proc { proc_: p, depth } => Described {
            name: format!("{}  {}", indent(*depth), basename(&p.comm)),
            mem: p.mem,
            extra: format!(
                "{}  {}  {}",
                fmt_age_short(p.etime_sec as f64),
                p.pid,
                short_path(if p.args.is_empty() { &p.comm } else { &p.args })
            ),
            tone: Tone::Normal,
        },
        RowKind::More { depth, count, mem, .. } => {
            Described { name: format!("{}  … 另外 {count} 個", indent(*depth)), mem: *mem, extra: String::new(), tone: Tone::Dim }
        }
        RowKind::Reclaim { item } => Described {
            name: format!("{} {}", if item.advisory { '?' } else { '●' }, item.title),
            mem: item.mem,
            extra: item.reason.clone(),
            tone: Tone::Normal,
        },
    })
}
