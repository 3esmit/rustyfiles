//! The add-on's one line. No disk or program lookup here, even when the notice names a file.
//! See notes/design/2026-12-23-hyperisland-addon-notices.md.

use std::path::{Component, Path, Prefix};

use super::{Kind, duration_ms};

pub(super) const LINE_LIMIT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Check,
    Copy,
    Image,
    Video,
    Download,
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub app: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Icon,
    pub open: Option<String>,
    pub ms: u64,
}

#[derive(serde::Deserialize)]
struct Line {
    v: u32,
    app: String,
    title: String,
    #[serde(default)]
    subtitle: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    open: String,
    #[serde(default = "default_ms")]
    ms: i128,
}

fn default_ms() -> i128 {
    duration_ms(Kind::AddOn).into()
}

fn clean(mut s: String) -> String {
    s.retain(|c| !c.is_control());
    s
}

fn words(s: String, limit: usize) -> Option<String> {
    let clean = clean(s);
    let s = clean.trim();
    if s.is_empty() {
        return None;
    }
    let mut text: String = s.chars().take(limit).collect();
    if text.len() < s.len() {
        text.pop();
        text.push('…');
    }
    Some(text)
}

pub fn parse(line: &[u8]) -> Option<Notice> {
    if line.len() > LINE_LIMIT {
        return None;
    }
    let json = std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?;
    // Serde can also fill a struct from a positional array. Only named fields are v1.
    if json.contains('\n') || !json.trim_start().starts_with('{') {
        return None;
    }
    let Line { v, app, title, subtitle, icon, open, ms } = serde_json::from_str(json).ok()?;
    if v != 1 || !(1..=32).contains(&app.len()) || !app.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return None;
    }
    let icon = match clean(icon).as_str() {
        "check" => Icon::Check,
        "copy" => Icon::Copy,
        "image" => Icon::Image,
        "video" => Icon::Video,
        "download" => Icon::Download,
        "warning" => Icon::Warning,
        "error" => Icon::Error,
        _ => Icon::Info,
    };
    let open = clean(open);
    Some(Notice {
        app,
        title: words(title, 80)?,
        subtitle: words(subtitle, 120),
        icon,
        open: (!open.is_empty()).then_some(open),
        ms: ms.clamp(1500, 8000) as u64,
    })
}

/// The decision for a click. Only a file or directory may be selected, and only the installed
/// program for this id may receive an address. Both facts must be checked afresh at click time.
#[derive(Debug, PartialEq, Eq)]
pub enum Target<'a> {
    Select(&'a Path),
    Address(&'a str),
}

impl Notice {
    pub fn target(&self, file_or_folder: impl FnOnce(&Path) -> bool, installed: impl FnOnce(&str) -> bool) -> Option<Target<'_>> {
        let value = self.open.as_deref()?;
        let path = Path::new(value);
        if path.is_absolute() {
            // Windows also calls device names and named pipes absolute. Neither is a folder entry.
            let Some(Component::Prefix(prefix)) = path.components().next() else { return None };
            match prefix.kind() {
                Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
                Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) if path.file_name().is_some() => {}
                _ => return None,
            }
            if path.components().any(|c| matches!(c, Component::Normal(s) if s.to_string_lossy().contains(':'))) {
                return None; // A data stream has no row of its own.
            }
            return file_or_folder(path).then_some(Target::Select(path));
        }
        let (scheme, _) = value.split_once(':')?;
        (scheme == self.app && installed(&self.app)).then_some(Target::Address(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock::hyperisland::{Activity, Form, Island};

    fn read(json: &str) -> Option<Notice> {
        parse(format!("{json}\n").as_bytes())
    }

    #[test]
    fn a_snip_and_the_defaults() {
        let n = read(r#"{"v":1,"app":"hypersnip","title":" GIF copied and saved ","subtitle":"file.gif","icon":"check","open":"C:\\file.gif","ms":5300,"future":[1]}"#).unwrap();
        assert_eq!(n, Notice {
            app: "hypersnip".into(), title: "GIF copied and saved".into(), subtitle: Some("file.gif".into()),
            icon: Icon::Check, open: Some(r"C:\file.gif".into()), ms: 5300,
        });
        let n = read(r#"{"v":1,"app":"test-2","title":"ok"}"#).unwrap();
        assert_eq!((n.ms, n.icon, n.subtitle, n.open), (4000, Icon::Info, None, None));
    }

    #[test]
    fn trim_strip_controls_and_count_letters_including_the_ellipsis() {
        let n = read(r#"{"v":1,"app":"x","title":" \nA\u0000B\t ","subtitle":"a\rb","icon":"new","open":"x:\u007f1","ms":-10}"#).unwrap();
        assert_eq!((n.title.as_str(), n.subtitle.as_deref(), n.open.as_deref(), n.icon, n.ms), ("AB", Some("ab"), Some("x:1"), Icon::Info, 1500));
        for extra in [0, 1] {
            let json = serde_json::json!({"v":1, "app":"x".repeat(32), "title":"ş".repeat(80 + extra), "subtitle":"🦀".repeat(120 + extra), "ms":9000});
            let n = read(&json.to_string()).unwrap();
            let sub = n.subtitle.unwrap();
            assert_eq!((n.title.chars().count(), sub.chars().count(), n.ms), (80, 120, 8000));
            assert_eq!((n.title.ends_with('…'), sub.ends_with('…')), (extra == 1, extra == 1));
        }
    }

    #[test]
    fn only_one_v1_line_with_an_id_and_words() {
        for bad in [
            r#"[1,"x","ok"]"#,
            r#"{"app":"x","title":"ok"}"#, r#"{"v":2,"app":"x","title":"ok"}"#,
            r#"{"v":1,"title":"ok"}"#, r#"{"v":1,"app":"x"}"#, r#"{"v":1,"app":"x","title":" \n "}"#,
            r#"{"v":1,"app":"x","title":"ok","ms":"4"}"#, r#"{"v":1,"app":"x","title":"ok","open":1}"#,
            r#"{"v":1,"app":"x","title":"ok","subtitle":[]}"#, r#"{"v":1,"app":"x","title":"ok","icon":false}"#,
        ] {
            assert!(read(bad).is_none(), "{bad}");
        }
        for app in ["", "Caps", "a.b", "a_b", "a b", "é", &"x".repeat(33)] {
            assert!(read(&serde_json::json!({"v":1, "app":app, "title":"ok"}).to_string()).is_none());
        }
        let json = r#"{"v":1,"app":"x","title":"ok"}"#;
        assert!(parse(json.as_bytes()).is_none());
        assert!(parse(b"\xff\n").is_none());
        assert!(read(&format!("{json}\n{json}")).is_none());
        assert!(read(&format!("{json:<4095}")).is_some());
        assert!(read(&format!("{json:<4096}")).is_none());
    }

    #[test]
    fn only_select_an_existing_path_or_address_the_installed_sender() {
        let mut n = read(r#"{"v":1,"app":"hypersnip","title":"ok"}"#).unwrap();
        let path = r"C:\snips\demo.exe";
        n.open = Some(path.into());
        assert_eq!(n.target(|p| p == Path::new(path), |_| false), Some(Target::Select(Path::new(path))));
        assert_eq!(n.target(|_| false, |_| true), None);
        n.open = Some("hypersnip:history".into());
        assert_eq!(n.target(|_| false, |id| id == "hypersnip"), Some(Target::Address("hypersnip:history")));
        assert_eq!(n.target(|_| true, |_| false), None);
        for other in ["other:history", "hypersnip-other:1", r"snips\demo.exe", r"C:demo.exe"] {
            n.open = Some(other.into());
            assert_eq!(n.target(|_| true, |_| true), None);
        }
    }

    #[test]
    fn drive_roots_and_items_in_shares_have_a_place_but_devices_and_share_roots_do_not() {
        let mut n = read(r#"{"v":1,"app":"hypersnip","title":"ok"}"#).unwrap();
        for path in [r"D:\", r"C:\snips\", r"\\host\share\file.cmd", r"\\?\C:\snips\file.gif"] {
            n.open = Some(path.into());
            assert_eq!(n.target(|_| true, |_| panic!()), Some(Target::Select(Path::new(path))));
        }
        for path in [r"\\host\share", r"\\host\share\", r"\\.\pipe\test", r"\\?\GLOBALROOT\Device\test", r"C:\a:stream"] {
            n.open = Some(path.into());
            assert_eq!(n.target(|_| panic!(), |_| panic!()), None);
        }
    }

    #[test]
    fn one_notice_at_a_time_and_its_own_time_again_after_expansion() {
        let mut island = Island::new();
        let mut n = read(r#"{"v":1,"app":"x","title":"a","ms":6250}"#).unwrap();
        island.push(Activity::AddOn(n.clone()), 0);
        n.title = "b".into();
        island.push(Activity::AddOn(n.clone()), 100);
        assert_eq!(island.compact(), Some(&Activity::AddOn(n.clone())));
        assert_eq!(island.next_deadline(), Some(6350));
        n.app = "y".into();
        island.push(Activity::AddOn(n), 200);
        assert_eq!(island.form(), Form::Compact);
        island.expand();
        island.collapse(9000);
        assert!(!island.tick(15249));
        assert!(island.tick(15250));
    }
}
