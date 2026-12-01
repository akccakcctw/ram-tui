// 預設門檻與規則。使用者在 ~/.config/ram-tui/config.json 寫的會疊上來（見 README）。

use std::path::PathBuf;

use regex::Regex;
use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct AppRule {
    /// 分組名稱
    pub name: String,
    /// 對 ps 的 comm（完整路徑）比對
    pub pattern: Regex,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// 一次要結束的行程超過這個數、或合計超過 big_kill_mb，要按大寫 Y 才送
    pub big_kill_procs: f64,
    pub big_kill_mb: f64,
    /// 每幾秒自動重量一次；0 是關掉
    pub refresh_seconds: f64,
    /// 跟開啟時相比，變化小於這個 MB 數不顯示
    pub delta_min_mb: f64,
    /// 讀 session 標題時只讀對話紀錄最後這麼多 bytes
    pub title_tail_bytes: f64,
    /// agent session（Claude Code、Codex、agy）閒置超過幾天算可釋放
    pub idle_session_days: f64,
    /// colima 在跑、存取紀錄超過幾小時沒動算可釋放
    pub colima_idle_hours: f64,
    /// 哪個 container 的 /var/log/nginx/*access*.log 代表「colima 有人在用」，比對 docker ps 的名稱。
    /// 沒有符合的 container 就不判定 colima。
    pub colima_access_container: Regex,
    /// 上層已不在（ppid = 1）時，哪些行程算孤兒。比對 comm 的完整路徑。
    /// pnpm、bun、yarn berry 這類獨立執行檔的包裝行程也算：dev server 常常是 `pnpm exec …` 帶起來的，留下來的是整棵樹。
    /// （npm、npx、yarn classic 是 node 腳本，comm 就是 node，上一條已經涵蓋。）
    pub orphan_match: Vec<Regex>,
    /// 命令列（args）符合這些就不算孤兒：某個 app 自己帶起來、刻意常駐的服務（ppid 也是 1）
    pub orphan_ignore: Vec<Regex>,
    /// 孤兒連同子孫小於這個 MB 數就不列（瀏覽器的 crashpad 之類），免得清單被雜訊淹掉
    pub orphan_min_mb: f64,
    /// 分組規則，依序比對，先中先贏。
    /// Claude Code、Codex、agy 不在這裡：它們看的是行程樹（自己或上層是 agent 本體），不是名字。
    /// 沒有任何規則命中時，用路徑裡的 .app 名稱分組；連 .app 都沒有就歸「其他」。
    pub app_rules: Vec<AppRule>,
    /// 合計小於這個 MB 數的分組併進「其他」，免得清單被幾十個小 app 撐長
    pub min_group_mb: f64,
    /// 展開一般分組時最多列幾個行程
    pub max_procs_per_group: f64,
    /// s 顯示最後幾則對話
    pub transcript_messages: f64,
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            big_kill_procs: 10.0,
            big_kill_mb: 1024.0,
            refresh_seconds: 10.0,
            delta_min_mb: 50.0,
            title_tail_bytes: 256.0 * 1024.0,
            idle_session_days: 3.0,
            colima_idle_hours: 6.0,
            colima_access_container: re("nginx"),
            orphan_match: vec![
                re(r"(^|/)node$"),
                re(r"(^|/)[Pp]ython[0-9.]*$"),
                re(r"(^|/)(pnpm|npm|npx|yarn|bun|bunx)$"),
                re(r"ms-playwright"),
                re(r"chrome-headless"),
            ],
            orphan_ignore: vec![re(r"/Applications/[^/]+\.app/")],
            orphan_min_mb: 20.0,
            app_rules: vec![
                AppRule {
                    name: "Docker VM".into(),
                    pattern: re(r"Virtualization\.VirtualMachine|(^|/)limactl$|(^|/)colima$"),
                },
                AppRule { name: "whisper-server".into(), pattern: re(r"(^|/)whisper-server$") },
            ],
            min_group_mb: 100.0,
            max_procs_per_group: 15.0,
            transcript_messages: 6.0,
        }
    }
}

/// 數字欄位：設定檔裡的名稱、是否要整數、最小值
const NUMBER_RULES: [(&str, bool, f64); 11] = [
    ("bigKillProcs", true, 1.0),
    ("bigKillMb", false, 0.0),
    ("refreshSeconds", false, 0.0),
    ("deltaMinMb", false, 0.0),
    ("titleTailBytes", true, 1024.0),
    ("idleSessionDays", false, 0.0),
    ("colimaIdleHours", false, 0.0),
    ("orphanMinMb", false, 0.0),
    ("minGroupMb", false, 0.0),
    ("maxProcsPerGroup", true, 1.0),
    ("transcriptMessages", true, 1.0),
];

impl Config {
    fn number_mut(&mut self, key: &str) -> &mut f64 {
        match key {
            "bigKillProcs" => &mut self.big_kill_procs,
            "bigKillMb" => &mut self.big_kill_mb,
            "refreshSeconds" => &mut self.refresh_seconds,
            "deltaMinMb" => &mut self.delta_min_mb,
            "titleTailBytes" => &mut self.title_tail_bytes,
            "idleSessionDays" => &mut self.idle_session_days,
            "colimaIdleHours" => &mut self.colima_idle_hours,
            "orphanMinMb" => &mut self.orphan_min_mb,
            "minGroupMb" => &mut self.min_group_mb,
            "maxProcsPerGroup" => &mut self.max_procs_per_group,
            "transcriptMessages" => &mut self.transcript_messages,
            _ => unreachable!("{key}"),
        }
    }

    pub fn max_procs_per_group(&self) -> usize {
        self.max_procs_per_group as usize
    }

    /// 載入使用者設定。錯誤訊息已經帶著路徑。
    pub fn load() -> Result<Config, String> {
        let explicit = std::env::var("RAM_TUI_CONFIG").ok().filter(|s| !s.is_empty());
        let path = config_path(explicit.as_deref(), std::env::var("XDG_CONFIG_HOME").ok().as_deref(), &home());
        let fail = |msg: String| format!("{}：{msg}", path.display());
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            // 預設位置沒有設定檔是常態；RAM_TUI_CONFIG 指到不存在的檔、讀不到、格式錯都要講出來
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && explicit.is_none() => return Ok(Config::default()),
            Err(e) => return Err(fail(e.to_string())),
        };
        let user: Value = serde_json::from_str(&text).map_err(|e| fail(e.to_string()))?;
        merge_config(&Config::default(), &user).map_err(fail)
    }
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// RAM_TUI_CONFIG 指定的檔，否則 $XDG_CONFIG_HOME/ram-tui/config.json，否則 ~/.config/ram-tui/config.json
pub fn config_path(explicit: Option<&str>, xdg: Option<&str>, home: &str) -> PathBuf {
    if let Some(p) = explicit.filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    let base = match xdg.filter(|s| !s.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(home).join(".config"),
    };
    base.join("ram-tui").join("config.json")
}

/// 把使用者設定疊到 base 上。regex 用字串寫。
/// orphanMatch、orphanIgnore、appRules 是加在預設之後（appRules 加在前面，因為先中先贏），不是取代。
/// 有錯直接回傳，訊息說出是哪個欄位：設定寫錯時默默用預設值，會讓人以為規則有生效。
pub fn merge_config(base: &Config, user: &Value) -> Result<Config, String> {
    let u: &Map<String, Value> = user.as_object().ok_or("設定檔最外層要是物件")?;
    let mut out = base.clone();
    let known = |k: &str| {
        NUMBER_RULES.iter().any(|(n, _, _)| *n == k) || ["colimaAccessContainer", "orphanMatch", "orphanIgnore", "appRules"].contains(&k)
    };
    if let Some(k) = u.keys().find(|k| !known(k)) {
        return Err(format!("不認得的欄位 {k}"));
    }

    for (key, int, min) in NUMBER_RULES {
        let Some(v) = u.get(key) else { continue };
        let n = v.as_f64().filter(|n| n.is_finite() && *n >= min && (!int || n.fract() == 0.0));
        let Some(n) = n else {
            return Err(format!("{key} 要是 {min} 以上的{}", if int { "整數" } else { "數字" }));
        };
        // 0 是關掉自動刷新；開著的話至少 1 秒，免得 top 一直跑
        if key == "refreshSeconds" && n > 0.0 && n < 1.0 {
            return Err("refreshSeconds 要是 0（關掉）或 1 以上".into());
        }
        *out.number_mut(key) = n;
    }
    if let Some(v) = u.get("colimaAccessContainer") {
        out.colima_access_container = to_regex(v, "colimaAccessContainer")?;
    }
    if let Some(v) = u.get("orphanMatch") {
        out.orphan_match.extend(to_regexes(v, "orphanMatch")?);
    }
    if let Some(v) = u.get("orphanIgnore") {
        out.orphan_ignore.extend(to_regexes(v, "orphanIgnore")?);
    }
    if let Some(v) = u.get("appRules") {
        let list = v.as_array().ok_or("appRules 要是陣列")?;
        let mut rules = Vec::with_capacity(list.len() + base.app_rules.len());
        for (i, r) in list.iter().enumerate() {
            let name = r.get("name").and_then(Value::as_str).filter(|s| !s.is_empty());
            let Some(name) = name else { return Err(format!("appRules[{i}].name 要是字串")) };
            let pattern = to_regex(r.get("match").unwrap_or(&Value::Null), &format!("appRules[{i}].match"))?;
            rules.push(AppRule { name: name.to_string(), pattern });
        }
        rules.extend(base.app_rules.iter().cloned());
        out.app_rules = rules;
    }
    Ok(out)
}

fn to_regex(v: &Value, field: &str) -> Result<Regex, String> {
    let s = v.as_str().ok_or_else(|| format!("{field} 要是 regex 字串"))?;
    Regex::new(s).map_err(|_| format!("{field} 不是合法的 regex：{s}"))
}

fn to_regexes(v: &Value, field: &str) -> Result<Vec<Regex>, String> {
    let list = v.as_array().ok_or_else(|| format!("{field} 要是 regex 字串的陣列"))?;
    list.iter().enumerate().map(|(i, s)| to_regex(s, &format!("{field}[{i}]"))).collect()
}
