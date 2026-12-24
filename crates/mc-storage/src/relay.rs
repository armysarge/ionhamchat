//! Messages passed on by another station (relay/1): one row per message a
//! station sent through a relay, carries for others, or received that way.
//! The text is in `sealed` only while it is still needed; the callsigns,
//! times and outcome stay as the operator's record.

use crate::{now_utc, OutState, Result, Store, Stored};
use rusqlite::{params, OptionalExtension, Row};

/// This station's part in a relayed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayRole {
    Origin,
    Relay,
    Destination,
}

impl RelayRole {
    pub fn as_str(self) -> &'static str {
        match self {
            RelayRole::Origin => "origin",
            RelayRole::Relay => "relay",
            RelayRole::Destination => "destination",
        }
    }
}

/// Where a relayed message stands at this station.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayState {
    /// A relay's operator has not decided yet.
    Review,
    /// Waiting for a link with the next station.
    Waiting,
    /// The next station has it.
    Handed,
    Delivered,
    Refused,
    Expired,
    /// The origin took it back before a relay had it.
    Cancelled,
}

impl RelayState {
    pub fn as_str(self) -> &'static str {
        match self {
            RelayState::Review => "review",
            RelayState::Waiting => "waiting",
            RelayState::Handed => "handed",
            RelayState::Delivered => "delivered",
            RelayState::Refused => "refused",
            RelayState::Expired => "expired",
            RelayState::Cancelled => "cancelled",
        }
    }
    fn parse(s: &str) -> RelayState {
        use RelayState::*;
        [Review, Waiting, Handed, Delivered, Refused, Cancelled]
            .into_iter()
            .find(|x| x.as_str() == s)
            .unwrap_or(Expired)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayRow {
    pub origin: String,
    pub wire_id: [u8; 16],
    pub role: RelayRole,
    pub destination: String,
    /// The station it came from, and the one it goes to next.
    pub prev: Option<String>,
    pub next: Option<String>,
    /// The bytes as sealed by the origin; `None` once no longer needed.
    pub sealed: Option<Vec<u8>>,
    /// SHA-256 of `sealed`, kept so that a repeat is recognised.
    pub digest: [u8; 32],
    pub state: RelayState,
    /// The last answer from the next station, or why it ended.
    pub detail: Option<String>,
    pub written_utc: String,
    pub created_utc: String,
    pub expires_utc: String,
    /// What became of it, as told or as this station tells it.
    pub status: Option<Vec<u8>>,
    /// The status still has to go back: to `prev`, and from the destination
    /// also to the origin itself, whichever link comes.
    pub status_due: bool,
}

const COLUMNS: &str = "origin, wire_id, role, destination, prev, next, sealed, digest, state, detail, written_utc, \
                       created_utc, expires_utc, status, status_due";

/// `status_due`: who is still to be told.
const TO_PREV: u8 = 1;
const TO_ORIGIN: u8 = 2;

fn row(r: &Row<'_>) -> rusqlite::Result<RelayRow> {
    let role: String = r.get(2)?;
    let state: String = r.get(8)?;
    Ok(RelayRow {
        origin: r.get(0)?,
        wire_id: r.get(1)?,
        role: match role.as_str() {
            "origin" => RelayRole::Origin,
            "relay" => RelayRole::Relay,
            _ => RelayRole::Destination,
        },
        destination: r.get(3)?,
        prev: r.get(4)?,
        next: r.get(5)?,
        sealed: r.get(6)?,
        digest: r.get(7)?,
        state: RelayState::parse(&state),
        detail: r.get(9)?,
        written_utc: r.get(10)?,
        created_utc: r.get(11)?,
        expires_utc: r.get(12)?,
        status: r.get(13)?,
        status_due: r.get::<_, u8>(14)? != 0,
    })
}

fn insert(tx: &rusqlite::Connection, i: &RelayRow) -> rusqlite::Result<usize> {
    tx.execute(
        &format!("INSERT INTO relay_items ({COLUMNS}, updated_utc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)"),
        params![
            i.origin,
            &i.wire_id[..],
            i.role.as_str(),
            i.destination,
            i.prev,
            i.next,
            i.sealed,
            &i.digest[..],
            i.state.as_str(),
            i.detail,
            i.written_utc,
            i.created_utc,
            i.expires_utc,
            i.status,
            match (i.status_due, i.role) {
                (false, _) => 0,
                (true, RelayRole::Destination) if i.prev.as_ref() != Some(&i.origin) => TO_PREV | TO_ORIGIN,
                (true, _) => TO_PREV,
            },
            now_utc()
        ],
    )
}

/// The operator's own messages that ran out of time (destination and id), and
/// whether anything else changed.
pub type Expired = (Vec<(String, [u8; 16])>, bool);

impl Store {
    /// Our own message, to go through `via`: the chat row and what the relay gets.
    pub fn relay_send(&mut self, i: &RelayRow, body: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO messages (wire_id, peer, direction, body, created_utc, state, relay_via)
             VALUES (?1, ?2, 'out', ?3, ?4, 'relay_waiting', ?5)",
            params![&i.wire_id[..], i.destination, body, now_utc(), i.next],
        )?;
        insert(&tx, i)?;
        tx.commit()?;
        Ok(())
    }

    /// A message to pass on for another station.
    pub fn relay_carry(&mut self, i: &RelayRow) -> Result<()> {
        insert(&self.conn, i)?;
        Ok(())
    }

    /// A message for us that came through `i.prev`: a chat row from its
    /// origin, unless a direct copy is already there, and the status owed.
    pub fn relay_deliver(&mut self, i: &RelayRow, body: &str, signature: Option<&str>) -> Result<Stored> {
        let tx = self.conn.transaction()?;
        insert(&tx, i)?;
        let fresh = tx.execute(
            "INSERT OR IGNORE INTO dedup (peer, kind, wire_id, first_utc) VALUES (?1, 'chat', ?2, ?3)",
            params![i.origin, &i.wire_id[..], i.created_utc],
        )?;
        if fresh > 0 {
            tx.execute(
                "INSERT INTO messages (wire_id, peer, direction, body, created_utc, received_utc, state, relay_via,
                                       relay_signature, relay_written_utc)
                 VALUES (?1, ?2, 'in', ?3, ?4, ?4, 'received', ?5, ?6, ?7)",
                params![&i.wire_id[..], i.origin, body, i.created_utc, i.prev, signature, i.written_utc],
            )?;
        }
        tx.commit()?;
        Ok(if fresh > 0 { Stored::New } else { Stored::Duplicate })
    }

    pub fn relay_item(&self, origin: &str, id: &[u8; 16]) -> Result<Option<RelayRow>> {
        let q = format!("SELECT {COLUMNS} FROM relay_items WHERE origin = ?1 AND wire_id = ?2");
        Ok(self.conn.query_row(&q, params![origin, &id[..]], row).optional()?)
    }

    fn relay_rows(&self, filter: &str, p: impl rusqlite::Params) -> Result<Vec<RelayRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLUMNS} FROM relay_items WHERE {filter}"))?;
        let rows = st.query_map(p, row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// What waits for a link with `next`, oldest first.
    pub fn relay_waiting_for(&self, next: &str, now: &str) -> Result<Vec<RelayRow>> {
        self.relay_rows(
            "next = ?1 AND state = 'waiting' AND sealed IS NOT NULL AND expires_utc > ?2 ORDER BY rowid",
            params![next, now],
        )
    }

    /// Statuses owed to `peer`: for what it handed us, or wrote itself.
    pub fn relay_statuses_for(&self, peer: &str) -> Result<Vec<RelayRow>> {
        self.relay_rows(
            "(status_due & 1 AND prev = ?1) OR (status_due & 2 AND origin = ?1) ORDER BY rowid",
            params![peer],
        )
    }

    /// The row a status from `from` is about: one we handed to it, or our own
    /// message to it.
    pub fn relay_status_target(&self, id: &[u8; 16], from: &str) -> Result<Option<RelayRow>> {
        Ok(self
            .relay_rows(
                "wire_id = ?1 AND role != 'destination' AND (next = ?2 OR (role = 'origin' AND destination = ?2))",
                params![&id[..], from],
            )?
            .pop())
    }

    /// What this station carries or carried for others, newest first.
    pub fn relay_carried(&self, limit: u32) -> Result<Vec<RelayRow>> {
        self.relay_rows("role = 'relay' ORDER BY rowid DESC LIMIT ?1", params![limit])
    }

    /// How many messages are held for others: in all, and from `origin`.
    pub fn relay_held(&self, origin: &str) -> Result<(u32, u32)> {
        Ok(self.conn.query_row(
            "SELECT count(*), coalesce(sum(origin = ?1), 0) FROM relay_items
             WHERE role = 'relay' AND state IN ('review', 'waiting')",
            params![origin],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// Move a message on. Its text goes unless it still waits here.
    pub fn relay_set_state(&mut self, origin: &str, id: &[u8; 16], st: RelayState, detail: Option<&str>) -> Result<()> {
        let keep = matches!(st, RelayState::Review | RelayState::Waiting);
        self.conn.execute(
            "UPDATE relay_items SET state = ?1, detail = ?2, updated_utc = ?3,
                    sealed = CASE WHEN ?4 THEN sealed ELSE NULL END
             WHERE origin = ?5 AND wire_id = ?6",
            params![st.as_str(), detail, now_utc(), keep, origin, &id[..]],
        )?;
        Ok(())
    }

    /// Keep what became of a message; `due` when it has to go back to `prev`.
    pub fn relay_set_status(&mut self, origin: &str, id: &[u8; 16], status: &[u8], due: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE relay_items SET status = ?1, status_due = ?2, updated_utc = ?3 WHERE origin = ?4 AND wire_id = ?5",
            params![status, if due { TO_PREV } else { 0 }, now_utc(), origin, &id[..]],
        )?;
        Ok(())
    }

    /// `to` has the status now.
    pub fn relay_status_sent(&mut self, origin: &str, id: &[u8; 16], to: &str) -> Result<()> {
        let told = if to == origin { TO_PREV | TO_ORIGIN } else { TO_PREV };
        self.conn.execute(
            "UPDATE relay_items SET status_due = status_due & ~?1 WHERE origin = ?2 AND wire_id = ?3",
            params![told, origin, &id[..]],
        )?;
        Ok(())
    }

    /// Our own relayed message's chat row: its state, and what is known of it.
    pub fn relay_mark_message(
        &mut self,
        peer: &str,
        id: &[u8; 16],
        st: OutState,
        detail: Option<&str>,
        signature: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET state = ?1, relay_detail = ?2, relay_signature = COALESCE(?3, relay_signature)
             WHERE peer = ?4 AND direction = 'out' AND wire_id = ?5 AND state != 'delivered'",
            params![st.as_str(), detail, signature, peer, &id[..]],
        )?;
        Ok(())
    }

    /// End what has run out by `now`. Returns our own messages it changed, as
    /// (peer, id), and whether anything changed at all.
    pub fn relay_expire(&mut self, now: &str) -> Result<Expired> {
        let tx = self.conn.transaction()?;
        let ours = {
            let mut st = tx.prepare(
                "SELECT destination, wire_id, state FROM relay_items
                 WHERE role = 'origin' AND state IN ('waiting', 'handed') AND expires_utc <= ?1",
            )?;
            let rows = st.query_map(params![now], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, [u8; 16]>(1)?, r.get::<_, String>(2)?))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for (peer, id, state) in &ours {
            // Never taken: certainly not sent. Taken: it may have arrived.
            let (to, detail) = if state == "waiting" { ("failed", "expired") } else { ("uncertain", "noReceipt") };
            tx.execute(
                "UPDATE messages SET state = ?1, relay_detail = ?2 WHERE peer = ?3 AND direction = 'out' AND wire_id = ?4
                 AND state IN ('relay_waiting', 'with_relay', 'queued', 'uncertain')",
                params![to, detail, peer, &id[..]],
            )?;
        }
        // A relay keeps a message it has handed on, for the status that may
        // still come back; everything else ends.
        let ended = tx.execute(
            "UPDATE relay_items SET state = 'expired', sealed = NULL, updated_utc = ?1
             WHERE expires_utc <= ?1 AND (state IN ('review', 'waiting') OR (role = 'origin' AND state = 'handed'))",
            params![now],
        )?;
        tx.commit()?;
        Ok((ours.into_iter().map(|(p, id, _)| (p, id)).collect(), ended > 0))
    }

    /// Statuses that have waited past `cutoff` are given up, and records
    /// from before `purge` are removed.
    pub fn relay_tidy(&mut self, cutoff: &str, purge: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE relay_items SET status_due = 0 WHERE status_due != 0 AND updated_utc <= ?1",
            params![cutoff],
        )?;
        self.conn.execute(
            "DELETE FROM relay_items WHERE updated_utc < ?1 AND state NOT IN ('review', 'waiting')",
            params![purge],
        )?;
        Ok(())
    }

    /// A link with `peer` is up: what still waits for a relay goes to it
    /// directly instead. [`Store::mark_in_flight_uncertain`] undoes it for what did
    /// not get through.
    pub fn relay_go_direct(&mut self, peer: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE messages SET state = 'queued' WHERE peer = ?1 AND direction = 'out' AND state = 'relay_waiting'",
            params![peer],
        )?)
    }

    pub fn is_favourite(&self, callsign: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT favourite FROM contacts WHERE callsign = ?1", params![callsign], |r| r.get::<_, bool>(0))
            .optional()?
            .unwrap_or(false))
    }
}
