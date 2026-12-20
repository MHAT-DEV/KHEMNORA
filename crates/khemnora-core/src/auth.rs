//! MCP client identity and credential lifecycle.
//!
//! Each client is an independently identifiable principal with its own
//! high-entropy bearer token, stored only as a SHA-256 hash. Capabilities are
//! enforced at the MCP service boundary. Revocation and capability changes are
//! re-read on every authorized operation, so an open session loses access as
//! soon as its client record changes.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::audit::AuditAttribution;
use crate::db::{audit_attributed, Store};
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;
use crate::security::{Capability, PermissionPolicy};

/// Environment variable carrying an MCP client token.
pub const MCP_TOKEN_ENV: &str = "KHEMNORA_MCP_TOKEN";
/// Environment variable naming a file that contains the token.
pub const MCP_TOKEN_FILE_ENV: &str = "KHEMNORA_MCP_TOKEN_FILE";
/// Optional task identifier recorded with every operation.
pub const MCP_TASK_ENV: &str = "KHEMNORA_MCP_TASK";

const TOKEN_PREFIX: &str = "khem";
const AUTH_FAILED: &str =
    "authentication failed: the client credential is missing, invalid, revoked or expired";

/// A registered MCP client. The token itself is never part of this record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRecord {
    pub id: String,
    pub name: String,
    pub capabilities: Vec<Capability>,
    pub task_scope: Option<String>,
    pub created_at: String,
    pub token_issued_at: String,
    /// Random generation of the active token. Rotation changes it, ending
    /// sessions that were opened with the previous token.
    pub token_generation: String,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
}

impl ClientRecord {
    pub fn is_revoked(&self) -> bool {
        self.revoked_at.is_some()
    }

    pub fn policy(&self) -> PermissionPolicy {
        PermissionPolicy::from_capabilities(self.capabilities.iter().copied())
    }

    pub fn is_expired(&self, now: &str) -> bool {
        match &self.expires_at {
            None => false,
            Some(expires) => match (
                chrono::DateTime::parse_from_rfc3339(expires),
                chrono::DateTime::parse_from_rfc3339(now),
            ) {
                (Ok(expires), Ok(now)) => now >= expires,
                // Fail closed on an unparseable expiry.
                _ => true,
            },
        }
    }
}

/// An authenticated MCP session principal.
#[derive(Debug, Clone)]
pub struct McpPrincipal {
    pub client_id: String,
    pub client_name: String,
    pub capabilities: PermissionPolicy,
    pub task_id: Option<String>,
    pub session_id: String,
    /// Generation of the token that opened this session. Rotation ends it.
    pub token_generation: String,
}

impl McpPrincipal {
    pub fn attribution(&self) -> AuditAttribution {
        AuditAttribution {
            client_id: Some(self.client_id.clone()),
            session_id: Some(self.session_id.clone()),
            task_id: self.task_id.clone(),
        }
    }

    /// Actor string written into the audit chain for this client.
    pub fn actor(&self) -> String {
        format!("mcp:{}", self.client_name)
    }

    pub fn require(&self, capability: Capability) -> Result<()> {
        self.capabilities.require(capability)
    }
}

/// A newly issued client and its token. The token is shown once and never
/// stored in plaintext.
#[derive(Clone)]
pub struct IssuedClient {
    pub record: ClientRecord,
    pub token: String,
}

impl std::fmt::Debug for IssuedClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedClient")
            .field("record", &self.record)
            .field("token", &"<redacted>")
            .finish()
    }
}

fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

fn random_secret_hex() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| KhemnoraError::Invalid(format!("random source failed: {error}")))?;
    Ok(hex::encode(bytes))
}

fn issue_token(client_id: &str) -> Result<(String, String)> {
    let secret = random_secret_hex()?;
    let token = format!("{TOKEN_PREFIX}_{client_id}_{secret}");
    let hash = sha256_hex(&secret);
    Ok((token, hash))
}

fn parse_token(token: &str) -> Option<(&str, &str)> {
    let rest = token.strip_prefix(TOKEN_PREFIX)?.strip_prefix('_')?;
    let (client_id, secret) = rest.rsplit_once('_')?;
    if client_id.is_empty() || secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some((client_id, secret))
}

fn capabilities_from_json(raw: &str) -> Result<Vec<Capability>> {
    let names: Vec<String> = serde_json::from_str(raw)
        .map_err(|error| KhemnoraError::Invalid(format!("invalid stored capabilities: {error}")))?;
    names.iter().map(|name| Capability::parse(name)).collect()
}

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClientRecord> {
    let capabilities: String = row.get(2)?;
    let capabilities = capabilities_from_json(&capabilities).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(ClientRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        capabilities,
        task_scope: row.get(3)?,
        created_at: row.get(4)?,
        token_issued_at: row.get(5)?,
        token_generation: row.get(6)?,
        expires_at: row.get(7)?,
        revoked_at: row.get(8)?,
        last_used_at: row.get(9)?,
    })
}

const CLIENT_COLUMNS: &str = "id, name, capabilities, task_scope, created_at, token_issued_at, \
     token_generation, expires_at, revoked_at, last_used_at";

/// Register a new client. An empty capability list creates a client that can do
/// nothing, which is the safe default.
pub fn create_client(
    store: &mut Store,
    name: &str,
    capabilities: impl IntoIterator<Item = Capability>,
    expires_at: Option<String>,
    task_scope: Option<String>,
    actor: &str,
) -> Result<IssuedClient> {
    let name = name.trim();
    if name.is_empty() {
        return Err(KhemnoraError::Invalid(
            "client name cannot be empty".to_string(),
        ));
    }
    if let Some(expires) = &expires_at {
        chrono::DateTime::parse_from_rfc3339(expires).map_err(|_| {
            KhemnoraError::Invalid(format!("expiry is not an RFC 3339 timestamp: {expires}"))
        })?;
    }
    let id = Uuid::new_v4().to_string();
    let (token, hash) = issue_token(&id)?;
    let token_generation = Uuid::new_v4().to_string();
    let capabilities: Vec<Capability> = {
        let mut set: Vec<Capability> = capabilities.into_iter().collect();
        set.sort();
        set.dedup();
        set
    };
    let capability_names: Vec<&str> = capabilities.iter().map(|cap| cap.as_str()).collect();
    let now = now_rfc3339();
    let tx = store.transaction()?;
    tx.execute(
        "INSERT INTO mcp_clients (id, name, token_hash, capabilities, task_scope, created_at, \
         token_issued_at, token_generation, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8)",
        params![
            id,
            name,
            hash,
            serde_json::to_string(&capability_names)?,
            task_scope,
            now,
            token_generation,
            expires_at,
        ],
    )
    .map_err(|error| match error {
        rusqlite::Error::SqliteFailure(_, Some(message))
            if message.contains("UNIQUE") || message.contains("unique") =>
        {
            KhemnoraError::Conflict(format!("a client named `{name}` already exists"))
        }
        other => other.into(),
    })?;
    audit_attributed(
        &tx,
        actor,
        "security.client_created",
        "mcp_client",
        Some(&id),
        serde_json::json!({
            "name": name,
            "capabilities": capability_names,
            "expires_at": expires_at,
            "task_scope": task_scope,
        }),
        &AuditAttribution::default(),
    )?;
    tx.commit()?;
    let record = get_client(store, &id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("client {id} after insert")))?;
    Ok(IssuedClient { record, token })
}

pub fn get_client(store: &Store, id: &str) -> Result<Option<ClientRecord>> {
    let mut stmt = store.conn.prepare(&format!(
        "SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE id = ?1"
    ))?;
    Ok(stmt.query_row([id], record_from_row).optional()?)
}

pub fn client_by_name(store: &Store, name: &str) -> Result<Option<ClientRecord>> {
    let mut stmt = store.conn.prepare(&format!(
        "SELECT {CLIENT_COLUMNS} FROM mcp_clients WHERE name = ?1"
    ))?;
    Ok(stmt.query_row([name], record_from_row).optional()?)
}

pub fn list_clients(store: &Store) -> Result<Vec<ClientRecord>> {
    let mut stmt = store.conn.prepare(&format!(
        "SELECT {CLIENT_COLUMNS} FROM mcp_clients ORDER BY name"
    ))?;
    let rows = stmt.query_map([], record_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Resolve a client by id or name.
pub fn resolve_client(store: &Store, id_or_name: &str) -> Result<ClientRecord> {
    get_client(store, id_or_name)?
        .or(client_by_name(store, id_or_name)?)
        .ok_or_else(|| KhemnoraError::NotFound(format!("MCP client `{id_or_name}`")))
}

/// Authenticate one bearer token and create a session principal.
pub fn authenticate(store: &Store, token: &str) -> Result<McpPrincipal> {
    let (client_id, secret) = parse_token(token.trim())
        .ok_or_else(|| KhemnoraError::Permission(AUTH_FAILED.to_string()))?;
    let mut stmt = store
        .conn
        .prepare("SELECT token_hash, revoked_at, expires_at FROM mcp_clients WHERE id = ?1")?;
    let row: Option<(String, Option<String>, Option<String>)> = stmt
        .query_row([client_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    // Hash and compare even when the id is unknown, so timing does not reveal
    // which client ids exist.
    let presented = sha256_hex(secret);
    let stored_hash = row
        .as_ref()
        .map(|(hash, _, _)| hash.as_str())
        .unwrap_or("0000000000000000000000000000000000000000000000000000000000000000");
    let secret_matches = bool::from(presented.as_bytes().ct_eq(stored_hash.as_bytes()));
    let Some((_, revoked_at, expires_at)) = row else {
        return Err(KhemnoraError::Permission(AUTH_FAILED.to_string()));
    };
    if !secret_matches {
        return Err(KhemnoraError::Permission(AUTH_FAILED.to_string()));
    }
    if revoked_at.is_some() {
        return Err(KhemnoraError::Permission(AUTH_FAILED.to_string()));
    }
    if let Some(expires) = &expires_at {
        let expired = match (
            chrono::DateTime::parse_from_rfc3339(expires),
            chrono::DateTime::parse_from_rfc3339(&now_rfc3339()),
        ) {
            (Ok(expires), Ok(now)) => now >= expires,
            _ => true,
        };
        if expired {
            return Err(KhemnoraError::Permission(AUTH_FAILED.to_string()));
        }
    }

    let record = get_client(store, client_id)?
        .ok_or_else(|| KhemnoraError::Permission(AUTH_FAILED.to_string()))?;
    let task_id = current_task_id(&record);
    let capabilities = record.policy();
    store.conn.execute(
        "UPDATE mcp_clients SET last_used_at = ?1 WHERE id = ?2",
        params![now_rfc3339(), record.id],
    )?;
    Ok(McpPrincipal {
        client_id: record.id,
        client_name: record.name,
        capabilities,
        task_id,
        session_id: Uuid::new_v4().to_string(),
        token_generation: record.token_generation,
    })
}

/// Task identity for a client: its operator-assigned scope, or the
/// self-asserted `KHEMNORA_MCP_TASK` from the launching process.
fn current_task_id(record: &ClientRecord) -> Option<String> {
    record.task_scope.clone().or_else(|| {
        std::env::var(MCP_TASK_ENV)
            .ok()
            .filter(|value| !value.trim().is_empty())
    })
}

/// Re-read the client record so revocation, expiry and capability changes take
/// effect inside an already authenticated session.
pub fn revalidate(store: &Store, principal: &McpPrincipal) -> Result<McpPrincipal> {
    let record = get_client(store, &principal.client_id)?
        .ok_or_else(|| KhemnoraError::Permission(AUTH_FAILED.to_string()))?;
    // A rotated token ends every session opened with the previous generation.
    if record.revoked_at.is_some()
        || record.is_expired(&now_rfc3339())
        || record.token_generation != principal.token_generation
    {
        return Err(KhemnoraError::Permission(AUTH_FAILED.to_string()));
    }
    let capabilities = record.policy();
    let task_id = current_task_id(&record);
    Ok(McpPrincipal {
        client_id: record.id,
        client_name: record.name,
        capabilities,
        task_id,
        session_id: principal.session_id.clone(),
        token_generation: principal.token_generation.clone(),
    })
}

/// Replace a client's token. The previous token stops working immediately.
pub fn rotate_token(store: &mut Store, id_or_name: &str, actor: &str) -> Result<IssuedClient> {
    let record = resolve_client(store, id_or_name)?;
    if record.revoked_at.is_some() {
        return Err(KhemnoraError::Conflict(format!(
            "client `{}` is revoked; create a new client instead",
            record.name
        )));
    }
    let (token, hash) = issue_token(&record.id)?;
    let now = now_rfc3339();
    let tx = store.transaction()?;
    tx.execute(
        "UPDATE mcp_clients SET token_hash = ?1, token_issued_at = ?2, token_generation = ?3 \
         WHERE id = ?4",
        params![hash, now, Uuid::new_v4().to_string(), record.id],
    )?;
    audit_attributed(
        &tx,
        actor,
        "security.client_token_rotated",
        "mcp_client",
        Some(&record.id),
        serde_json::json!({ "name": record.name }),
        &AuditAttribution::default(),
    )?;
    tx.commit()?;
    let record = get_client(store, &record.id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("client {} after rotation", record.id)))?;
    Ok(IssuedClient { record, token })
}

/// Revoke a client. Every subsequent authorization in every open session fails.
pub fn revoke_client(store: &mut Store, id_or_name: &str, actor: &str) -> Result<ClientRecord> {
    let record = resolve_client(store, id_or_name)?;
    if record.revoked_at.is_some() {
        return Err(KhemnoraError::Conflict(format!(
            "client `{}` is already revoked",
            record.name
        )));
    }
    let now = now_rfc3339();
    let tx = store.transaction()?;
    tx.execute(
        "UPDATE mcp_clients SET revoked_at = ?1 WHERE id = ?2",
        params![now, record.id],
    )?;
    audit_attributed(
        &tx,
        actor,
        "security.client_revoked",
        "mcp_client",
        Some(&record.id),
        serde_json::json!({ "name": record.name }),
        &AuditAttribution::default(),
    )?;
    tx.commit()?;
    get_client(store, &record.id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("client {}", record.id)))
}

/// Replace a client's capability grants. Takes effect on the next operation.
pub fn set_capabilities(
    store: &mut Store,
    id_or_name: &str,
    capabilities: impl IntoIterator<Item = Capability>,
    actor: &str,
) -> Result<ClientRecord> {
    let record = resolve_client(store, id_or_name)?;
    let mut capabilities: Vec<Capability> = capabilities.into_iter().collect();
    capabilities.sort();
    capabilities.dedup();
    let names: Vec<&str> = capabilities.iter().map(|cap| cap.as_str()).collect();
    let previous: Vec<&str> = record.capabilities.iter().map(|cap| cap.as_str()).collect();
    let tx = store.transaction()?;
    tx.execute(
        "UPDATE mcp_clients SET capabilities = ?1 WHERE id = ?2",
        params![serde_json::to_string(&names)?, record.id],
    )?;
    audit_attributed(
        &tx,
        actor,
        "security.client_capabilities_changed",
        "mcp_client",
        Some(&record.id),
        serde_json::json!({ "name": record.name, "before": previous, "after": names }),
        &AuditAttribution::default(),
    )?;
    tx.commit()?;
    get_client(store, &record.id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("client {}", record.id)))
}

/// In-process brute-force guard for transports that allow repeated attempts.
#[derive(Debug)]
pub struct AuthLimiter {
    failures: HashMap<String, (u32, Instant)>,
    max_failures: u32,
    lockout: Duration,
}

impl AuthLimiter {
    pub fn new(max_failures: u32, lockout: Duration) -> Self {
        Self {
            failures: HashMap::new(),
            max_failures,
            lockout,
        }
    }

    /// Refuse while a client is locked out.
    pub fn check(&self, client_id: &str) -> Result<()> {
        if let Some((count, last)) = self.failures.get(client_id) {
            if *count >= self.max_failures && last.elapsed() < self.lockout {
                return Err(KhemnoraError::Permission(
                    "authentication temporarily locked after repeated failures".to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn record_failure(&mut self, client_id: &str) {
        let entry = self
            .failures
            .entry(client_id.to_string())
            .or_insert((0, Instant::now()));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = Instant::now();
    }

    pub fn record_success(&mut self, client_id: &str) {
        self.failures.remove(client_id);
    }
}

impl Default for AuthLimiter {
    fn default() -> Self {
        Self::new(5, Duration::from_secs(30))
    }
}
