//! Texts of the user interface in English and German. One table pair per area of the program
//! (so areas can be translated independently); English is the fallback for missing texts.
//! Ported from OSULZER FTP.

mod agents_de;
mod agents_en;
mod core_de;
mod core_en;
mod files_de;
mod files_en;
mod ftp_de;
mod ftp_en;
mod misc_de;
mod misc_en;
mod pw_de;
mod pw_en;
mod rdp_de;
mod rdp_en;
mod ui_de;
mod ui_en;
mod update_de;
mod update_en;

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    De,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::De];

    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::De => "Deutsch",
        }
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        static EN: std::sync::OnceLock<Vec<(&'static str, &'static str)>> = std::sync::OnceLock::new();
        static DE: std::sync::OnceLock<Vec<(&'static str, &'static str)>> = std::sync::OnceLock::new();
        match self {
            Lang::En => EN.get_or_init(|| [core_en::T, ui_en::T, pw_en::T, files_en::T, misc_en::T, ftp_en::T, update_en::T, agents_en::T, rdp_en::T].concat()),
            Lang::De => DE.get_or_init(|| [core_de::T, ui_de::T, pw_de::T, files_de::T, misc_de::T, ftp_de::T, update_de::T, agents_de::T, rdp_de::T].concat()),
        }
    }
}

impl Lang {
    /// The table by key, for the lookup: `t()` runs a few hundred times a frame, and a scan
    /// of all texts for each of them adds up. The first entry of a key counts, as in the table.
    fn by_key(self) -> &'static std::collections::HashMap<&'static str, &'static str> {
        static EN: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static str>> = std::sync::OnceLock::new();
        static DE: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static str>> = std::sync::OnceLock::new();
        let build = move || {
            let mut m = std::collections::HashMap::with_capacity(self.table().len());
            for (k, v) in self.table() {
                m.entry(*k).or_insert(*v);
            }
            m
        };
        match self {
            Lang::En => EN.get_or_init(build),
            Lang::De => DE.get_or_init(build),
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Tests that change or depend on the global language hold this, so they don't race each other.
#[cfg(test)]
pub static TEST_LANG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// In tests every test thread has its own language: tests run side by side, and one that
// switches the language must not change the texts another one is comparing.
#[cfg(test)]
thread_local! {
    static TEST_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

#[cfg(not(test))]
pub fn set_lang(l: Lang) {
    CURRENT.store(l as u8, Ordering::Relaxed);
}

#[cfg(test)]
pub fn set_lang(l: Lang) {
    TEST_LANG.with(|c| c.set(Some(l)));
}

pub fn lang() -> Lang {
    #[cfg(test)]
    if let Some(l) = TEST_LANG.with(|c| c.get()) {
        return l;
    }
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::De,
        _ => Lang::En,
    }
}

/// Applies the "language" setting: "system" (default), "en" or "de".
pub fn apply_setting(setting: &str) {
    set_lang(match setting {
        "en" => Lang::En,
        "de" => Lang::De,
        _ => detect_system_lang(),
    });
}

pub fn t(key: &'static str) -> &'static str {
    t_in(lang(), key)
}

pub fn t_in(l: Lang, key: &'static str) -> &'static str {
    let find = |l: Lang| l.by_key().get(key).copied();
    find(l).or_else(|| find(Lang::En)).unwrap_or(key)
}

/// A text with `{name}` placeholders filled in.
pub fn tf(key: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    tf_in(lang(), key, args)
}

pub fn tf_in(l: Lang, key: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = t_in(l, key).to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

/// A number with `decimals` places; German with a comma, English with a point.
pub fn fmt_decimal(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if lang() == Lang::De { text.replace('.', ",") } else { text }
}

/// Date and time: German `07.03.2026 14:05`, English `2026-03-07 14:05` (with `:09` seconds when asked).
pub fn fmt_datetime(d: &chrono::DateTime<chrono::Local>, seconds: bool) -> String {
    let f = match (lang(), seconds) {
        (Lang::De, false) => "%d.%m.%Y %H:%M",
        (Lang::De, true) => "%d.%m.%Y %H:%M:%S",
        (Lang::En, false) => "%Y-%m-%d %H:%M",
        (Lang::En, true) => "%Y-%m-%d %H:%M:%S",
    };
    d.format(f).to_string()
}

/// German when the system language is German, otherwise English.
pub fn detect_system_lang() -> Lang {
    match sys_locale::get_locale() {
        Some(l) if l.to_ascii_lowercase().starts_with("de") => Lang::De,
        _ => Lang::En,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet};

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(start) = rest.find('{') {
            let Some(len) = rest[start..].find('}') else { break };
            out.insert(rest[start + 1..start + len].to_string());
            rest = &rest[start + len + 1..];
        }
        out
    }

    #[test]
    fn the_lookup_gives_what_the_table_says() {
        for l in Lang::ALL {
            for (k, _) in l.table() {
                let first = l.table().iter().find(|(x, _)| x == k).map(|(_, v)| *v).unwrap();
                assert_eq!(t_in(l, k), first, "{k}");
            }
        }
        assert_eq!(t_in(Lang::De, "no.such.key"), "no.such.key");
    }

    #[test]
    fn every_key_exists_in_both_languages() {
        let en: BTreeSet<_> = Lang::En.table().iter().map(|(k, _)| *k).collect();
        let de: BTreeSet<_> = Lang::De.table().iter().map(|(k, _)| *k).collect();
        assert_eq!(en.difference(&de).collect::<Vec<_>>(), Vec::<&&str>::new(), "only in English");
        assert_eq!(de.difference(&en).collect::<Vec<_>>(), Vec::<&&str>::new(), "only in German");
    }

    #[test]
    fn no_duplicate_keys() {
        for l in Lang::ALL {
            let mut seen = HashSet::new();
            for (k, _) in l.table() {
                assert!(seen.insert(*k), "duplicate in {l:?}: {k}");
            }
        }
    }

    #[test]
    fn placeholders_match_between_languages() {
        for (k, en) in Lang::En.table() {
            if let Some((_, de)) = Lang::De.table().iter().find(|(dk, _)| dk == k) {
                assert_eq!(placeholders(en), placeholders(de), "placeholders of {k}");
            }
        }
    }

    #[test]
    fn fallback_to_english_then_key() {
        assert_eq!(t_in(Lang::De, "app.name"), "OSULZER Connect");
        assert_eq!(t_in(Lang::De, "does.not.exist"), "does.not.exist");
    }

    #[test]
    fn tf_replaces_placeholders() {
        assert_eq!(tf_in(Lang::De, "common.tabs_count", &[("n", &3)]), "3 Tab(s)");
        assert_eq!(tf_in(Lang::En, "common.tabs_count", &[("n", &3)]), "3 tab(s)");
    }

    #[test]
    fn fmt_datetime_follows_language() {
        use chrono::TimeZone;
        let _g = TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = chrono::Local.with_ymd_and_hms(2026, 3, 7, 14, 5, 9).unwrap();
        set_lang(Lang::De);
        let de = (fmt_datetime(&d, false), fmt_datetime(&d, true));
        set_lang(Lang::En);
        let en = (fmt_datetime(&d, false), fmt_datetime(&d, true));
        assert_eq!(de, ("07.03.2026 14:05".to_string(), "07.03.2026 14:05:09".to_string()));
        assert_eq!(en, ("2026-03-07 14:05".to_string(), "2026-03-07 14:05:09".to_string()));
    }

    #[test]
    fn decimals_follow_language() {
        let _g = TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_lang(Lang::De);
        let de = fmt_decimal(1.5, 1);
        set_lang(Lang::En);
        assert_eq!((de, fmt_decimal(1.5, 1)), ("1,5".to_string(), "1.5".to_string()));
    }

    /// All source files under src/ (with subfolders such as src/ftp), without the tables in src/i18n.
    fn sources() -> Vec<(std::path::PathBuf, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "i18n") {
                        walk(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push((path.clone(), std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    /// Lines to check: up to the first `#[cfg(test)]`, without comments and `// i18n-ok` lines.
    fn checked_lines(text: &str) -> Vec<(usize, &str)> {
        let lines: Vec<&str> = text.lines().collect();
        // The test module starts where `#[cfg(test)]` is followed by `mod …`; a single
        // `#[cfg(test)]` helper inside the code does not end the checked part.
        let end = (0..lines.len())
            .find(|&i| lines[i].trim_start().starts_with("#[cfg(test)]") && lines.get(i + 1).is_some_and(|n| n.trim_start().starts_with("mod ") || n.trim_start().starts_with("pub mod ")))
            .unwrap_or(lines.len());
        lines[..end].iter().copied().enumerate().filter(|(_, l)| !l.contains("// i18n-ok") && !l.trim_start().starts_with("//")).collect()
    }

    /// No string literal with German special characters outside src/i18n.
    #[test]
    fn no_german_literals_outside_tables() {
        let mut found = Vec::new();
        for (path, text) in sources() {
            for (no, line) in checked_lines(&text) {
                let mut inside = false;
                let mut prev = ' ';
                for c in line.chars() {
                    if c == '"' && prev != '\\' {
                        inside = !inside;
                    } else if inside && "äöüÄÖÜß„“".contains(c) {
                        found.push(format!("{}:{}: {}", path.display(), no + 1, line.trim()));
                        break;
                    }
                    prev = c;
                }
            }
        }
        assert!(found.is_empty(), "German text outside the tables:\n{}", found.join("\n"));
    }

    /// Lines with a fixed text in one of the usual UI calls.
    pub(crate) fn ui_literals() -> Vec<String> {
        const CALLS: [&str; 16] = [
            "button(\"", "label(\"", "heading(\"", "on_hover_text(\"", "hint_text(\"", "RichText::new(\"", "selectable_label(", "checkbox(",
            "radio(", "Window::new(\"", "menu_button(\"", "bar_menu(", "colored_label(", "small_button(\"", "section(ui, \"", "heading(ui, \"",
        ];
        let mut found = Vec::new();
        for (path, text) in sources() {
            // control.rs stays English: command line and MCP.
            if path.file_name().is_some_and(|n| n == "control.rs") {
                continue;
            }
            for (no, line) in checked_lines(&text) {
                'calls: for call in CALLS {
                    let mut rest = line;
                    while let Some(i) = rest.find(call) {
                        let after = &rest[i + call.len()..];
                        // The literal right after the call, or the next "..." before the call's ")".
                        // (A literal right after `t(`/`tf(` is a key, already translated.)
                        let lit = if call.ends_with('"') { Some(after) } else { after.find('"').filter(|q| !after[..*q].contains(')') && !after[..*q].ends_with("t(") && !after[..*q].ends_with("tf(")).map(|q| &after[q + 1..]) };
                        if let Some(l) = lit {
                            let text: String = l.chars().take_while(|c| *c != '"').collect();
                            if text.chars().any(|c| c.is_alphabetic()) {
                                found.push(format!("{}:{}: {}", path.display(), no + 1, line.trim()));
                                break 'calls;
                            }
                        }
                        rest = after;
                    }
                }
            }
        }
        found
    }

    /// Every key the code asks for with `t("…")`, `tf("…"` or `t_in(…, "…")` is in the tables.
    #[test]
    fn every_used_key_exists() {
        let known: HashSet<&str> = Lang::En.table().iter().map(|(k, _)| *k).collect();
        let mut missing = Vec::new();
        for (path, text) in sources() {
            for (no, line) in checked_lines(&text) {
                for call in ["t(\"", "tf(\"", "t_in(l, \"", "tf_in(l, \""] {
                    let mut rest = line;
                    while let Some(i) = rest.find(call) {
                        let before = rest[..i].chars().last();
                        let after = &rest[i + call.len()..];
                        let key: String = after.chars().take_while(|c| *c != '"').collect();
                        // `t(` must be the function, not the end of another name (`list(`, `print(`).
                        let is_call = !before.is_some_and(|c| c.is_alphanumeric() || c == '_');
                        if is_call && key.contains('.') && !key.contains(' ') && !known.contains(key.as_str()) {
                            missing.push(format!("{}:{}: {key}", path.display(), no + 1));
                        }
                        rest = after;
                    }
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from the tables:\n{}", missing.join("\n"));
    }

    /// Text keys written as plain strings (passed on to `t`/`tf` later) must exist too: every
    /// literal in the code that looks like a key of a table area is checked.
    #[test]
    fn key_like_literals_exist() {
        let known: HashSet<&str> = Lang::En.table().iter().map(|(k, _)| *k).collect();
        // Areas: the first part of a key, and for "ftp.<area>.…" also <area> (a key that lost its prefix).
        let mut areas: BTreeSet<&str> = known.iter().filter_map(|k| k.split('.').next()).collect();
        areas.extend(known.iter().filter_map(|k| k.strip_prefix("ftp.")).filter_map(|k| k.split('.').next()));
        const FILE_ENDINGS: [&str; 8] = ["json", "js", "rs", "txt", "html", "log", "png", "toml"];
        let mut missing = Vec::new();
        for (path, text) in sources() {
            for (no, line) in checked_lines(&text) {
                for (i, lit) in line.split('"').enumerate() {
                    let looks_like_key = i % 2 == 1
                        && lit.contains('.')
                        && lit.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
                        && lit.split('.').next().is_some_and(|a| areas.contains(a))
                        && !lit.ends_with('.')
                        && !lit.rsplit('.').next().is_some_and(|e| FILE_ENDINGS.contains(&e));
                    if looks_like_key && !known.contains(lit) {
                        missing.push(format!("{}:{}: {lit}", path.display(), no + 1));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "key-like strings missing from the tables:\n{}", missing.join("\n"));
    }

    /// No fixed text in the usual UI calls outside the tables.
    #[test]
    fn no_ui_literals_outside_tables() {
        let found = ui_literals();
        assert!(found.is_empty(), "{} fixed UI texts outside the tables:\n{}", found.len(), found.join("\n"));
    }
}
