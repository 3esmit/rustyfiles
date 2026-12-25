//! Whether this process runs from an MSIX package: the Microsoft Store edition (notes/design/2026-12-08-store-edition.md). Such a
//! copy is updated by the Store, not by Velopack, and its writes to the user's registry go to a private copy unless the manifest
//! leaves a key out of that.

use std::sync::OnceLock;

// kernel32 has had this since Windows 8, like `dock::iconload`'s package calls: the `windows` crate feature that wraps it is not
// enabled here. It only reads.
unsafe extern "system" {
    fn GetCurrentPackageFullName(len: *mut u32, name: *mut u16) -> i32;
}

/// The package's full name ("Publisher.App_1.2.0.0_x64__hash"), or None for a copy that is not packaged (Velopack, portable, a
/// build), where Windows answers APPMODEL_ERROR_NO_PACKAGE.
pub fn full_name() -> Option<String> {
    let mut len = 0u32;
    // ERROR_INSUFFICIENT_BUFFER with the length when packaged
    if unsafe { GetCurrentPackageFullName(&mut len, std::ptr::null_mut()) } != 122 || len == 0 || len > 1024 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    if unsafe { GetCurrentPackageFullName(&mut len, buf.as_mut_ptr()) } != 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize]))
}

/// Whether the Microsoft Store has an update of this app waiting. The Store edition still checks for updates, and the answer leads
/// to the Store (the user, 2026-12-08: "the update check stays, but it should send people to the Store"); it asks the Store
/// itself, not GitHub, since a release reaches the Store only after its certification. Blocking: off the UI thread. An error when
/// the Store cannot be asked (a copy that is not from the Store, no network).
pub fn store_update_available() -> anyhow::Result<bool> {
    let store = windows::Services::Store::StoreContext::GetDefault()?;
    let updates = store.GetAppAndOptionalStorePackageUpdatesAsync()?.join()?;
    Ok(updates.Size()? > 0)
}

/// The path other programs and Windows are given to start rustyfiles: the registry (default file manager, Start with Windows),
/// jump lists, the Open/Save dialog's DLL and the browser add-on's host. For a packaged copy that is the Store edition's launcher
/// outside the package ([`store_launcher`]), else the app execution alias (`%LOCALAPPDATA%\Microsoft\WindowsApps\rustyfiles.exe`,
/// AppxManifest.xml): the package's own folder under WindowsApps changes with every Store update, and other programs may not start
/// an exe there by its path. Anything else: `exe` itself.
pub fn launch_path(exe: &std::path::Path) -> std::path::PathBuf {
    if is_packaged() {
        if let Some(launcher) = store_launcher() {
            return launcher;
        }
        if let Some(alias) = local_app_data().map(|d| d.join("Microsoft").join("WindowsApps").join("rustyfiles.exe"))
            && alias.exists()
        {
            return alias;
        }
    }
    exe.to_path_buf()
}

fn local_app_data() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
}

/// The launcher's name, beside the app in the package (scripts/msix-pack.ps1) and in its copy outside it.
pub const STORE_LAUNCHER: &str = "rustyfiles-open.exe";

/// The Store edition's launcher (crates/rf-launcher, src/open.rs), copied out of the package into
/// `%LOCALAPPDATA%\rustyfiles\store` once per process and refreshed when the package brings a different one. WHY: an MSIX
/// uninstall runs none of our code, and what Windows was given to start (a folder verb, Win+E, the sign-in start) would name a
/// program that is gone: Windows then cannot open any folder. Given the launcher instead, Windows starts IT after an uninstall, and
/// it puts everything back (notes/design/2026-12-16-store-uninstall-safety.md). None when not packaged or the copy failed.
pub fn store_launcher() -> Option<std::path::PathBuf> {
    static COPY: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    COPY.get_or_init(|| {
        if !is_packaged() {
            return None;
        }
        let src = std::env::current_exe().ok()?.with_file_name(STORE_LAUNCHER);
        let dir = local_app_data()?.join("rustyfiles").join("store");
        let dst = dir.join(STORE_LAUNCHER);
        let fresh = std::fs::read(&src).ok()?;
        if std::fs::read(&dst).ok().as_deref() != Some(fresh.as_slice()) {
            // (a copy that is running right now cannot be replaced: the old one keeps working, the next start tries again)
            let _ = std::fs::create_dir_all(&dir);
            if let Err(e) = std::fs::write(&dst, &fresh) {
                log::warn!("store launcher: not copied to {}: {e}", dst.display());
            }
        }
        dst.exists().then_some(dst)
    })
    .clone()
}

/// The Run value that has the launcher look, at each sign-in, whether the package is still installed ([`store_launcher`];
/// crates/rf-launcher/src/open.rs `CHECK_VALUE`). It is there only while the Store edition has changed something in Windows that
/// an uninstall would leave behind (`needed`), and it does nothing while the package is installed.
pub fn sync_uninstall_check(needed: bool) {
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "rustyfiles uninstall check";
    if !is_packaged() {
        return;
    }
    let Ok(run) = windows_registry::CURRENT_USER.create(RUN_KEY) else { return };
    match store_launcher().filter(|_| needed) {
        Some(launcher) => {
            let command = format!("\"{}\" --uninstall-check", launcher.display());
            if run.get_string(VALUE).ok().as_deref() != Some(command.as_str()) {
                let _ = run.set_string(VALUE, &command);
            }
        }
        None => {
            let _ = run.remove_value(VALUE);
        }
    }
}

/// [`full_name`] is some: asked once, a process does not change package.
pub fn is_packaged() -> bool {
    static PACKAGED: OnceLock<bool> = OnceLock::new();
    *PACKAGED.get_or_init(|| full_name().is_some())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_test_run_is_not_packaged() {
        assert_eq!(super::full_name(), None);
        assert!(!super::is_packaged());
    }
}
