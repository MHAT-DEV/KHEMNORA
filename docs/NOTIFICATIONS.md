# Notifications Hub (0.4.3)

KHEMNORA keeps a durable notification inbox in the vault. It is the place
for events that need awareness or action, while **Activity** (the audit log)
remains the operational history of what the system and agents did.

- Not every Activity entry becomes a notification.
- A notification can point at the Activity page or another safe target.
- Notifications survive restarts, are included in backups and are never stored
  outside the vault.

Schema v12 adds one additive table; vaults from older versions migrate
automatically with the usual pre-migration snapshot.

## Where notifications appear

| Surface | Behaviour |
| --- | --- |
| Titlebar bell | Unread badge; opens the inbox. Critical unread entries tint it. |
| Inbox | All / Unread / Important / Errors tabs, category filter, actions. |
| Toast | Non-blocking popup with an optional action, governed by preferences. |
| CLI | `khem notif ...` reads and changes the same entries. |

The inbox is a non-modal side panel: the workspace stays usable behind it.
Closing or dismissing a toast never deletes the durable entry.

## Lifecycle

1. **Create** - an integration builds a `NewNotification` and calls
   `Store::notify`.
2. **Coalesce** - if a live entry has the same deduplication key, it is updated
   instead of inserted: the stronger severity wins, the occurrence counter
   grows, progress replaces progress, and the entry becomes unread again only
   for error-or-higher updates.
3. **Read / unread** - explicit user state. Reading does not resolve.
4. **Dismiss / restore** - dismissal removes the entry from the active inbox
   and the badge; restore brings it back.
5. **Resolve / reopen** - marks the underlying event handled. Resolved entries
   remain visible in history until cleaned.
6. **Expire** - entries with an expiry date are dismissed when it passes.
   Active critical entries are never expired automatically.
7. **Clear** - explicit cleanup deletes dismissed or resolved entries older
   than the retention window. Active entries, and unresolved critical entries,
   are kept.

Unread means `read_at IS NULL AND dismissed_at IS NULL`, consistently for the
badge, the inbox and the CLI.

## Policy and grouping

`NotificationPolicy` is the one place that decides how events are normalized:

- Low-severity events without an explicit key are grouped per source and event
  type (`auto:<source>:<event>`), so a flapping component updates one entry.
- Warnings, errors and critical events keep their own entry unless the caller
  supplies a key.
- Critical and security entries always deserve a toast.
- The desktop additionally applies repeat cooldowns and per-category
  preferences; grouped informational entries toast only on their first
  occurrence.

Repetitive events are grouped with a counter instead of flooding the inbox.
Critical errors and approval requests are never hidden by that grouping.

## Categories and severities

Categories: `update`, `model`, `task`, `agent`, `vault`, `system`, `security`.

Severities, weakest to strongest: `info`, `success`, `warning`, `error`,
`critical`. A repeated event can only raise the stored severity.

## What creates notifications today

- **Updater**: a newer release was discovered (coalesced per version), or an
  installation failed. Routine successful checks stay silent.
- **Background maintenance**: a task completed, failed or was cancelled. A run
  that merely reached its batch budget stays pending and is not announced.
- **Agent proposals**: one grouped entry with the number of proposals waiting
  for review.
- **Model downloads** (`khem embeddings pull` / `init` with a URL): one entry
  that starts at 0, updates at most every 5% (or 4 MiB when the size is
  unknown), and ends as downloaded or failed. A retry closes the previous
  progress entry first, so it never inherits an old error severity.
- **Backup** (`khem backup`): success after the snapshot is written and
  verified, or the failure reason.
- **Restore** (`khem restore`): success or failure in the vault that survives
  the operation. Unresolved critical entries from the vault being replaced are
  carried into the restored vault.
- **CLI and Desktop**: the entries are readable and actionable from both.

Vault-open failures cannot be stored in the vault that failed to open; the
desktop recovery screen reports those. Model download, backup and restore are
CLI operations, so the desktop shows their notifications but does not start
them.

## Cross-process consistency

Every notification write is a normal vault write, so SQLite's `data_version`
changes for other connections. The desktop watcher compares the vault change
token every 5 seconds (and on window focus) and refreshes the badge and inbox;
same-process changes also emit `notifications:changed`. Two processes creating
or updating the same deduplication key are serialized by SQLite's single
writer and the immediate transaction, so the partial unique index never sees
two live rows.

The token combines `data_version`, the audit head and user-visible row counts.
A test verifies that create, read-state and dismiss changes all move it for a
second connection.

## Settings

Settings → General → Notifications controls toasts:

- a master switch;
- one switch per category;
- critical entries bypass the switches and are always shown;
- the switches affect toasts only. The inbox keeps every event.

Preferences are stored in the desktop `localStorage`
(`khemnora.notifications.prefs`), like the other interface preferences. They
are not vault data. This is deliberate: they describe how this installation
should interrupt the user, not what the vault contains, so they do not travel
with a vault or a backup. Invalid or outdated JSON is merged over the defaults
and never breaks the hub.

The inbox itself is strictly per-vault because it lives in the vault database:
opening another vault shows that vault's entries and badge, and reopening a
vault restores its state.

## Storage and safety

Migration `0012_notifications.sql`:

```sql
notifications(
  id TEXT PRIMARY KEY, category, event_type, severity CHECK(...),
  title, message, source, related_id, target, actions_json, dedup_key,
  progress_json, metadata_json, occurrences, created_at, updated_at,
  read_at, dismissed_at, resolved_at, expires_at
)
```

Indexes cover inbox order, the unread badge, severity and category. A partial
unique index enforces one live row per deduplication key; dismissing or
resolving frees the key.

Validation happens before every write:

- bounded title, message, source, event type, key and metadata;
- no control characters;
- targets are relative, lowercase identifiers (`memory/mem-123`,
  `settings/updates`), never URLs or absolute paths; the desktop additionally
  maps only known page prefixes;
- actions are labels plus a target, never executable code;
- metadata is a bounded string map, not arbitrary JSON;
- at most four actions and sixteen metadata entries.

Notification text carries ids, counts and short labels. Integrations must never
put memory contents, credentials, tokens or agent-private data into a
notification.

## Developer notes

Core API (`khemnora_core::notifications`):

```rust
let mut new = NewNotification::new(
    NotificationCategory::Update,
    "update.available",
    NotificationSeverity::Info,
    format!("KHEMNORA {version} is available"),
)
.message("Open Settings → Updates to install it.")
.source("updater")
.dedup(format!("update:{version}"));
new.target = Some(NotificationTarget::parse("settings/updates")?);
store.notify(&new)?;
```

Reading and changing state:

```rust
store.list_notifications(&NotificationFilter::default())?;
store.notification_summary()?;
store.set_notification_read(&id, true)?;
store.mark_all_notifications_read()?;
store.dismiss_notification(&id)?;
store.restore_notification(&id)?;
store.resolve_notification(&id, true)?;
store.expire_notifications()?;
store.clear_notifications(30)?;
```

To add an integration, build a `NewNotification` from a real event, choose a
stable deduplication key, set a safe target, and keep the message free of
private data. Do not notify on routine reads, searches or successful checks.

## Limits

- The hub needs an open, writable vault.
- Grouping is per deduplication key; unrelated events are not merged.
- Retention only deletes dismissed or resolved rows after the window; an
  unresolved critical entry stays until a person resolves or dismisses it.
- There is no push service: the desktop refreshes from the vault revision
  watcher and the in-process `notifications:changed` event.
- Toast behavior is desktop-only; the CLI prints entries.
- The inbox is paged with "Load more" (50 per request), not virtualized. A
  scale harness measures the indexed queries at 10K entries.
- Critical carry across a restore only happens through `khem restore`; a manual
  file replacement of the database cannot be tracked.
- Preferences are per installation, not per vault.
