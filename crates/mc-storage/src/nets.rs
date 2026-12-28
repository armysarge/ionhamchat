//! Nets this station ran, took part in or heard: one row each. What is known
//! of a net is one JSON value, the application's own (`mc-core` nets.rs).

use crate::{Result, Store};
use rusqlite::{params, OptionalExtension, Row};

/// The most ended nets kept, newest first.
const KEEP_CLOSED: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetRow {
    pub id: i64,
    pub opened_utc: String,
    /// None while it runs.
    pub closed_utc: Option<String>,
    pub data: String,
}

fn row(r: &Row<'_>) -> rusqlite::Result<NetRow> {
    Ok(NetRow { id: r.get(0)?, opened_utc: r.get(1)?, closed_utc: r.get(2)?, data: r.get(3)? })
}

impl Store {
    /// Write a net, new (`id` 0) or changed, and give its id. Ended nets
    /// beyond the newest are dropped.
    pub fn net_save(&mut self, n: &NetRow) -> Result<i64> {
        let id = if n.id == 0 {
            self.conn.execute(
                "INSERT INTO nets (opened_utc, closed_utc, data) VALUES (?1, ?2, ?3)",
                params![n.opened_utc, n.closed_utc, n.data],
            )?;
            self.conn.last_insert_rowid()
        } else {
            self.conn.execute(
                "UPDATE nets SET opened_utc = ?2, closed_utc = ?3, data = ?4 WHERE id = ?1",
                params![n.id, n.opened_utc, n.closed_utc, n.data],
            )?;
            n.id
        };
        if n.closed_utc.is_some() {
            self.conn.execute(
                "DELETE FROM nets WHERE closed_utc IS NOT NULL AND id NOT IN
                 (SELECT id FROM nets WHERE closed_utc IS NOT NULL ORDER BY opened_utc DESC, id DESC LIMIT ?1)",
                [KEEP_CLOSED],
            )?;
        }
        Ok(id)
    }

    pub fn net(&self, id: i64) -> Result<Option<NetRow>> {
        let q = "SELECT id, opened_utc, closed_utc, data FROM nets WHERE id = ?1";
        Ok(self.conn.query_row(q, [id], row).optional()?)
    }

    /// Every net kept, the latest first.
    pub fn nets(&self) -> Result<Vec<NetRow>> {
        let mut st =
            self.conn.prepare("SELECT id, opened_utc, closed_utc, data FROM nets ORDER BY opened_utc DESC, id DESC")?;
        let rows = st.query_map([], row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn net_delete(&mut self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM nets WHERE id = ?1", [id])? > 0)
    }
}
