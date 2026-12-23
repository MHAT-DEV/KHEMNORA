//! Security primitives: capability-based MCP permissions and path containment.
//!
//! Permissions are enforced by the MCP server, not merely documented. The
//! default policy preserves historical behavior (everything allowed); a
//! deployment can restrict a server to a read-only or task-scoped set.
//!
//! The vault is not encrypted at rest in this release. See `SECURITY.md`.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{KhemnoraError, Result};

/// One independently grantable MCP capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Read records, sources and graph.
    Read,
    /// Run retrieval over stored knowledge, including context assembly.
    Search,
    /// Create memories and documents.
    Create,
    /// Update, correct, merge or archive existing records.
    Update,
    /// Permanently delete records.
    Delete,
    /// Index maintenance, audit access and vault-wide operations.
    Admin,
}

impl Capability {
    pub const ALL: [Capability; 6] = [
        Capability::Read,
        Capability::Search,
        Capability::Create,
        Capability::Update,
        Capability::Delete,
        Capability::Admin,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Capability::Read => "read",
            Capability::Search => "search",
            Capability::Create => "create",
            Capability::Update => "update",
            Capability::Delete => "delete",
            Capability::Admin => "admin",
        }
    }

    /// Parse one capability name.
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read" => Ok(Capability::Read),
            "search" => Ok(Capability::Search),
            "create" => Ok(Capability::Create),
            "update" => Ok(Capability::Update),
            "delete" => Ok(Capability::Delete),
            "admin" => Ok(Capability::Admin),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown capability `{other}` (expected one of: read, search, create, update, delete, admin)"
            ))),
        }
    }
}

impl std::fmt::Display for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Set of capabilities granted to one MCP server instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionPolicy {
    granted: BTreeSet<Capability>,
}

impl PermissionPolicy {
    /// Every capability. This is the backward-compatible default.
    pub fn allow_all() -> Self {
        Self {
            granted: Capability::ALL.into_iter().collect(),
        }
    }

    /// Nothing at all.
    pub fn none() -> Self {
        Self {
            granted: BTreeSet::new(),
        }
    }

    /// Read and search only.
    pub fn read_only() -> Self {
        Self::from_capabilities([Capability::Read, Capability::Search])
    }

    pub fn from_capabilities(capabilities: impl IntoIterator<Item = Capability>) -> Self {
        Self {
            granted: capabilities.into_iter().collect(),
        }
    }

    /// Parse a comma-separated list such as `read,search`. Empty means no
    /// capability, which is safer than silently allowing everything.
    pub fn from_csv(value: &str) -> Result<Self> {
        let mut granted = BTreeSet::new();
        for part in value.split(',') {
            if part.trim().is_empty() {
                continue;
            }
            granted.insert(Capability::parse(part)?);
        }
        Ok(Self { granted })
    }

    pub fn grant(&mut self, capability: Capability) {
        self.granted.insert(capability);
    }

    pub fn revoke(&mut self, capability: Capability) {
        self.granted.remove(&capability);
    }

    pub fn is_granted(&self, capability: Capability) -> bool {
        self.granted.contains(&capability)
    }

    pub fn granted(&self) -> Vec<Capability> {
        self.granted.iter().copied().collect()
    }

    /// Enforce one capability.
    pub fn require(&self, capability: Capability) -> Result<()> {
        if self.is_granted(capability) {
            Ok(())
        } else {
            Err(KhemnoraError::Permission(format!(
                "requires the `{capability}` capability"
            )))
        }
    }
}

impl Default for PermissionPolicy {
    /// Deny by default. A caller that wants the historical allow-all behavior
    /// must ask for [`PermissionPolicy::allow_all`] explicitly.
    fn default() -> Self {
        Self::none()
    }
}

/// Validate a path supplied for a vault-relative import.
///
/// Rejects absolute paths, drive/UNC prefixes, parent traversal and empty
/// components. Returns the cleaned path; the caller still joins it to a trusted
/// root and should verify containment after canonicalization.
pub fn validate_relative_path(value: &str) -> Result<PathBuf> {
    if value.trim().is_empty() {
        return Err(KhemnoraError::Invalid("path cannot be empty".to_string()));
    }
    if value.contains('\0') {
        return Err(KhemnoraError::Invalid(
            "path cannot contain NUL bytes".to_string(),
        ));
    }
    // On Unix a backslash is a legal file-name character, so `..\..\secret`
    // would pass the component check below as one normal component. The same
    // string is a traversal when the vault is later read on Windows, so reject
    // it instead of guessing. Windows handles backslashes as separators.
    #[cfg(not(windows))]
    if value.contains('\\') {
        return Err(KhemnoraError::Invalid(format!(
            "backslash separators are not allowed on this platform: {value}"
        )));
    }
    let path = Path::new(value);
    if path.is_absolute() {
        return Err(KhemnoraError::Invalid(format!(
            "absolute paths are not allowed: {value}"
        )));
    }
    let mut cleaned = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => cleaned.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(KhemnoraError::Invalid(format!(
                    "parent traversal is not allowed: {value}"
                )))
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(KhemnoraError::Invalid(format!(
                    "absolute paths are not allowed: {value}"
                )))
            }
        }
    }
    if cleaned.as_os_str().is_empty() {
        return Err(KhemnoraError::Invalid(format!(
            "path does not name a file: {value}"
        )));
    }
    Ok(cleaned)
}

/// Join `relative` to `root` after validation and prove the result stays inside
/// `root`. `root` must exist; `relative` need not.
pub fn resolve_within(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = validate_relative_path(relative)?;
    let root = root.canonicalize().map_err(|error| {
        KhemnoraError::Io(std::io::Error::new(
            error.kind(),
            format!("cannot resolve root {}: {error}", root.display()),
        ))
    })?;
    let joined = root.join(&relative);
    // Canonicalize the deepest existing ancestor to defeat symlink escapes.
    let mut existing = joined.as_path();
    let mut suffix = Vec::new();
    loop {
        if existing.exists() {
            break;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                suffix.push(name.to_os_string());
                existing = parent;
            }
            _ => {
                return Err(KhemnoraError::Invalid(format!(
                    "path escapes the vault root: {relative:?}"
                )))
            }
        }
    }
    let mut resolved = existing.canonicalize()?;
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    if !resolved.starts_with(&root) {
        return Err(KhemnoraError::Invalid(format!(
            "path escapes the vault root: {}",
            resolved.display()
        )));
    }
    Ok(resolved)
}
