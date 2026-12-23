//! A notice can name an item to select or an address for its own installed program.
//! Nothing here runs on receipt of the line or on the Dock's interface thread.

use std::path::{Path, PathBuf};
use std::process::Command;

use rf_win::dock::hyperisland::notice::{Notice, Target};

pub(super) fn follow(notice: Notice) {
    let mut program = None;
    let target = notice.target(
        |p| p.metadata().is_ok_and(|m| m.is_file() || m.is_dir()),
        |id| {
            program = crate::addons::program(id);
            program.is_some()
        },
    );
    match target {
        Some(Target::Select(path)) => select(path),
        Some(Target::Address(address)) => {
            if let Some(mut cmd) = program.and_then(|exe| address_command(exe, address)) {
                let _ = cmd.spawn();
            }
        }
        None => {}
    }
}

fn address_command(exe: PathBuf, address: &str) -> Option<Command> {
    // Even a damaged installation record must never send an address through a batch interpreter.
    if !exe.is_absolute() || !exe.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    let mut cmd = Command::new(exe);
    cmd.arg("--open").arg(address);
    Some(cmd)
}

fn select(path: &Path) {
    let mut path = rf_core::history::clean_path(path);
    let Some((parent, name)) = crate::workspace::selection_for(&path) else { return };
    if let rf_core::Location::Path(dir) = parent {
        // The list selects by exact name. Ask for the spelling on disk without resolving a link to its target.
        let Ok(Some(entry)) = rf_win::stat_entry(&dir, &name) else { return };
        path = dir.join(&*entry.name);
    }
    let message = format!("{}{}", crate::workspace::SELECT_PREFIX, path.display());
    if std::env::var_os("RUSTYFILES_MULTI_INSTANCE").is_none()
        && rf_win::single_instance::send_to(&rf_win::single_instance::instance_name(), &message)
    {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = selection_command(&exe, &path).spawn();
    }
}

// The Dock lives in a separate process. On a cold start pass the path privately to
// the selection branch, never as a command-line argument that could reach Explorer.
pub(crate) const SELECT_ARG: &str = "--island-select";
pub(crate) const SELECT_ENV: &str = "RUSTYFILES_ISLAND_SELECT";

fn selection_command(exe: &Path, path: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.arg(SELECT_ARG).env(SELECT_ENV, path);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn the_address_is_a_single_argument_even_with_quotes_and_switches() {
        let exe = Path::new(r"C:\add ons\hypersnip.exe");
        let address = r#"hypersnip:show "a b" --other & more"#;
        let cmd = address_command(exe.into(), address).unwrap();
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert!(cmd.get_args().eq([OsStr::new("--open"), OsStr::new(address)]));
        for bad in [r"C:\test.cmd", r"C:\test.bat", "hypersnip.exe"] {
            assert!(address_command(bad.into(), address).is_none());
        }
    }

    #[test]
    fn a_cold_start_keeps_the_item_off_the_command_line() {
        let exe = Path::new(r"C:\app\rustyfiles.exe");
        let file = Path::new(r"C:\clips\A & B, test.exe");
        let cmd = selection_command(exe, file);
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert!(cmd.get_args().eq([OsStr::new(SELECT_ARG)]));
        assert!(cmd.get_envs().eq([(OsStr::new(SELECT_ENV), Some(file.as_os_str()))]));
    }
}
