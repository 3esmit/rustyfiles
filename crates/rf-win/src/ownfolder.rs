//! A program of rustyfiles does not keep its own installation folder as its working directory.
//!
//! WHY (updates from 0.7.0 to 0.7.2 did not apply). The updater replaces the installed program by renaming its
//! folder (`...\rustyfiles\current`), and Windows refuses to rename a folder that is some process's working directory (error 32,
//! "used by another process"; tried in a scratch folder: a child whose working directory is the folder blocks the rename, and the
//! rename goes through the moment the child ends). The installed shortcuts start rustyfiles IN that folder ("Start in":
//! `...\current`), and so does the updater when it starts the program again. Everything the program starts without naming a folder
//! inherits it: the window shown while an update is applied (a copy of the program run from the temporary folder, so the updater's
//! own check for "processes running from the installation" does not see it), every document opened from a folder view, every app
//! started from the dock. An updater's log: five of six updates that day gave up after ten tries with "one or more
//! running processes prevented it" and started the old version again. Every version from 0.7.0-beta.1 (the first with the update
//! window) to 0.7.3 has this.
//!
//! THE RULE. First thing in `main`, a program whose working directory lies inside its own installation moves to a neutral folder
//! (the user's profile; the temporary folder when there is none). Nothing in the program reads files relative to the working
//! directory.
//!
//! AND ANY OTHER FOLDER IT WAS STARTED IN, unless an argument needs it (issue 622: a USB disk "in use" at every eject, with no
//! window showing it). A process keeps a handle on its working directory for as long as it lives, and a drive with an open handle
//! cannot be ejected. Whoever starts rustyfiles chooses that directory: a program that opens a folder on the disk, a shortcut's
//! "Start in", AutoPlay. The dock, DirectLook and every program opened from a folder view inherit it. So the process leaves it
//! too, when none of its arguments is a path written relative to it ([`needs_the_folder`]): a terminal's `rustyfiles .` or
//! `rustyfiles sub\file.txt` still means the folder the terminal stands in, and there the directory is kept.

use std::path::{Path, PathBuf};

/// A path's parts for a comparison: without the `\\?\` prefix, either slash, lower case (Windows paths do not tell cases apart).
fn parts(p: &Path) -> Vec<String> {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.split(['\\', '/']).filter(|c| !c.is_empty()).map(str::to_lowercase).collect()
}

/// Whether `dir` is `root` or lies under it.
pub fn is_inside(dir: &Path, root: &Path) -> bool {
    let (d, r) = (parts(dir), parts(root));
    !r.is_empty() && d.len() >= r.len() && d[..r.len()] == r[..]
}

/// The folder an update or an uninstall has to be able to move: the program's own folder, and when that is the updater's `current`
/// the whole installation above it.
pub fn install_root(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let is_current = dir.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("current"));
    match dir.parent() {
        Some(up) if is_current && up.parent().is_some() => Some(up.to_path_buf()),
        _ => Some(dir.to_path_buf()),
    }
}

/// Where the process goes instead: the user's profile folder when there is one, else the temporary folder.
pub fn neutral(profile: Option<PathBuf>, temp: PathBuf) -> PathBuf {
    profile.unwrap_or(temp)
}

/// Whether a process started from `exe` with the working directory `cwd` has to leave it (pure: the decision of [`leave`]).
pub fn must_leave(exe: &Path, cwd: &Path) -> bool {
    install_root(exe).is_some_and(|root| is_inside(cwd, &root))
}

/// Whether one of the arguments (without the program's own name) only means something from the working directory: a path that is
/// not written in full. Options without a value (`--dock`), full paths (`E:\`, `\\server\share`), shell names (`shell:Downloads`,
/// `::{…}`) and addresses (`ftp://…`) do not. Anything else counts as needing it, an option's value too (`--select=notes.txt`,
/// `/select,notes.txt`): keeping the directory is what every version did, so a doubt changes nothing. Pure.
pub fn needs_the_folder(args: &[String]) -> bool {
    let mut args = args.iter().map(|a| a.trim().trim_matches('"'));
    while let Some(a) = args.next() {
        // our own option and its process number: rustyfiles starts DirectLook with `--parent <pid>`, and that number is no path (issue 4225:
        // it kept DirectLook in whatever folder it was started in, a disk's root included, and a disk with a process standing in it
        // cannot be ejected)
        if a == "--parent" {
            args.next();
            continue;
        }
        let whole = Path::new(a).is_absolute() || a.starts_with(r"\\") || a.starts_with("::") || a.contains("://") || a.to_ascii_lowercase().starts_with("shell:");
        let bare_option = a.starts_with("--") && !a.contains('=');
        if !(a.is_empty() || whole || bare_option || is_bare_drive(a)) {
            return true;
        }
    }
    false
}

/// `I:` and nothing more: a drive without a folder (issue 4225: `rustyfiles.exe "I:"`). Windows would read it as the drive's own
/// current directory, but the program opens the drive's root for it (tried with the working directory in a folder of the drive), so
/// nothing here needs the folder the process stands in.
fn is_bare_drive(a: &str) -> bool {
    let b = a.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Called first thing by every program of rustyfiles: leaves the installation folder when the process was started in it, and any
/// other folder when no argument needs it. Returns the folder it moved to, `None` when it stays where it is (or cannot move: then
/// nothing has changed).
pub fn leave() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cwd = std::env::current_dir().ok()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !must_leave(&exe, &cwd) && needs_the_folder(&args) {
        return None;
    }
    let to = neutral(std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir()), std::env::temp_dir());
    if parts(&to) == parts(&cwd) {
        return None;
    }
    // (a neutral folder that is itself inside the installation would be no way out)
    if is_inside(&to, &install_root(&exe)?) {
        return None;
    }
    std::env::set_current_dir(&to).ok().map(|()| to)
}

/// A drive is about to be ejected: when this process's working directory is on it, the process leaves it (issue 4225). Whoever
/// started rustyfiles chose that directory, and `.` or a relative path keeps it for good ([`needs_the_folder`]); a process standing
/// in a folder of a disk is a handle on it that no window of ours shows. Returns whether it moved.
pub fn leave_drive(letter: char) -> bool {
    let Ok(cwd) = std::env::current_dir() else { return false };
    let s = cwd.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut c = s.chars();
    if !matches!((c.next(), c.next()), (Some(l), Some(':')) if l.eq_ignore_ascii_case(&letter)) {
        return false;
    }
    let to = neutral(std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir()), std::env::temp_dir());
    std::env::set_current_dir(&to).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\x\AppData\Local\rustyfiles\current\rustyfiles.exe";

    #[test]
    fn the_installation_is_the_folder_above_current() {
        assert_eq!(install_root(Path::new(EXE)), Some(PathBuf::from(r"C:\Users\x\AppData\Local\rustyfiles")));
        assert_eq!(install_root(Path::new(r"C:\Users\x\AppData\Local\rustyfiles\CURRENT\directlook.exe")), Some(PathBuf::from(r"C:\Users\x\AppData\Local\rustyfiles")));
        // a portable copy or a build: the program's own folder
        assert_eq!(install_root(Path::new(r"D:\tools\rustyfiles\rustyfiles.exe")), Some(PathBuf::from(r"D:\tools\rustyfiles")));
        assert_eq!(install_root(Path::new(r"C:\dev\rustyfiles\target\release\rustyfiles.exe")), Some(PathBuf::from(r"C:\dev\rustyfiles\target\release")));
        // a folder called "current" at the top of a drive is not the updater's layout: the drive is never the installation
        assert_eq!(install_root(Path::new(r"C:\current\rustyfiles.exe")), Some(PathBuf::from(r"C:\current")));
    }

    #[test]
    fn a_process_started_in_its_installation_leaves_and_any_other_stays() {
        let exe = Path::new(EXE);
        // what the shortcut's "Start in" and the updater's restart give
        assert!(must_leave(exe, Path::new(r"C:\Users\x\AppData\Local\rustyfiles\current")));
        assert!(must_leave(exe, Path::new(r"C:\Users\x\AppData\Local\rustyfiles\current\")));
        assert!(must_leave(exe, Path::new(r"\\?\C:\Users\x\AppData\Local\rustyfiles\current")));
        assert!(must_leave(exe, Path::new(r"c:\users\X\appdata\local\RUSTYFILES\Current")), "cases are not told apart");
        assert!(must_leave(exe, Path::new(r"C:\Users\x\AppData\Local\rustyfiles")), "the installation itself: an uninstall removes it");
        assert!(must_leave(exe, Path::new(r"C:/Users/x/AppData/Local/rustyfiles/current")));
        // a terminal that starts `rustyfiles .` somewhere else means that folder
        assert!(!must_leave(exe, Path::new(r"C:\Users\x\Documents")));
        assert!(!must_leave(exe, Path::new(r"C:\Users\x\AppData\Local")));
        assert!(!must_leave(exe, Path::new(r"C:\Users\x\AppData\Local\rustyfiles-data")), "a folder that only begins with the same letters");
        assert!(!must_leave(exe, Path::new(r"D:\")));
        // the copy of the program that shows the update window runs from the temporary folder
        let copy = Path::new(r"C:\Users\x\AppData\Local\Temp\rustyfiles-update\rustyfiles-update.exe");
        assert!(!must_leave(copy, Path::new(r"C:\Users\x\AppData\Local\Temp")));
        assert!(must_leave(copy, Path::new(r"C:\Users\x\AppData\Local\Temp\rustyfiles-update")));
    }

    #[test]
    fn only_an_argument_written_from_the_folder_keeps_the_process_in_it() {
        let needs = |a: &[&str]| needs_the_folder(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        // what AutoPlay, a folder's "Open" and our own starts give: nothing that needs the folder (issue 622)
        assert!(!needs(&[]));
        assert!(!needs(&[r"N:\"]));
        assert!(!needs(&[r#""N:\Photos\2026""#]));
        assert!(!needs(&[r"\\server\share\x"]));
        assert!(!needs(&["--dock"]));
        assert!(!needs(&["--background"]));
        assert!(!needs(&["shell:Downloads"]));
        assert!(!needs(&["::{645FF040-5081-101B-9F08-00AA002F954E}"]));
        assert!(!needs(&["ftp://example.org/pub"]));
        // a terminal's way of naming things
        assert!(needs(&["."]));
        assert!(needs(&[r"sub\file.txt"]));
        assert!(needs(&["notes.txt"]));
        assert!(needs(&["C:notes.txt"]), "a drive without a root is read from that drive's own directory");
        // an option's value may be such a path: the directory stays, as before
        assert!(needs(&["--select", "notes.txt"]));
        assert!(needs(&["--select=notes.txt"]));
        assert!(needs(&["/select,notes.txt"]));
        assert!(needs(&[r"N:\", "."]));
    }

    /// Issue 4225: the Event Log named rustyfiles.exe ("I:") and directlook.exe (`--background --parent <pid>`) as the two programs that
    /// stopped an eject. Neither argument is a path that needs the folder the process was started in.
    #[test]
    fn a_bare_drive_and_our_own_process_number_need_no_folder() {
        let needs = |a: &[&str]| needs_the_folder(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(!needs(&["I:"]));
        assert!(!needs(&[r#""i:""#]));
        assert!(!needs(&["--background", "--parent", "26788"]));
        assert!(needs(&["--msg", "x"]), "an option's other values still count");
        assert!(!needs(&["--parent", "26788", "--background"]));
        // the number belongs to the option only: a path after it still counts
        assert!(needs(&["--parent", "26788", "notes.txt"]));
        // more than the drive is something else
        assert!(needs(&["I:notes.txt"]));
        assert!(needs(&["I:."]));
        assert!(!is_bare_drive("I"));
        assert!(!is_bare_drive("1:"));
        assert!(!is_bare_drive("I:\\"));
    }

    #[test]
    fn a_process_not_standing_on_the_drive_stays_put() {
        let here = std::env::current_dir().unwrap();
        let on = here.to_string_lossy().chars().next().unwrap().to_ascii_uppercase();
        let other = if on == 'Q' { 'R' } else { 'Q' };
        assert!(!leave_drive(other));
        assert_eq!(std::env::current_dir().unwrap(), here);
    }

    #[test]
    fn inside_means_the_folder_or_below_it() {
        assert!(is_inside(Path::new(r"C:\a\b"), Path::new(r"C:\a")));
        assert!(is_inside(Path::new(r"C:\a"), Path::new(r"C:\a")));
        assert!(!is_inside(Path::new(r"C:\a"), Path::new(r"C:\a\b")));
        assert!(!is_inside(Path::new(r"C:\ab"), Path::new(r"C:\a")));
        assert!(!is_inside(Path::new(r"C:\a"), Path::new("")), "no folder holds everything");
    }

    #[test]
    fn the_way_out_is_the_profile_and_the_temporary_folder_without_one() {
        assert_eq!(neutral(Some(PathBuf::from(r"C:\Users\x")), PathBuf::from(r"C:\T")), PathBuf::from(r"C:\Users\x"));
        assert_eq!(neutral(None, PathBuf::from(r"C:\T")), PathBuf::from(r"C:\T"));
    }

    /// The reason for this module, on the system the tests run on: a folder that is a process's working directory cannot be renamed,
    /// and can be the moment that process is gone. (A child process stands in the folder: the test process's own working directory is
    /// one value for all tests of this binary and is not touched.)
    #[test]
    fn a_folder_that_is_a_working_directory_cannot_be_renamed_until_the_process_is_gone() {
        let base = std::env::temp_dir().join(format!("rf-ownfolder-{}", std::process::id()));
        let (here, moved) = (base.join("here"), base.join("moved"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&here).unwrap();
        // a child that only waits (a few seconds at most; it is ended below)
        // (one process and no shell around it: a shell's own child would inherit the folder and outlive the shell)
        let mut child = std::process::Command::new("ping")
            .args(["-n", "6", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .current_dir(&here)
            .spawn()
            .expect("ping starts");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let blocked = std::fs::rename(&here, &moved).is_err();
        let _ = child.kill();
        let _ = child.wait();
        // (the folder is free a moment after the process has ended)
        let free = (0..20).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            std::fs::rename(&here, &moved).is_ok()
        });
        let _ = std::fs::remove_dir_all(&base);
        assert!(blocked, "Windows renamed a folder that was a working directory: the reason for this module is gone");
        assert!(free, "the folder could not be renamed after the process had ended");
    }
}
