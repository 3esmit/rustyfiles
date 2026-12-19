//! The opt-in dock passes explicit requests to the installed AirDrop add-on.

use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const ID: &str = "airdrop";
const RECEIVE_UI_VERSION: &str = "0.2.0";
const TRUSTED_UI_VERSION: &str = "0.3.0";
const PROMPTED_UI_VERSION: &str = "0.4.0";

#[derive(Clone, Copy)]
pub(super) enum Action { Open, Everyone, Trusted, Prompted }

#[derive(Clone, Deserialize, Eq, PartialEq)]
pub(super) struct Session {
    token: String,
    end_ms: Option<u64>,
    #[serde(default)]
    trusted: bool,
    #[serde(default)]
    pub(super) prompted: bool,
    pid: u32,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct Status {
    pub ready: bool,
    pub receive_controls: bool,
    pub trusted_controls: bool,
    pub prompted_controls: bool,
    pub session: Option<Session>,
    pub radio_active: Option<bool>,
}

impl Status {
    pub(super) fn rows(&self) -> usize {
        let receiving = if self.session.is_some() { 1 }
            else if self.ready { usize::from(self.receive_controls) + usize::from(self.trusted_controls) + usize::from(self.prompted_controls) }
            else { 0 };
        1 + usize::from(self.radio_active.is_some()) + receiving
    }
}

pub(super) fn managed_shell() -> bool {
    std::env::var_os(rf_win::shellhost::ready::VAR).is_some()
        && crate::shell::live::current() == Some(rf_win::shellhost::ShellMode::Shell)
}

fn receive_capable(minimum: &str) -> bool {
    crate::addons::installed(ID).is_some_and(|addon| !crate::addons::newer(minimum, &addon.version))
}

fn state_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RUSTYFILES_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("airdrop-data"));
    }
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("rustyfiles-addons").join("airdrop-data"))
}

fn valid_token(token: &str) -> bool {
    token.len() == 32 && token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn read_session(dir: &Path, program: &Path) -> Option<Session> {
    let file = std::fs::File::open(dir.join("receive-state.json")).ok()?;
    let mut data = Vec::new();
    file.take(4097).read_to_end(&mut data).ok()?;
    if data.len() > 4096 { return None; }
    let session = Session::parse(&data)?;
    // Ignore a stale state file left by a previous process or an add-on update.
    rf_win::folder_procs::running_in(program.parent()?).into_iter()
        .any(|(pid, path)| pid == session.pid && path == program).then_some(session)
}

pub(super) fn status(enabled: bool, shell: bool) -> Option<Status> {
    if !enabled { return None; }
    let program = crate::addons::program(ID)?;
    let installed = if shell { crate::addons::installed(ID) } else { None };
    let capable = |minimum| installed.as_ref().is_some_and(|addon| !crate::addons::newer(minimum, &addon.version));
    let receive_controls = capable(RECEIVE_UI_VERSION);
    let trusted_controls = capable(TRUSTED_UI_VERSION);
    let prompted_controls = capable(PROMPTED_UI_VERSION);
    let session = if receive_controls { state_directory().and_then(|dir| read_session(&dir, &program)) } else { None };
    let radio_active = if shell { rf_win::network::awdl::dock_radio_active() } else { None };
    Some(Status { ready: rf_win::network::awdl::ready(), receive_controls, trusted_controls, prompted_controls, session, radio_active })
}

pub(super) fn open(theme: &str, lang: &str, action: Action, shell: bool) -> Result<(), String> {
    let exe = crate::addons::program(ID).ok_or("The AirDrop add-on is unavailable.")?;
    let mut command = std::process::Command::new(exe);
    command.args(["--theme", theme, "--lang", lang]);
    let receive = match action {
        Action::Open => None,
        Action::Everyone => Some(("--receive-everyone", RECEIVE_UI_VERSION)),
        Action::Trusted => Some(("--receive-trusted", TRUSTED_UI_VERSION)),
        Action::Prompted => Some(("--receive-prompted", PROMPTED_UI_VERSION)),
    };
    if let Some((flag, minimum)) = receive {
        if !shell || !receive_capable(minimum) || !rf_win::network::awdl::ready() {
            return Err("The AirDrop receive controls need an active link and the current add-on in the replacement shell.".into());
        }
        command.arg(flag);
    }
    if shell && receive_capable(RECEIVE_UI_VERSION) {
        command.args(["--shell-owner", &std::process::id().to_string()]);
    }
    command.spawn().map(|_| ()).map_err(|err| err.to_string())
}

pub(super) fn stop(session: &Session, shell: bool) -> Result<(), String> {
    if !shell || !valid_token(&session.token) { return Err("The AirDrop session is unavailable.".into()); }
    let dir = state_directory().ok_or("No AirDrop state directory.")?;
    let program = crate::addons::program(ID).ok_or("The AirDrop add-on is unavailable.")?;
    if read_session(&dir, &program).as_ref() != Some(session) { return Ok(()); }
    let flag = dir.join(format!("stop-{}", session.token));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(flag) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err.to_string()),
    }
}

impl Session {
    fn parse(data: &[u8]) -> Option<Self> {
        let session: Self = serde_json::from_slice(data).ok()?;
        let policy_is_valid = matches!((session.end_ms, session.trusted, session.prompted),
            (Some(_), false, false) | (None, true, false) | (None, false, true));
        (valid_token(&session.token) && policy_is_valid).then_some(session)
    }

    pub(super) fn remaining(&self) -> Option<u64> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        self.end_ms.map(|end| (u128::from(end).saturating_sub(now).div_ceil(1000).min(600)) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_generated_tokens_can_name_a_stop_request() {
        assert!(valid_token("0123456789abcdef0123456789abcdef"));
        assert!(!valid_token("../a9876543210fedcba9876543210fed"));
        assert!(!valid_token("abc"));
    }

    #[test]
    fn dock_reserves_space_for_radio_controls_and_receive_policy_independently() {
        let mut state = Status { ready: false, receive_controls: true, trusted_controls: false, prompted_controls: false, session: None, radio_active: None };
        assert_eq!(state.rows(), 1);
        state.radio_active = Some(false);
        assert_eq!(state.rows(), 2);
        state.ready = true;
        assert_eq!(state.rows(), 3);
        state.radio_active = Some(true);
        assert_eq!(state.rows(), 3);
        state.trusted_controls = true;
        assert_eq!(state.rows(), 4);
        state.prompted_controls = true;
        assert_eq!(state.rows(), 5);
        state.session = Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":null,"trusted":true}"#);
        assert_eq!(state.rows(), 3);
        state.ready = false;
        assert_eq!(state.rows(), 3);
    }

    #[test]
    fn status_distinguishes_legacy_timed_sessions_from_both_untimed_policies() {
        let timed = Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":1}"#).unwrap();
        let trusted = Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":null,"trusted":true}"#).unwrap();
        let prompted = Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":null,"trusted":false,"prompted":true}"#).unwrap();
        assert_eq!(timed.remaining(), Some(0));
        assert_eq!(trusted.remaining(), None);
        assert_eq!(prompted.remaining(), None);
        assert!(!timed.prompted && !trusted.prompted && prompted.prompted);
        assert!(Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":null}"#).is_none());
        assert!(Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":null,"trusted":true,"prompted":true}"#).is_none());
        assert!(Session::parse(br#"{"token":"0123456789abcdef0123456789abcdef","pid":5,"end_ms":1,"prompted":true}"#).is_none());
    }
}
