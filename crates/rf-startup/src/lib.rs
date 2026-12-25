//! What Windows starts at sign-in, as a list, and the plan of a run: the half of the start-up code that touches no Windows API.
//!
//! This was `rf_win::startup` (shell plan increment H1) and moved here so that HyperTask can list the same entries without
//! depending on all of rf-win. The real machine behind the traits (registry, Startup folders, shortcuts, processes, launching)
//! stays in `rf_win::startup::system`, which re-exports everything below under the old paths.
//!
//! | module | what it is |
//! |---|---|
//! | `model` | sources and their order, the entry, the counts |
//! | `command` | cutting a Run value into program and arguments as `CreateProcess` does; `%VARIABLES%` |
//! | `approved` | the `StartupApproved` binary value (on/off as Task Manager and Settings write it) |
//! | `runonce` | the `!` and `*` prefixes of a RunOnce name |
//! | `collect` | the list, built through traits (registry, folders, shortcuts, processes, disk, environment) |
//! | `plan` | order, stagger, what is skipped and why |
//! | `run` | `run_all` over `Launcher`, `RunOnceStore` and `Pacer`, covered by fakes |
//!
//! NOTHING HERE STARTS A PROGRAM OR DELETES A VALUE BY ITSELF.

pub mod approved;
pub mod collect;
pub mod command;
pub mod model;
pub mod plan;
pub mod run;
pub mod runonce;
