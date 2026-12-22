//! Desktop bridge for the durable Notifications Hub.
//!
//! The core owns storage, validation and policy. This layer only translates
//! arguments, serializes access through the shared vault state and tells the
//! webview when the inbox changed.

use khemnora_core::notifications::{
    Notification, NotificationCategory, NotificationFilter, NotificationSeverity,
    NotificationSummary,
};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, State};

use crate::vault::AppState;

/// Emitted after a mutation so the badge and the inbox refresh without polling.
pub const NOTIFICATIONS_CHANGED_EVENT: &str = "notifications:changed";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationListArgs {
    pub unread_only: bool,
    pub important_only: bool,
    pub category: Option<String>,
    pub severity: Option<String>,
    pub include_dismissed: bool,
    pub include_resolved: bool,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

impl NotificationListArgs {
    fn into_filter(self) -> Result<NotificationFilter, String> {
        let category = match self.category.as_deref() {
            None | Some("") => None,
            Some(value) => Some(
                NotificationCategory::parse(value)
                    .ok_or_else(|| format!("unknown notification category `{value}`"))?,
            ),
        };
        let severity = match self.severity.as_deref() {
            None | Some("") => None,
            Some(value) => Some(
                NotificationSeverity::parse(value)
                    .ok_or_else(|| format!("unknown notification severity `{value}`"))?,
            ),
        };
        Ok(NotificationFilter {
            unread_only: self.unread_only,
            important_only: self.important_only,
            category,
            severity,
            include_dismissed: self.include_dismissed,
            include_resolved: self.include_resolved,
            limit: self.limit.unwrap_or(50),
            offset: self.offset.unwrap_or(0),
        })
    }
}

fn changed(app: &AppHandle) {
    let _ = app.emit(NOTIFICATIONS_CHANGED_EVENT, ());
}

#[tauri::command]
pub fn notifications_list(
    state: State<'_, AppState>,
    args: NotificationListArgs,
) -> Result<Vec<Notification>, String> {
    let filter = args.into_filter()?;
    state.with_vault(|vault| vault.store.list_notifications(&filter))
}

#[tauri::command]
pub fn notifications_summary(state: State<'_, AppState>) -> Result<NotificationSummary, String> {
    state.with_vault(|vault| vault.store.notification_summary())
}

#[tauri::command]
pub fn notifications_mark_read(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    read: bool,
) -> Result<Notification, String> {
    let notification = state.with_vault(|vault| vault.store.set_notification_read(&id, read))?;
    changed(&app);
    Ok(notification)
}

#[tauri::command]
pub fn notifications_mark_all_read(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let count = state.with_vault(|vault| vault.store.mark_all_notifications_read())?;
    changed(&app);
    Ok(count)
}

#[tauri::command]
pub fn notifications_dismiss(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Notification, String> {
    let notification = state.with_vault(|vault| vault.store.dismiss_notification(&id))?;
    changed(&app);
    Ok(notification)
}

#[tauri::command]
pub fn notifications_restore(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Notification, String> {
    let notification = state.with_vault(|vault| vault.store.restore_notification(&id))?;
    changed(&app);
    Ok(notification)
}

#[tauri::command]
pub fn notifications_resolve(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    resolved: bool,
) -> Result<Notification, String> {
    let notification = state.with_vault(|vault| vault.store.resolve_notification(&id, resolved))?;
    changed(&app);
    Ok(notification)
}

#[tauri::command]
pub fn notifications_clear(
    app: AppHandle,
    state: State<'_, AppState>,
    older_than_days: u32,
) -> Result<usize, String> {
    let count = state.with_vault(|vault| vault.store.clear_notifications(older_than_days))?;
    changed(&app);
    Ok(count)
}

/// Expire stale entries; called once when the hub mounts.
#[tauri::command]
pub fn notifications_expire(app: AppHandle, state: State<'_, AppState>) -> Result<usize, String> {
    let count = state.with_vault(|vault| vault.store.expire_notifications())?;
    if count > 0 {
        changed(&app);
    }
    Ok(count)
}
