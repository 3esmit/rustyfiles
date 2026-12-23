//! The privacy decision for one clipboard change, made from the list of formats alone, before any
//! data is read. Format names are from Microsoft's "Clipboard Formats" page (Cloud Clipboard and
//! Clipboard History Formats), except `FORMAT_VIEWER_IGNORE`, which is an older convention that
//! password managers follow and is NOT on a Microsoft page.

/// Any data in this format keeps all formats out of history and cloud sync.
pub const FORMAT_EXCLUDE: &str = "ExcludeClipboardContentFromMonitorProcessing";
/// A DWORD: 0 = not in history, 1 = explicitly include.
pub const FORMAT_CAN_INCLUDE: &str = "CanIncludeInClipboardHistory";
/// A DWORD: 0 = not synchronised. Does not affect local history.
pub const FORMAT_CAN_UPLOAD: &str = "CanUploadToCloudClipboard";
/// Convention (not Microsoft's): clipboard viewers must not record this change.
pub const FORMAT_VIEWER_IGNORE: &str = "Clipboard Viewer Ignore";

/// What the clipboard offered, as far as privacy is concerned.
pub struct Present<'a> {
    /// Names of the registered formats on the clipboard (standard formats need not be listed).
    pub names: &'a [&'a str],
    /// The value of `CanIncludeInClipboardHistory` if it is present and could be read.
    pub can_include_dword: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    ExcludedByProgram,
    HistoryForbidden,
    ViewerIgnore,
    OurOwnWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Record,
    Skip(SkipReason),
}

fn has(p: &Present, wanted: &str) -> bool {
    p.names.iter().any(|n| n.eq_ignore_ascii_case(wanted))
}

/// Decides whether this clipboard change goes into the history. `own_write` is true when the
/// change was made by our own paste. Order matters only for the reason reported: any one rule
/// is enough to skip. `CanIncludeInClipboardHistory` on the clipboard with a value that could not
/// be read is a skip too: the program said something about its history and we do not know what
/// (a value rendered late, or a read that failed), and recording a password is the worse mistake.
/// Without the format nothing is forbidden, and `CanUploadToCloudClipboard` = 0 alone still
/// records (it is about sync).
pub fn decide(p: &Present, own_write: bool) -> Verdict {
    if own_write {
        return Verdict::Skip(SkipReason::OurOwnWrite);
    }
    if has(p, FORMAT_EXCLUDE) {
        return Verdict::Skip(SkipReason::ExcludedByProgram);
    }
    if has(p, FORMAT_CAN_INCLUDE) && p.can_include_dword.is_none_or(|v| v == 0) {
        return Verdict::Skip(SkipReason::HistoryForbidden);
    }
    if has(p, FORMAT_VIEWER_IGNORE) {
        return Verdict::Skip(SkipReason::ViewerIgnore);
    }
    Verdict::Record
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p<'a>(names: &'a [&'a str], d: Option<u32>) -> Present<'a> {
        Present { names, can_include_dword: d }
    }

    #[test]
    fn exclude_format_means_skip() {
        assert_eq!(decide(&p(&["ExcludeClipboardContentFromMonitorProcessing"], None), false), Verdict::Skip(SkipReason::ExcludedByProgram));
        assert_eq!(decide(&p(&["excludeclipboardcontentfrommonitorprocessing"], None), false), Verdict::Skip(SkipReason::ExcludedByProgram));
    }

    #[test]
    fn can_include_zero_means_skip() {
        assert_eq!(decide(&p(&[FORMAT_CAN_INCLUDE], Some(0)), false), Verdict::Skip(SkipReason::HistoryForbidden));
    }

    #[test]
    fn can_include_one_records_unless_excluded() {
        assert_eq!(decide(&p(&[FORMAT_CAN_INCLUDE], Some(1)), false), Verdict::Record);
        assert_eq!(decide(&p(&[FORMAT_CAN_INCLUDE, FORMAT_EXCLUDE], Some(1)), false), Verdict::Skip(SkipReason::ExcludedByProgram));
        // present but unreadable: we do not know what the program said, so it is not recorded
        assert_eq!(decide(&p(&[FORMAT_CAN_INCLUDE], None), false), Verdict::Skip(SkipReason::HistoryForbidden));
    }

    #[test]
    fn viewer_ignore_means_skip() {
        assert_eq!(decide(&p(&[FORMAT_VIEWER_IGNORE], None), false), Verdict::Skip(SkipReason::ViewerIgnore));
    }

    #[test]
    fn cloud_upload_zero_alone_still_records() {
        assert_eq!(decide(&p(&[FORMAT_CAN_UPLOAD], Some(0)), false), Verdict::Record);
    }

    #[test]
    fn own_write_is_skipped() {
        assert_eq!(decide(&p(&[], None), true), Verdict::Skip(SkipReason::OurOwnWrite));
    }

    #[test]
    fn no_special_formats_records() {
        assert_eq!(decide(&p(&[], None), false), Verdict::Record);
        assert_eq!(decide(&p(&["PNG", "Preferred DropEffect"], None), false), Verdict::Record);
    }

    #[test]
    fn names_compare_without_case() {
        assert_eq!(decide(&p(&["CLIPBOARD VIEWER IGNORE"], None), false), Verdict::Skip(SkipReason::ViewerIgnore));
        assert_eq!(decide(&p(&["canincludeinclipboardhistory"], Some(0)), false), Verdict::Skip(SkipReason::HistoryForbidden));
    }
}
