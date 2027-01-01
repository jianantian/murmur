//! Reactive internationalization backed by NSH's built-in `nsh_core::i18n`.
//!
//! Dictionaries live in `native/locales/zh.json` and `native/locales/en.json` and are embedded
//! at compile time so macOS, iOS, Android, Linux, Windows, and headless tests all load identical
//! translations without runtime asset plumbing.

use chrono::{DateTime, Local, NaiveDate};
use nsh_core::i18n::{Translations, add_translations, set_locale, translate};
use nsh_core::platform::Locale;
use nsh_core::prelude::*;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

const ZH_JSON: &str = include_str!("../locales/zh.json");
const EN_JSON: &str = include_str!("../locales/en.json");
const PREF_FILE: &str = "language";

/// User-selectable app language preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    System,
    Zh,
    En,
}

impl Language {
    fn as_tag(self) -> Option<&'static str> {
        match self {
            Language::System => None,
            Language::Zh => Some("zh"),
            Language::En => Some("en"),
        }
    }

    fn as_stored(self) -> &'static str {
        match self {
            Language::System => "system",
            Language::Zh => "zh",
            Language::En => "en",
        }
    }

    fn from_stored(raw: &str) -> Self {
        match raw.trim() {
            "zh" | "zh-Hans" | "zh-CN" => Language::Zh,
            "en" => Language::En,
            _ => Language::System,
        }
    }
}

fn parsed_map() -> HashMap<String, HashMap<String, String>> {
    let zh: HashMap<String, String> =
        serde_json::from_str(ZH_JSON).expect("native/locales/zh.json must be valid JSON");
    let en: HashMap<String, String> =
        serde_json::from_str(EN_JSON).expect("native/locales/en.json must be valid JSON");
    HashMap::from([("zh".to_owned(), zh), ("en".to_owned(), en)])
}

fn static_fallback() -> &'static Translations {
    static FALLBACK: OnceLock<Translations> = OnceLock::new();
    FALLBACK.get_or_init(|| Translations::from_map(parsed_map()))
}

/// Initializes NSH's reactive translation store for the current surface and restores any
/// persisted language override from `data_dir()`.
pub fn init() {
    add_translations(parsed_map());
    let pref = load_preference();
    apply_preference(pref);
}

/// Loads the persisted language preference from `data_dir()`, defaulting to [`Language::System`].
pub fn load_preference() -> Language {
    data_dir()
        .and_then(|dir| std::fs::read_to_string(dir.join(PREF_FILE)).ok())
        .map(|raw| Language::from_stored(&raw))
        .unwrap_or(Language::System)
}

/// Applies `lang` to the active NSH surface and persists it to `data_dir()`.
pub fn set_preference(lang: Language) {
    if let Some(dir) = data_dir() {
        let path = dir.join(PREF_FILE);
        if lang == Language::System {
            let _ = std::fs::remove_file(path);
        } else {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, lang.as_stored());
        }
    }
    apply_preference(lang);
}

fn apply_preference(lang: Language) {
    let target = lang.as_tag().and_then(Locale::parse);
    set_locale(target);
}

/// Returns whether the currently displayed locale resolves to Chinese (`zh*`).
/// Subscribes reactively to locale & translation changes when inside an NSH runtime.
pub fn is_zh() -> bool {
    let Some(stored) = try_global::<Translations>() else {
        return true;
    };
    let translations = stored.get();
    let shown = translations
        .pick(locale_settings().languages.iter())
        .unwrap_or_else(locale);
    shown.language().eq_ignore_ascii_case("zh")
}

/// Translates `key` in the currently displayed locale (reactive inside NSH runtime; safe
/// fallback outside). Returns an empty string when `key` is empty.
pub fn tr(key: &str) -> String {
    if key.is_empty() {
        return String::new();
    }
    if try_global::<Translations>().is_some() {
        translate(key, None, &[])
    } else {
        static_fallback().translate("en", key, &[])
    }
}

/// Translates `key` with `%{name}` placeholder arguments.
pub fn tr_args(key: &str, args: &[(&str, &dyn Display)]) -> String {
    if key.is_empty() {
        return String::new();
    }
    if try_global::<Translations>().is_some() {
        translate(key, None, args)
    } else {
        let owned: Vec<(&str, String)> = args.iter().map(|(k, v)| (*k, v.to_string())).collect();
        static_fallback().translate("en", key, &owned)
    }
}

/// Reactive `String` getter for `text(i18n::s("..."))`, `.placeholder(...)`, `.label(...)`.
/// Returns `String` because `String` satisfies both `IntoReactive<SharedString>` and
/// `IntoReactive<String>`.
pub fn s(key: &'static str) -> impl Fn() -> String + Copy + 'static {
    move || tr(key)
}

/// Reactive `Option<SharedString>` getter for `.accessibility_label(i18n::a11y("..."))`.
pub fn a11y(key: &'static str) -> impl Fn() -> Option<SharedString> + Copy + 'static {
    move || Some(SharedString::from(tr(key)))
}

/// Reactive `Reactive<SharedString>` for navigation titles.
pub fn reactive(key: &'static str) -> Reactive<SharedString> {
    Reactive::Bound(std::rc::Rc::new(move || SharedString::from(tr(key))))
}

/// Locale-aware short month & day (e.g. `"1月1日"` / `"Jan 1"`).
pub fn fmt_month_day(date: NaiveDate) -> String {
    if is_zh() {
        date.format("%-m月%-d日").to_string()
    } else {
        date.format("%b %-d").to_string()
    }
}

/// Locale-aware month/day with `· HH:MM` (e.g. `"12月3日 · 16:00"` / `"Dec 3 · 16:00"`).
pub fn fmt_month_day_dot_time(dt: DateTime<Local>) -> String {
    if is_zh() {
        dt.format("%-m月%-d日 · %H:%M").to_string()
    } else {
        dt.format("%b %-d · %H:%M").to_string()
    }
}

/// Locale-aware month/day with `HH:MM` (e.g. `"12月3日 16:00"` / `"Dec 3 16:00"`).
pub fn fmt_month_day_hm(dt: DateTime<Local>) -> String {
    if is_zh() {
        dt.format("%-m月%-d日 %H:%M").to_string()
    } else {
        dt.format("%b %-d %H:%M").to_string()
    }
}

/// Locale-aware full date (e.g. `"2026 年 12 月 1 日"` / `"Dec 1, 2026"`).
pub fn fmt_ymd_spaced(dt: DateTime<Local>) -> String {
    if is_zh() {
        dt.format("%Y 年 %-m 月 %-d 日").to_string()
    } else {
        dt.format("%b %-d, %Y").to_string()
    }
}

/// Locale-aware full date with time (e.g. `"2026 年 12 月 1 日 16:30"` / `"Dec 1, 2026 16:30"`).
pub fn fmt_ymd_spaced_hm(dt: DateTime<Local>) -> String {
    if is_zh() {
        dt.format("%Y 年 %-m 月 %-d 日 %H:%M").to_string()
    } else {
        dt.format("%b %-d, %Y %H:%M").to_string()
    }
}

/// Locale-aware compact full date (e.g. `"2026年12月1日"` / `"Dec 1, 2026"`).
pub fn fmt_ymd_compact(date: NaiveDate) -> String {
    if is_zh() {
        date.format("%Y年%-m月%-d日").to_string()
    } else {
        date.format("%b %-d, %Y").to_string()
    }
}

/// Locale-aware year & month header (e.g. `"2027 · 1月"` / `"Jan 2027"`).
pub fn fmt_year_month(date: NaiveDate) -> String {
    if is_zh() {
        date.format("%Y · %-m月").to_string()
    } else {
        date.format("%b %Y").to_string()
    }
}

/// Locale-aware year label (e.g. `"2026年"` / `"2026"`).
pub fn fmt_year(dt: DateTime<Local>) -> String {
    if is_zh() {
        dt.format("%Y年").to_string()
    } else {
        dt.format("%Y").to_string()
    }
}

/// Locale-aware Monday-first weekday initials.
pub fn weekday_labels() -> [&'static str; 7] {
    if is_zh() {
        ["一", "二", "三", "四", "五", "六", "日"]
    } else {
        ["M", "T", "W", "T", "F", "S", "S"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn extract_placeholders(value: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = value;
        while let Some(start) = rest.find("%{") {
            let after = &rest[start + 2..];
            if let Some(end) = after.find('}') {
                out.insert(after[..end].to_owned());
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
        out
    }

    #[test]
    fn zh_and_en_dictionaries_have_identical_keys_and_placeholders() {
        let map = parsed_map();
        let zh = &map["zh"];
        let en = &map["en"];

        let zh_keys: BTreeSet<&String> = zh.keys().collect();
        let en_keys: BTreeSet<&String> = en.keys().collect();

        let missing_in_en: Vec<_> = zh_keys.difference(&en_keys).collect();
        let missing_in_zh: Vec<_> = en_keys.difference(&zh_keys).collect();
        assert!(
            missing_in_en.is_empty(),
            "keys missing in en.json: {missing_in_en:?}"
        );
        assert!(
            missing_in_zh.is_empty(),
            "keys missing in zh.json: {missing_in_zh:?}"
        );

        for key in &zh_keys {
            let z = &zh[*key];
            let e = &en[*key];
            assert!(!z.trim().is_empty(), "empty zh translation for {key}");
            assert!(!e.trim().is_empty(), "empty en translation for {key}");
            assert_eq!(
                extract_placeholders(z),
                extract_placeholders(e),
                "placeholder mismatch for key {key}: zh={z:?} en={e:?}"
            );
        }
    }
}
