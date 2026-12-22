// 讀 agent session 的對話紀錄，取最後幾則使用者與 agent 的文字。

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// 「你」、「Claude」或「Codex」
    pub role: &'static str,
    pub at: String,
    pub text: String,
}

pub const USER: &str = "你";
pub const CLAUDE: &str = "Claude";
pub const CODEX: &str = "Codex";

/// ISO 時間取到分鐘：`2026-11-02T06:15:30.000Z` → `2026-11-02 06:15`
fn minute(ts: &str) -> String {
    ts.chars().take(16).collect::<String>().replacen('T', " ", 1)
}

/// ~/.claude/projects/{cwd 的 / 與 . 換成 -}/{sessionId}.jsonl
pub fn transcript_path(home: &str, cwd: &str, session_id: &str) -> PathBuf {
    let dir: String = cwd.chars().map(|c| if c == '/' || c == '.' { '-' } else { c }).collect();
    Path::new(home).join(".claude").join("projects").join(dir).join(format!("{session_id}.jsonl"))
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// jsonl 文字 → 最後 n 則訊息。讀不懂的行略過。
pub fn last_messages(jsonl: &str, n: usize) -> Vec<Message> {
    let mut out = Vec::new();
    for line in jsonl.split('\n') {
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        let role = match o.get("type").and_then(Value::as_str) {
            Some("user") => USER,
            Some("assistant") => CLAUDE,
            _ => continue,
        };
        // isMeta 是工具注入的（skill 內文、fork 通知…），type 是 user 但不是人打的字。
        if truthy(o.get("isMeta")) {
            continue;
        }
        let text = text_of(o.get("message").and_then(|m| m.get("content"))).trim().to_string();
        // 工具結果、系統注入（<system-reminder> 之類）不是人寫的話。
        if text.is_empty() || text.starts_with('<') {
            continue;
        }
        let at = minute(o.get("timestamp").and_then(Value::as_str).unwrap_or(""));
        out.push(Message { role, at, text });
    }
    let skip = out.len().saturating_sub(n);
    out.split_off(skip)
}

/// Codex 的 rollout jsonl → 最後 n 則。每行 `{timestamp, type, payload}`，只看 response_item 裡的 message。
/// developer 是系統指示，不顯示；user 訊息以 `<` 或 `# AGENTS.md` 開頭的是注入的（AGENTS.md、環境資訊），不是人打的字。
pub fn codex_messages(jsonl: &str, n: usize) -> Vec<Message> {
    let mut out = Vec::new();
    for line in jsonl.split('\n') {
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        if o.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        let Some(payload) = o.get("payload").filter(|p| p.get("type").and_then(Value::as_str) == Some("message")) else { continue };
        let role = match payload.get("role").and_then(Value::as_str) {
            Some("user") => USER,
            Some("assistant") => CODEX,
            _ => continue,
        };
        let text = payload
            .get("content")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter(|c| matches!(c.get("type").and_then(Value::as_str), Some("input_text" | "output_text")))
                    .filter_map(|c| c.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
            .trim()
            .to_string();
        if text.is_empty() || (role == USER && (text.starts_with('<') || text.starts_with("# AGENTS.md"))) {
            continue;
        }
        let at = minute(o.get("timestamp").and_then(Value::as_str).unwrap_or(""));
        out.push(Message { role, at, text });
    }
    let skip = out.len().saturating_sub(n);
    out.split_off(skip)
}

/// agy 的 history.jsonl → 這個 conversation 最後 n 則使用者輸入。
/// 它只記使用者打的字（`{display, timestamp(ms), conversationId, type?}`）；slash command 不是對話，略過。
/// agy 的回覆在 protobuf 裡，不解析，也不拿別的東西假裝成回覆。
pub fn agy_messages(jsonl: &str, conversation_id: &str, n: usize) -> Vec<Message> {
    let mut out = Vec::new();
    for line in jsonl.split('\n') {
        if !line.contains(conversation_id) {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        if o.get("conversationId").and_then(Value::as_str) != Some(conversation_id) || o.get("type").and_then(Value::as_str) == Some("slash_command") {
            continue;
        }
        let text = o.get("display").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if text.is_empty() {
            continue;
        }
        let at = o.get("timestamp").and_then(Value::as_i64).map(|ms| minute(&crate::format::iso_utc(ms))).unwrap_or_default();
        out.push(Message { role: USER, at, text });
    }
    let skip = out.len().saturating_sub(n);
    out.split_off(skip)
}

/// session 在做什麼：最新的 ai-title；沒有就用最後一則使用者寫的話（截短）；都沒有回 None。
/// jsonl 通常是 read_tail 讀回來的尾巴。
pub fn session_title(jsonl: &str, max_len: usize) -> Option<String> {
    let mut title = None;
    for line in jsonl.split('\n') {
        if !line.contains("\"ai-title\"") {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(line) else { continue };
        if o.get("type").and_then(Value::as_str) != Some("ai-title") {
            continue;
        }
        if let Some(t) = o.get("aiTitle").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) {
            title = Some(t.to_string());
        }
    }
    if title.is_some() {
        return title;
    }
    let last_user = last_messages(jsonl, usize::MAX).into_iter().rev().find(|m| m.role == USER)?;
    // text 已經去掉頭尾空白，所以這等於把連續空白換成一個空格
    let one_line = last_user.text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(crate::format::truncate(&one_line, max_len))
}

/// 只開一般檔案，回傳檔案與大小。O_NONBLOCK：FIFO 沒有人寫時，一般的 open 會一直等
fn open_regular(path: &Path) -> Option<(File, u64)> {
    let f = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    let m = f.metadata().ok()?;
    m.is_file().then_some((f, m.len()))
}

/// 讀整個小檔。不是一般檔案、超過 max bytes、不是 UTF-8 都回 None。
pub fn read_small(path: &Path, max: u64) -> Option<String> {
    let (f, _) = open_regular(path)?;
    let mut text = String::new();
    f.take(max + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= max).then_some(text)
}

/// 紀錄可能有幾十 MB，只讀尾巴。找不到檔案、不是一般檔案回 None。
pub fn read_tail(path: &Path, bytes: u64) -> Option<String> {
    let (mut f, size) = open_regular(path)?;
    let start = size.saturating_sub(bytes);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((size - start) as usize);
    // 讀的時候檔案可能還在長，只讀到剛才量的大小
    f.take(size - start).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    // 從中間切開的第一行不完整，丟掉。
    if start > 0 {
        return Some(match text.find('\n') {
            Some(i) => text[i + 1..].to_string(),
            None => text,
        });
    }
    Some(text)
}

pub const DEFAULT_TAIL_BYTES: u64 = 4 * 1024 * 1024;
