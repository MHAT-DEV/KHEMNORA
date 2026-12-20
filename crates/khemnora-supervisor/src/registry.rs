//! One-shot resume registration for a reboot during an update.
//!
//! `RunOnce` is used instead of `Run`: it executes at most once, so a failing
//! supervisor cannot create a logon loop. The state file remains the source of
//! truth; a user can always run `khem recovery app resume` manually.

use std::path::Path;

#[cfg(windows)]
use crate::error::io_error;
use crate::error::Result;

pub const RUN_ONCE_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\RunOnce";
pub const RUN_ONCE_VALUE: &str = "KHEMNORA-Recovery";

/// The exact command stored in `RunOnce`.
pub fn resume_command(supervisor: &Path, transaction: &str) -> String {
    format!(
        "\"{}\" --supervisor-resume {transaction}",
        supervisor.display()
    )
}

/// Register the supervisor to resume after the next logon.
pub fn register_resume(supervisor: &Path, transaction: &str) -> Result<()> {
    let command = resume_command(supervisor, transaction);
    reg(&[
        "add",
        RUN_ONCE_KEY,
        "/v",
        RUN_ONCE_VALUE,
        "/t",
        "REG_SZ",
        "/d",
        &command,
        "/f",
    ])
}

/// Remove the resume entry. A missing entry is not an error.
pub fn clear_resume() -> Result<()> {
    reg(&["delete", RUN_ONCE_KEY, "/v", RUN_ONCE_VALUE, "/f"])
}

fn reg(arguments: &[&str]) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = arguments;
        return Err(crate::error::SupervisorError::Unsupported(
            "RunOnce registration",
        ));
    }
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("reg.exe");
        command.args(arguments);
        crate::process::hidden(&mut command);
        let status = command
            .status()
            .map_err(|error| io_error("reg.exe", error))?;
        if !status.success() {
            // `reg delete` on a missing value exits non-zero; that is benign.
            let deleting = arguments.first() == Some(&"delete");
            if !deleting {
                return Err(crate::error::SupervisorError::State(format!(
                    "reg.exe {} failed with {status}",
                    arguments.join(" ")
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_command_quotes_the_supervisor_path() {
        let command = resume_command(
            Path::new(
                r"C:\Users\A B\AppData\Local\KHEMNORA\recovery\supervisor\khemnora-supervisor.exe",
            ),
            "tx-0123456789abcdef",
        );
        assert!(command.starts_with('"'));
        assert!(command.contains("--supervisor-resume tx-0123456789abcdef"));
        assert!(command.contains("A B"));
    }
}
