// 畫面與 JSON 共用的格式化。數字的進位跟 JS 一樣，輸出才能跟舊版逐字相同。

/// JS 的 Math.round：.5 一律往上
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// JS 的 Number.prototype.toFixed。
/// Rust 的 `{:.2}` 碰到剛好在中間的值會進到偶數（1.125 → 1.12），JS 是取大的那個（1.13）。
pub fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        // 跟 JS 一樣：NaN、Infinity、-Infinity
        return if x.is_nan() { "NaN".into() } else if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let normal = format!("{x:.digits$}");
    // 二進位浮點數的十進位展開是有限的；多印 60 位足以看出是不是剛好 5000…
    let exact = format!("{:.*}", digits + 60, x.abs());
    let tail = &exact[exact.len() - 60..];
    let is_tie = tail.starts_with('5') && tail[1..].bytes().all(|b| b == b'0');
    if !is_tie {
        return normal;
    }
    let step = 10f64.powi(-(digits as i32));
    let truncated = &exact[..exact.len() - 60];
    let base: f64 = truncated.trim_end_matches('.').parse().unwrap_or(0.0);
    let up = if x < 0.0 { -(base + step) } else { base + step };
    format!("{up:.digits$}")
}

pub fn fmt_mem(mb: f64) -> String {
    if mb >= 1024.0 {
        format!("{} GB", to_fixed(mb / 1024.0, 2))
    } else {
        format!("{} MB", js_round(mb))
    }
}

/// 只留最大的單位：5 天、3 時、12 分
pub fn fmt_age_short(sec: f64) -> String {
    if sec >= 86400.0 {
        format!("{} 天", (sec / 86400.0).floor())
    } else if sec >= 3600.0 {
        format!("{} 時", (sec / 3600.0).floor())
    } else {
        format!("{} 分", (sec / 60.0).floor())
    }
}

/// 24 小時制 HH:MM:SS，本地時間
pub fn fmt_clock(ms: i64) -> String {
    let Ok(ts) = jiff::Timestamp::from_millisecond(ms) else {
        return "--:--:--".into();
    };
    ts.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string()
}

/// JS 的 Date.prototype.toISOString
pub fn iso_utc(ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(ms) {
        Ok(ts) => ts.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        Err(_) => String::new(),
    }
}

pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn short_path_with(path: &str, home: &str) -> String {
    if !home.is_empty() && path.starts_with(home) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

pub fn short_path(path: &str) -> String {
    short_path_with(path, &std::env::var("HOME").unwrap_or_default())
}

/// 超過 max 個字就截斷，最後一個字換成 …
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let kept: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{kept}…")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_fixed_matches_js() {
        assert_eq!(to_fixed(1.125, 2), "1.13");
        assert_eq!(to_fixed(0.125, 2), "0.13");
        assert_eq!(to_fixed(0.375, 2), "0.38");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(10.0 / 3.0, 2), "3.33");
        assert_eq!(to_fixed(3.0, 1), "3.0");
        assert_eq!(to_fixed(0.0, 2), "0.00");
        assert_eq!(to_fixed(f64::NAN, 1), "NaN");
        assert_eq!(to_fixed(f64::INFINITY, 2), "Infinity");
    }

    #[test]
    fn iso() {
        assert_eq!(iso_utc(1_793_836_800_000), "2026-11-05T00:00:00.000Z");
        assert_eq!(iso_utc(1_793_836_800_123), "2026-11-05T00:00:00.123Z");
    }

    #[test]
    fn truncate_counts_chars() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abcd", 4), "abcd");
        assert_eq!(truncate("中文標題很長", 4), "中文標…");
    }
}
