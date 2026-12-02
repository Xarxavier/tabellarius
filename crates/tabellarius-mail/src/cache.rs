//! Local mail cache (SQLite, `mail-cache.sqlite3` in the app's local data folder): folder sync
//! state, message headers and flags, the detector's result and capped raw bodies. Everything here
//! can be rebuilt from the servers; deleting the file only costs a full resync.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{MailError, MailResult};
use crate::model::FolderRole;
use crate::trust::normalize_address;

pub const CACHE_FILE: &str = "mail-cache.sqlite3";

/// Raw messages larger than this are not kept (fetched again when needed).
pub const MAX_RAW_BYTES: usize = 4 * 1024 * 1024;
/// Total raw bytes kept; the oldest bodies are dropped beyond it (headers and results stay).
pub const MAX_TOTAL_RAW_BYTES: i64 = 512 * 1024 * 1024;

/// 1: first versioned schema. 2: `trusted_senders` (per-account trusted From addresses) replaces
/// the per-message `messages.trusted` flag, which is migrated and no longer read.
const SCHEMA_VERSION: i32 = 2;

const SCHEMA: &str = "
create table if not exists folders (
    account_id text not null,
    role text not null,
    remote_id text not null,
    uid_validity integer,
    highest_modseq integer,
    delta_link text,
    primary key (account_id, role)
);
create table if not exists messages (
    id integer primary key autoincrement,
    account_id text not null,
    folder text not null,
    uid integer,
    remote_id text,
    message_id text,
    date integer not null,
    from_name text not null default '',
    from_email text not null default '',
    to_text text not null default '',
    cc_text text not null default '',
    subject text not null default '',
    size integer not null default 0,
    unread integer not null default 0,
    flagged integer not null default 0,
    -- Schema 1 only (per-message trust); migrated into trusted_senders, never read since.
    trusted integer not null default 0,
    local_only integer not null default 0,
    pending integer not null default 0,
    preview text not null default '',
    inspection text,
    draft_text text,
    raw blob,
    raw_size integer not null default 0
);
create index if not exists messages_list on messages (account_id, folder, date desc);
create unique index if not exists messages_uid on messages (account_id, folder, uid) where uid is not null;
create unique index if not exists messages_remote on messages (account_id, remote_id) where remote_id is not null;
create index if not exists messages_message_id on messages (account_id, message_id);
create table if not exists trusted_senders (
    account_id text not null,
    address text not null,
    added_at integer not null,
    primary key (account_id, address)
);
";

/// Sync state of one folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderState {
    pub remote_id: String,
    pub uid_validity: Option<u32>,
    pub highest_modseq: Option<u64>,
    pub delta_link: Option<String>,
}

/// Header data as received from a server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeaderRow {
    pub uid: Option<u32>,
    pub remote_id: Option<String>,
    pub message_id: Option<String>,
    /// Unix seconds.
    pub date: i64,
    pub from_name: String,
    pub from_email: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub size: u64,
    pub unread: bool,
    pub flagged: bool,
    pub preview: String,
}

/// A cached message as the engine reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedMessage {
    pub id: i64,
    pub account_id: String,
    pub folder: FolderRole,
    pub uid: Option<u32>,
    pub remote_id: Option<String>,
    pub message_id: Option<String>,
    pub date: i64,
    pub from_name: String,
    pub from_email: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub unread: bool,
    pub flagged: bool,
    pub local_only: bool,
    pub preview: String,
    /// JSON of `tabellarius_mail_security::Inspection`, once the body was scanned.
    pub inspection: Option<String>,
    pub draft_text: Option<String>,
    /// RFC822.SIZE from the server (0 when unknown, e.g. Graph).
    pub size: u64,
}

const MESSAGE_COLUMNS: &str = "id, account_id, folder, uid, remote_id, message_id, date, from_name, from_email, to_text, cc_text, subject, unread, flagged, local_only, preview, inspection, draft_text, size";

fn read_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<CachedMessage> {
    let folder: String = row.get(2)?;
    Ok(CachedMessage {
        id: row.get(0)?,
        account_id: row.get(1)?,
        folder: FolderRole::parse(&folder).unwrap_or(FolderRole::Inbox),
        uid: row.get(3)?,
        remote_id: row.get(4)?,
        message_id: row.get(5)?,
        date: row.get(6)?,
        from_name: row.get(7)?,
        from_email: row.get(8)?,
        to: row.get(9)?,
        cc: row.get(10)?,
        subject: row.get(11)?,
        unread: row.get(12)?,
        flagged: row.get(13)?,
        local_only: row.get(14)?,
        preview: row.get(15)?,
        inspection: row.get(16)?,
        draft_text: row.get(17)?,
        size: row.get::<_, i64>(18)?.max(0) as u64,
    })
}

/// A From address the user trusts for one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSender {
    pub account_id: String,
    /// Normalized ([`crate::trust::normalize_address`]).
    pub address: String,
    /// Unix seconds.
    pub added_at: i64,
}

/// Schema 1 -> 2: every message the user had marked trusted makes its sender trusted for its
/// account; the per-message flags are cleared.
fn migrate_trusted_flags(conn: &Connection) -> rusqlite::Result<()> {
    let has_flag: bool = conn.query_row(
        "select count(*) > 0 from pragma_table_info('messages') where name = 'trusted'",
        [],
        |r| r.get(0),
    )?;
    if !has_flag {
        return Ok(());
    }
    let flagged: Vec<(String, String)> = {
        let mut statement = conn
            .prepare("select distinct account_id, from_email from messages where trusted <> 0")?;
        statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let now = chrono::Utc::now().timestamp();
    for (account, from) in flagged {
        if let Some(address) = normalize_address(&from) {
            conn.execute(
                "insert or ignore into trusted_senders (account_id, address, added_at) values (?1, ?2, ?3)",
                params![account, address, now],
            )?;
        }
    }
    conn.execute("update messages set trusted = 0 where trusted <> 0", [])
        .map(drop)
}

pub struct Cache {
    conn: Mutex<Connection>,
}

impl Cache {
    pub fn open(dir: &Path) -> MailResult<Self> {
        std::fs::create_dir_all(dir).map_err(MailError::storage)?;
        Self::from_connection(Connection::open(dir.join(CACHE_FILE)).map_err(MailError::storage)?)
    }

    pub fn in_memory() -> MailResult<Self> {
        Self::from_connection(Connection::open_in_memory().map_err(MailError::storage)?)
    }

    fn from_connection(conn: Connection) -> MailResult<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(MailError::storage)?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(MailError::storage)?;
        // Deleted rows are overwritten, not left in free pages.
        conn.pragma_update(None, "secure_delete", "ON")
            .map_err(MailError::storage)?;
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(MailError::storage)?;
        if version > SCHEMA_VERSION {
            return Err(MailError::storage(
                "the mail cache was written by a newer version",
            ));
        }
        conn.execute_batch(SCHEMA).map_err(MailError::storage)?;
        if version < 2 {
            migrate_trusted_flags(&conn).map_err(MailError::storage)?;
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(MailError::storage)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> MailResult<T> {
        let conn = self.conn.lock().map_err(MailError::storage)?;
        f(&conn).map_err(MailError::storage)
    }

    // ---- folders ---------------------------------------------------------------------------

    pub fn folder_state(&self, account: &str, role: FolderRole) -> MailResult<Option<FolderState>> {
        self.with(|c| {
            c.query_row(
                "select remote_id, uid_validity, highest_modseq, delta_link from folders where account_id = ?1 and role = ?2",
                params![account, role.as_str()],
                |r| {
                    Ok(FolderState {
                        remote_id: r.get(0)?,
                        uid_validity: r.get(1)?,
                        highest_modseq: r.get::<_, Option<i64>>(2)?.map(|v| v as u64),
                        delta_link: r.get(3)?,
                    })
                },
            )
            .optional()
        })
    }

    pub fn set_folder_state(
        &self,
        account: &str,
        role: FolderRole,
        state: &FolderState,
    ) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "insert into folders (account_id, role, remote_id, uid_validity, highest_modseq, delta_link)
                 values (?1, ?2, ?3, ?4, ?5, ?6)
                 on conflict (account_id, role) do update set remote_id = excluded.remote_id,
                   uid_validity = excluded.uid_validity, highest_modseq = excluded.highest_modseq,
                   delta_link = excluded.delta_link",
                params![
                    account,
                    role.as_str(),
                    state.remote_id,
                    state.uid_validity,
                    state.highest_modseq.map(|v| v as i64),
                    state.delta_link
                ],
            )
            .map(drop)
        })
    }

    /// Forgets a folder's server copies (UIDVALIDITY changed). Local-only rows stay.
    pub fn clear_folder(&self, account: &str, role: FolderRole) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "delete from messages where account_id = ?1 and folder = ?2 and local_only = 0",
                params![account, role.as_str()],
            )
            .map(drop)
        })
    }

    // ---- headers ---------------------------------------------------------------------------

    /// Inserts or updates a server message. A pending local copy (moved or sent by this app,
    /// waiting for its server identity) with the same Message-ID is adopted, so its id stays.
    /// Returns the row id and whether it is new to the UI.
    pub fn upsert_header(
        &self,
        account: &str,
        role: FolderRole,
        h: &HeaderRow,
    ) -> MailResult<(i64, bool)> {
        self.with(|c| {
            let existing: Option<i64> = if let Some(uid) = h.uid {
                c.query_row(
                    "select id from messages where account_id = ?1 and folder = ?2 and uid = ?3",
                    params![account, role.as_str(), uid],
                    |r| r.get(0),
                )
                .optional()?
            } else if let Some(remote) = &h.remote_id {
                c.query_row(
                    "select id from messages where account_id = ?1 and remote_id = ?2",
                    params![account, remote],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                None
            };
            if let Some(id) = existing {
                c.execute(
                    "update messages set folder = ?2, unread = ?3, flagged = ?4, pending = 0 where id = ?1",
                    params![id, role.as_str(), h.unread, h.flagged],
                )?;
                return Ok((id, false));
            }
            let adopted: Option<i64> = match &h.message_id {
                Some(mid) => c
                    .query_row(
                        "select id from messages where account_id = ?1 and folder = ?2 and pending = 1 and message_id = ?3 limit 1",
                        params![account, role.as_str(), mid],
                        |r| r.get(0),
                    )
                    .optional()?,
                None => None,
            };
            if let Some(id) = adopted {
                c.execute(
                    "update messages set uid = ?2, remote_id = ?3, unread = ?4, flagged = ?5, pending = 0, local_only = 0 where id = ?1",
                    params![id, h.uid, h.remote_id, h.unread, h.flagged],
                )?;
                return Ok((id, false));
            }
            c.execute(
                "insert into messages (account_id, folder, uid, remote_id, message_id, date, from_name, from_email, to_text, cc_text, subject, size, unread, flagged, preview)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    account,
                    role.as_str(),
                    h.uid,
                    h.remote_id,
                    h.message_id,
                    h.date,
                    h.from_name,
                    h.from_email,
                    h.to,
                    h.cc,
                    h.subject,
                    h.size as i64,
                    h.unread,
                    h.flagged,
                    h.preview
                ],
            )?;
            Ok((c.last_insert_rowid(), true))
        })
    }

    /// Updates flags of a message known by UID; returns false when unknown.
    pub fn set_flags_by_uid(
        &self,
        account: &str,
        role: FolderRole,
        uid: u32,
        unread: bool,
        flagged: bool,
    ) -> MailResult<bool> {
        self.with(|c| {
            c.execute(
                "update messages set unread = ?4, flagged = ?5 where account_id = ?1 and folder = ?2 and uid = ?3",
                params![account, role.as_str(), uid, unread, flagged],
            )
            .map(|n| n > 0)
        })
    }

    pub fn uids(&self, account: &str, role: FolderRole) -> MailResult<Vec<u32>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "select uid from messages where account_id = ?1 and folder = ?2 and uid is not null",
            )?;
            stmt.query_map(params![account, role.as_str()], |r| r.get(0))?
                .collect()
        })
    }

    pub fn remove_uids(&self, account: &str, role: FolderRole, uids: &[u32]) -> MailResult<usize> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "delete from messages where account_id = ?1 and folder = ?2 and uid = ?3",
            )?;
            let mut n = 0;
            for uid in uids {
                n += stmt.execute(params![account, role.as_str(), uid])?;
            }
            Ok(n)
        })
    }

    pub fn remove_remote_ids(&self, account: &str, ids: &[String]) -> MailResult<usize> {
        self.with(|c| {
            let mut stmt =
                c.prepare("delete from messages where account_id = ?1 and remote_id = ?2")?;
            let mut n = 0;
            for id in ids {
                n += stmt.execute(params![account, id])?;
            }
            Ok(n)
        })
    }

    /// Pending copies older than a full folder sync that never matched a server message
    /// (no Message-ID to adopt them by) are dropped: the server copy is in the list already.
    pub fn drop_stale_pending(&self, account: &str, role: FolderRole) -> MailResult<usize> {
        self.with(|c| {
            c.execute(
                "delete from messages where account_id = ?1 and folder = ?2 and pending = 1 and local_only = 0",
                params![account, role.as_str()],
            )
        })
    }

    // ---- reads -----------------------------------------------------------------------------

    /// Every cached message, newest first.
    pub fn list(&self) -> MailResult<Vec<CachedMessage>> {
        self.with(|c| {
            let mut stmt = c.prepare(&format!(
                "select {MESSAGE_COLUMNS} from messages order by date desc"
            ))?;
            stmt.query_map([], read_message)?.collect()
        })
    }

    pub fn get(&self, id: i64) -> MailResult<Option<CachedMessage>> {
        self.with(|c| {
            c.query_row(
                &format!("select {MESSAGE_COLUMNS} from messages where id = ?1"),
                params![id],
                read_message,
            )
            .optional()
        })
    }

    pub fn get_many(&self, ids: &[i64]) -> MailResult<Vec<CachedMessage>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(m) = self.get(*id)? {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Inbox messages not scanned yet, newest first (the "scanning" stage).
    pub fn unscanned(
        &self,
        account: &str,
        role: FolderRole,
        limit: usize,
    ) -> MailResult<Vec<CachedMessage>> {
        self.with(|c| {
            let mut stmt = c.prepare(&format!(
                "select {MESSAGE_COLUMNS} from messages where account_id = ?1 and folder = ?2 and inspection is null and local_only = 0 and size <= ?3 order by date desc limit ?4"
            ))?;
            stmt.query_map(
                params![account, role.as_str(), MAX_RAW_BYTES as i64, limit as i64],
                read_message,
            )?
            .collect()
        })
    }

    pub fn raw(&self, id: i64) -> MailResult<Option<Vec<u8>>> {
        self.with(|c| {
            c.query_row("select raw from messages where id = ?1", params![id], |r| {
                r.get::<_, Option<Vec<u8>>>(0)
            })
            .optional()
            .map(Option::flatten)
        })
    }

    // ---- writes ----------------------------------------------------------------------------

    /// Stores the detector's result (and the raw message when small enough).
    pub fn store_body(
        &self,
        id: i64,
        raw: &[u8],
        inspection_json: &str,
        preview: &str,
    ) -> MailResult<()> {
        let keep = raw.len() <= MAX_RAW_BYTES;
        self.with(|c| {
            c.execute(
                "update messages set inspection = ?2, preview = ?3, raw = ?4, raw_size = ?5 where id = ?1",
                params![
                    id,
                    inspection_json,
                    preview,
                    keep.then_some(raw),
                    if keep { raw.len() as i64 } else { 0 }
                ],
            )?;
            // Size cap: drop the oldest raw bodies (results and headers stay).
            let total: i64 =
                c.query_row("select coalesce(sum(raw_size), 0) from messages", [], |r| r.get(0))?;
            if total > MAX_TOTAL_RAW_BYTES {
                let mut excess = total - MAX_TOTAL_RAW_BYTES;
                let mut stmt = c.prepare(
                    "select id, raw_size from messages where raw_size > 0 and local_only = 0 order by date asc",
                )?;
                let rows: Vec<(i64, i64)> = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                for (old, size) in rows {
                    if excess <= 0 {
                        break;
                    }
                    c.execute(
                        "update messages set raw = null, raw_size = 0 where id = ?1",
                        params![old],
                    )?;
                    excess -= size;
                }
            }
            Ok(())
        })
    }

    pub fn set_unread(&self, ids: &[i64], unread: bool) -> MailResult<()> {
        self.with(|c| {
            for id in ids {
                c.execute(
                    "update messages set unread = ?2 where id = ?1",
                    params![id, unread],
                )?;
            }
            Ok(())
        })
    }

    /// Records the server UID of a pending row (found by Message-ID).
    pub fn set_uid(&self, id: i64, uid: u32) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "update messages set uid = ?2, pending = 0 where id = ?1",
                params![id, uid],
            )
            .map(drop)
        })
    }

    pub fn set_flagged(&self, id: i64, flagged: bool) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "update messages set flagged = ?2 where id = ?1",
                params![id, flagged],
            )
            .map(drop)
        })
    }

    // ---- trusted senders ---------------------------------------------------------------------

    /// Every trusted sender, by account then address.
    pub fn trusted_senders(&self) -> MailResult<Vec<TrustedSender>> {
        self.with(|c| {
            let mut statement = c.prepare(
                "select account_id, address, added_at from trusted_senders order by account_id, address",
            )?;
            statement
                .query_map([], |r| {
                    Ok(TrustedSender {
                        account_id: r.get(0)?,
                        address: r.get(1)?,
                        added_at: r.get(2)?,
                    })
                })?
                .collect()
        })
    }

    /// Adds a normalized address; false when it was already trusted (its date is kept).
    pub fn trust_sender(&self, account: &str, address: &str, added_at: i64) -> MailResult<bool> {
        self.with(|c| {
            c.execute(
                "insert or ignore into trusted_senders (account_id, address, added_at) values (?1, ?2, ?3)",
                params![account, address, added_at],
            )
            .map(|n| n > 0)
        })
    }

    /// Removes a normalized address; false when it was not trusted.
    pub fn untrust_sender(&self, account: &str, address: &str) -> MailResult<bool> {
        self.with(|c| {
            c.execute(
                "delete from trusted_senders where account_id = ?1 and address = ?2",
                params![account, address],
            )
            .map(|n| n > 0)
        })
    }

    /// After a server move: the row moves with it and waits for its new server identity.
    pub fn mark_moved(
        &self,
        id: i64,
        target: FolderRole,
        new_remote_id: Option<&str>,
    ) -> MailResult<()> {
        self.with(|c| {
            match new_remote_id {
                // Graph returns the moved message's id: the row is complete.
                Some(remote) => c.execute(
                    "update messages set folder = ?2, uid = null, remote_id = ?3, pending = 0 where id = ?1",
                    params![id, target.as_str(), remote],
                ),
                None => c.execute(
                    "update messages set folder = ?2, uid = null, pending = 1 where id = ?1",
                    params![id, target.as_str()],
                ),
            }
            .map(drop)
        })
    }

    /// Moves a local-only row (drafts kept on this PC).
    pub fn move_local(&self, id: i64, target: FolderRole) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "update messages set folder = ?2 where id = ?1 and local_only = 1",
                params![id, target.as_str()],
            )
            .map(drop)
        })
    }

    pub fn delete(&self, ids: &[i64]) -> MailResult<()> {
        self.with(|c| {
            for id in ids {
                c.execute("delete from messages where id = ?1", params![id])?;
            }
            Ok(())
        })
    }

    pub fn delete_account(&self, account: &str) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "delete from messages where account_id = ?1",
                params![account],
            )?;
            c.execute(
                "delete from folders where account_id = ?1",
                params![account],
            )?;
            c.execute(
                "delete from trusted_senders where account_id = ?1",
                params![account],
            )?;
            // Remove the account's data from the WAL and free pages too, not only from the tables.
            c.execute_batch("pragma wal_checkpoint(TRUNCATE); vacuum;")
        })
    }

    /// Creates or updates a local draft (drafts are kept on this PC).
    #[allow(clippy::too_many_arguments)]
    pub fn save_local(
        &self,
        existing: Option<i64>,
        account: &str,
        role: FolderRole,
        date: i64,
        from: (&str, &str),
        to: &str,
        cc: &str,
        subject: &str,
        preview: &str,
        draft_text: Option<&str>,
        message_id: Option<&str>,
        pending: bool,
    ) -> MailResult<i64> {
        self.with(|c| {
            if let Some(id) = existing {
                let n = c.execute(
                    "update messages set date = ?2, to_text = ?3, cc_text = ?4, subject = ?5, preview = ?6, draft_text = ?7, inspection = null where id = ?1 and local_only = 1",
                    params![id, date, to, cc, subject, preview, draft_text],
                )?;
                if n > 0 {
                    return Ok(id);
                }
            }
            c.execute(
                "insert into messages (account_id, folder, message_id, date, from_name, from_email, to_text, cc_text, subject, unread, flagged, local_only, pending, preview, draft_text)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, ?10, ?11, ?12, ?13)",
                params![
                    account,
                    role.as_str(),
                    message_id,
                    date,
                    from.0,
                    from.1,
                    to,
                    cc,
                    subject,
                    !pending,
                    pending,
                    preview,
                    draft_text
                ],
            )?;
            Ok(c.last_insert_rowid())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(uid: u32, mid: &str) -> HeaderRow {
        HeaderRow {
            uid: Some(uid),
            message_id: Some(mid.into()),
            date: 1_700_000_000 + i64::from(uid),
            from_email: "sender@example.com".into(),
            subject: format!("Message {uid}"),
            unread: true,
            ..HeaderRow::default()
        }
    }

    #[test]
    fn upserts_by_uid_and_lists_newest_first() {
        let cache = Cache::in_memory().unwrap();
        let (a, new_a) = cache
            .upsert_header("acc", FolderRole::Inbox, &header(1, "<1@example.com>"))
            .unwrap();
        let (b, _) = cache
            .upsert_header("acc", FolderRole::Inbox, &header(2, "<2@example.com>"))
            .unwrap();
        assert!(new_a);
        let (again, new_again) = cache
            .upsert_header(
                "acc",
                FolderRole::Inbox,
                &HeaderRow {
                    unread: false,
                    ..header(1, "<1@example.com>")
                },
            )
            .unwrap();
        assert_eq!((again, new_again), (a, false));
        let list = cache.list().unwrap();
        assert_eq!(list.iter().map(|m| m.id).collect::<Vec<_>>(), vec![b, a]);
        assert!(!list[1].unread);
        assert_eq!(cache.uids("acc", FolderRole::Inbox).unwrap().len(), 2);
    }

    #[test]
    fn a_moved_message_keeps_its_id_when_the_server_copy_arrives() {
        let cache = Cache::in_memory().unwrap();
        let (id, _) = cache
            .upsert_header("acc", FolderRole::Inbox, &header(7, "<m@example.com>"))
            .unwrap();
        cache.mark_moved(id, FolderRole::Archive, None).unwrap();
        let (adopted, new) = cache
            .upsert_header("acc", FolderRole::Archive, &header(70, "<m@example.com>"))
            .unwrap();
        assert_eq!((adopted, new), (id, false));
        let m = cache.get(id).unwrap().unwrap();
        assert_eq!((m.folder, m.uid), (FolderRole::Archive, Some(70)));
    }

    #[test]
    fn uid_validity_reset_keeps_local_drafts() {
        let cache = Cache::in_memory().unwrap();
        cache
            .upsert_header("acc", FolderRole::Drafts, &header(1, "<1@example.com>"))
            .unwrap();
        let local = cache
            .save_local(
                None,
                "acc",
                FolderRole::Drafts,
                1,
                ("You", "you@example.com"),
                "",
                "",
                "Draft",
                "",
                Some("text"),
                None,
                false,
            )
            .unwrap();
        cache.clear_folder("acc", FolderRole::Drafts).unwrap();
        let ids: Vec<_> = cache.list().unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![local]);
    }

    #[test]
    fn bodies_over_the_cap_keep_the_result_but_not_the_raw_bytes() {
        let cache = Cache::in_memory().unwrap();
        let (id, _) = cache
            .upsert_header("acc", FolderRole::Inbox, &header(1, "<1@example.com>"))
            .unwrap();
        cache
            .store_body(id, &vec![b'a'; MAX_RAW_BYTES + 1], "{}", "preview")
            .unwrap();
        assert_eq!(cache.raw(id).unwrap(), None);
        assert_eq!(
            cache.get(id).unwrap().unwrap().inspection.as_deref(),
            Some("{}")
        );
        cache.store_body(id, b"small", "{}", "preview").unwrap();
        assert_eq!(cache.raw(id).unwrap().as_deref(), Some(&b"small"[..]));
    }

    #[test]
    fn removing_an_account_removes_its_rows_and_folders() {
        let cache = Cache::in_memory().unwrap();
        cache
            .upsert_header("a", FolderRole::Inbox, &header(1, "<1@example.com>"))
            .unwrap();
        cache
            .upsert_header("b", FolderRole::Inbox, &header(1, "<1@example.com>"))
            .unwrap();
        cache
            .set_folder_state(
                "a",
                FolderRole::Inbox,
                &FolderState {
                    remote_id: "INBOX".into(),
                    uid_validity: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        cache.trust_sender("a", "x@example.com", 1).unwrap();
        cache.trust_sender("b", "x@example.com", 1).unwrap();
        cache.delete_account("a").unwrap();
        assert!(cache.list().unwrap().iter().all(|m| m.account_id == "b"));
        assert_eq!(cache.folder_state("a", FolderRole::Inbox).unwrap(), None);
        let left = cache.trusted_senders().unwrap();
        assert_eq!(1, left.len());
        assert_eq!("b", left[0].account_id);
    }

    #[test]
    fn trusting_twice_keeps_one_entry_and_untrusting_removes_it() {
        let cache = Cache::in_memory().unwrap();
        assert!(cache.trust_sender("a", "x@example.com", 10).unwrap());
        assert!(!cache.trust_sender("a", "x@example.com", 20).unwrap());
        assert_eq!(
            vec![TrustedSender {
                account_id: "a".into(),
                address: "x@example.com".into(),
                added_at: 10,
            }],
            cache.trusted_senders().unwrap()
        );
        assert!(cache.untrust_sender("a", "x@example.com").unwrap());
        assert!(!cache.untrust_sender("a", "x@example.com").unwrap());
        assert!(cache.trusted_senders().unwrap().is_empty());
    }

    /// The messages table as schema 1 wrote it (with the per-message trust flag).
    const SCHEMA_1_MESSAGES: &str = "
    create table messages (
        id integer primary key autoincrement, account_id text not null, folder text not null,
        uid integer, remote_id text, message_id text, date integer not null,
        from_name text not null default '', from_email text not null default '',
        to_text text not null default '', cc_text text not null default '',
        subject text not null default '', size integer not null default 0,
        unread integer not null default 0, flagged integer not null default 0,
        trusted integer not null default 0, local_only integer not null default 0,
        pending integer not null default 0, preview text not null default '', inspection text,
        draft_text text, raw blob, raw_size integer not null default 0
    );
    insert into messages (account_id, folder, date, from_email, trusted) values
        ('a', 'inbox', 1, ' BILLING@example.com ', 1),
        ('a', 'inbox', 2, 'billing@example.com', 1),
        ('a', 'inbox', 3, 'other@example.com', 0),
        ('b', 'inbox', 4, 'news@example.org', 1),
        ('b', 'inbox', 5, 'not an address', 1);
    pragma user_version = 1;
    ";

    #[test]
    fn schema_1_trust_flags_become_trusted_senders() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_1_MESSAGES).unwrap();
        let cache = Cache::from_connection(conn).unwrap();
        let senders: Vec<(String, String)> = cache
            .trusted_senders()
            .unwrap()
            .into_iter()
            .map(|t| (t.account_id, t.address))
            .collect();
        assert_eq!(
            vec![
                ("a".to_string(), "billing@example.com".to_string()),
                ("b".to_string(), "news@example.org".to_string()),
            ],
            senders
        );
        let still_flagged: i64 = cache
            .with(|c| {
                c.query_row(
                    "select count(*) from messages where trusted <> 0",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_eq!(0, still_flagged);
        let version: i32 = cache
            .with(|c| c.pragma_query_value(None, "user_version", |r| r.get(0)))
            .unwrap();
        assert_eq!(SCHEMA_VERSION, version);
        assert_eq!(5, cache.list().unwrap().len());
    }
}
