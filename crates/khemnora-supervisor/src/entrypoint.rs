//! Process entry point for the detached supervisor.
//!
//! The desktop executable is copied to the recovery area and started with
//! either `--supervise <transaction>` (immediately before an install) or
//! `--supervisor-resume <transaction>` (from `RunOnce` after a reboot).

use std::ffi::OsString;

use crate::layout::{Layout, RecoveryRoot};
use crate::state::State;
use crate::supervise::{supervise, SupervisorOptions};

/// Run supervisor mode if the arguments request it. Returns an exit code, or
/// `None` for a normal application start.
pub fn run_if_supervisor(args: &[OsString]) -> Option<i32> {
    let mode = args.get(1)?.to_str()?;
    if mode != "--supervise" && mode != "--supervisor-resume" {
        return None;
    }
    let Some(transaction) = args.get(2) else {
        eprintln!("KHEMNORA supervisor: {mode} requires a transaction id");
        return Some(2);
    };
    Some(supervise_from_exe(&transaction.to_string_lossy()))
}

fn supervise_from_exe(transaction: &str) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(_) => return 1,
    };
    let root = match RecoveryRoot::from_supervisor_exe(&exe) {
        Ok(root) => root,
        Err(error) => {
            let _ = std::fs::write(
                std::env::temp_dir().join("khemnora-supervisor-error.log"),
                format!("invalid supervisor location: {error}\n"),
            );
            return 1;
        }
    };
    let state = match State::load(&root) {
        Ok(state) => state,
        Err(error) => {
            root.log(transaction, format!("cannot read state: {error}"));
            return 1;
        }
    };
    let Some(active) = state.active else {
        root.log(transaction, "no active transaction");
        return 0;
    };
    let layout = match Layout::new(root.clone(), &active.install_dir) {
        Ok(layout) => layout,
        Err(error) => {
            root.log(transaction, format!("invalid installation: {error}"));
            return 1;
        }
    };
    match supervise(&layout, transaction, &SupervisorOptions::default()) {
        Ok(outcome) => {
            root.log(transaction, format!("supervisor finished: {outcome:?}"));
            outcome.exit_code()
        }
        Err(error) => {
            root.log(transaction, format!("supervisor error: {error}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_arguments_do_not_enter_supervisor_mode() {
        assert_eq!(run_if_supervisor(&[OsString::from("khemnora")]), None);
        assert_eq!(
            run_if_supervisor(&[OsString::from("khemnora"), OsString::from("--json")]),
            None
        );
    }

    #[test]
    fn a_supervisor_mode_without_a_transaction_is_refused() {
        let args = vec![
            OsString::from("khemnora-supervisor"),
            OsString::from("--supervise"),
        ];
        assert_eq!(run_if_supervisor(&args), Some(2));
    }
}
