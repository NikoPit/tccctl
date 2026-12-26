use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

pub enum Change {
    Allow(Vec<u8>),
    Deny(Vec<u8>),
    Reset,
}

pub struct Entry {
    pub app: String,
    pub service: String,
    pub decision: String,
}

fn open(path: &Path, mode: OpenFlags) -> Result<Connection> {
    // Never create a database or change tccd's journal mode.
    let db = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW).context(
        "cannot open the existing TCC database, check file access and macOS privacy permissions",
    )?;
    db.busy_timeout(Duration::from_secs(3))?;
    if mode.contains(OpenFlags::SQLITE_OPEN_READ_WRITE) {
        ensure!(
            !db.is_readonly(rusqlite::MAIN_DB)?,
            "TCC database is read-only"
        );
    }
    Ok(db)
}

// TCC uses client_type 0 for bundle IDs and the literal 'UNUSED' for a
// decision without an indirect target. Path clients and target pairs are separate.
pub fn list(path: &Path, app: Option<&str>) -> Result<Vec<Entry>> {
    let db = open(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut query = db
        .prepare(
            "SELECT client, service, auth_value FROM access
         WHERE client_type = 0 AND indirect_object_identifier = 'UNUSED'
           AND (?1 IS NULL OR client = ?1)
         ORDER BY client, service",
        )
        .context("unsupported TCC access table")?;
    let rows = query.query_map([app], |row| {
        let decision = match row.get::<_, i64>(2)? {
            0 => "deny".into(),
            1 => "undetermined".into(),
            2 => "allow".into(),
            3 => "limited".into(),
            other => format!("auth_value={other}"),
        };
        Ok(Entry {
            app: row.get(0)?,
            service: row.get(1)?,
            decision,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn validate_schema(db: &Connection) -> Result<()> {
    let mut query =
        db.prepare("SELECT name FROM pragma_table_info('access') WHERE pk > 0 ORDER BY pk")?;
    let key = query
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        key == [
            "service",
            "client",
            "client_type",
            "indirect_object_identifier"
        ],
        "unsupported TCC access table primary key"
    );
    db.prepare(
        "SELECT auth_value, auth_reason, auth_version, csreq, policy_id,
                indirect_object_identifier_type, flags, last_modified FROM access LIMIT 0",
    )
    .context("unsupported TCC access table columns (requires macOS 11 or newer)")?;
    Ok(())
}

/// Returns true only if a decision was inserted, changed, or deleted.
pub fn apply(path: &Path, service: &str, app: &str, change: Change) -> Result<bool> {
    let mut db = open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    validate_schema(&tx)?;

    // Only user consent (2) and user settings (3) may be edited. Check inside
    // the write transaction so a policy cannot be installed between operations.
    let protected: bool = tx.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM access
            WHERE service = ?1 AND client = ?2 AND client_type = 0
              AND indirect_object_identifier = 'UNUSED'
              AND (policy_id IS NOT NULL OR auth_reason NOT IN (2, 3))
        )",
        [service, app],
        |row| row.get(0),
    )?;
    ensure!(
        !protected,
        "refusing to change a managed or non-user decision"
    );

    let affected = match change {
        Change::Reset => tx.execute(
            "DELETE FROM access
             WHERE service = ?1 AND client = ?2 AND client_type = 0
               AND indirect_object_identifier = 'UNUSED'",
            [service, app],
        )?,
        Change::Allow(ref csreq) | Change::Deny(ref csreq) => {
            let value = if matches!(change, Change::Allow(_)) {
                2
            } else {
                0
            };
            tx.execute(
                "INSERT INTO access (
                    service, client, client_type, auth_value, auth_reason, auth_version,
                    csreq, indirect_object_identifier_type, indirect_object_identifier,
                    flags, last_modified
                 ) VALUES (?1, ?2, 0, ?3, 3, 1, ?4, 0, 'UNUSED', 0, unixepoch())
                 ON CONFLICT(service, client, client_type, indirect_object_identifier)
                 DO UPDATE SET
                    auth_value = excluded.auth_value,
                    auth_reason = excluded.auth_reason,
                    auth_version = excluded.auth_version,
                    csreq = excluded.csreq,
                    last_modified = excluded.last_modified
                 WHERE access.auth_value IS NOT excluded.auth_value
                    OR access.csreq IS NOT excluded.csreq",
                params![service, app, value, csreq],
            )?
        }
    };
    ensure!(affected <= 1, "expected at most one matching decision");
    tx.commit()?;
    Ok(affected == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const SERVICE: &str = "kTCCServiceCamera";
    const APP: &str = "org.example.App";

    fn fixture() -> (TempDir, std::path::PathBuf, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("TCC.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE access (
                service TEXT NOT NULL, client TEXT NOT NULL, client_type INTEGER NOT NULL,
                auth_value INTEGER NOT NULL, auth_reason INTEGER NOT NULL, auth_version INTEGER NOT NULL,
                csreq BLOB, policy_id INTEGER, indirect_object_identifier_type INTEGER,
                indirect_object_identifier TEXT NOT NULL DEFAULT 'UNUSED',
                indirect_object_code_identity BLOB, flags INTEGER, last_modified INTEGER NOT NULL,
                pid INTEGER, boot_uuid TEXT NOT NULL DEFAULT 'UNUSED',
                last_reminded INTEGER NOT NULL DEFAULT (unixepoch()),
                PRIMARY KEY (service, client, client_type, indirect_object_identifier)
            )",
        ).unwrap();
        (dir, path, db)
    }

    #[test]
    fn decisions_are_idempotent_and_preserve_unrelated_columns() {
        let (_dir, path, db) = fixture();
        let change = |change| apply(&path, SERVICE, APP, change).unwrap();
        assert!(!change(Change::Reset));
        assert!(change(Change::Allow(vec![1, 2])));
        assert_eq!(list(&path, Some(APP)).unwrap()[0].decision, "allow");
        db.execute(
            "UPDATE access SET flags = 5, pid = 44, last_modified = 1",
            [],
        )
        .unwrap();
        assert!(!change(Change::Allow(vec![1, 2])));
        let timestamp: i64 = db
            .query_row("SELECT last_modified FROM access", [], |r| r.get(0))
            .unwrap();
        assert_eq!(timestamp, 1);
        assert!(change(Change::Deny(vec![1, 2])));
        assert!(change(Change::Deny(vec![3, 4])));
        assert_eq!(list(&path, None).unwrap()[0].decision, "deny");
        let matches: i64 = db
            .query_row(
                "SELECT count(*) FROM access WHERE auth_value = 0 AND csreq = x'0304'
             AND flags = 5 AND pid = 44 AND last_modified > 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(matches, 1);
        assert!(change(Change::Reset));
        assert!(list(&path, None).unwrap().is_empty());
        assert!(!change(Change::Reset));
    }

    #[test]
    fn matches_only_the_requested_app_service_and_target_type() {
        let (_dir, path, db) = fixture();
        db.execute_batch(
            "INSERT INTO access (service, client, client_type, indirect_object_identifier,
                                  auth_value, auth_reason, auth_version, last_modified)
             VALUES
                ('kTCCServiceCamera', 'org.example.App', 1, 'UNUSED', 0, 2, 1, 1),
                ('kTCCServiceCamera', 'org.example.App', 0, 'org.example.Target', 0, 2, 1, 1),
                ('kTCCServiceMicrophone', 'org.example.App', 0, 'UNUSED', 3, 2, 1, 1),
                ('kTCCServiceCamera', 'org.example.App2', 0, 'UNUSED', 7, 2, 1, 1)",
        )
        .unwrap();
        assert!(apply(&path, SERVICE, APP, Change::Allow(vec![1])).unwrap());
        assert_eq!(list(&path, Some(APP)).unwrap().len(), 2);
        assert!(apply(&path, SERVICE, APP, Change::Reset).unwrap());
        let rows = list(&path, None).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].service, "kTCCServiceMicrophone");
        assert_eq!(rows[0].decision, "limited");
        assert_eq!(rows[1].app, "org.example.App2");
        assert_eq!(rows[1].decision, "auth_value=7");
        let remaining: i64 = db
            .query_row(
                "SELECT count(*) FROM access WHERE last_modified = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 4);
    }

    #[test]
    fn refuses_policy_and_system_rows() {
        let (_dir, path, db) = fixture();
        apply(&path, SERVICE, APP, Change::Deny(vec![1])).unwrap();
        for (reason, policy) in [(2, Some(42)), (6, None), (4, None)] {
            db.execute(
                "UPDATE access SET auth_reason = ?1, policy_id = ?2",
                params![reason, policy],
            )
            .unwrap();
            for change in [Change::Reset, Change::Allow(vec![2]), Change::Deny(vec![2])] {
                let error = apply(&path, SERVICE, APP, change).unwrap_err();
                assert!(error.to_string().contains("managed"));
            }
            assert_eq!(list(&path, None).unwrap()[0].decision, "deny");
        }
    }

    #[test]
    fn refuses_incompatible_tables_and_does_not_create_missing_files() {
        let (dir, path, db) = fixture();
        let missing = dir.path().join("missing.db");
        assert!(list(&missing, None).is_err());
        assert!(apply(&missing, SERVICE, APP, Change::Reset).is_err());
        assert!(!missing.exists());

        db.execute_batch("ALTER TABLE access RENAME COLUMN auth_version TO legacy")
            .unwrap();
        assert!(apply(&path, SERVICE, APP, Change::Reset).is_err());
        db.execute_batch("DROP TABLE access; CREATE TABLE access (service TEXT, client TEXT)")
            .unwrap();
        assert!(apply(&path, SERVICE, APP, Change::Deny(vec![1])).is_err());
    }

    #[test]
    fn failed_writes_roll_back_without_changing_journal_mode() {
        let (_dir, path, db) = fixture();
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TRIGGER reject AFTER INSERT ON access BEGIN
                SELECT RAISE(FAIL, 'test failure');
             END",
        )
        .unwrap();
        let error = apply(&path, SERVICE, APP, Change::Allow(vec![1])).unwrap_err();
        assert!(error.to_string().contains("test failure"));
        assert!(list(&path, None).unwrap().is_empty());
        let mode: String = db
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }
}
