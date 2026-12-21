//! Read-only vault diagnostics shared by the CLI and the desktop health screen.
//!
//! Every value here comes from the live store or the vault directory; nothing
//! is inferred from configuration alone. Checks never mutate the vault, never
//! return key material and never echo a token.

use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::ann::AnnStatus;
use crate::auth::{self, ClientRecord};
use crate::db::Store;
use crate::embedding::HashingEmbedder;
use crate::error::Result;
use crate::retrieval::RetrievalQuery;

/// Outcome of one diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    /// Working as intended.
    Healthy,
    /// Working, but something should be reviewed.
    Warning,
    /// Broken and needs attention.
    Failed,
    /// Cannot be checked in this environment.
    Unavailable,
}

/// One check rendered by the desktop health screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub id: String,
    pub state: CheckState,
    pub summary: String,
    pub detail: Option<String>,
    /// What the user can do about a warning or failure.
    pub action: Option<String>,
}

impl DiagnosticCheck {
    pub fn healthy(id: &str, summary: impl Into<String>) -> Self {
        Self::new(id, CheckState::Healthy, summary, None, None)
    }

    pub fn warning(id: &str, summary: impl Into<String>, action: impl Into<String>) -> Self {
        Self::new(id, CheckState::Warning, summary, None, Some(action.into()))
    }

    pub fn failed(id: &str, summary: impl Into<String>, action: impl Into<String>) -> Self {
        Self::new(id, CheckState::Failed, summary, None, Some(action.into()))
    }

    pub fn unavailable(id: &str, summary: impl Into<String>) -> Self {
        Self::new(id, CheckState::Unavailable, summary, None, None)
    }

    pub fn new(
        id: &str,
        state: CheckState,
        summary: impl Into<String>,
        detail: Option<String>,
        action: Option<String>,
    ) -> Self {
        Self {
            id: id.to_string(),
            state,
            summary: summary.into(),
            detail,
            action,
        }
    }
}

/// Aggregate state of the registered MCP client identities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSummary {
    pub total: usize,
    pub active: usize,
    pub revoked: usize,
    pub expired: usize,
    pub admin: usize,
}

/// Audit chain verification result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditSummary {
    pub ok: bool,
    pub entries: i64,
    pub head_seq: i64,
    pub problem: Option<String>,
    pub checkpoint: String,
}

/// One candidate backup or preserved vault file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFile {
    pub name: String,
    pub size_bytes: u64,
}

/// Everything the vault can report about itself without a UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultDiagnostics {
    pub schema_version: i64,
    pub integrity: String,
    pub encrypted: bool,
    pub memories: i64,
    pub documents: i64,
    pub fts_entries: i64,
    pub embeddings: i64,
    pub audit_entries: i64,
    pub clients: ClientSummary,
    pub ann: AnnStatus,
    pub retrieval_ok: bool,
    pub retrieval_error: Option<String>,
    pub retrieval_ms: u128,
    pub audit: AuditSummary,
    pub backups: Vec<BackupFile>,
}

/// Summarize client records. Expiry is evaluated against `now`.
pub fn summarize_clients(clients: &[ClientRecord], now: &str) -> ClientSummary {
    let mut summary = ClientSummary {
        total: clients.len(),
        active: 0,
        revoked: 0,
        expired: 0,
        admin: 0,
    };
    for client in clients {
        if client.revoked_at.is_some() {
            summary.revoked += 1;
        } else if client.is_expired(now) {
            summary.expired += 1;
        } else {
            summary.active += 1;
        }
        if client
            .capabilities
            .contains(&crate::security::Capability::Admin)
            && client.revoked_at.is_none()
            && !client.is_expired(now)
        {
            summary.admin += 1;
        }
    }
    summary
}

/// List backup-like files kept next to the vault database, newest names first.
///
/// The vault never deletes preserved copies automatically, so this is a
/// report, not a retention policy.
pub fn list_backups(vault_dir: &Path) -> Vec<BackupFile> {
    let mut backups = Vec::new();
    let Ok(entries) = std::fs::read_dir(vault_dir) else {
        return backups;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let is_backup = lower.ends_with(".bak")
            || lower.ends_with(".backup")
            || lower.contains(".pre-restore-")
            || lower.contains("backup");
        if !is_backup {
            continue;
        }
        let size_bytes = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        backups.push(BackupFile {
            name: name.to_string(),
            size_bytes,
        });
    }
    backups.sort_by(|left, right| right.name.cmp(&left.name));
    backups
}

/// Collect vault diagnostics.
///
/// `audit_key` is required to verify an encrypted audit chain; pass `None` for
/// a plaintext vault. The key is used for verification only and is never
/// included in the result.
pub fn vault_diagnostics(
    store: &Store,
    vault_dir: &Path,
    audit_key: Option<&[u8; 32]>,
    checkpoint_path: Option<&Path>,
) -> Result<VaultDiagnostics> {
    let schema_version = store.schema_version()?;
    let integrity = store.quick_check()?;
    let stats = store.stats()?;
    let fts_entries = count(store, "SELECT COUNT(*) FROM memory_fts")?;
    let embeddings = count(store, "SELECT COUNT(*) FROM memory_embeddings")?;
    let clients = auth::list_clients(store)?;
    let client_summary = summarize_clients(&clients, &crate::now_rfc3339());
    let ann = store.ann_status(&HashingEmbedder::default())?;

    let started = Instant::now();
    let retrieval = store.hybrid_search(
        &RetrievalQuery {
            limit: 1,
            candidate_pool: 10,
            ..RetrievalQuery::default()
        },
        &HashingEmbedder::default(),
    );
    let retrieval_ms = started.elapsed().as_millis();
    let (retrieval_ok, retrieval_error) = match retrieval {
        Ok(_) => (true, None),
        Err(error) => (false, Some(error.to_string())),
    };

    let audit = match store.verify_audit(checkpoint_path, audit_key) {
        Ok(verification) => AuditSummary {
            ok: verification.ok,
            entries: verification.entries,
            head_seq: verification.head_seq,
            problem: verification.problem,
            checkpoint: format!("{:?}", verification.checkpoint),
        },
        Err(error) => AuditSummary {
            ok: false,
            entries: 0,
            head_seq: 0,
            problem: Some(error.to_string()),
            checkpoint: "unavailable".to_string(),
        },
    };

    Ok(VaultDiagnostics {
        schema_version,
        integrity,
        encrypted: store.is_encrypted(),
        memories: stats.memories_total,
        documents: stats.documents,
        fts_entries,
        embeddings,
        audit_entries: stats.audit_entries,
        clients: client_summary,
        ann,
        retrieval_ok,
        retrieval_error,
        retrieval_ms,
        audit,
        backups: list_backups(vault_dir),
    })
}

fn count(store: &Store, sql: &str) -> Result<i64> {
    Ok(store.conn.query_row(sql, [], |row| row.get(0))?)
}

/// Turn vault diagnostics into user-facing checks.
pub fn vault_checks(diagnostics: &VaultDiagnostics) -> Vec<DiagnosticCheck> {
    let mut checks = Vec::new();

    checks.push(if diagnostics.integrity.eq_ignore_ascii_case("ok") {
        DiagnosticCheck::healthy("database_integrity", "Database integrity check passed.")
    } else {
        DiagnosticCheck::failed(
            "database_integrity",
            format!(
                "Database integrity check reported: {}",
                diagnostics.integrity
            ),
            "Restore a verified backup from the Recovery workflow before continuing.",
        )
    });

    checks.push(if diagnostics.encrypted {
        DiagnosticCheck::healthy(
            "encryption",
            "Vault database is encrypted at rest and unlocked for this session.",
        )
    } else {
        DiagnosticCheck::warning(
            "encryption",
            "Vault database is not encrypted at rest.",
            "Run `khem vault encrypt --yes` from the CLI and keep the recovery key offline.",
        )
    });

    checks.push(if diagnostics.fts_entries >= diagnostics.memories {
        DiagnosticCheck::healthy(
            "fts_index",
            format!(
                "Full-text index covers {} entries for {} memories.",
                diagnostics.fts_entries, diagnostics.memories
            ),
        )
    } else {
        DiagnosticCheck::warning(
            "fts_index",
            format!(
                "Full-text index has {} entries for {} memories.",
                diagnostics.fts_entries, diagnostics.memories
            ),
            "Open Settings → Index maintenance and refresh the index.",
        )
    });

    checks.push(if diagnostics.embeddings >= diagnostics.memories {
        DiagnosticCheck::healthy(
            "vector_index",
            format!(
                "Vector index has {} embeddings for {} memories.",
                diagnostics.embeddings, diagnostics.memories
            ),
        )
    } else {
        DiagnosticCheck::warning(
            "vector_index",
            format!(
                "Vector index has {} embeddings for {} memories.",
                diagnostics.embeddings, diagnostics.memories
            ),
            "Open Settings → Index maintenance and refresh the index.",
        )
    });

    checks.push(if diagnostics.retrieval_ok {
        DiagnosticCheck::healthy(
            "retrieval",
            format!(
                "Hybrid retrieval answered in {} ms.",
                diagnostics.retrieval_ms
            ),
        )
    } else {
        DiagnosticCheck::failed(
            "retrieval",
            format!(
                "Hybrid retrieval failed: {}",
                diagnostics
                    .retrieval_error
                    .as_deref()
                    .unwrap_or("unknown error")
            ),
            "Refresh the search index, then retry. If it still fails, check the ANN state.",
        )
    });

    checks.push(if !diagnostics.ann.present {
        DiagnosticCheck::warning(
            "ann",
            "ANN index is not built; exact search fallback is active.",
            "Rebuild the ANN index from Settings → Index maintenance when the vault is large.",
        )
    } else if diagnostics.ann.consistent && !diagnostics.ann.stale {
        DiagnosticCheck::healthy(
            "ann",
            format!(
                "ANN index is consistent: {} vectors assigned.",
                diagnostics.ann.assigned
            ),
        )
    } else {
        DiagnosticCheck::warning(
            "ann",
            diagnostics
                .ann
                .problem
                .clone()
                .unwrap_or_else(|| "ANN index is stale or inconsistent.".to_string()),
            "Rebuild the ANN index. Queries fall back to exact search until it is rebuilt.",
        )
    });

    checks.push(if diagnostics.audit.ok {
        DiagnosticCheck::healthy(
            "audit_chain",
            format!(
                "Audit chain verified: {} entries, head {}.",
                diagnostics.audit.entries, diagnostics.audit.head_seq
            ),
        )
    } else {
        DiagnosticCheck::failed(
            "audit_chain",
            format!(
                "Audit chain verification failed: {}",
                diagnostics
                    .audit
                    .problem
                    .as_deref()
                    .unwrap_or("unknown problem")
            ),
            "Do not write to this vault until the audit chain is investigated.",
        )
    });

    checks.push(match diagnostics.backups.len() {
        0 => DiagnosticCheck::warning(
            "backup",
            "No backup file was found next to the vault.",
            "Create one with `khem backup --to <path>` before large maintenance.",
        ),
        count => DiagnosticCheck::healthy(
            "backup",
            format!("{count} backup or preserved vault file(s) found."),
        ),
    });

    checks
}
