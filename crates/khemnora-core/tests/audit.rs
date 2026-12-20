//! Tamper-evidence tests for the audit hash chain and signed checkpoints.

use std::sync::{Arc, Barrier};
use std::thread;

use khemnora_core::audit::{self, AuditAttribution, AuditFields, CheckpointState};
use khemnora_core::{MemoryKind, NewMemory, Store};
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

fn open(dir: &TempDir) -> (std::path::PathBuf, Store) {
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    (path, store)
}

fn seed(store: &mut Store, count: usize) {
    for index in 0..count {
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, format!("audited {index}")),
                "test",
            )
            .expect("memory");
    }
}

fn audit_key() -> [u8; 32] {
    [5u8; 32]
}

/// Simulate a competent attacker: change one record and recompute every later
/// hash and the chain head. The unkeyed chain alone cannot see this.
#[allow(clippy::type_complexity)]
fn rewrite_and_rehash(path: &std::path::Path, id: i64, detail: Value) {
    let conn = Connection::open(path).expect("raw connection");
    let (mut previous, head_seq): (String, i64) = conn
        .query_row(
            "SELECT (SELECT prev_hash FROM audit_log WHERE id = ?1), \
                    (SELECT head_seq FROM audit_chain WHERE id = 1)",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("chain state");
    let rows: Vec<(
        i64,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    )> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, at, actor, action, entity_type, entity_id, detail_json, event_id, \
                 client_id, session_id, task_id, schema_version FROM audit_log \
                 WHERE id >= ?1 ORDER BY id",
            )
            .expect("prepare rows");
        stmt.query_map([id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
            ))
        })
        .expect("rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect")
    };
    for (
        row_id,
        at,
        actor,
        action,
        entity_type,
        entity_id,
        detail_json,
        event_id,
        client_id,
        session_id,
        task_id,
        schema_version,
    ) in rows
    {
        let detail: Value = if row_id == id {
            detail.clone()
        } else {
            serde_json::from_str(&detail_json).expect("detail json")
        };
        let attribution = AuditAttribution {
            client_id,
            session_id,
            task_id,
        };
        let fields = AuditFields {
            schema_version,
            event_id: &event_id,
            at: &at,
            actor: &actor,
            action: &action,
            entity_type: &entity_type,
            entity_id: entity_id.as_deref(),
            detail: &detail,
        };
        let hash = audit::record_hash(&fields, &attribution, &previous).expect("hash");
        conn.execute(
            "UPDATE audit_log SET detail_json = ?1, prev_hash = ?2, entry_hash = ?3 WHERE id = ?4",
            rusqlite::params![
                serde_json::to_string(&detail).unwrap(),
                previous,
                hash,
                row_id
            ],
        )
        .expect("rewrite row");
        previous = hash;
    }
    conn.execute(
        "UPDATE audit_chain SET head_hash = ?1 WHERE id = 1 AND head_seq = ?2",
        rusqlite::params![previous, head_seq],
    )
    .expect("rewrite head");
}

#[test]
fn a_rewritten_prefix_is_detected_even_after_new_rows_are_appended() {
    let dir = TempDir::new().expect("tempdir");
    let (path, mut store) = open(&dir);
    seed(&mut store, 3);
    let checkpoint_path = dir.path().join("audit.checkpoint");
    store
        .write_audit_checkpoint(&audit_key(), &checkpoint_path)
        .expect("checkpoint");

    rewrite_and_rehash(&path, 2, serde_json::json!({ "rewritten": true }));
    // Ordinary use appends after the rewrite.
    store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "after rewrite"),
            "test",
        )
        .expect("append");

    let report = store
        .verify_audit(Some(&checkpoint_path), Some(&audit_key()))
        .expect("verify");
    assert!(!report.ok, "rewritten prefix accepted: {report:?}");
    assert_eq!(
        report.checkpoint,
        CheckpointState::Rewritten { checkpoint_seq: 3 }
    );
}

#[test]
fn a_missing_checkpoint_file_is_reported_as_evidence_loss() {
    let dir = TempDir::new().expect("tempdir");
    let (_path, mut store) = open(&dir);
    seed(&mut store, 2);
    let checkpoint_path = dir.path().join("audit.checkpoint");
    store
        .write_audit_checkpoint(&audit_key(), &checkpoint_path)
        .expect("checkpoint");
    std::fs::remove_file(&checkpoint_path).expect("remove checkpoint");

    let report = store
        .verify_audit(Some(&checkpoint_path), Some(&audit_key()))
        .expect("verify");
    assert!(!report.ok);
    assert!(report
        .problem
        .unwrap_or_default()
        .contains("checkpoint file is missing"));
}

#[test]
fn an_unauthenticated_checkpoint_is_never_reported_as_verified() {
    let dir = TempDir::new().expect("tempdir");
    let (_path, mut store) = open(&dir);
    seed(&mut store, 2);
    let checkpoint_path = dir.path().join("audit.checkpoint");
    store
        .write_audit_checkpoint(&audit_key(), &checkpoint_path)
        .expect("checkpoint");

    let report = store
        .verify_audit(Some(&checkpoint_path), None)
        .expect("verify");
    assert!(!report.ok);
    assert_eq!(report.checkpoint, CheckpointState::NotChecked);
}

#[test]
fn chain_verifies_and_detects_modification_and_deletion() {
    let dir = TempDir::new().expect("tempdir");
    let (path, mut store) = open(&dir);
    seed(&mut store, 3);

    let report = store.verify_audit(None, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.entries, 3);
    assert_eq!(report.checkpoint, CheckpointState::Missing);

    // Modify one record.
    {
        let conn = Connection::open(&path).expect("raw connection");
        conn.execute(
            "UPDATE audit_log SET detail_json = '{\"tampered\":true}' WHERE id = 2",
            [],
        )
        .expect("tamper");
    }
    let report = store.verify_audit(None, None).expect("verify");
    assert!(!report.ok);
    assert!(report.problem.as_deref().unwrap_or("").contains("modified"));

    // Restore the row content, then delete a middle record.
    {
        let conn = Connection::open(&path).expect("raw connection");
        conn.execute(
            "UPDATE audit_log SET detail_json = '{\"kind\":\"semantic\"}' WHERE id = 2",
            [],
        )
        .expect("tamper");
        conn.execute("DELETE FROM audit_log WHERE id = 2", [])
            .expect("delete");
    }
    let report = store.verify_audit(None, None).expect("verify");
    assert!(!report.ok);
    let problem = report.problem.unwrap_or_default();
    assert!(
        problem.contains("does not follow") || problem.contains("missing"),
        "{problem}"
    );
}

#[test]
fn checkpoint_detects_tail_truncation_and_forgery() {
    let dir = TempDir::new().expect("tempdir");
    let (path, mut store) = open(&dir);
    seed(&mut store, 4);
    let checkpoint_path = dir.path().join("audit.checkpoint");
    let checkpoint = store
        .write_audit_checkpoint(&audit_key(), &checkpoint_path)
        .expect("checkpoint");
    assert_eq!(checkpoint.seq, 4);

    let verified = store
        .verify_audit(Some(&checkpoint_path), Some(&audit_key()))
        .expect("verify");
    assert!(verified.ok, "{verified:?}");
    assert_eq!(verified.checkpoint, CheckpointState::Verified { seq: 4 });

    // Remove the tail: the hash chain alone cannot see it, the checkpoint can.
    {
        let conn = Connection::open(&path).expect("raw connection");
        conn.execute("DELETE FROM audit_log WHERE id = 4", [])
            .expect("truncate");
        conn.execute("UPDATE audit_chain SET head_seq = 3", [])
            .expect("move head");
    }
    let truncated = store
        .verify_audit(Some(&checkpoint_path), Some(&audit_key()))
        .expect("verify");
    assert!(!truncated.ok);
    assert_eq!(
        truncated.checkpoint,
        CheckpointState::Truncated {
            checkpoint_seq: 4,
            head_seq: 3
        }
    );

    // A forged checkpoint fails its MAC.
    let mut forged = audit::load_checkpoint(&checkpoint_path)
        .expect("read checkpoint")
        .expect("checkpoint");
    forged.head_hash = "f".repeat(64);
    std::fs::write(&checkpoint_path, serde_json::to_string(&forged).unwrap()).unwrap();
    let forged_report = store
        .verify_audit(Some(&checkpoint_path), Some(&audit_key()))
        .expect("verify");
    assert!(!forged_report.ok);
    assert_eq!(forged_report.checkpoint, CheckpointState::InvalidMac);

    // The right checkpoint with the wrong key is also rejected.
    std::fs::write(
        &checkpoint_path,
        serde_json::to_string(&checkpoint).unwrap(),
    )
    .unwrap();
    let wrong_key = store
        .verify_audit(Some(&checkpoint_path), Some(&[9u8; 32]))
        .expect("verify");
    assert_eq!(wrong_key.checkpoint, CheckpointState::InvalidMac);
}

#[test]
fn export_is_complete_jsonl() {
    let dir = TempDir::new().expect("tempdir");
    let (_path, mut store) = open(&dir);
    seed(&mut store, 5);
    let mut output = Vec::new();
    let count = store.export_audit(&mut output).expect("export");
    assert_eq!(count, 5);
    let text = String::from_utf8(output).expect("utf8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5);
    for line in lines {
        let value: serde_json::Value = serde_json::from_str(line).expect("json line");
        assert!(value["entry_hash"].is_string());
        assert!(value["prev_hash"].is_string());
    }
}

#[test]
fn concurrent_direct_appends_never_fork_the_chain() {
    let dir = TempDir::new().expect("tempdir");
    let (path, mut store) = open(&dir);
    seed(&mut store, 1);
    drop(store);

    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for worker in 0..4 {
        let path = path.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut store = Store::open(&path).expect("open worker");
            store.migrate().expect("migrate worker");
            barrier.wait();
            for index in 0..10 {
                // Contention may legitimately fail one append; it must roll
                // back, never leave a forked row.
                let _ = store.append_audit(
                    &format!("worker-{worker}"),
                    "test.concurrent_append",
                    "test",
                    None,
                    serde_json::json!({ "index": index }),
                );
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker");
    }

    let store = Store::open(&path).expect("reopen");
    let report = store.verify_audit(None, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert!(report.entries >= 2, "no append survived: {report:?}");
}

#[test]
fn concurrent_writers_keep_one_valid_chain() {
    let dir = TempDir::new().expect("tempdir");
    let (path, mut store) = open(&dir);
    seed(&mut store, 1);
    drop(store);

    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for worker in 0..4 {
        let path = path.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut store = Store::open(&path).expect("open worker");
            store.migrate().expect("migrate worker");
            barrier.wait();
            for index in 0..10 {
                store
                    .create_memory(
                        &NewMemory::new(
                            MemoryKind::Episodic,
                            format!("worker {worker} record {index}"),
                        ),
                        &format!("worker-{worker}"),
                    )
                    .expect("concurrent write");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker");
    }

    let store = Store::open(&path).expect("reopen");
    let report = store.verify_audit(None, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.entries, 41);
    assert_eq!(store.stats().expect("stats").memories_total, 41);
}
