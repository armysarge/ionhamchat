//! docs/02 §6: migrations take a backup first, run one transaction each, and a
//! failure leaves the original database recoverable at its old version.

use mc_storage::{Migration, StorageError, Store, MIGRATIONS};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

const ID: [u8; 16] = [7; 16];

fn version(path: &Path) -> i64 {
    Connection::open(path).unwrap().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap()
}

fn has_table(path: &Path, name: &str) -> bool {
    let n: i64 = Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1", [name], |r| r.get(0))
        .unwrap();
    n == 1
}

/// A version-1 database holding one incoming chat.
fn v1_db(dir: &Path) -> PathBuf {
    let path = dir.join("station.db");
    let mut s = Store::open_with_migrations(&path, &MIGRATIONS[..1]).unwrap();
    s.store_incoming_chat("ZS6ABC", &ID, "hello", 1).unwrap();
    drop(s);
    assert_eq!(version(&path), 1);
    path
}

/// Read from the file itself: `Store::messages` needs the latest schema, and
/// some of these databases are kept at an older one.
fn chat_survives(path: &Path) {
    let conn = Connection::open(path).unwrap();
    let mut q = conn.prepare("SELECT body FROM messages WHERE peer = 'ZS6ABC'").unwrap();
    let bodies: Vec<String> = q.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(bodies, ["hello"]);
}

fn backups(dir: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(dir.join("backups")) {
        Ok(rd) => rd.map(|e| e.unwrap().path()).collect(),
        Err(_) => Vec::new(),
    }
}

#[test]
fn fresh_database_is_at_latest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    drop(s);
    assert!(has_table(&path, "station_profiles"));
    assert!(has_table(&path, "settings"));
    assert!(backups(dir.path()).is_empty(), "a new database needs no backup");
}

#[test]
fn v1_database_upgrades_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = v1_db(dir.path());
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    assert_eq!(s.messages("ZS6ABC").unwrap()[0].body, "hello");
    drop(s);
    chat_survives(&path);

    let b = backups(dir.path());
    assert_eq!(b.len(), 1, "{b:?}");
    let name = b[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("station-v1-") && name.ends_with("Z.db"), "{name}");
    assert_eq!(version(&b[0]), 1);
    drop(Store::open_with_migrations(&b[0], &MIGRATIONS[..1]).unwrap());
    chat_survives(&b[0]);
}

#[test]
fn failed_migration_leaves_original_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let path = v1_db(dir.path());
    let broken = [MIGRATIONS[0], Migration { to: 2, sql: "CREATE TABLE t(a); SELECT no_such_fn();" }];
    match Store::open_with_migrations(&path, &broken) {
        Err(e @ StorageError::Migration { from: 1, to: 2, backup: Some(_), .. }) => {
            let msg = e.to_string();
            assert!(
                msg.contains("the database was left at version 1; a copy taken before the upgrade is at "),
                "{msg}"
            );
        }
        Err(e) => panic!("expected Migration error, got {e}"),
        Ok(_) => panic!("broken migration succeeded"),
    }
    assert_eq!(version(&path), 1);
    assert!(!has_table(&path, "t"), "the failed migration's changes were rolled back");
    drop(Store::open_with_migrations(&path, &MIGRATIONS[..1]).unwrap());
    chat_survives(&path);
}

#[test]
fn backup_failure_blocks_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = v1_db(dir.path());
    std::fs::write(dir.path().join("backups"), "not a directory").unwrap();
    match Store::open(&path) {
        Err(StorageError::Backup { .. }) => {}
        Err(e) => panic!("expected Backup error, got {e}"),
        Ok(_) => panic!("migrated without a backup"),
    }
    assert_eq!(version(&path), 1);
    assert!(!has_table(&path, "station_profiles"));
}

#[test]
fn newer_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
    assert!(matches!(Store::open(&path), Err(StorageError::TooNew(99))));
}

fn profile_row(id: &str) -> mc_storage::ProfileRow {
    mc_storage::ProfileRow {
        id: id.into(),
        callsign: "ZS6ABC".into(),
        name: None,
        grid: None,
        modem_kind: "simulator".into(),
        host: None,
        control_port: None,
        data_port: None,
        broadcast_port: None,
        telemetry_url: None,
        lab: false,
        receive_only: false,
        qth: None,
        rig: None,
        power: None,
        antenna: None,
        email: None,
        about: None,
        ui_port: None,
        rigctld_port: None,
    }
}

#[test]
fn v3_profile_survives_migration_4_with_station_info_absent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.db");
    {
        let conn = Connection::open(&path).unwrap();
        for m in &MIGRATIONS[..3] {
            conn.execute_batch(m.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.execute(
            "INSERT INTO station_profiles (id, callsign, modem_kind, lab, created_utc, updated_utc)
             VALUES ('p3', 'ZS6ABC', 'simulator', 0, '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&path).unwrap();
    let rows = s.profiles().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].callsign, "ZS6ABC");
    assert_eq!(
        (&rows[0].qth, &rows[0].rig, &rows[0].power, &rows[0].antenna, &rows[0].email, &rows[0].about),
        (&None, &None, &None, &None, &None, &None)
    );
}

#[test]
fn deleting_a_profile_deletes_its_macros() {
    let mut s = Store::open_in_memory().unwrap();
    s.save_profile(&profile_row("p1")).unwrap();
    s.save_profile(&profile_row("p2")).unwrap();
    for (id, profile) in [("m1", "p1"), ("m2", "p1"), ("m3", "p2")] {
        s.save_macro(&mc_storage::MacroRow {
            id: id.into(),
            profile_id: profile.into(),
            name: id.into(),
            body: "b".into(),
            sort: 0,
            quick: false,
        })
        .unwrap();
    }
    assert!(s.delete_profile("p1").unwrap());
    assert!(s.macros("p1").unwrap().is_empty(), "the deleted profile's macros went with it");
    assert_eq!(s.macros("p2").unwrap().len(), 1, "another profile's macros stay");
}

#[test]
fn migration_7_adds_source_columns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    {
        let s = Store::open_with_migrations(&path, &MIGRATIONS[..6]).unwrap();
        drop(s);
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO qso_records (id, peer, start_utc, rst_rcvd, name, state)
                 VALUES ('q6', 'ZS6ABC', '2026-11-01T00:00:00Z', '59', 'Pat', 'draft')",
                [],
            )
            .unwrap();
    }
    assert_eq!(version(&path), 6);
    let s = Store::open(&path).unwrap();
    assert!(version(&path) >= 7);
    let cols: Vec<String> = {
        let conn = Connection::open(&path).unwrap();
        let mut st = conn.prepare("SELECT name FROM pragma_table_info('qso_records')").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    for c in ["rst_rcvd_source", "name_source", "qth_source"] {
        assert!(cols.iter().any(|n| n == c), "no {c} in {cols:?}");
    }
    // A record from before keeps its values, with no source.
    let q = &s.qsos(10).unwrap()[0];
    assert_eq!((q.rst_rcvd.as_deref(), q.name.as_deref()), (Some("59"), Some("Pat")));
    assert_eq!((&q.rst_rcvd_source, &q.name_source, &q.qth_source), (&None, &None, &None));
}

#[test]
fn migration_8_defaults_quick_off() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    {
        let s = Store::open_with_migrations(&path, &MIGRATIONS[..7]).unwrap();
        drop(s);
        Connection::open(&path)
            .unwrap()
            .execute("INSERT INTO macros (id, profile_id, name, body, sort) VALUES ('m1', 'p1', 'TU', 'TU 73', 0)", [])
            .unwrap();
    }
    assert_eq!(version(&path), 7);
    let mut s = Store::open(&path).unwrap();
    assert!(version(&path) >= 8);
    let m = s.macros("p1").unwrap().remove(0);
    assert_eq!((m.name.as_str(), m.quick), ("TU", false), "a macro from before is not quick");
    s.save_macro(&mc_storage::MacroRow { quick: true, ..m }).unwrap();
    assert!(s.macros("p1").unwrap()[0].quick);
}

/// M4 C5: migration 9 extends M0's transfers table; an old row keeps its
/// values and reads with wire size = size and a creation time.
#[test]
fn migration_9_adds_transfers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    {
        let _s = Store::open_with_migrations(&path, &MIGRATIONS[..8]).unwrap();
    }
    {
        // An M0-era row, as M0's engine wrote it.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute(
            "INSERT INTO transfers (wire_id, peer, direction, offered_name, size, sha256, state, updated_utc)
             VALUES (?1, 'ZS6PEER', 'out', 'old.txt', 42, 'ab', 'delivered', '2026-01-01T00:00:00Z')",
            rusqlite::params![&ID[..]],
        )
        .unwrap();
    }
    assert_eq!(version(&path), 8);
    let s = Store::open(&path).unwrap();
    assert!(version(&path) >= 9);
    assert!(!backups(dir.path()).is_empty(), "a backup before upgrading");
    let r = s.transfer(mc_storage::Direction::Out, &ID).unwrap().expect("the old row");
    assert_eq!((r.original_name.as_str(), r.size, r.wire_size), ("old.txt", 42, 42));
    assert_eq!(r.state, mc_storage::TransferState::Complete, "M0's delivered is complete");
    assert_eq!(r.created_utc, r.updated_utc);
}

/// M5 §5.1: migration 10 gives station profiles a built-in modem's UI and
/// rigctld ports; existing rows keep NULL there.
#[test]
fn migration_10_adds_builtin_ports() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.db");
    {
        let _s = Store::open_with_migrations(&path, &MIGRATIONS[..9]).unwrap();
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute(
            "INSERT INTO station_profiles (id, callsign, modem_kind, lab, created_utc, updated_utc)
             VALUES ('p1', 'ZS6ABC', 'existing', 0, 't', 't')",
            [],
        )
        .unwrap();
    }
    assert_eq!(version(&path), 9);
    let s = Store::open(&path).unwrap();
    assert!(version(&path) >= 10);
    let r = s.profiles().unwrap().into_iter().find(|r| r.id == "p1").unwrap();
    assert_eq!((r.ui_port, r.rigctld_port), (None, None));
}

/// Station ID (8 Dec 2026): migration 12 lets a heard row say the station was
/// heard by its `DE <CALL>`. Rows already there are kept, with their ids and
/// values, and a kind nobody knows is still refused.
#[test]
fn migration_12_heard_takes_station_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let insert =
        "INSERT INTO heard_observations (callsign, observed_utc, kind) VALUES (?1, '2026-12-08T10:00:00.000Z', ?2)";
    {
        let _s = Store::open_with_migrations(&path, &MIGRATIONS[..11]).unwrap();
        let c = Connection::open(&path).unwrap();
        c.execute(
            "INSERT INTO heard_observations (id, callsign, observed_utc, kind, snr_db, freq_hz)
             VALUES (41, 'ZS1XYZ', '2026-12-08T09:00:00.000Z', 'cq', -3.5, 7105000)",
            [],
        )
        .unwrap();
        assert!(c.execute(insert, ["ZS6ABC", "id"]).is_err(), "version 11 refuses an ID row");
    }
    assert_eq!(version(&path), 11);
    drop(Store::open(&path).unwrap());
    assert!(version(&path) >= 12);
    let c = Connection::open(&path).unwrap();
    let kept: (i64, String, String, f64, i64) = c
        .query_row("SELECT id, callsign, kind, snr_db, freq_hz FROM heard_observations", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap();
    assert_eq!(kept, (41, "ZS1XYZ".to_string(), "cq".to_string(), -3.5, 7_105_000));
    c.execute(insert, ["ZS6ABC", "id"]).unwrap();
    assert!(c.execute(insert, ["ZS6ABC", "bogus"]).is_err(), "an unknown kind is still refused");
    let index: i64 = c
        .query_row("SELECT count(*) FROM sqlite_master WHERE type='index' AND name='heard_callsign_time'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(index, 1, "the callsign-and-time index is back");
}

/// Chat extras: version 13 adds the reactions table, and a version-12
/// database upgrades to it with its chat intact.
#[test]
fn migration_13_adds_reactions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let mut s = Store::open_with_migrations(&path, &MIGRATIONS[..12]).unwrap();
    s.store_incoming_chat("ZS6ABC", &ID, "hello", 1).unwrap();
    drop(s);
    assert_eq!(version(&path), 12);
    assert!(!has_table(&path, "reactions"));
    let s = Store::open_with_migrations(&path, &MIGRATIONS[..13]).unwrap();
    assert_eq!(s.schema_version().unwrap(), 13);
    chat_survives(&path);
    drop(s);
    assert!(has_table(&path, "reactions"));
}

/// Signed messages (12 Dec 2026): sessions and heard broadcasts gain a
/// signature result and its fingerprint; rows already there keep everything
/// and have neither.
#[test]
fn migration_14_adds_signature_columns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let at13 = MIGRATIONS.iter().position(|m| m.to == 13).unwrap() + 1;
    let mut s = Store::open_with_migrations(&path, &MIGRATIONS[..at13]).unwrap();
    s.begin_session(&mc_storage::SessionRow {
        id: "s1".into(),
        peer: "ZS6ABC".into(),
        generation: 1,
        direction: "in".into(),
        started_utc: "2026-12-12T10:00:00Z".into(),
        ended_utc: None,
        peer_app: None,
        outcome: None,
    })
    .unwrap();
    drop(s);
    assert_eq!(version(&path), 13);
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    let conn = Connection::open(&path).unwrap();
    let row: (String, Option<String>, Option<String>) = conn
        .query_row("SELECT peer, signature, signature_fp FROM sessions WHERE id = 's1'", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(row, ("ZS6ABC".into(), None, None));
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM pragma_table_info('broadcasts_heard') WHERE name IN ('signature', 'signature_fp')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
    s.set_session_signature("s1", "verified", Some("15f742d27d6487bb")).unwrap();
    let row: (Option<String>, Option<String>) = conn
        .query_row("SELECT signature, signature_fp FROM sessions WHERE id = 's1'", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(row, (Some("verified".into()), Some("15f742d27d6487bb".into())));
}

/// Relay (24 Dec 2026): messages already there keep everything and went
/// through nobody; the new table is empty.
#[test]
fn migration_15_adds_relay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let at14 = MIGRATIONS.iter().position(|m| m.to == 14).unwrap() + 1;
    drop(Store::open_with_migrations(&path, &MIGRATIONS[..at14]).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO messages (wire_id, peer, direction, body, created_utc, state)
         VALUES (?1, 'ZS6ABC', 'out', 'hello', '2026-12-01T10:00:00.000Z', 'queued')",
        [&[7u8; 16][..]],
    )
    .unwrap();
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    let m = s.message("ZS6ABC", &[7; 16]).unwrap().unwrap();
    assert_eq!((m.body.as_str(), m.state.as_str(), m.relay_via), ("hello", "queued", None));
    assert!(s.relay_carried(10).unwrap().is_empty());
}

/// A contact from before the modem was kept stays as it is, with none named.
#[test]
fn migration_16_adds_the_modem_of_a_qso() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let at15 = MIGRATIONS.iter().position(|m| m.to == 15).unwrap() + 1;
    drop(Store::open_with_migrations(&path, &MIGRATIONS[..at15]).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO qso_records (id, peer, start_utc, notes, state)
         VALUES ('q1', 'ZS6ABC', '2026-12-01T10:00:00.000Z', 'first', 'final')",
        [],
    )
    .unwrap();
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    let q = &s.qsos(10).unwrap()[0];
    assert_eq!((q.peer.as_str(), q.notes.as_deref(), q.modem.as_deref()), ("ZS6ABC", Some("first"), None));
}

/// Planned contacts (28 Dec 2026): what was there stays, with no plans yet.
#[test]
fn migration_17_adds_plans() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let at16 = MIGRATIONS.iter().position(|m| m.to == 16).unwrap() + 1;
    drop(Store::open_with_migrations(&path, &MIGRATIONS[..at16]).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO messages (wire_id, peer, direction, body, created_utc, state)
         VALUES (?1, 'ZS6ABC', 'out', 'hello', '2026-12-01T10:00:00.000Z', 'queued')",
        [&ID[..]],
    )
    .unwrap();
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    assert_eq!(s.message("ZS6ABC", &ID).unwrap().unwrap().body, "hello");
    assert!(s.plans_open().unwrap().is_empty() && s.plans_closed().unwrap().is_empty());
}

/// Nets (28 Dec 2026): the plans stay.
#[test]
fn migration_18_adds_nets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let at17 = MIGRATIONS.iter().position(|m| m.to == 17).unwrap() + 1;
    drop(Store::open_with_migrations(&path, &MIGRATIONS[..at17]).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO plans (peer, wire_id, state, start_utc, repeat, i_call, freq_hz, mode, modem, created_utc, updated_utc)
         VALUES ('ZS6ABC', ?1, 'own', '2027-01-03T06:30:00.000Z', 'never', 1, 7105000, 'USB', '', '', '')",
        [&ID[..]],
    )
    .unwrap();
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    assert_eq!(s.plans_open().unwrap()[0].kind, "contact");
    assert!(s.nets().unwrap().is_empty());
}

/// A contact from before its station was kept stays as it is, and is not sent
/// anywhere yet.
#[test]
fn migration_19_adds_whose_a_qso_was_and_what_was_sent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("station.db");
    let at18 = MIGRATIONS.iter().position(|m| m.to == 18).unwrap() + 1;
    drop(Store::open_with_migrations(&path, &MIGRATIONS[..at18]).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO qso_records (id, peer, start_utc, modem, state)
             VALUES ('q1', 'ZS6ABC', '2026-12-01T10:00:00.000Z', 'XARA HF', 'final')",
            [],
        )
        .unwrap();
    let mut s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), MIGRATIONS.last().unwrap().to);
    let q = s.qso_by_id("q1").unwrap();
    assert_eq!((q.modem.as_deref(), &q.my_call, &q.my_grid, &q.log_sent), (Some("XARA HF"), &None, &None, &None));
    assert_eq!(s.set_qso_log_sent("q1", "[]").unwrap().log_sent.as_deref(), Some("[]"));
}
