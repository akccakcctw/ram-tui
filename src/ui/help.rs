// 按 ? 的說明畫面。

use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};

use crate::config::Config;

const KEY_W: usize = 15;

/// 用量怎麼算，兩個平台不同
#[cfg(target_os = "macos")]
const USAGE: &str = "用量是 top 的 footprint（含壓縮與 swap），不是 RSS。";
#[cfg(not(target_os = "macos"))]
const USAGE: &str = "用量是 /proc 的 PSS＋SwapPss（共享的頁依共用的行程數分攤，含 swap），不是 RSS。";

const KEYS: [(&str, &str); 16] = [
    ("k j  ↑ ↓", "上下移動（hjkl 同 vim）"),
    ("l  h", "展開／收合；在子列上按 h 回到上層並收合"),
    ("gg  G", "跳到第一列／最後一列"),
    ("Ctrl-d Ctrl-u", "往下／往上半頁"),
    ("PgUp PgDn", "一次移動 10 列"),
    ("enter", "展開／收合分組或 session"),
    ("… 另外 N 個", "那一列按 l／enter 多列一批，h 收回"),
    ("/", "搜尋：comm、命令列、session 標題與 cwd，邊打邊篩；分組與 session 的用量只算命中的行程"),
    ("n  N", "跳到下一個／上一個命中的行程"),
    ("esc", "清除搜尋（輸入中按是取消）；enter 結束輸入、保留篩選"),
    ("x", "結束選中那一列（整棵行程樹），先列出會結束哪些，按 y 才送 SIGTERM"),
    ("s", "看 agent session 最後幾則對話，判斷能不能關"),
    ("c", "colima stop（同樣要按 y）"),
    ("r", "刷新：重新量一次，並把變化量的基準換成這一次"),
    ("?", "這個說明"),
    ("q", "離開"),
];

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

pub fn help_text(c: &Config) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec!["說明".bold(), Span::styled("　任意鍵返回", dim())])];

    lines.push(Line::default());
    lines.push(Line::from("按鍵".bold()));
    for (k, what) in KEYS {
        let pad = KEY_W.saturating_sub(unicode_width::UnicodeWidthStr::width(k));
        lines.push(Line::from(vec![Span::styled(format!("{k}{}", " ".repeat(pad)), Color::Cyan), Span::from(what)]));
    }
    lines.push(Line::styled(
        format!(
            "一次結束超過 {} 個行程或 {} GB 時要按大寫 Y。不會碰別的使用者的行程、ram-tui 自己和它的上層。",
            c.big_kill_procs,
            c.big_kill_mb / 1024.0
        ),
        dim(),
    ));

    lines.push(Line::default());
    lines.push(Line::from("可以釋放的（最上面）".bold()));
    lines.push(Line::from(vec![
        "紅色".red(),
        format!(
            "：閒置超過 {} 天的 agent session、上層已經不在的孤兒行程、超過 {} 小時沒人存取的 colima。",
            c.idle_session_days, c.colima_idle_hours
        )
        .into(),
    ]));
    lines.push(Line::from(vec!["黃色".yellow(), "：只是提醒，工具判斷不了能不能關（例如 whisper-server）。".into()]));

    lines.push(Line::default());
    lines.push(Line::from("變化量與基準".bold()));
    lines.push(Line::from(vec![
        "每一列旁邊是跟基準相比的變化：".into(),
        "↑".red(),
        " 長了、".into(),
        "↓".green(),
        " 少了、".into(),
        "新".red(),
        format!(" 是基準之後才出現的。小於 {} MB 不顯示。", c.delta_min_mb).into(),
    ]));
    lines.push(Line::from("標頭的「11:15 → 11:20:19」是「基準 → 這次量測」。基準是打開時那一次，按 r 換成當下。"));
    let auto = if c.refresh_seconds > 0.0 { format!("每 {} 秒自動刷新", c.refresh_seconds) } else { "自動刷新已關閉".into() };
    lines.push(Line::from(format!("{auto}，確認框、對話或這個說明開著時暫停。")));

    lines.push(Line::default());
    lines.push(Line::from("分組與用量".bold()));
    lines.push(Line::from(format!("{USAGE}長條全畫面共用一個比例尺，最大的分組佔滿。")));
    lines.push(Line::from("Claude Code、Codex、Antigravity 依 session 分組並顯示對話標題，MCP、背景 session、MCP 開的瀏覽器算在 session 身上。"));
    lines.push(Line::from("Codex app-server 同時服務 VS Code 擴充與 codex app，不列進可以釋放的。"));
    lines.push(Line::from("Codex、agy 靠工作目錄對應對話：同一個目錄開了好幾個、或還沒對話時對不到，不判定閒置。"));
    lines.push(Line::from(format!("小於 {} MB 的分組併進「其他」，要展開後才能選單一行程結束。", c.min_group_mb)));
    lines
}
