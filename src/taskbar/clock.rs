//! The bar clock: its text and when to redraw it next.

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{DATE_LONGDATE, DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetTimeFormatEx, GetUserDefaultLocaleName, TIME_FORMAT_FLAGS, TIME_NOSECONDS, TIME_NOTIMEMARKER};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{PCWSTR, w};

use crate::config::ClockDate;

const MINUTE_MS: u32 = 60_000;

/// Milliseconds from `sec:ms` past the minute to the next minute (1..=60000).
pub fn ms_to_next_minute(sec: u16, ms: u16) -> u32 {
    let into = u32::from(sec.min(59)) * 1_000 + u32::from(ms.min(999));
    MINUTE_MS - into
}

/// Milliseconds until the clock next changes.
pub fn delay_now() -> u32 {
    let t = unsafe { GetLocalTime() };
    ms_to_next_minute(t.wSecond, t.wMilliseconds)
}

/// Milliseconds until the next whole second (1..=1000).
pub fn ms_to_next_second(ms: u16) -> u32 {
    1_000 - u32::from(ms.min(999))
}

/// Milliseconds until the clock next changes, to the second for a format
/// that shows seconds.
pub fn delay_now_with(seconds: bool) -> u32 {
    let t = unsafe { GetLocalTime() };
    if seconds { ms_to_next_second(t.wMilliseconds) } else { ms_to_next_minute(t.wSecond, t.wMilliseconds) }
}

/// (time, date) in the user's own formats, e.g. ("8:45 PM", "12/6/2026").
pub fn clock_text() -> (String, String) {
    (time_text(TIME_NOSECONDS), date_text())
}

/// The narrow bar's clock, as Windows shows it there: ("8:45", "12/6").
pub fn clock_text_short() -> (String, String) {
    let year = unsafe { GetLocalTime() }.wYear;
    (time_text(TIME_NOSECONDS | TIME_NOTIMEMARKER), strip_year(&date_text(), year))
}

/// A time of day (minutes from midnight) in the user's format.
pub fn time_of(minute: u16) -> String {
    let t = SYSTEMTIME { wHour: minute / 60 % 24, wMinute: minute % 60, ..Default::default() };
    let mut buf = [0u16; 64];
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&t), PCWSTR::null(), Some(&mut buf)) };
    wide_to_string(&buf, n)
}

// A null locale name is LOCALE_NAME_USER_DEFAULT.
fn time_text(flags: TIME_FORMAT_FLAGS) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), flags, None, PCWSTR::null(), Some(&mut buf)) };
    wide_to_string(&buf, n)
}

fn date_text() -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), DATE_SHORTDATE, None, PCWSTR::null(), Some(&mut buf), PCWSTR::null()) };
    wide_to_string(&buf, n)
}

/// The longest custom date format, in characters: a longer one wouldn't fit
/// beside the time anyway.
pub const DATE_FORMAT_MAX: usize = 40;

/// Whether `picture` is a date format for `clock_date = "custom"`: the date
/// fields `d`, `M` and `y`, other text as it is, and literal text in single
/// quotes. At least one field, no other Latin letters, quotes closed.
pub fn date_format_ok(picture: &str) -> bool {
    let chars: Vec<char> = picture.chars().collect();
    if chars.is_empty() || chars.len() > DATE_FORMAT_MAX {
        return false;
    }
    let mut fields = false;
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            if c == '\'' {
                if chars.get(i + 1) == Some(&'\'') {
                    i += 2;
                    continue;
                }
                quoted = false;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' => quoted = true,
            'd' | 'M' | 'y' => fields = true,
            c if c.is_ascii_alphabetic() || c.is_control() => return false,
            _ => {}
        }
        i += 1;
    }
    fields && !quoted
}

/// The longest custom time format, in characters: a longer one wouldn't fit
/// beside the day anyway.
pub const TIME_FORMAT_MAX: usize = 40;

/// Whether `picture` is a time format of the user's own: the time fields
/// `h`, `H`, `m`, `s` and the day marker `t`, other text as it is, and
/// literal text in single quotes. At least one hour, minute or second field,
/// no other Latin letters, quotes closed.
pub fn time_format_ok(picture: &str) -> bool {
    let chars: Vec<char> = picture.chars().collect();
    if chars.is_empty() || chars.len() > TIME_FORMAT_MAX {
        return false;
    }
    let mut fields = false;
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            if c == '\'' {
                if chars.get(i + 1) == Some(&'\'') {
                    i += 2;
                    continue;
                }
                quoted = false;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' => quoted = true,
            'h' | 'H' | 'm' | 's' => fields = true,
            't' => {}
            c if c.is_ascii_alphabetic() || c.is_control() => return false,
            _ => {}
        }
        i += 1;
    }
    fields && !quoted
}

/// Whether `picture` shows seconds, so the clock has to be redrawn each
/// second rather than each minute.
pub fn shows_seconds(picture: &str) -> bool {
    if !time_format_ok(picture) {
        return false;
    }
    let mut quoted = false;
    let mut i = 0;
    let chars: Vec<char> = picture.chars().collect();
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            if c == '\'' {
                if chars.get(i + 1) == Some(&'\'') {
                    i += 2;
                    continue;
                }
                quoted = false;
            }
        } else {
            match c {
                '\'' => quoted = true,
                's' => return true,
                _ => {}
            }
        }
        i += 1;
    }
    false
}

/// The closed island's time as the chosen 12/24-hour style, with or
/// without seconds. Nothing else from a user picture is used any more.
pub fn time_text_clock(use_24h: bool, seconds: bool) -> String {
    let picture = match (use_24h, seconds) {
        (true, true) => w!("HH:mm:ss"),
        (true, false) => w!("HH:mm"),
        (false, true) => w!("h:mm:ss tt"),
        (false, false) => w!("h:mm tt"),
    };
    let mut buf = [0u16; 64];
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_FORMAT_FLAGS(0), None, picture, Some(&mut buf)) };
    wide_to_string(&buf, n)
}

/// The time in the user's format, or the Windows short time when
/// `picture` isn't a format we accept or is empty.
pub fn time_text_with(picture: &str) -> String {
    if !time_format_ok(picture) {
        return time_text(TIME_NOSECONDS);
    }
    let wide: Vec<u16> = picture.encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 128];
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_FORMAT_FLAGS(0), None, PCWSTR::from_raw(wide.as_ptr()), Some(&mut buf)) };
    wide_to_string(&buf, n)
}

/// `picture` in today's date, in the user's language; the ISO date when it
/// isn't a format we accept.
pub fn custom_date(picture: &str) -> String {
    if !date_format_ok(picture) {
        return date_picture(None, w!("yyyy-MM-dd"));
    }
    let wide: Vec<u16> = picture.encode_utf16().chain([0]).collect();
    date_picture(None, PCWSTR::from_raw(wide.as_ptr()))
}

/// Today as the closed island's clock shows it ("Mon 7 Dec"); empty when
/// only the time is wanted. `custom` is the format for `ClockDate::Custom`.
pub fn day_text(style: ClockDate, custom: &str) -> String {
    match style {
        ClockDate::None => String::new(),
        ClockDate::Weekday => date_picture(None, w!("ddd")),
        ClockDate::Day => date_picture(None, day_order(&user_locale())),
        ClockDate::Short => date_text(),
        ClockDate::Iso => date_picture(None, w!("yyyy-MM-dd")),
        // Custom date formats were taken out: old settings show the day.
        ClockDate::Custom => date_picture(None, day_order(&user_locale())),
    }
}

/// The weekday, day and month in the order the language writes them: the dates
/// are in Windows' own language, so its locale decides.
fn day_order(locale: &str) -> PCWSTR {
    match locale.split('-').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "zh" | "ja" => w!("M'月'd'日' ddd"),
        "ko" => w!("M'월' d'일' ddd"),
        _ => w!("ddd d MMM"),
    }
}

fn user_locale() -> String {
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
    wide_to_string(&buf, n)
}

/// `day` (today if none) written after `picture`, in the user's language.
fn date_picture(day: Option<&SYSTEMTIME>, picture: PCWSTR) -> String {
    let mut buf = [0u16; 64];
    let day = day.map(std::ptr::from_ref);
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), day, picture, Some(&mut buf), PCWSTR::null()) };
    wide_to_string(&buf, n)
}

/// Today in the user's long format ("Monday, December 7, 2026"), for the
/// clock's tip.
pub fn long_date() -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), DATE_LONGDATE, None, PCWSTR::null(), Some(&mut buf), PCWSTR::null()) };
    wide_to_string(&buf, n)
}

/// A short date without its year (four digits, or two), wherever the
/// user's format puts it, and without the separator next to it.
pub fn strip_year(date: &str, year: u16) -> String {
    let not_part = |c: char| !c.is_alphanumeric();
    for y in [year.to_string(), format!("{:02}", year % 100)] {
        if let Some(rest) = date.strip_suffix(y.as_str()) {
            return rest.trim_end_matches(not_part).to_string();
        }
        if let Some(rest) = date.strip_prefix(y.as_str()) {
            return rest.trim_start_matches(not_part).to_string();
        }
    }
    date.to_string()
}

/// The text GetTimeFormatEx/GetDateFormatEx wrote (`n` counts the trailing nul).
fn wide_to_string(buf: &[u16], n: i32) -> String {
    let len = usize::try_from(n).unwrap_or(0).saturating_sub(1).min(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_minute_delay_counts_to_the_top_of_the_minute() {
        assert_eq!(ms_to_next_minute(15, 250), 44_750);
        assert_eq!(ms_to_next_minute(59, 999), 1);
        assert_eq!(ms_to_next_minute(0, 0), 60_000);
    }

    #[test]
    fn the_islands_day_follows_the_chosen_format() {
        assert_eq!(day_text(ClockDate::None, ""), "", "only the time");
        assert_eq!(day_text(ClockDate::Short, ""), date_text());
        let iso = day_text(ClockDate::Iso, "");
        assert!(iso.len() == 10 && iso.chars().filter(|c| *c == '-').count() == 2, "{iso}");
        let (weekday, day) = (day_text(ClockDate::Weekday, ""), day_text(ClockDate::Day, ""));
        assert!(!weekday.is_empty() && day.starts_with(&weekday) && day.len() > weekday.len(), "{weekday} / {day}");
    }

    #[test]
    fn a_custom_date_format_is_checked_and_used() {
        for good in ["dd MMM yyyy", "yyyy-MM-dd", "dddd d MMMM", "yyyy'年'M'月'd'日'", "d.M.yy", "M/d"] {
            assert!(date_format_ok(good), "{good}");
        }
        for bad in ["", "yyyy-mm-dd", "d\u{0}d", "hello", "dd MMM yyyy, hello", "yyyy'年'M'月'd'日"] {
            assert!(!date_format_ok(bad), "{bad}");
        }
        assert!(!date_format_ok(&"y".repeat(DATE_FORMAT_MAX + 1)), "too long for the clock");
        assert!(date_format_ok("yyyy'年'M'月'd'日'"), "other letters stand in quotes");
        assert!(date_format_ok("yyyy-MM-dd'T'"), "a quoted letter is literal text");
        assert_eq!(custom_date("yyyy-mm-dd").len(), 10, "an ASCII letter that isn't a date field: the ISO date");
        assert_eq!(day_text(ClockDate::Custom, "dd MMM"), day_text(ClockDate::Day, ""));
        assert_eq!(custom_date(""), date_picture(None, w!("yyyy-MM-dd")), "no format yet: the ISO date");
        assert!(custom_date("yyyy-MM-dd").len() == 10);
    }

    #[test]
    fn the_clock_style_is_twelve_or_twentyfour_with_optional_seconds() {
        let h24 = time_text_clock(true, false);
        let h24s = time_text_clock(true, true);
        assert_eq!(h24.matches(':').count(), 1, "{h24}");
        assert_eq!(h24s.matches(':').count(), 2, "{h24s}");
        assert!(h24s.starts_with(&h24[..2]), "{h24} / {h24s}");
        assert_eq!(h24.chars().filter(|c| c.is_ascii_digit()).count(), 4, "{h24}");
        let h12 = time_text_clock(false, false);
        assert_eq!(h12.matches(':').count(), 1, "{h12}");
        assert!(h12.len() > h24.len(), "a 12-hour time has its marker: {h12}");
    }

    #[test]
    fn next_second_delay_counts_to_the_top_of_the_second() {
        assert_eq!(ms_to_next_second(0), 1_000);
        assert_eq!(ms_to_next_second(250), 750);
        assert_eq!(ms_to_next_second(999), 1);
    }

    #[test]
    fn a_custom_time_format_is_checked_and_used() {
        for good in ["HH:mm", "h:mm tt", "HH:mm:ss", "hh 'o''clock' tt", "H.mm", "mm:ss", "HH'时'mm'分'"] {
            assert!(time_format_ok(good), "{good}");
        }
        for bad in ["", "HH:MM", "hh:mm:ss x", "h\u{0}h", "hello", "HH:mm x", "'unclosed"] {
            assert!(!time_format_ok(bad), "{bad}");
        }
        assert!(!time_format_ok(&"H".repeat(TIME_FORMAT_MAX + 1)), "too long for the clock");
        assert!(time_format_ok("HH'时'mm'分'"), "other letters stand in quotes");
        assert_eq!(time_text_with(""), time_text(TIME_NOSECONDS), "no format: the Windows short time");
        assert_eq!(time_text_with("HH:MM"), time_text(TIME_NOSECONDS), "an ASCII letter that isn't a field: the Windows time");
        let got = time_text_with("HH:mm");
        assert_eq!(got.chars().filter(|c| *c == ':').count(), 1, "{got}");
        assert_eq!(got.len(), 5, "{got}");
        assert!(shows_seconds("HH:mm:ss"));
        assert!(!shows_seconds("HH:mm"));
        assert!(!shows_seconds("HH'时'mm"), "a quoted s is text, not seconds");
    }

    #[test]
    fn the_month_comes_first_where_it_is_written_so() {
        let day = SYSTEMTIME { wYear: 2026, wMonth: 12, wDay: 19, wDayOfWeek: 6, ..Default::default() };
        let shown = |l| date_picture(Some(&day), day_order(l));
        assert!(shown("zh-CN").starts_with("12月19日 "), "{}", shown("zh-CN"));
        assert!(shown("ja-JP").starts_with("12月19日 "));
        assert!(shown("ko-KR").starts_with("12월 19일 "));
        assert_eq!(shown("en-US"), shown("de-DE"));
        assert!(!shown("en-US").starts_with("12"));
        assert!(!user_locale().is_empty());
    }

    #[test]
    fn short_date_drops_the_year_in_any_order() {
        assert_eq!(strip_year("12/6/2026", 2026), "12/6");
        assert_eq!(strip_year("06-12-2026", 2026), "06-12");
        assert_eq!(strip_year("2026-12-06", 2026), "12-06");
        assert_eq!(strip_year("6.12.26", 2026), "6.12");
    }
}
