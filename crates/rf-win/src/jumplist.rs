//! Taskbar jump list (right-click on the taskbar button): "New window" / "New tab" tasks, the
//! pinned folders and the folders used last, like Files. Blocking + COM: call off the UI thread.

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, SHFILEINFOW,
    SHGFI_ICONLOCATION, SHGetFileInfoW, ShellLink,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::core::{Interface, PCWSTR};

use crate::shell::ensure_com;
use crate::wide::{from_wide, wide};

/// Command-line switch of the "New window" task.
pub const NEW_WINDOW_ARG: &str = "--new-window";

fn link(exe: &Path, args: &str, title: &str, icon: Option<(&str, i32)>) -> windows::core::Result<IShellLinkW> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let we = wide(exe);
        l.SetPath(PCWSTR(we.as_ptr()))?;
        let wa = wide(args);
        l.SetArguments(PCWSTR(wa.as_ptr()))?;
        match icon {
            Some((file, ix)) => {
                let wi = wide(file);
                l.SetIconLocation(PCWSTR(wi.as_ptr()), ix)?;
            }
            None => l.SetIconLocation(PCWSTR(we.as_ptr()), 0)?,
        }
        let store: IPropertyStore = l.cast()?;
        store.SetValue(&PKEY_Title, &PROPVARIANT::from(title))?;
        store.Commit()?;
        Ok(l)
    }
}

/// An icon file the list can point at. A missing file would leave the entry with no picture at all
/// and a file on another computer is never opened for a picture here.
fn usable_icon(file: PathBuf, index: i32, folder: &Path) -> Option<(String, i32)> {
    if file.as_os_str().is_empty() || crate::folder_custom::icon_on_another_computer(&file, Some(folder)) || !file.exists() {
        return None;
    }
    Some((file.to_string_lossy().into_owned(), index))
}

/// The icon the folder names in its own desktop.ini. The shell is asked only after this because it
/// can hand back an older icon for a folder whose icon was changed while the program was running.
fn custom_folder_icon(path: &Path) -> Option<(String, i32)> {
    let attrs = std::fs::metadata(path).ok().map(|m| std::os::windows::fs::MetadataExt::file_attributes(&m))?;
    if !crate::thumbs::folder_has_own_icon(attrs) {
        return None;
    }
    let (file, index) = crate::folder_custom::folder_icon(path)?;
    let file = PathBuf::from(crate::folder_custom::expand_env(&file));
    let file = if file.is_relative() { path.join(file) } else { file };
    usable_icon(file, index, path)
}

/// The icon location the shell gives the folder itself. This is what names the Downloads and
/// Documents pictures when no desktop.ini followed the folder to where it stands now.
fn shell_folder_icon(path: &Path) -> Option<(String, i32)> {
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let got = unsafe {
        SHGetFileInfoW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICONLOCATION)
    };
    if got == 0 {
        return None;
    }
    let file = from_wide(&info.szDisplayName);
    usable_icon(PathBuf::from(crate::folder_custom::expand_env(&file)), info.iIcon, path)
}

/// The icon a folder entry in the list carries (issue 4452). Every entry used to point at the plain
/// folder picture so a pinned Downloads folder and a folder with its own icon both looked plain.
/// The plain picture stays only for a folder that gives no usable icon of its own.
fn icon_of_folder(path: &Path, fallback: &str) -> (String, i32) {
    custom_folder_icon(path).or_else(|| shell_folder_icon(path)).unwrap_or_else(|| (fallback.to_string(), 3))
}

/// A named group of folders in the jump list: `(title, folder)` each.
pub type Category = (String, Vec<(String, PathBuf)>);

/// One write of the list at a time in this process.
///
/// WHY. `CommitList` writes the list's file by replacing it. Two commits at once collide, and the loser fails with "unable to
/// remove the file to be replaced" (0x80070497): nine of those within five seconds in a user's log (the log in issue 33,
/// 2026-11-15), where every change of the recent folders started a write of its own on a thread of its own.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How often a write is tried again when the list's file was in other hands, and the wait before the first of those tries.
const BUSY_RETRIES: u32 = 2;
const BUSY_WAIT_MS: u64 = 150;

/// Whether a failed write is worth another try: the list's file was held for a moment (another program's commit for the same
/// taskbar identity, the shell reading it). Windows' codes for a file that cannot be replaced, is shared or is locked:
/// ERROR_UNABLE_TO_REMOVE_REPLACED, ERROR_UNABLE_TO_MOVE_REPLACEMENT and its second form, ERROR_SHARING_VIOLATION,
/// ERROR_LOCK_VIOLATION; and ERROR_ALREADY_EXISTS, which is what one of six writers at once got here (`writers_at_once_without_turns`,
/// 2026-11-16: three of them 0x80070497, one 0x800700B7, two got through).
pub fn busy(hresult: u32) -> bool {
    matches!(hresult, 0x8007_0497 | 0x8007_0498 | 0x8007_0499 | 0x8007_0020 | 0x8007_0021 | 0x8007_00B7)
}

/// Whether `AppendCategory` refused the folders because of the user's privacy settings: with "Show recently opened items in
/// Jump Lists" off (or the policy that turns it off) every custom category is refused with E_ACCESSDENIED, and Microsoft's
/// documentation of `AppendCategory` says to go on with the tasks and commit. Before, that refusal ended the whole write, so those
/// users got no jump list at all, not even "New window".
pub fn categories_refused(hresult: u32) -> bool {
    hresult == 0x8007_0005
}

/// Replaces the jump list: tasks + categories of folders, in the order given (Windows shows
/// only as many items as the list has room for; the first category is filled first).
/// Writers take turns (see [`WRITING`]), and a write that found the list's file busy is tried again.
pub fn set(exe: &Path, tasks: &[(&str, &str)], categories: &[Category]) -> anyhow::Result<()> {
    ensure_com();
    let _turn = WRITING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut tried = 0;
    loop {
        match write(exe, tasks, categories) {
            Ok(()) => return Ok(()),
            Err(e) if tried < BUSY_RETRIES && busy(e.code().0 as u32) => {
                tried += 1;
                std::thread::sleep(std::time::Duration::from_millis(BUSY_WAIT_MS * u64::from(tried)));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// One write, as it is: no turn, no second try (see [`set`]).
fn write(exe: &Path, tasks: &[(&str, &str)], categories: &[Category]) -> windows::core::Result<()> {
    unsafe {
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut slots = 0u32;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        let fallback_icon = std::env::var("SystemRoot").map(|r| format!(r"{r}\System32\imageres.dll")).unwrap_or_default();
        let mut room = slots.max(5) as usize;
        for (cat_title, folders) in categories {
            if folders.is_empty() || room == 0 {
                continue;
            }
            let coll: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            for (title, path) in folders.iter().take(room) {
                let args = format!("\"{}\"", path.display());
                let icon = icon_of_folder(path, &fallback_icon);
                if let Ok(l) = link(exe, &args, title, Some((&icon.0, icon.1))) {
                    coll.AddObject(&l)?;
                }
            }
            room = room.saturating_sub(folders.len());
            let wt = wide(cat_title);
            match list.AppendCategory(PCWSTR(wt.as_ptr()), &coll.cast::<IObjectArray>()?) {
                Ok(()) => {}
                // (the next categories would be refused the same way: the tasks still go in)
                Err(e) if categories_refused(e.code().0 as u32) => break,
                Err(e) => return Err(e),
            }
        }
        if !tasks.is_empty() {
            let coll: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            for (title, args) in tasks {
                coll.AddObject(&link(exe, args, title, None)?)?;
            }
            list.AddUserTasks(&coll.cast::<IObjectArray>()?)?;
        }
        list.CommitList()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Writes a jump list for the *test binary's* own taskbar identity (not the app's).
    #[test]
    fn builds_jump_list() {
        let exe = std::env::current_exe().unwrap();
        let pins = vec![("Belgeler".to_string(), std::env::temp_dir())];
        let recent = vec![("Son".to_string(), std::env::temp_dir()), ("Önceki".to_string(), std::env::temp_dir())];
        let cats = [("Sabitlenenler".to_string(), pins), ("Son klasörler".to_string(), recent), ("Boş".to_string(), Vec::new())];
        super::set(&exe, &[("Yeni pencere", super::NEW_WINDOW_ARG)], &cats).unwrap();
    }

    #[test]
    fn a_folder_with_its_own_icon_keeps_it_in_the_list() {
        let dir = std::env::temp_dir().join(format!("rf-jumplist-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shell32 = format!(r"{}\System32\shell32.dll", std::env::var("SystemRoot").unwrap());
        crate::folder_custom::set_folder_icon(&dir, Some((&shell32, 15))).unwrap();
        let icon = super::icon_of_folder(&dir, r"C:\Windows\System32\imageres.dll");
        assert_eq!(icon, (shell32, 15));
        let _ = crate::folder_custom::set_folder_icon(&dir, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_privacy_refusal_lets_the_tasks_go_on() {
        assert!(super::categories_refused(0x8007_0005), "E_ACCESSDENIED: recent items are off");
        assert!(!super::categories_refused(0x8004_0F03), "no file type registration: a real failure");
        assert!(!super::categories_refused(0x8007_0497), "a busy file is tried again, not skipped");
    }

    fn one_category(i: usize) -> [super::Category; 1] {
        [("Son klasörler".to_string(), vec![(format!("Klasör {i}"), std::env::temp_dir())])]
    }

    /// Several writers at once each get their turn (they collided until 2026-11-16: see `WRITING`).
    #[test]
    fn writers_at_once_take_turns() {
        let exe = std::env::current_exe().unwrap();
        let writers: Vec<_> = (0..6)
            .map(|i| {
                let exe = exe.clone();
                std::thread::spawn(move || super::set(&exe, &[("Yeni pencere", super::NEW_WINDOW_ARG)], &one_category(i)).map_err(|e| format!("{e:#}")))
            })
            .collect();
        for w in writers {
            w.join().unwrap().unwrap();
        }
    }

    /// What the turns prevent, for a look (`--ignored --nocapture`): the same writers without them. It shows Windows' behaviour,
    /// which is why it asserts nothing: on a quiet machine every one of them may get through.
    #[test]
    #[ignore]
    fn writers_at_once_without_turns() {
        let exe = std::env::current_exe().unwrap();
        let writers: Vec<_> = (0..6)
            .map(|i| {
                let exe = exe.clone();
                std::thread::spawn(move || {
                    crate::shell::ensure_com();
                    super::write(&exe, &[("Yeni pencere", super::NEW_WINDOW_ARG)], &one_category(i)).map_err(|e| format!("{:#x} {}", e.code().0, e.message()))
                })
            })
            .collect();
        for (i, w) in writers.into_iter().enumerate() {
            eprintln!("writer {i}: {:?}", w.join().unwrap());
        }
    }

    #[test]
    fn a_list_file_in_other_hands_is_worth_another_try_other_failures_are_not() {
        for code in [0x8007_0497u32, 0x8007_0498, 0x8007_0499, 0x8007_0020, 0x8007_0021, 0x8007_00B7] {
            assert!(super::busy(code), "{code:#x}");
        }
        // access denied (a policy that switches the lists off), not found, out of memory, a generic failure, success
        for code in [0x8007_0005u32, 0x8007_0002, 0x8007_000E, 0x8000_4005, 0] {
            assert!(!super::busy(code), "{code:#x}");
        }
    }
}