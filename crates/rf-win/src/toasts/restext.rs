//! A notification text that is not text yet: a packaged app may hand over a REFERENCE into its own texts (`ms-resource:TimerDoneText`
//! is what Clock sends for a finished timer; an app's name can come the same way), and the list showed the reference as it came.
//! Here it is looked up in the app's package, the way the shell does it (`SHLoadIndirectString`).
//!
//! Measured on Windows 11 26300 with Calculator and Windows Security: the short form (`@{full?ms-resource:AppName}`) is refused
//! (0x80073B17, no such resource), the long one (`@{full?ms-resource://Microsoft.WindowsCalculator/Resources/AppName}`) answers
//! "Hesap Makinesi". So the long form is asked first. Clock 1.1.197 has no text called `TimerDoneText` in its package at all: a
//! reference nothing answers is left out of the notification, because a row that reads `ms-resource:…` tells the reader nothing.

use std::collections::HashMap;
use std::sync::Mutex;

/// How many answers are kept: the same few references come again at every read of the list.
const KEEP: usize = 256;

static ANSWERS: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);

/// Whether a text is a reference into a package's texts and not words. Pure.
pub(super) fn is_reference(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("@{") || t.get(..12).is_some_and(|p| p.eq_ignore_ascii_case("ms-resource:"))
}

/// What to ask the shell for a reference, most likely first; nothing when it cannot be asked (no package to look in). Pure.
pub(super) fn specs(text: &str, package_full: &str) -> Vec<String> {
    let t = text.trim();
    if t.starts_with("@{") {
        return vec![t.to_string()];
    }
    let Some(rest) = t.get(12..).filter(|_| is_reference(t)) else { return Vec::new() };
    if package_full.is_empty() || rest.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    // (the long form: the package's name is the full name up to its first underscore)
    if !rest.starts_with("//")
        && let Some(name) = package_full.split('_').next().filter(|n| !n.is_empty())
    {
        out.push(format!("@{{{package_full}?ms-resource://{name}/Resources/{}}}", rest.trim_start_matches('/')));
    }
    out.push(format!("@{{{package_full}?ms-resource:{rest}}}"));
    out
}

/// The words of a notification text: the text itself when it is words, what the package says when it is a reference, `None` when it
/// is a reference that nothing answers.
pub(super) fn real(text: String, package_full: &str) -> Option<String> {
    if !is_reference(&text) {
        return Some(text);
    }
    let key = format!("{package_full}|{}", text.trim());
    if let Ok(guard) = ANSWERS.lock()
        && let Some(hit) = guard.as_ref().and_then(|m| m.get(&key))
    {
        return hit.clone();
    }
    let answer = specs(&text, package_full).iter().filter_map(|s| crate::pkgverbs::load_indirect_string(s)).find(|s| !s.trim().is_empty() && !is_reference(s));
    if let Ok(mut guard) = ANSWERS.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() >= KEEP {
            map.clear();
        }
        map.insert(key, answer.clone());
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::{is_reference, real, specs};

    #[test]
    fn words_are_not_a_reference() {
        assert!(!is_reference("Timer done"));
        assert!(!is_reference("10m"));
        assert!(!is_reference(""));
        // (a text that merely mentions the scheme is words)
        assert!(!is_reference("see ms-resource:Foo"));
        assert!(is_reference("ms-resource:TimerDoneText"));
        assert!(is_reference("MS-Resource:AppName"));
        assert!(is_reference("@{Microsoft.Foo_1.0.0.0_x64__abc?ms-resource://Microsoft.Foo/Resources/Name}"));
    }

    #[test]
    fn the_long_form_is_asked_first() {
        let full = "Microsoft.WindowsAlarms_1.1.197.0_x64__8wekyb3d8bbwe";
        assert_eq!(
            specs("ms-resource:TimerDoneText", full),
            [
                "@{Microsoft.WindowsAlarms_1.1.197.0_x64__8wekyb3d8bbwe?ms-resource://Microsoft.WindowsAlarms/Resources/TimerDoneText}",
                "@{Microsoft.WindowsAlarms_1.1.197.0_x64__8wekyb3d8bbwe?ms-resource:TimerDoneText}",
            ]
        );
        // a reference that names its place already is asked as it is
        assert_eq!(specs("ms-resource://Microsoft.Foo/Bar/Name", "Microsoft.Foo_1_x64__a"), ["@{Microsoft.Foo_1_x64__a?ms-resource://Microsoft.Foo/Bar/Name}"]);
        assert_eq!(specs("@{a?b}", ""), ["@{a?b}"]);
        // no package to look in, or nothing to look for: nothing is asked
        assert!(specs("ms-resource:TimerDoneText", "").is_empty());
        assert!(specs("ms-resource:", full).is_empty());
        assert!(specs("Timer done", full).is_empty());
    }

    #[test]
    fn words_come_back_as_they_are_and_a_reference_without_a_package_is_left_out() {
        assert_eq!(real("Timer done".to_string(), ""), Some("Timer done".to_string()));
        assert_eq!(real("ms-resource:TimerDoneText".to_string(), ""), None);
    }

    /// Calculator's own name through the long form, on this PC (the short form is refused: see the notes at the top).
    #[test]
    #[ignore = "asks this PC's packages"]
    fn calculator_says_its_name() {
        // (RF_TEST_PACKAGE_FULL: `(Get-AppxPackage Microsoft.WindowsCalculator).PackageFullName`)
        let Ok(full) = std::env::var("RF_TEST_PACKAGE_FULL") else { return };
        let name = real("ms-resource:AppName".to_string(), &full);
        println!("{full} -> {name:?}");
        assert!(name.is_some_and(|n| !n.is_empty() && !is_reference(&n)));
    }
}
