//! Unified system health composed from live backend results.
//!
//! Each check is produced by the owner of the data: the vault reports vault
//! facts, the MCP module reports MCP facts, the CLI module reports PATH facts.
//! This module only composes and classifies them.

use serde::{Deserialize, Serialize};

use khemnora_core::{diagnostics::vault_checks, DiagnosticCheck, VaultDiagnostics};

use crate::cli::{CliPaths, CliStatus};
use crate::mcp::{self, McpService};
use crate::vault::VaultState;

/// Facts about the running desktop application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub executable: String,
    pub install_dir: String,
    pub data_dir: String,
    /// True when the executable runs from a temporary directory.
    pub temporary_install: bool,
}

impl AppInfo {
    pub fn new(
        version: impl Into<String>,
        executable: impl Into<String>,
        data_dir: impl Into<String>,
    ) -> Self {
        let executable = executable.into();
        let install_dir = std::path::Path::new(&executable)
            .parent()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let lower = executable.to_ascii_lowercase();
        let temporary_install =
            lower.contains("\\temp\\") || lower.contains("/temp/") || lower.contains("\\tmp\\");
        Self {
            name: "KHEMNORA".to_string(),
            version: version.into(),
            executable,
            install_dir,
            data_dir: data_dir.into(),
            temporary_install,
        }
    }
}

/// Full health payload for the desktop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemDiagnostics {
    pub generated_at: String,
    pub app: AppInfo,
    pub checks: Vec<DiagnosticCheck>,
    pub vault: Option<VaultDiagnostics>,
    pub cli: CliStatus,
    /// Present when the vault could not be inspected.
    pub vault_error: Option<String>,
}

/// Compose system diagnostics. Never mutates the vault.
pub fn system_diagnostics(
    app: AppInfo,
    vault: Result<&VaultState, String>,
    paths: &CliPaths,
    service: &McpService,
) -> SystemDiagnostics {
    let mut checks = Vec::new();

    checks.push(DiagnosticCheck::healthy(
        "application",
        format!(
            "KHEMNORA {} is running from {}.",
            app.version, app.executable
        ),
    ));
    checks.push(if app.temporary_install {
        DiagnosticCheck::warning(
            "installation_location",
            format!(
                "The application is installed in a temporary directory: {}",
                app.install_dir
            ),
            "Reinstall the MSI to a permanent location. Temporary directories can be removed by \
             disk cleanup and disappear after a reboot.",
        )
    } else {
        DiagnosticCheck::healthy(
            "installation_location",
            format!("Application files are in {}.", app.install_dir),
        )
    });

    let cli = crate::cli::status(paths);
    checks.push(if cli.found {
        DiagnosticCheck::healthy(
            "cli",
            format!(
                "CLI found at {} ({}).",
                cli.executable.as_deref().unwrap_or("unknown"),
                cli.version.as_deref().unwrap_or("version unavailable")
            ),
        )
    } else {
        DiagnosticCheck::failed(
            "cli",
            "No `khem` executable was found.",
            "Open the CLI tab and install the CLI, or add its directory to PATH.",
        )
    });
    checks.push(
        if cli.managed_dir_in_user_path || cli.resolved_from_path.is_some() {
            DiagnosticCheck::healthy("cli_path", "The CLI directory is on PATH.")
        } else {
            DiagnosticCheck::warning(
                "cli_path",
                "The CLI directory is not on the user PATH.",
                "Open the CLI tab and add it to PATH; unrelated PATH entries are preserved.",
            )
        },
    );
    if !cli.duplicate_path_entries.is_empty() {
        checks.push(DiagnosticCheck::warning(
            "cli_path_duplicates",
            format!(
                "PATH contains {} duplicate entr{}.",
                cli.duplicate_path_entries.len(),
                if cli.duplicate_path_entries.len() == 1 {
                    "y"
                } else {
                    "ies"
                }
            ),
            "Review PATH manually; the desktop only removes the entry it added.",
        ));
    }
    if let Some(verification) = &cli.verification {
        checks.push(if verification.ok {
            DiagnosticCheck::healthy(
                "cli_verification",
                format!(
                    "A new PowerShell session resolves `khem` to {} ({})",
                    verification.resolved_path.as_deref().unwrap_or("unknown"),
                    verification
                        .version
                        .as_deref()
                        .unwrap_or("version unavailable")
                ),
            )
        } else {
            DiagnosticCheck::warning(
                "cli_verification",
                format!(
                    "A new PowerShell session could not run `khem`: {}",
                    verification.error.as_deref().unwrap_or("unknown error")
                ),
                "Add the CLI directory to PATH, then verify again. Existing windows keep their \
                 old environment until reopened.",
            )
        });
    }

    let (vault_diagnostics, vault_error) = match vault {
        Ok(vault) => {
            checks.extend(mcp::diagnostics(vault, paths, service));
            match vault.diagnostics() {
                Ok(diagnostics) => {
                    checks.push(DiagnosticCheck::healthy(
                        "vault",
                        format!(
                            "Vault opened at {} (schema v{}).",
                            vault.config.vault_dir.display(),
                            diagnostics.schema_version
                        ),
                    ));
                    checks.extend(vault_checks(&diagnostics));
                    (Some(diagnostics), None)
                }
                Err(error) => {
                    checks.push(DiagnosticCheck::failed(
                        "vault",
                        format!("Vault diagnostics failed: {error}"),
                        "Restart KHEMNORA with the vault unlocked. Do not modify the database \
                         manually.",
                    ));
                    (None, Some(error.to_string()))
                }
            }
        }
        Err(error) => {
            checks.push(DiagnosticCheck::failed(
                "vault",
                format!("No vault is open: {error}"),
                "Open a vault from the vault strip or restart KHEMNORA.",
            ));
            (None, Some(error))
        }
    };

    SystemDiagnostics {
        generated_at: khemnora_core::now_rfc3339(),
        app,
        checks,
        vault: vault_diagnostics,
        cli,
        vault_error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_install_is_flagged() {
        let info = AppInfo::new(
            "0.2.1",
            r"C:\Users\me\AppData\Local\Temp\khemnora-e2e\install\khemnora-desktop.exe",
            r"C:\Users\me\AppData\Roaming\KHEMNORA",
        );
        assert!(info.temporary_install);
        let info = AppInfo::new(
            "0.2.1",
            r"C:\Program Files\KHEMNORA\khemnora-desktop.exe",
            r"C:\Users\me\AppData\Roaming\KHEMNORA",
        );
        assert!(!info.temporary_install);
    }
}
