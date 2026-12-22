//! Durable notification lifecycle over the public API: coalescing, read
//! state, dismissal, retention, validation, restart persistence, concurrent
//! writers and the additive v12 migration.

use std::collections::BTreeMap;

use khemnora_core::notifications::{
    NewNotification, NotificationAction, NotificationCategory, NotificationFilter,
    NotificationPolicy, NotificationProgress, NotificationSeverity, NotificationTarget,
};
use khemnora_core::{MemoryKind, NewMemory, Store};
use tempfile::TempDir;

fn store() -> Store {
    let mut store = Store::open_in_memory().expect("in-memory store");
    store.migrate().expect("migrate");
    store
}

/// File-backed store plus a raw connection for fault injection.
fn file_store() -> (TempDir, std::path::PathBuf, Store) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    (directory, path, store)
}

fn update_available(version: &str) -> NewNotification {
    NewNotification::new(
        NotificationCategory::Update,
        "update.available",
        NotificationSeverity::Info,
        format!("KHEMNORA {version} is available"),
    )
    .message(format!(
        "Version {version} can be downloaded and installed."
    ))
    .source("updater")
    .dedup(format!("update:{version}"))
}

#[test]
fn lifecycle_create_read_dismiss_restore_resolve() {
    let mut store = store();
    let created = store.notify(&update_available("0.5.0")).expect("notify");
    assert!(created.is_unread());
    assert!(created.is_active());
    assert_eq!(created.occurrences, 1);

    let summary = store.notification_summary().expect("summary");
    assert_eq!(summary.unread, 1);
    assert_eq!(summary.active, 1);

    let read = store
        .set_notification_read(&created.id, true)
        .expect("mark read");
    assert!(read.read_at.is_some());
    assert!(!read.is_unread());
    assert_eq!(store.notification_summary().unwrap().unread, 0);

    let unread = store
        .set_notification_read(&created.id, false)
        .expect("mark unread");
    assert!(unread.read_at.is_none());

    let dismissed = store.dismiss_notification(&created.id).expect("dismiss");
    assert!(dismissed.dismissed_at.is_some());
    assert!(!dismissed.is_unread());
    assert!(store
        .list_notifications(&NotificationFilter::default())
        .unwrap()
        .is_empty());
    let all = store
        .list_notifications(&NotificationFilter {
            include_dismissed: true,
            ..NotificationFilter::default()
        })
        .unwrap();
    assert_eq!(all.len(), 1);

    let restored = store.restore_notification(&created.id).expect("restore");
    assert!(restored.dismissed_at.is_none());

    let resolved = store
        .resolve_notification(&created.id, true)
        .expect("resolve");
    assert!(resolved.resolved_at.is_some());
    assert!(!resolved.is_active());
    let reopened = store
        .resolve_notification(&created.id, false)
        .expect("reopen");
    assert!(reopened.resolved_at.is_none());

    // Unknown ids are a clear error for every mutation.
    assert!(store.dismiss_notification("missing").is_err());
    assert!(store.set_notification_read("missing", true).is_err());
}

#[test]
fn deduplication_coalesces_and_keeps_the_strongest_severity() {
    let mut store = store();
    let first = store.notify(&update_available("0.5.0")).expect("first");
    let mut progress = update_available("0.5.0");
    progress.severity = NotificationSeverity::Warning;
    progress.progress = Some(NotificationProgress::new(5, Some(10), "items"));
    let second = store.notify(&progress).expect("second");

    assert_eq!(first.id, second.id, "same key must update one entry");
    assert_eq!(second.occurrences, 2);
    assert_eq!(second.severity, NotificationSeverity::Warning);
    assert_eq!(second.progress.unwrap().current, 5);

    let mut error = update_available("0.5.0");
    error.severity = NotificationSeverity::Error;
    let third = store.notify(&error).expect("third");
    assert_eq!(third.id, first.id);
    assert_eq!(third.severity, NotificationSeverity::Error);
    // An error-level update becomes unread again after the user read it.
    store.set_notification_read(&third.id, true).unwrap();
    let fourth = store.notify(&error).expect("fourth");
    assert!(fourth.read_at.is_none());

    // A dismissed entry frees the key for a fresh entry.
    store.dismiss_notification(&fourth.id).unwrap();
    let fresh = store.notify(&update_available("0.5.0")).expect("fresh");
    assert_ne!(fresh.id, fourth.id);
    assert_eq!(fresh.occurrences, 1);
}

#[test]
fn low_severity_events_are_grouped_by_policy() {
    let mut info = NewNotification::new(
        NotificationCategory::Model,
        "model.progress",
        NotificationSeverity::Info,
        "Model download",
    )
    .source("models");
    NotificationPolicy::normalize(&mut info);
    assert_eq!(
        info.dedup_key.as_deref(),
        Some("auto:models:model.progress")
    );

    let mut warning = NewNotification::new(
        NotificationCategory::Vault,
        "vault.integrity",
        NotificationSeverity::Warning,
        "Vault check failed",
    )
    .source("vault");
    NotificationPolicy::normalize(&mut warning);
    assert!(warning.dedup_key.is_none(), "warnings stay separate");
}

#[test]
fn filters_pagination_and_summary_are_bounded() {
    let mut store = store();
    for index in 0..12 {
        let mut new = NewNotification::new(
            if index % 2 == 0 {
                NotificationCategory::Task
            } else {
                NotificationCategory::Agent
            },
            "task.completed",
            if index % 3 == 0 {
                NotificationSeverity::Warning
            } else {
                NotificationSeverity::Info
            },
            format!("Task {index} finished"),
        );
        new.message = "A bounded background task finished.".to_string();
        new.source = "maintenance".to_string();
        new.dedup_key = Some(format!("task:{index}"));
        store.notify(&new).expect("notify");
    }
    let page = store
        .list_notifications(&NotificationFilter {
            limit: 5,
            ..NotificationFilter::default()
        })
        .unwrap();
    assert_eq!(page.len(), 5);
    let next = store
        .list_notifications(&NotificationFilter {
            limit: 5,
            offset: 5,
            ..NotificationFilter::default()
        })
        .unwrap();
    assert_eq!(next.len(), 5);
    assert!(page
        .iter()
        .all(|item| !next.iter().any(|other| other.id == item.id)));

    let tasks = store
        .list_notifications(&NotificationFilter {
            category: Some(NotificationCategory::Task),
            ..NotificationFilter::default()
        })
        .unwrap();
    assert_eq!(tasks.len(), 6);

    let important = store
        .list_notifications(&NotificationFilter {
            important_only: true,
            ..NotificationFilter::default()
        })
        .unwrap();
    assert_eq!(important.len(), 4);

    store.mark_all_notifications_read().unwrap();
    let summary = store.notification_summary().unwrap();
    assert_eq!(summary.unread, 0);
    assert_eq!(summary.active, 12);
}

#[test]
fn notifications_survive_reopening_the_vault() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("vault").join("khemnora.db");
    let id = {
        let mut store = Store::open(&path).expect("open");
        store.migrate().expect("migrate");
        store.notify(&update_available("0.5.0")).expect("notify").id
    };
    let store = Store::open(&path).expect("reopen");
    let found = store.get_notification(&id).expect("get").expect("kept");
    assert_eq!(found.title, "KHEMNORA 0.5.0 is available");
    assert!(found.is_unread());
}

#[test]
fn validation_rejects_unsafe_or_oversized_content() {
    let mut store = store();
    let base = update_available("0.5.0");

    let mut too_long = base.clone();
    too_long.title = "x".repeat(201);
    assert!(store.notify(&too_long).is_err());

    let mut control = base.clone();
    control.message = "bad\u{7}message".to_string();
    assert!(store.notify(&control).is_err());

    let mut empty = base.clone();
    empty.message.clear();
    assert!(store.notify(&empty).is_err());

    let mut bad_key = base.clone();
    bad_key.dedup_key = Some("has spaces".to_string());
    assert!(store.notify(&bad_key).is_err());

    let mut bad_metadata = base.clone();
    bad_metadata.metadata = BTreeMap::from([("token:secret".to_string(), "x".to_string())]);
    assert!(store.notify(&bad_metadata).is_err());

    let mut too_many = base.clone();
    too_many.actions = (0..5)
        .map(|index| {
            NotificationAction::navigate(
                format!("action{index}"),
                "Open",
                NotificationTarget::parse("settings/updates").unwrap(),
            )
        })
        .collect();
    assert!(store.notify(&too_many).is_err());

    let mut duplicate = base.clone();
    duplicate.actions = vec![
        NotificationAction::navigate(
            "same",
            "Open",
            NotificationTarget::parse("settings/updates").unwrap(),
        ),
        NotificationAction::navigate(
            "same",
            "Open again",
            NotificationTarget::parse("settings/updates").unwrap(),
        ),
    ];
    assert!(store.notify(&duplicate).is_err());

    let mut impossible_progress = base;
    impossible_progress.progress = Some(NotificationProgress::new(11, Some(10), "items"));
    assert!(store.notify(&impossible_progress).is_err());

    // Targets cannot escape into URLs or absolute paths.
    assert!(NotificationTarget::parse("https://example.com").is_err());
    assert!(NotificationTarget::parse("../secrets").is_err());
    assert!(NotificationTarget::parse("/absolute").is_err());
    assert!(NotificationTarget::parse("memory/mem-123").is_ok());
}

#[test]
fn malformed_stored_metadata_is_an_error_not_a_silent_default() {
    let (_directory, path, mut store) = file_store();
    let created = store.notify(&update_available("0.5.0")).unwrap();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE notifications SET actions_json = 'not json' WHERE id = ?1",
            [&created.id],
        )
        .unwrap();
    }
    assert!(store
        .list_notifications(&NotificationFilter::default())
        .is_err());
}

#[test]
fn retention_keeps_active_and_unresolved_critical_entries() {
    let (_directory, path, mut store) = file_store();
    let old_resolved = store.notify(&update_available("0.5.0")).unwrap();
    store.resolve_notification(&old_resolved.id, true).unwrap();
    let active = store.notify(&update_available("0.6.0")).unwrap();
    let critical = store
        .notify(
            &NewNotification::new(
                NotificationCategory::Security,
                "security.violation",
                NotificationSeverity::Critical,
                "Permission violation",
            )
            .message("An agent attempted an operation outside its capabilities.")
            .source("mcp"),
        )
        .unwrap();
    store.dismiss_notification(&critical.id).unwrap();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE notifications SET created_at = '2020-01-01T00:00:00.000Z' WHERE id IN (?1, ?2)",
            rusqlite::params![old_resolved.id, critical.id],
        )
        .unwrap();
    }

    let removed = store.clear_notifications(30).unwrap();
    assert_eq!(removed, 1, "only the old resolved entry is removed");
    assert!(store.get_notification(&active.id).unwrap().is_some());
    // A dismissed critical with no resolution is still kept.
    assert!(store.get_notification(&critical.id).unwrap().is_some());
}

#[test]
fn expiry_dismisses_old_entries_but_never_an_active_critical() {
    let mut store = store();
    let mut expiring = update_available("0.5.0");
    expiring.expires_at = Some("2000-01-01T00:00:00.000Z".to_string());
    let expiring = store.notify(&expiring).unwrap();
    let mut critical = NewNotification::new(
        NotificationCategory::Vault,
        "vault.corrupt",
        NotificationSeverity::Critical,
        "Vault integrity error",
    )
    .message("Run a vault check before writing.");
    critical.expires_at = Some("2000-01-01T00:00:00.000Z".to_string());
    let critical = store.notify(&critical).unwrap();

    assert_eq!(store.expire_notifications().unwrap(), 1);
    assert!(store
        .get_notification(&expiring.id)
        .unwrap()
        .unwrap()
        .dismissed_at
        .is_some());
    assert!(store
        .get_notification(&critical.id)
        .unwrap()
        .unwrap()
        .dismissed_at
        .is_none());
}

#[test]
fn two_connections_can_write_and_read_without_losing_updates() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("vault").join("khemnora.db");
    {
        let mut store = Store::open(&path).unwrap();
        store.migrate().unwrap();
    }
    let mut first = Store::open(&path).unwrap();
    let mut second = Store::open(&path).unwrap();

    let a = first.notify(&update_available("0.5.0")).unwrap();
    let b = second.notify(&update_available("0.6.0")).unwrap();
    assert_ne!(a.id, b.id);

    // Concurrent read-state writes: last writer wins, but both succeed.
    first.set_notification_read(&a.id, true).unwrap();
    second.set_notification_read(&a.id, false).unwrap();
    assert!(first
        .get_notification(&a.id)
        .unwrap()
        .unwrap()
        .read_at
        .is_none());

    // The same dedup key from two connections still yields one live entry.
    let c = first.notify(&update_available("0.7.0")).unwrap();
    let d = second.notify(&update_available("0.7.0")).unwrap();
    assert_eq!(c.id, d.id);
    assert_eq!(d.occurrences, 2);
    assert_eq!(
        first
            .list_notifications(&NotificationFilter::default())
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn critical_entries_are_carried_across_a_restore() {
    let mut source = store();
    let critical = source
        .notify(
            &NewNotification::new(
                NotificationCategory::Security,
                "security.violation",
                NotificationSeverity::Critical,
                "Permission violation",
            )
            .message("An agent exceeded its capabilities.")
            .source("mcp")
            .target(NotificationTarget::parse("activity").unwrap()),
        )
        .unwrap();
    let ordinary = source.notify(&update_available("0.5.0")).unwrap();

    let carried =
        khemnora_core::notifications::carried_notifications(&[critical.clone(), ordinary]);
    assert_eq!(carried.len(), 1, "only unresolved critical entries carry");
    assert_eq!(carried[0].severity, NotificationSeverity::Critical);
    assert_eq!(carried[0].title, critical.title);
    assert_eq!(carried[0].target, critical.target);

    // The recreated entry lands in the restored vault with the same urgency.
    let mut restored = store();
    let recreated = restored.notify(&carried[0]).unwrap();
    assert_eq!(recreated.severity, NotificationSeverity::Critical);
    assert_eq!(recreated.title, "Permission violation");
}

#[test]
fn notification_changes_move_the_vault_change_token() {
    // The desktop watcher is a second connection: SQLite's data_version only
    // moves for commits from another connection, which is exactly the case a
    // CLI or maintenance process creates.
    let (_directory, path, mut writer) = file_store();
    let observer = Store::open(&path).unwrap();
    let before = observer.change_token().unwrap();
    let created = writer.notify(&update_available("0.5.0")).unwrap();
    let after_create = observer.change_token().unwrap();
    assert_ne!(before, after_create, "create must change the token");
    writer.set_notification_read(&created.id, true).unwrap();
    let after_read = observer.change_token().unwrap();
    assert_ne!(after_create, after_read, "read state must change the token");
    writer.dismiss_notification(&created.id).unwrap();
    assert_ne!(
        after_read,
        observer.change_token().unwrap(),
        "dismiss must change the token"
    );
}

#[test]
fn notifications_do_not_leak_between_vaults() {
    let directory_a = TempDir::new().unwrap();
    let directory_b = TempDir::new().unwrap();
    let path_a = directory_a.path().join("vault").join("khemnora.db");
    let path_b = directory_b.path().join("vault").join("khemnora.db");
    let mut a = Store::open(&path_a).unwrap();
    a.migrate().unwrap();
    let mut b = Store::open(&path_b).unwrap();
    b.migrate().unwrap();

    a.notify(&update_available("0.5.0")).unwrap();
    assert!(b
        .list_notifications(&NotificationFilter::default())
        .unwrap()
        .is_empty());
    b.notify(&update_available("0.6.0")).unwrap();

    let from_a = a
        .list_notifications(&NotificationFilter::default())
        .unwrap();
    let from_b = b
        .list_notifications(&NotificationFilter::default())
        .unwrap();
    assert_eq!(from_a.len(), 1);
    assert_eq!(from_b.len(), 1);
    assert!(from_a[0].title.contains("0.5.0"));
    assert!(from_b[0].title.contains("0.6.0"));
    assert_eq!(a.notification_summary().unwrap().unread, 1);
    assert_eq!(b.notification_summary().unwrap().unread, 1);
}

#[test]
fn dismissing_a_progress_entry_frees_its_key_for_the_terminal_state() {
    let mut store = store();
    let mut progress = update_available("0.5.0");
    progress.progress = Some(NotificationProgress::new(5, Some(10), "items"));
    let first = store.notify(&progress).unwrap();

    assert_eq!(
        store
            .dismiss_notifications_by_dedup("update:0.5.0")
            .unwrap(),
        1
    );
    let mut terminal = update_available("0.5.0");
    terminal.severity = NotificationSeverity::Success;
    let second = store.notify(&terminal).unwrap();

    assert_ne!(first.id, second.id);
    assert_eq!(second.severity, NotificationSeverity::Success);
    assert_eq!(second.occurrences, 1);
}

/// Scale harness, not part of the default suite:
/// `cargo test --release -p khemnora-core --test notifications notification_scale_harness -- --ignored --nocapture`
#[test]
#[ignore = "notification scale harness"]
fn notification_scale_harness() {
    use std::time::Instant;

    let mut store = store();
    let seed = Instant::now();
    for index in 0..10_000 {
        let mut new = NewNotification::new(
            NotificationCategory::Task,
            "task.completed",
            if index % 10 == 0 {
                NotificationSeverity::Warning
            } else {
                NotificationSeverity::Info
            },
            format!("Task {index} finished"),
        );
        new.message = "A background task finished.".to_string();
        new.source = "maintenance".to_string();
        new.dedup_key = Some(format!("task:{index}"));
        store.notify(&new).unwrap();
    }
    println!("seed 10000 notifications: {:?}", seed.elapsed());

    let started = Instant::now();
    let page = store
        .list_notifications(&NotificationFilter::default())
        .unwrap();
    println!(
        "inbox page (50 of 10000): {:.2} ms ({} rows)",
        started.elapsed().as_secs_f64() * 1_000.0,
        page.len()
    );

    let started = Instant::now();
    let summary = store.notification_summary().unwrap();
    println!(
        "unread summary over 10000: {:.2} ms (unread {}, important {})",
        started.elapsed().as_secs_f64() * 1_000.0,
        summary.unread,
        summary.important_unread
    );

    let started = Instant::now();
    let important = store
        .list_notifications(&NotificationFilter {
            important_only: true,
            ..NotificationFilter::default()
        })
        .unwrap();
    println!(
        "important filter: {:.2} ms ({} rows)",
        started.elapsed().as_secs_f64() * 1_000.0,
        important.len()
    );

    let started = Instant::now();
    let mut update = update_available("0.5.0");
    update.progress = Some(NotificationProgress::new(1, Some(10), "items"));
    store.notify(&update).unwrap();
    update.progress = Some(NotificationProgress::new(9, Some(10), "items"));
    store.notify(&update).unwrap();
    println!(
        "two coalesced updates: {:.2} ms",
        started.elapsed().as_secs_f64() * 1_000.0
    );
}

#[test]
fn v12_migration_is_additive_and_preserves_v11_data() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).unwrap();
    let first = store.migrate().unwrap();
    assert_eq!(
        first.current_version,
        khemnora_core::migrations::latest_version()
    );
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "survives the notifications migration"),
            "test",
        )
        .unwrap();
    let audit_head = store.audit_head().unwrap();

    // Recreate the v11 shape on this disposable vault: the notification table
    // and its migration record are the only things removed.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE memory_quality_decisions;
             DELETE FROM schema_migrations WHERE version = 13;
             DROP TABLE notifications;
             DELETE FROM schema_migrations WHERE version = 12;",
        )
        .unwrap();
    }
    assert_eq!(store.schema_version().unwrap(), 11);

    let outcome = store.migrate().unwrap();
    assert_eq!(outcome.applied, vec![12, 13]);
    assert_eq!(
        outcome.current_version,
        khemnora_core::migrations::latest_version()
    );
    assert_eq!(
        store.get_memory(&memory.id).unwrap().unwrap().content,
        "survives the notifications migration"
    );
    assert_eq!(store.audit_head().unwrap(), audit_head);
    store.notify(&update_available("0.5.0")).unwrap();
}
