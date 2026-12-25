//! Whether Smart App Control is on (issue 4165). It blocks programs and DLLs that are not signed or not reputable, and rustyfiles'
//! Open / Save dialog DLL (loaded into other programs, browsers above all) is not signed yet: the reporter's browser downloads were
//! blocked until "rustyfiles in Open / Save dialogs" was turned off. The setting's card and the first-start question say so.
//!
//! The state is Microsoft's documented policy value `VerifiedAndReputablePolicyState` under
//! `HKLM\SYSTEM\CurrentControlSet\Control\CI\Policy` (readable without administrator rights): 0 off, 1 on (enforcing), 2 evaluation
//! (it is learning and blocks nothing yet). Read only; nothing here changes it.

use windows_registry::LOCAL_MACHINE;

const KEY: &str = r"SYSTEM\CurrentControlSet\Control\CI\Policy";
const VALUE: &str = "VerifiedAndReputablePolicyState";

/// What the policy value says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    /// Enforcing: unsigned DLLs are blocked.
    On,
    /// Still learning whether to turn itself on: blocks nothing yet.
    Evaluation,
    /// The value is missing (a Windows without Smart App Control) or unreadable.
    Unknown,
}

/// The value's meaning. Pure.
pub fn state_from(value: Option<u32>) -> State {
    match value {
        Some(0) => State::Off,
        Some(1) => State::On,
        Some(2) => State::Evaluation,
        _ => State::Unknown,
    }
}

/// Smart App Control's state now (a registry read, read only).
pub fn state() -> State {
    state_from(LOCAL_MACHINE.open(KEY).and_then(|k| k.get_u32(VALUE)).ok())
}

/// Whether it is on and blocks unsigned programs.
pub fn is_on() -> bool {
    state() == State::On
}

#[cfg(test)]
mod tests {
    use super::{State, state_from};

    #[test]
    fn the_policy_value_means_off_on_or_evaluation() {
        assert_eq!(state_from(Some(0)), State::Off);
        assert_eq!(state_from(Some(1)), State::On);
        assert_eq!(state_from(Some(2)), State::Evaluation, "evaluation mode blocks nothing: no warning");
        assert_eq!(state_from(None), State::Unknown);
        assert_eq!(state_from(Some(7)), State::Unknown);
    }

    #[test]
    fn only_the_enforcing_state_is_a_block() {
        assert!(state_from(Some(1)) == State::On && state_from(Some(2)) != State::On && state_from(Some(0)) != State::On);
    }
}
