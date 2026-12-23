//! Durable notifications for the desktop Notifications Hub.
//!
//! Activity (the audit log) is the operational history of what happened.
//! A notification is an item that asks for awareness or action, derived from
//! domain events by [`NotificationPolicy`]. Not every Activity entry becomes a
//! notification.
//!
//! Safety rules:
//!
//! - only ids, counts and short labels are stored: never memory contents,
//!   credentials, tokens or agent-private data;
//! - navigation targets are opaque, validated strings; the desktop resolves
//!   them against its own page list before navigating;
//! - actions are declarative labels plus a target, never executable code;
//! - metadata is a bounded map of short strings, not arbitrary JSON.

use std::collections::{BTreeMap, HashSet};

use rusqlite::{params, types::Value, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::{format_rfc3339_millis, now_rfc3339};

/// Maximum actions attached to one notification.
pub const MAX_NOTIFICATION_ACTIONS: usize = 4;
/// Maximum metadata entries attached to one notification.
pub const MAX_NOTIFICATION_METADATA: usize = 16;
/// Hard cap for one inbox page.
pub const MAX_NOTIFICATION_PAGE: usize = 200;

const NOTIFICATION_COLUMNS: &str = "id, category, event_type, severity, title, message, \
     source, related_id, target, actions_json, dedup_key, progress_json, metadata_json, \
     occurrences, created_at, updated_at, read_at, dismissed_at, resolved_at, expires_at";

// ------------------------------------------------------------------ severity

/// How much attention one notification deserves. Ordered from least to most
/// important so a deduplicated update can keep the strongest severity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationSeverity {
    #[default]
    Info,
    Success,
    Warning,
    Error,
    Critical,
}

impl NotificationSeverity {
    pub const ALL: [Self; 5] = [
        Self::Info,
        Self::Success,
        Self::Warning,
        Self::Error,
        Self::Critical,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.as_str() == value)
    }

    /// Warning and above are "important" for filtering and toasts.
    pub fn is_important(self) -> bool {
        self >= Self::Warning
    }
}

// ------------------------------------------------------------------ category

/// Which part of the product produced a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationCategory {
    Update,
    Model,
    Task,
    Agent,
    Vault,
    System,
    Security,
}

impl NotificationCategory {
    pub const ALL: [Self; 7] = [
        Self::Update,
        Self::Model,
        Self::Task,
        Self::Agent,
        Self::Vault,
        Self::System,
        Self::Security,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Model => "model",
            Self::Task => "task",
            Self::Agent => "agent",
            Self::Vault => "vault",
            Self::System => "system",
            Self::Security => "security",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.as_str() == value)
    }
}

// -------------------------------------------------------------------- target

/// A validated, opaque navigation target such as `memory/mem-123` or
/// `settings/updates`.
///
/// The core validates its shape only. The desktop checks the page prefix
/// against the pages it actually has before navigating, so a stored value can
/// never become an arbitrary URL or command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NotificationTarget(String);

impl NotificationTarget {
    pub fn parse(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 160
            && value.starts_with(|character: char| character.is_ascii_lowercase())
            && value.chars().all(|character| {
                character.is_ascii_lowercase()
                    || character.is_ascii_digit()
                    || matches!(character, '.' | '_' | ':' | '/' | '-')
            })
            && !value.contains("..")
            && !value.contains("//")
            && !value.ends_with('/');
        if !valid {
            return Err(KhemnoraError::Invalid(format!(
                "notification target `{value}` is not a safe relative target"
            )));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

// -------------------------------------------------------------------- action

/// A declarative action: a label and an optional safe target. There is no
/// callback, URL or command in stored data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationAction {
    pub id: String,
    pub label: String,
    pub target: Option<NotificationTarget>,
}

impl NotificationAction {
    pub fn navigate(
        id: impl Into<String>,
        label: impl Into<String>,
        target: NotificationTarget,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            target: Some(target),
        }
    }

    fn validate(&self) -> Result<()> {
        validate_slug(&self.id, 64, "action id")?;
        validate_line(&self.label, 80, "action label")
    }
}

// ------------------------------------------------------------------ progress

/// Coalesced progress for a long-running operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationProgress {
    pub current: u64,
    pub total: Option<u64>,
    pub unit: String,
}

impl NotificationProgress {
    pub fn new(current: u64, total: Option<u64>, unit: impl Into<String>) -> Self {
        Self {
            current,
            total,
            unit: unit.into(),
        }
    }

    fn validate(&self) -> Result<()> {
        validate_slug(&self.unit, 24, "progress unit")?;
        if let Some(total) = self.total {
            if self.current > total {
                return Err(KhemnoraError::Invalid(
                    "notification progress exceeds its total".to_string(),
                ));
            }
        }
        Ok(())
    }
}

// ----------------------------------------------------------------- new input

/// One notification to create or coalesce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNotification {
    pub category: NotificationCategory,
    pub event_type: String,
    pub severity: NotificationSeverity,
    pub title: String,
    pub message: String,
    pub source: String,
    pub related_id: Option<String>,
    pub target: Option<NotificationTarget>,
    pub actions: Vec<NotificationAction>,
    pub dedup_key: Option<String>,
    pub progress: Option<NotificationProgress>,
    pub metadata: BTreeMap<String, String>,
    pub expires_at: Option<String>,
}

impl NewNotification {
    pub fn new(
        category: NotificationCategory,
        event_type: impl Into<String>,
        severity: NotificationSeverity,
        title: impl Into<String>,
    ) -> Self {
        Self {
            category,
            event_type: event_type.into(),
            severity,
            title: title.into(),
            message: String::new(),
            source: "khemnora".to_string(),
            related_id: None,
            target: None,
            actions: Vec::new(),
            dedup_key: None,
            progress: None,
            metadata: BTreeMap::new(),
            expires_at: None,
        }
    }

    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    pub fn related(mut self, id: impl Into<String>) -> Self {
        self.related_id = Some(id.into());
        self
    }

    pub fn target(mut self, target: NotificationTarget) -> Self {
        self.target = Some(target);
        self
    }

    pub fn action(mut self, action: NotificationAction) -> Self {
        self.actions.push(action);
        self
    }

    pub fn dedup(mut self, key: impl Into<String>) -> Self {
        self.dedup_key = Some(key.into());
        self
    }

    pub fn progress(mut self, progress: NotificationProgress) -> Self {
        self.progress = Some(progress);
        self
    }

    pub fn metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.metadata.insert(key.into(), value.into());
        self
    }

    pub fn expires_at(mut self, instant: impl Into<String>) -> Self {
        self.expires_at = Some(instant.into());
        self
    }

    /// Reject anything that could not be safely stored or rendered.
    pub fn validate(&self) -> Result<()> {
        validate_slug(&self.event_type, 64, "event type")?;
        validate_slug(&self.source, 64, "source")?;
        validate_line(&self.title, 200, "title")?;
        validate_line(&self.message, 2_000, "message")?;
        if let Some(id) = &self.related_id {
            validate_line(id, 128, "related id")?;
        }
        if let Some(key) = &self.dedup_key {
            validate_dedup_key(key)?;
        }
        if let Some(progress) = &self.progress {
            progress.validate()?;
        }
        if let Some(expires) = &self.expires_at {
            validate_line(expires, 64, "expiry")?;
        }
        if self.actions.len() > MAX_NOTIFICATION_ACTIONS {
            return Err(KhemnoraError::Invalid(format!(
                "a notification may carry at most {MAX_NOTIFICATION_ACTIONS} actions"
            )));
        }
        let mut action_ids = HashSet::new();
        for action in &self.actions {
            action.validate()?;
            if !action_ids.insert(action.id.as_str()) {
                return Err(KhemnoraError::Invalid(format!(
                    "duplicate notification action `{}`",
                    action.id
                )));
            }
        }
        if self.metadata.len() > MAX_NOTIFICATION_METADATA {
            return Err(KhemnoraError::Invalid(format!(
                "a notification may carry at most {MAX_NOTIFICATION_METADATA} metadata entries"
            )));
        }
        for (key, value) in &self.metadata {
            validate_metadata_key(key)?;
            validate_line(value, 512, "metadata value")?;
        }
        Ok(())
    }
}

// -------------------------------------------------------------- stored entry

/// One durable notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub id: String,
    pub category: NotificationCategory,
    pub event_type: String,
    pub severity: NotificationSeverity,
    pub title: String,
    pub message: String,
    pub source: String,
    pub related_id: Option<String>,
    pub target: Option<NotificationTarget>,
    pub actions: Vec<NotificationAction>,
    pub dedup_key: Option<String>,
    pub progress: Option<NotificationProgress>,
    pub metadata: BTreeMap<String, String>,
    /// How many events were coalesced into this row.
    pub occurrences: i64,
    pub created_at: String,
    pub updated_at: String,
    pub read_at: Option<String>,
    pub dismissed_at: Option<String>,
    pub resolved_at: Option<String>,
    pub expires_at: Option<String>,
}

impl Notification {
    pub fn is_unread(&self) -> bool {
        self.read_at.is_none() && self.dismissed_at.is_none()
    }

    pub fn is_active(&self) -> bool {
        self.dismissed_at.is_none() && self.resolved_at.is_none()
    }
}

fn conversion_error(
    column: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
}

fn notification_from_row(row: &Row<'_>) -> rusqlite::Result<Notification> {
    let category_raw: String = row.get(1)?;
    let severity_raw: String = row.get(3)?;
    let target_raw: Option<String> = row.get(8)?;
    let actions_raw: String = row.get(9)?;
    let progress_raw: Option<String> = row.get(11)?;
    let metadata_raw: String = row.get(12)?;
    let unknown = |column: usize, kind: &str, value: &str| {
        conversion_error(
            column,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown {kind} `{value}`"),
            ),
        )
    };
    Ok(Notification {
        id: row.get(0)?,
        category: NotificationCategory::parse(&category_raw)
            .ok_or_else(|| unknown(1, "notification category", &category_raw))?,
        event_type: row.get(2)?,
        severity: NotificationSeverity::parse(&severity_raw)
            .ok_or_else(|| unknown(3, "notification severity", &severity_raw))?,
        title: row.get(4)?,
        message: row.get(5)?,
        source: row.get(6)?,
        related_id: row.get(7)?,
        target: target_raw
            .map(NotificationTarget::parse)
            .transpose()
            .map_err(|error| conversion_error(8, error))?,
        actions: serde_json::from_str(&actions_raw).map_err(|error| conversion_error(9, error))?,
        dedup_key: row.get(10)?,
        progress: progress_raw
            .map(|raw| serde_json::from_str(&raw))
            .transpose()
            .map_err(|error| conversion_error(11, error))?,
        metadata: serde_json::from_str(&metadata_raw)
            .map_err(|error| conversion_error(12, error))?,
        occurrences: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        read_at: row.get(16)?,
        dismissed_at: row.get(17)?,
        resolved_at: row.get(18)?,
        expires_at: row.get(19)?,
    })
}

// -------------------------------------------------------------------- filter

/// Bounded inbox query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationFilter {
    pub unread_only: bool,
    pub important_only: bool,
    pub category: Option<NotificationCategory>,
    pub severity: Option<NotificationSeverity>,
    pub include_dismissed: bool,
    pub include_resolved: bool,
    pub limit: usize,
    pub offset: usize,
}

impl Default for NotificationFilter {
    fn default() -> Self {
        Self {
            unread_only: false,
            important_only: false,
            category: None,
            severity: None,
            include_dismissed: false,
            include_resolved: true,
            limit: 50,
            offset: 0,
        }
    }
}

/// Counts for the badge and the inbox header.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSummary {
    pub unread: i64,
    pub important_unread: i64,
    pub critical_unread: i64,
    pub active: i64,
}

// -------------------------------------------------------------------- policy

/// Central policy for turning domain events into durable notifications.
///
/// Integrations describe the event; this layer decides what is normalized,
/// what may coalesce and what is urgent enough to interrupt the user.
pub struct NotificationPolicy;

impl NotificationPolicy {
    /// Retention window for read, dismissed or resolved entries.
    pub const RETENTION_DAYS: u32 = 30;

    /// Normalize an event before storage.
    ///
    /// Low-severity events without an explicit key are grouped by source and
    /// event type, so a flapping component produces one updating entry instead
    /// of an unbounded stream. Warnings, errors and critical events always keep
    /// their own entry unless the caller supplied a key.
    pub fn normalize(new: &mut NewNotification) {
        if new.severity < NotificationSeverity::Warning && new.dedup_key.is_none() {
            new.dedup_key = Some(format!("auto:{}:{}", new.source, new.event_type));
        }
    }

    /// Whether this entry should interrupt with a toast. Critical and
    /// security-relevant entries always do; the desktop still applies the
    /// user's preferences for the rest.
    pub fn deserves_toast(notification: &Notification) -> bool {
        notification.severity >= NotificationSeverity::Warning
            || notification.category == NotificationCategory::Security
    }
}

// ------------------------------------------------------------------- storage

impl Store {
    /// Create a notification, or coalesce it into the live entry with the same
    /// deduplication key.
    pub fn notify(&mut self, new: &NewNotification) -> Result<Notification> {
        let mut new = new.clone();
        NotificationPolicy::normalize(&mut new);
        new.validate()?;
        let now = now_rfc3339();
        let actions = serde_json::to_string(&new.actions)?;
        let progress = new
            .progress
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let metadata = serde_json::to_string(&new.metadata)?;
        let target = new.target.as_ref().map(NotificationTarget::as_str);

        let tx = self.transaction()?;
        let existing: Option<String> = match &new.dedup_key {
            Some(key) => tx
                .query_row(
                    "SELECT id FROM notifications WHERE dedup_key = ?1 \
                     AND dismissed_at IS NULL AND resolved_at IS NULL \
                     ORDER BY created_at DESC, id DESC LIMIT 1",
                    [key],
                    |row| row.get(0),
                )
                .optional()?,
            None => None,
        };
        let id = match existing {
            Some(id) => {
                let current: String = tx.query_row(
                    "SELECT severity FROM notifications WHERE id = ?1",
                    [&id],
                    |row| row.get(0),
                )?;
                let severity = NotificationSeverity::parse(&current)
                    .unwrap_or_default()
                    .max(new.severity);
                tx.execute(
                    "UPDATE notifications SET severity = ?2, title = ?3, message = ?4, \
                     source = ?5, related_id = COALESCE(?6, related_id), \
                     target = COALESCE(?7, target), actions_json = ?8, \
                     progress_json = COALESCE(?9, progress_json), metadata_json = ?10, \
                     occurrences = occurrences + 1, updated_at = ?11, \
                     read_at = CASE WHEN ?12 THEN NULL ELSE read_at END, \
                     expires_at = COALESCE(?13, expires_at) WHERE id = ?1",
                    params![
                        id,
                        severity.as_str(),
                        new.title,
                        new.message,
                        new.source,
                        new.related_id,
                        target,
                        actions,
                        progress,
                        metadata,
                        now,
                        new.severity >= NotificationSeverity::Error,
                        new.expires_at,
                    ],
                )?;
                id
            }
            None => {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO notifications \
                     (id, category, event_type, severity, title, message, source, \
                      related_id, target, actions_json, dedup_key, progress_json, \
                      metadata_json, occurrences, created_at, updated_at, expires_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 1, ?14, ?14, ?15)",
                    params![
                        id,
                        new.category.as_str(),
                        new.event_type,
                        new.severity.as_str(),
                        new.title,
                        new.message,
                        new.source,
                        new.related_id,
                        target,
                        actions,
                        new.dedup_key,
                        progress,
                        metadata,
                        now,
                        new.expires_at,
                    ],
                )?;
                id
            }
        };
        tx.commit()?;
        self.get_notification(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("notification {id}")))
    }

    pub fn get_notification(&self, id: &str) -> Result<Option<Notification>> {
        let sql = format!("SELECT {NOTIFICATION_COLUMNS} FROM notifications WHERE id = ?1");
        Ok(self
            .conn
            .query_row(&sql, [id], notification_from_row)
            .optional()?)
    }

    /// Newest first, bounded by the filter.
    pub fn list_notifications(&self, filter: &NotificationFilter) -> Result<Vec<Notification>> {
        let mut clauses = vec!["1=1".to_string()];
        let mut values: Vec<Value> = Vec::new();
        if filter.unread_only {
            clauses.push("read_at IS NULL AND dismissed_at IS NULL".to_string());
        }
        if filter.important_only {
            clauses.push("severity IN ('warning', 'error', 'critical')".to_string());
        }
        if let Some(category) = filter.category {
            values.push(Value::Text(category.as_str().to_string()));
            clauses.push(format!("category = ?{}", values.len()));
        }
        if let Some(severity) = filter.severity {
            values.push(Value::Text(severity.as_str().to_string()));
            clauses.push(format!("severity = ?{}", values.len()));
        }
        if !filter.include_dismissed {
            clauses.push("dismissed_at IS NULL".to_string());
        }
        if !filter.include_resolved {
            clauses.push("resolved_at IS NULL".to_string());
        }
        let limit = filter.limit.clamp(1, MAX_NOTIFICATION_PAGE);
        values.push(Value::Integer(limit as i64));
        let limit_placeholder = values.len();
        values.push(Value::Integer(filter.offset.min(i64::MAX as usize) as i64));
        let offset_placeholder = values.len();
        let sql = format!(
            "SELECT {NOTIFICATION_COLUMNS} FROM notifications WHERE {} \
             ORDER BY created_at DESC, id DESC LIMIT ?{limit_placeholder} OFFSET ?{offset_placeholder}",
            clauses.join(" AND ")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), notification_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Badge counts in one indexed query.
    pub fn notification_summary(&self) -> Result<NotificationSummary> {
        Ok(self.conn.query_row(
            "SELECT \
               COALESCE(SUM(CASE WHEN read_at IS NULL AND dismissed_at IS NULL THEN 1 ELSE 0 END), 0), \
               COALESCE(SUM(CASE WHEN read_at IS NULL AND dismissed_at IS NULL \
                 AND severity IN ('warning', 'error', 'critical') THEN 1 ELSE 0 END), 0), \
               COALESCE(SUM(CASE WHEN read_at IS NULL AND dismissed_at IS NULL \
                 AND severity = 'critical' THEN 1 ELSE 0 END), 0), \
               COALESCE(SUM(CASE WHEN dismissed_at IS NULL THEN 1 ELSE 0 END), 0) \
             FROM notifications",
            [],
            |row| {
                Ok(NotificationSummary {
                    unread: row.get(0)?,
                    important_unread: row.get(1)?,
                    critical_unread: row.get(2)?,
                    active: row.get(3)?,
                })
            },
        )?)
    }

    pub fn set_notification_read(&mut self, id: &str, read: bool) -> Result<Notification> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET read_at = CASE WHEN ?2 THEN COALESCE(read_at, ?3) ELSE NULL END, \
             updated_at = ?3 WHERE id = ?1",
            params![id, read, now],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::NotFound(format!("notification {id}")));
        }
        tx.commit()?;
        self.get_notification(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("notification {id}")))
    }

    /// Mark every active notification read. Returns how many changed.
    pub fn mark_all_notifications_read(&mut self) -> Result<usize> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET read_at = ?1, updated_at = ?1 \
             WHERE read_at IS NULL AND dismissed_at IS NULL",
            [&now],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    pub fn dismiss_notification(&mut self, id: &str) -> Result<Notification> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET dismissed_at = COALESCE(dismissed_at, ?2), updated_at = ?2 \
             WHERE id = ?1",
            params![id, now],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::NotFound(format!("notification {id}")));
        }
        tx.commit()?;
        self.get_notification(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("notification {id}")))
    }

    /// Dismiss every active entry for one deduplication key.
    ///
    /// Used to close a progress entry before the terminal entry with the same
    /// key is written, so a retry after a failure shows the real outcome
    /// instead of keeping the old severity.
    pub fn dismiss_notifications_by_dedup(&mut self, dedup_key: &str) -> Result<usize> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET dismissed_at = ?1, updated_at = ?1 \
             WHERE dedup_key = ?2 AND dismissed_at IS NULL AND resolved_at IS NULL",
            params![now, dedup_key],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    /// Bring a dismissed notification back into the inbox.
    pub fn restore_notification(&mut self, id: &str) -> Result<Notification> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET dismissed_at = NULL, updated_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::NotFound(format!("notification {id}")));
        }
        tx.commit()?;
        self.get_notification(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("notification {id}")))
    }

    /// Mark a notification resolved (or reopen it).
    pub fn resolve_notification(&mut self, id: &str, resolved: bool) -> Result<Notification> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET resolved_at = CASE WHEN ?2 THEN COALESCE(resolved_at, ?3) ELSE NULL END, \
             updated_at = ?3 WHERE id = ?1",
            params![id, resolved, now],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::NotFound(format!("notification {id}")));
        }
        tx.commit()?;
        self.get_notification(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("notification {id}")))
    }

    /// Dismiss expired notifications. Active critical entries are never
    /// touched: they need an explicit resolve or dismiss.
    pub fn expire_notifications(&mut self) -> Result<usize> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE notifications SET dismissed_at = ?1, updated_at = ?1 \
             WHERE dismissed_at IS NULL AND resolved_at IS NULL \
               AND expires_at IS NOT NULL AND expires_at <= ?1 AND severity != 'critical'",
            [&now],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    /// Delete dismissed or resolved entries older than `older_than_days`.
    /// Active entries, including every unresolved critical one, are kept.
    pub fn clear_notifications(&mut self, older_than_days: u32) -> Result<usize> {
        let days = i64::from(older_than_days.clamp(1, 3_650));
        let cutoff = format_rfc3339_millis(
            jiff::Timestamp::now() - jiff::SignedDuration::from_hours(days * 24),
        );
        let tx = self.transaction()?;
        let changed = tx.execute(
            "DELETE FROM notifications WHERE created_at < ?1 \
             AND (dismissed_at IS NOT NULL OR resolved_at IS NOT NULL) \
             AND NOT (severity = 'critical' AND resolved_at IS NULL)",
            [&cutoff],
        )?;
        tx.commit()?;
        Ok(changed)
    }
}

/// Rebuild the durable content of unresolved critical entries for a vault that
/// is about to be replaced by a backup restore.
///
/// The restored database is the old snapshot, so entries created after it
/// would otherwise disappear. The original severity, text, target and
/// deduplication key are preserved.
pub fn carried_notifications(entries: &[Notification]) -> Vec<NewNotification> {
    entries
        .iter()
        .filter(|entry| {
            entry.severity == NotificationSeverity::Critical
                && entry.resolved_at.is_none()
                && entry.dismissed_at.is_none()
        })
        .map(|entry| {
            let key = entry
                .dedup_key
                .clone()
                .unwrap_or_else(|| format!("restore:carried:{}", entry.id));
            let mut new = NewNotification::new(
                entry.category,
                "vault.restore.carried",
                entry.severity,
                entry.title.clone(),
            )
            .message(entry.message.clone())
            .source("cli")
            .dedup(key)
            .metadata("carried_from", &entry.id);
            new.target = entry.target.clone();
            new
        })
        .collect()
}

// ---------------------------------------------------------------- validation

fn validate_line(value: &str, max_chars: usize, label: &str) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(KhemnoraError::Invalid(format!("{label} is required")));
    }
    if value.chars().count() > max_chars {
        return Err(KhemnoraError::Invalid(format!(
            "{label} exceeds {max_chars} characters"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(KhemnoraError::Invalid(format!(
            "{label} must not contain control characters"
        )));
    }
    Ok(())
}

fn validate_slug(value: &str, max_chars: usize, label: &str) -> Result<()> {
    let valid = !value.is_empty()
        && value.chars().count() <= max_chars
        && value
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        });
    if !valid {
        return Err(KhemnoraError::Invalid(format!(
            "{label} `{value}` must be a short lowercase identifier"
        )));
    }
    Ok(())
}

fn validate_dedup_key(value: &str) -> Result<()> {
    let valid = !value.is_empty()
        && value.chars().count() <= 160
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ':' | '-' | '/')
        });
    if !valid {
        return Err(KhemnoraError::Invalid(
            "deduplication key must be a short identifier".to_string(),
        ));
    }
    Ok(())
}

fn validate_metadata_key(value: &str) -> Result<()> {
    validate_slug(value, 64, "metadata key")
}
