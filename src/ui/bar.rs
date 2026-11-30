// 用量長條、百分比、跟基準相比的變化量。純函式。

use std::collections::HashMap;

use crate::format::{fmt_mem, js_round};
use crate::types::Snapshot;

const PARTIAL: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

/// mem 佔 max 的比例畫成 width 個字元寬的長條；0 是空字串，大於 0 至少一格 ▏。1/8 字元精度
pub fn bar_of(mem: f64, max: f64, width: usize) -> String {
    if width == 0 || mem <= 0.0 || max <= 0.0 {
        return String::new();
    }
    let eighths = ((width * 8) as f64).min(js_round(mem / max * width as f64 * 8.0).max(1.0)) as usize;
    format!("{}{}", "█".repeat(eighths / 8), PARTIAL[eighths % 8])
}

/// 百分比欄寬：「100%」4 格，加兩格間距
pub const PCT_W: usize = 6;

/// mem 佔 total 的百分比，取整數；大於 0 而四捨五入是 0 的寫 <1%
pub fn pct_of(mem: f64, total: f64) -> String {
    if total <= 0.0 || mem <= 0.0 {
        return "0%".into();
    }
    let p = js_round(mem * 100.0 / total);
    if p == 0.0 { "<1%".into() } else { format!("{p}%") }
}

/// 名稱、用量、變化量、百分比之外剩下的寬度，再留 24 欄給最後的說明
const FIXED: usize = 1 + 44 + 11 + 12 + 2 + PCT_W;
const MIN_EXTRA: usize = 24;

/// 長條欄寬：終端少於 80 欄不畫，其餘介於 10 到 30
pub fn bar_width(columns: usize) -> usize {
    if columns < 80 {
        return 0;
    }
    columns.saturating_sub(FIXED + MIN_EXTRA).clamp(10, 30)
}

/// 列 id → MB。id 跟 rows 用的一樣，所以展開、游標、變化量對得上同一列。
pub fn baseline_of(snap: &Snapshot) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for g in &snap.groups {
        out.insert(format!("group:{}", g.name), g.mem);
        for s in g.sessions.iter().flatten() {
            out.insert(format!("session:{}", s.root_pid), s.mem);
        }
    }
    for r in &snap.reclaimable {
        out.insert(format!("reclaim:{}", r.id), r.mem);
    }
    out
}

/// "↑ 280 MB"、"↓ 1.20 GB"、"新"；變化小於門檻回空字串
pub fn delta_label(id: &str, mem: f64, baseline: &HashMap<String, f64>, min_mb: f64) -> String {
    let Some(before) = baseline.get(id) else { return "新".into() };
    let delta = mem - before;
    if delta.abs() < min_mb {
        return String::new();
    }
    format!("{} {}", if delta > 0.0 { '↑' } else { '↓' }, fmt_mem(delta.abs()))
}
