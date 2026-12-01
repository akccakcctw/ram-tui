// 把 App 的狀態畫出來。欄寬、顏色、截斷方式跟 Ink 版一樣。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::format::{fmt_clock, fmt_mem, truncate};
use crate::guard::{KillPlan, skip_reasons};
use crate::transcript::USER;
use crate::ui::app::{App, Mode};
use crate::ui::bar::{PCT_W, bar_of, bar_width, delta_label, pct_of};
use crate::ui::help::help_text;
use crate::ui::rows::{RowKind, Tone, describe};

const NAME_W: usize = 44;
const MEM_W: usize = 10;
const DELTA_W: usize = 12;
pub const BAR_COLOR: Color = Color::Cyan;

pub const KEYS_HINT: &str = "hjkl 移動／展開  x 結束  s 對話  c 停 colima  r 刷新  ? 說明  q 離開";

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

/// 超過 width 格就截斷，最後一格換成 …（全形字佔兩格）
pub fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        // 整串量：emoji 加 VS16（❤️）單字加總是 1 格，整串算是 2 格
        if out.width() > width - 1 {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

fn pad_right(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width())))
}

fn pad_left(text: &str, width: usize) -> String {
    format!("{}{text}", " ".repeat(width.saturating_sub(text.width())))
}

pub fn draw(app: &App, f: &mut Frame) {
    let area = f.area();
    let Some(snap) = &app.snap else {
        let msg = app.busy.clone().or_else(|| app.notice.clone()).unwrap_or_default();
        f.render_widget(Paragraph::new(msg), area);
        return;
    };

    match &app.mode {
        Mode::Help => {
            f.render_widget(Paragraph::new(help_text(&app.config)).wrap(Wrap { trim: false }), area);
            return;
        }
        Mode::Transcript { title, content } => {
            let mut lines = vec![Line::from(vec![Span::from(title.clone()).bold(), Span::styled("　任意鍵返回", dim())])];
            match content {
                Err(msg) => lines.extend(Text::from(msg.clone()).lines.into_iter().map(|l| l.yellow())),
                Ok(messages) => {
                    for m in messages {
                        lines.push(Line::default());
                        let color = if m.role == USER { Color::Cyan } else { Color::Green };
                        lines.push(Line::styled(format!("{}　{}", m.role, m.at), color));
                        lines.extend(Text::from(truncate(&m.text, 600)).lines);
                    }
                }
            }
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
            return;
        }
        _ => {}
    }

    // 篩選中畫篩過的那份；標頭的總量照舊是整台機器的
    let shown = app.displayed().unwrap_or(snap);
    let cols = area.width as usize;
    let rows_total = area.height as usize;
    let rows = app.rows();
    let choices: Vec<_> = rows.iter().filter(|r| r.selectable()).collect();
    let current_id = app.current_id();
    let current = choices.iter().find(|r| Some(&r.id) == current_id.as_ref());

    let boxed = confirm_box(app);
    let box_h = boxed.as_ref().map_or(0, |(lines, _)| lines.len() + 2);
    // 標頭 1 行、底部 2 行，確認框開著時再讓出它的高度
    let list_h = app.height().min(rows_total.saturating_sub(3 + box_h)).max(1);

    // 游標保持在可視範圍內。
    let cursor_row = current.and_then(|c| rows.iter().position(|r| r.id == c.id)).unwrap_or(0);
    let start = cursor_row.saturating_sub(list_h / 2).min(rows.len().saturating_sub(list_h));
    let visible = &rows[start..rows.len().min(start + list_h)];

    let bar_w = bar_width(cols);
    // 終端太窄時縮名稱欄，其他欄照舊
    let name_w = NAME_W.min(cols.saturating_sub(1 + MEM_W + 1 + DELTA_W + bar_w + PCT_W + 2)).max(8);
    let used = 1 + name_w + MEM_W + 1 + DELTA_W + bar_w + PCT_W + 2;
    let extra_w = cols.saturating_sub(used);
    // 全畫面共用一個比例尺：最大的分組佔滿長條欄。
    let scale_max = shown.groups.first().map_or(0.0, |g| g.mem);

    let mut lines: Vec<Line> = Vec::new();
    let mut header = vec![Span::from(fmt_mem(snap.total)).bold()];
    if let Some(swap) = &snap.swap {
        header.push(Span::from(format!("   swap {swap}")));
    }
    header.push(Span::from("   "));
    if let Some(b) = &app.baseline {
        header.push(Span::styled(format!("{} → ", &fmt_clock(b.at)[..5]), dim()));
    }
    header.push(Span::styled(fmt_clock(snap.at), dim()));
    lines.push(Line::from(header));

    for row in visible {
        let Some(d) = describe(row) else {
            lines.push(Line::from(" "));
            continue;
        };
        let selected = Some(&row.id) == current_id.as_ref();
        let mut name_style = match (&row.kind, d.tone) {
            (RowKind::Reclaim { item }, _) => Style::new().fg(if item.advisory { Color::Yellow } else { Color::Red }),
            (_, Tone::Warn) => Style::new().fg(Color::Yellow),
            (_, Tone::Dim) => dim(),
            _ => Style::new(),
        };
        if selected {
            name_style = name_style.add_modifier(Modifier::REVERSED);
        }
        let delta = match (&row.kind, &app.baseline) {
            (RowKind::Proc { .. } | RowKind::More { .. }, _) | (_, None) => String::new(),
            // 篩選中分組與 session 的用量只算命中的行程，跟整組的基準比沒有意義
            (RowKind::Group { .. } | RowKind::Session { .. }, _) if app.matches().is_some() => String::new(),
            (_, Some(b)) => delta_label(&row.id, d.mem, &b.mem, app.config.delta_min_mb),
        };
        let delta_color = if delta.starts_with('↑') || delta == "新" { Color::Red } else { Color::Green };
        let name = fit(&d.name, name_w);
        let mut spans = vec![
            if selected { Span::from("›").reversed() } else { Span::from(" ") },
            Span::styled(name.clone(), name_style),
            Span::from(" ".repeat(name_w.saturating_sub(name.width()))),
            Span::from(pad_left(&fmt_mem(d.mem), MEM_W)),
            Span::from(" "),
            Span::styled(pad_right(&delta, DELTA_W), Style::new().fg(delta_color)),
        ];
        if bar_w > 0 {
            spans.push(Span::styled(pad_right(&bar_of(d.mem, scale_max, bar_w), bar_w), Style::new().fg(BAR_COLOR)));
        }
        spans.push(Span::from(pad_left(&pct_of(d.mem, snap.total), PCT_W)));
        spans.push(Span::from("  "));
        spans.push(Span::styled(fit(&d.extra, extra_w), dim()));
        lines.push(Line::from(spans));
    }

    if rows.is_empty() && app.matches().is_some() {
        lines.push(Line::styled(" 沒有符合的行程", dim()));
    }

    let list_area = Rect { height: (lines.len() as u16).min(area.height), ..area };
    f.render_widget(Paragraph::new(lines), list_area);
    let mut y = list_area.y + list_area.height;

    if let Some((box_lines, _)) = boxed {
        let h = (box_lines.len() as u16 + 2).min(area.height.saturating_sub(y - area.y));
        let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(Color::Red));
        let rect = Rect { x: area.x, y, width: area.width, height: h };
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let padded = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
        f.render_widget(Paragraph::new(box_lines), padded);
        y += h;
    }

    let status = app.busy.clone().or_else(|| app.notice.clone()).unwrap_or_else(|| " ".into());
    let bottom = Rect { x: area.x, y, width: area.width, height: 2.min(area.height.saturating_sub(y - area.y)) };
    f.render_widget(Paragraph::new(vec![Line::styled(status, Color::Yellow), search_line(app)]), bottom);
}

/// 最底下一行：篩選或輸入關鍵字時是「/關鍵字  命中數 · 合計」，平常是按鍵提示
fn search_line(app: &App) -> Line<'static> {
    if !app.typing && app.matches().is_none() {
        return Line::styled(KEYS_HINT, dim());
    }
    let mut spans = vec![Span::from(format!("/{}", app.query))];
    if app.typing {
        spans.push(Span::from(" ").reversed());
    }
    if let Some(m) = app.matches() {
        spans.push(Span::styled(format!("  {} · {}", m.procs, fmt_mem(m.mem)), dim()));
    }
    Line::from(spans)
}

fn confirm_box(app: &App) -> Option<(Vec<Line<'static>>, ())> {
    match &app.mode {
        Mode::ConfirmKill { title, plan, strong, hint } => Some((kill_lines(title, plan, *strong, hint.as_deref()), ())),
        Mode::ConfirmColima => Some((vec![Line::from(vec!["colima stop？".into(), "y".bold(), " 確定，其他鍵取消".into()])], ())),
        _ => None,
    }
}

fn kill_lines(title: &str, plan: &KillPlan, strong: bool, hint: Option<&str>) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        "結束 ".into(),
        Span::from(title.to_string()).bold(),
        format!("　{} 個行程 · {}", plan.targets.len(), fmt_mem(plan.mem)).into(),
    ])];
    let shown = &plan.targets[..plan.targets.len().min(8)];
    for p in shown {
        lines.push(Line::styled(format!("  {}　{}　{}", p.pid, fmt_mem(p.mem), p.comm), dim()));
    }
    if plan.targets.len() > shown.len() {
        lines.push(Line::styled(format!("  … +{}", plan.targets.len() - shown.len()), dim()));
    }
    if !plan.skipped.is_empty() {
        lines.push(Line::styled(format!("略過 {} 個：{}", plan.skipped.len(), skip_reasons(&plan.skipped).join("、")), dim()));
    }
    lines.push(if strong {
        Line::from(vec!["大範圍：".red(), "Y".red().bold(), " 確定，其他鍵取消".red()])
    } else {
        Line::from(vec!["y".bold(), " 確定，其他鍵取消".into()])
    });
    if let Some(h) = hint {
        lines.push(Line::styled(h.to_string(), Color::Yellow));
    }
    lines
}
