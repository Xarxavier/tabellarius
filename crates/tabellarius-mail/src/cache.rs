//! Local mail store (`mail-cache.sqlite3` in the app's local data folder), encrypted with
//! SQLCipher (AES-256, key from `at_rest.rs`): account settings, folder sync state, message
//! headers and flags, the detector's result, capped raw bodies and local drafts. Mail can be
//! rebuilt from the servers; deleting the file costs a full resync and the account list.
//! Personal data kept on this PC belongs here (trusted senders, signatures), not in plain files.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use zeroize::Zeroizing;

use crate::at_rest::{self, KeyProtector, KeyState, StoreKey};
use crate::error::{MailError, MailResult};
use crate::model::{
    AccountConfig, Folder, FolderId, FolderKey, FolderListing, FolderRole, ReconcileReport,
    ReplyKind, ReplyRef,
};

pub const CACHE_FILE: &str = "mail-cache.sqlite3";
/// SQLite's companion files, removed together with the store.
const COMPANION_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];
/// The first bytes of an unencrypted SQLite file (SQLCipher encrypts the header too).
const PLAIN_SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Raw messages larger than this are not kept (fetched again when needed).
pub const MAX_RAW_BYTES: usize = 4 * 1024 * 1024;
/// Total raw bytes kept; the oldest bodies are dropped beyond it (headers and results stay).
pub const MAX_TOTAL_RAW_BYTES: i64 = 512 * 1024 * 1024;

/// Tables added since (composer drafts and files, signatures) are created by `SCHEMA` with
/// `if not exists` and leave the version at 3, so a 0.3 build (an update rolled back) still opens
/// the store and ignores them.
/// 3: every server folder (`mail_folders`, messages reference it by `folder_id`); migrated from 2
/// in place by [`migrate_v2_to_v3`] (message ids, results and sync state kept).
/// 2: the encrypted store (account list, trusted senders, `meta`). 1 was the unencrypted cache,
/// which is discarded on upgrade (never migrated: it cannot be opened with the store key), so its
/// per-message trust flags do not carry over to `trusted_senders`.
const SCHEMA_VERSION: i32 = 3;

/// Version of the detector's results kept in `messages.inspection`. Raising it re-inspects the
/// cached results it changed (see [`Cache::refresh_inspections`]). Independent of
/// `SCHEMA_VERSION`: it only invalidates stored results, never the tables.
const INSPECTOR_VERSION: i64 = 2;

/// A folder the server stops listing is deleted (with its cached mail) only after this many
/// consecutive complete listings without it, spread over at least `MISSING_SECONDS_BEFORE_DELETE`.
pub const MISSING_LISTINGS_BEFORE_DELETE: i64 = 3;
pub const MISSING_SECONDS_BEFORE_DELETE: i64 = 24 * 60 * 60;
/// A listing that drops more folders than this at once (or more than half of them) is treated as
/// a server glitch: nothing is marked gone.
pub const MAX_FOLDERS_DROPPED_AT_ONCE: usize = 5;

/// True when a listing that newly drops `dropped` of `known` folders looks like a server glitch.
fn drops_too_many(dropped: usize, known: usize) -> bool {
    dropped > MAX_FOLDERS_DROPPED_AT_ONCE || (dropped > 1 && dropped * 2 > known)
}

/// The `mail_folders` table (also created by the v2 → v3 migration, before `SCHEMA` runs).
macro_rules! folders_table {
    () => {
        "
create table if not exists mail_folders (
    id integer primary key autoincrement,
    account_id text not null,
    role text,
    remote_id text,
    parent_id integer,
    name text not null default '',
    delimiter text,
    selectable integer not null default 1,
    subscribed integer not null default 1,
    uid_validity integer,
    highest_modseq integer,
    delta_link text,
    unread integer,
    total integer,
    last_synced_at integer,
    missing_since integer,
    missing_count integer not null default 0
);
"
    };
}

/// The current schema, applied (idempotently) on every open after any migration. `messages.folder`
/// is the version 2 role column, kept unused (rebuilding the table would renumber messages).
const SCHEMA: &str = concat!(
    folders_table!(),
    "
create unique index if not exists mail_folders_remote on mail_folders (account_id, remote_id) where remote_id is not null;
create unique index if not exists mail_folders_role on mail_folders (account_id, role) where role is not null;
create table if not exists messages (
    id integer primary key autoincrement,
    account_id text not null,
    folder text not null default '',
    folder_id integer references mail_folders (id) on delete cascade,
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
    local_only integer not null default 0,
    pending integer not null default 0,
    preview text not null default '',
    inspection text,
    draft_text text,
    raw blob,
    raw_size integer not null default 0
);
create index if not exists messages_folder on messages (folder_id, date desc);
create unique index if not exists messages_folder_uid on messages (folder_id, uid) where uid is not null;
create unique index if not exists messages_remote on messages (account_id, remote_id) where remote_id is not null;
create index if not exists messages_message_id on messages (account_id, message_id);
create table if not exists meta (
    key text primary key,
    value integer not null
);
create table if not exists accounts (
    id text primary key,
    position integer not null,
    config text not null
);
create table if not exists trusted_senders (
    account_id text not null,
    address text not null,
    added_at integer not null,
    primary key (account_id, address)
);
create table if not exists draft_content (
    message_id integer primary key references messages (id) on delete cascade,
    bcc text not null default '',
    html text,
    reply_to text,
    reply_kind text
);
create table if not exists draft_attachments (
    id integer primary key autoincrement,
    account_id text not null,
    message_id integer references messages (id) on delete cascade,
    name text not null,
    content_type text not null,
    size integer not null,
    data blob not null,
    created_at integer not null
);
create index if not exists draft_attachments_message on draft_attachments (message_id);
create table if not exists signatures (
    id integer primary key autoincrement,
    account_id text not null,
    name text not null,
    html text not null,
    created_at integer not null
);
create index if not exists signatures_account on signatures (account_id);
create table if not exists signature_defaults (
    account_id text primary key,
    new_message integer references signatures (id) on delete set null,
    reply integer references signatures (id) on delete set null
);
"
);

/// How the store was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheStart {
    /// The existing store, with its key.
    Opened,
    /// No store yet (first run, or the file was deleted).
    Created,
    /// The store on disk could not be used and was replaced by an empty one; the next sync is a
    /// full first sync (no folder state is left).
    Rebuilt(RebuildReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildReason {
    /// An unencrypted cache from an earlier version.
    Unencrypted,
    /// The key could not be unwrapped (another Windows user or PC, or a damaged key file).
    KeyUnavailable,
    /// The key was unwrapped but does not open the file (damaged or replaced file).
    Unreadable,
}

/// Sync state of one folder (present once its headers were synced).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderState {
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
    pub folder: FolderId,
    /// The folder's role (`None`: a custom folder).
    pub role: Option<FolderRole>,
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

impl CachedMessage {
    pub fn folder_key(&self) -> FolderKey {
        match self.role {
            Some(role) => FolderKey::Role(role),
            None => FolderKey::Custom(self.folder),
        }
    }
}

/// Message columns (`m`) with the folder's role (`f`); callers add `where`/`order by`.
const MESSAGE_SELECT: &str = "select m.id, m.account_id, m.folder_id, f.role, m.uid, m.remote_id, m.message_id, m.date, m.from_name, m.from_email, m.to_text, m.cc_text, m.subject, m.unread, m.flagged, m.local_only, m.preview, m.inspection, m.draft_text, m.size from messages m join mail_folders f on f.id = m.folder_id";

fn read_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<CachedMessage> {
    let role: Option<String> = row.get(3)?;
    Ok(CachedMessage {
        id: row.get(0)?,
        account_id: row.get(1)?,
        folder: FolderId(row.get(2)?),
        role: role.as_deref().and_then(FolderRole::parse),
        uid: row.get(4)?,
        remote_id: row.get(5)?,
        message_id: row.get(6)?,
        date: row.get(7)?,
        from_name: row.get(8)?,
        from_email: row.get(9)?,
        to: row.get(10)?,
        cc: row.get(11)?,
        subject: row.get(12)?,
        unread: row.get(13)?,
        flagged: row.get(14)?,
        local_only: row.get(15)?,
        preview: row.get(16)?,
        inspection: row.get(17)?,
        draft_text: row.get(18)?,
        size: row.get::<_, i64>(19)?.max(0) as u64,
    })
}

const FOLDER_COLUMNS: &str = "id, account_id, role, remote_id, parent_id, name, delimiter, selectable, subscribed, unread, total, last_synced_at";

fn read_folder(row: &rusqlite::Row<'_>) -> rusqlite::Result<Folder> {
    let role: Option<String> = row.get(2)?;
    Ok(Folder {
        id: FolderId(row.get(0)?),
        account_id: row.get(1)?,
        role: role.as_deref().and_then(FolderRole::parse),
        remote_id: row.get(3)?,
        parent: row.get::<_, Option<i64>>(4)?.map(FolderId),
        name: row.get(5)?,
        delimiter: row.get(6)?,
        selectable: row.get(7)?,
        subscribed: row.get(8)?,
        unread: row.get::<_, Option<i64>>(9)?.map(count),
        total: row.get::<_, Option<i64>>(10)?.map(count),
        last_synced_at: row.get(11)?,
    })
}

fn count(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

/// Version 2 → 3, in one transaction, before `SCHEMA` runs (its indexes need `folder_id`):
/// every `folders` row (with its UIDVALIDITY/MODSEQ/delta link, so nothing is downloaded again)
/// becomes a `mail_folders` row, as does each (account, role) only messages mention (local
/// drafts); messages point at them by `folder_id`. Two roles on one server folder (never written
/// by version 2, but not excluded by its schema) keep the first; the other is synced again. Message rows keep their ids (the legacy
/// `folder` column stays, unused), the `folders` table and the role indexes go.
fn migrate_v2_to_v3(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(folders_table!())?;
    let has_old_folders: bool = tx.query_row(
        "select count(*) > 0 from sqlite_schema where type = 'table' and name = 'folders'",
        [],
        |r| r.get(0),
    )?;
    let roles = FolderRole::ALL.map(FolderRole::as_str);
    let role_list = roles.map(|r| format!("'{r}'")).join(", ");
    if has_old_folders {
        tx.execute(
            &format!(
                "insert into mail_folders (account_id, role, remote_id, name, uid_validity, highest_modseq, delta_link, last_synced_at)
                 select account_id, role, remote_id, role, uid_validity, highest_modseq, delta_link, cast(strftime('%s', 'now') as integer)
                 from folders where role in ({role_list})"
            ),
            [],
        )?;
    }
    tx.execute(
        &format!(
            "insert into mail_folders (account_id, role, name)
             select distinct m.account_id, m.folder, m.folder from messages m
             where m.folder in ({role_list})
               and not exists (select 1 from mail_folders f where f.account_id = m.account_id and f.role = m.folder)"
        ),
        [],
    )?;
    tx.execute_batch(
        "alter table messages add column folder_id integer references mail_folders (id) on delete cascade;
         update messages set folder_id = (select f.id from mail_folders f where f.account_id = messages.account_id and f.role = messages.folder);
         delete from messages where folder_id is null;
         delete from messages where local_only = 0 and folder_id in (
             select f.id from mail_folders f where f.remote_id is not null and exists (
                 select 1 from mail_folders g where g.account_id = f.account_id and g.remote_id = f.remote_id and g.id < f.id));
         update mail_folders set remote_id = null, uid_validity = null, highest_modseq = null, delta_link = null, last_synced_at = null
             where remote_id is not null and exists (
                 select 1 from mail_folders g where g.account_id = mail_folders.account_id and g.remote_id = mail_folders.remote_id and g.id < mail_folders.id);
         drop index if exists messages_list;
         drop index if exists messages_uid;
         drop table if exists folders;
         pragma user_version = 3;",
    )?;
    tx.commit()
}

/// Pre-release builds of version 3 created `mail_folders` without the absence columns; they are
/// added in place (idempotent: a column that exists is left alone).
fn add_missing_folder_columns(conn: &Connection) -> rusqlite::Result<()> {
    let columns: HashSet<String> = {
        let mut stmt = conn.prepare("select name from pragma_table_info('mail_folders')")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    if !columns.contains("missing_since") {
        conn.execute_batch("alter table mail_folders add column missing_since integer;")?;
    }
    if !columns.contains("missing_count") {
        conn.execute_batch(
            "alter table mail_folders add column missing_count integer not null default 0;",
        )?;
    }
    Ok(())
}

/// Pre-release builds of the composer created `draft_content` without the reply columns; they
/// are added in place (idempotent).
fn add_missing_draft_columns(conn: &Connection) -> rusqlite::Result<()> {
    let columns: HashSet<String> = {
        let mut stmt = conn.prepare("select name from pragma_table_info('draft_content')")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for column in ["reply_to", "reply_kind"] {
        if !columns.contains(column) {
            conn.execute_batch(&format!(
                "alter table draft_content add column {column} text;"
            ))?;
        }
    }
    Ok(())
}

/// Rows per range of the once-per-build recheck of failed inspections.
const RECHECK_CHUNK: i64 = 500;

/// FNV-1a of `text` as an `i64` (the `meta` table holds integers): stable across Rust versions
/// and platforms, unlike `DefaultHasher`.
fn stable_hash(text: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash as i64
}

/// A stored folder as `Cache::reconcile_folders` matches it against a listing.
struct KnownFolder {
    id: i64,
    role: Option<String>,
    remote_id: Option<String>,
    missing_since: Option<i64>,
}

/// Deletes a folder with its cached server copies (cascade). Its local-only rows (drafts kept on
/// this PC) move to the account's Drafts folder first, created on this PC when there is none.
fn delete_folder_keeping_local(tx: &Connection, account: &str, id: i64) -> rusqlite::Result<()> {
    let has_local: bool = tx.query_row(
        "select exists (select 1 from messages where folder_id = ?1 and local_only = 1)",
        params![id],
        |r| r.get(0),
    )?;
    if has_local {
        let drafts = FolderRole::Drafts.as_str();
        let kept: Option<i64> = tx
            .query_row(
                "select id from mail_folders where account_id = ?1 and role = ?2 and id <> ?3",
                params![account, drafts, id],
                |r| r.get(0),
            )
            .optional()?;
        let target = match kept {
            Some(target) => target,
            None => {
                // The folder going away may hold the Drafts role itself.
                tx.execute(
                    "update mail_folders set role = null where id = ?1",
                    params![id],
                )?;
                tx.execute(
                    "insert into mail_folders (account_id, role, name) values (?1, ?2, ?2)",
                    params![account, drafts],
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "update messages set folder_id = ?2 where folder_id = ?1 and local_only = 1",
            params![id, target],
        )?;
    }
    tx.execute(
        "update mail_folders set parent_id = null where parent_id = ?1",
        params![id],
    )?;
    tx.execute("delete from mail_folders where id = ?1", params![id])?;
    Ok(())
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

pub struct Cache {
    conn: Mutex<Connection>,
}

impl Cache {
    /// Opens the encrypted store in `dir`, creating its key on first run. A store that cannot be
    /// opened with the key (an unencrypted cache from an earlier version, a key that cannot be
    /// unwrapped, a damaged file) is deleted, its WAL and shared-memory files scrubbed, and an
    /// empty store takes its place.
    pub fn open(dir: &Path, protector: &dyn KeyProtector) -> MailResult<(Self, CacheStart)> {
        std::fs::create_dir_all(dir).map_err(MailError::storage)?;
        let (key, key_state) = at_rest::load_or_create_key(dir, protector)?;
        let path = dir.join(CACHE_FILE);
        if !path.exists() {
            // Leftover companion files of a deleted store must not be replayed into the new one.
            remove_store_files(dir);
            let conn = open_encrypted(&path, &key).map_err(MailError::storage)?;
            return Ok((Self::from_connection(conn)?, CacheStart::Created));
        }
        match open_encrypted(&path, &key) {
            Ok(conn) => Ok((Self::from_connection(conn)?, CacheStart::Opened)),
            Err(e) if is_not_a_database(&e) => {
                let reason = if starts_with_plain_header(&path) {
                    RebuildReason::Unencrypted
                } else if key_state == KeyState::Existing {
                    RebuildReason::Unreadable
                } else {
                    RebuildReason::KeyUnavailable
                };
                tracing::info!(
                    "the local mail store could not be opened ({reason:?}); it is deleted and rebuilt by the next sync"
                );
                remove_store_files(dir);
                let conn = open_encrypted(&path, &key).map_err(MailError::storage)?;
                Ok((Self::from_connection(conn)?, CacheStart::Rebuilt(reason)))
            }
            Err(e) => Err(MailError::storage(e)),
        }
    }

    /// An unencrypted in-memory store (tests).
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
        if version == 2 {
            migrate_v2_to_v3(&conn).map_err(MailError::storage)?;
        }
        conn.execute_batch(SCHEMA).map_err(MailError::storage)?;
        add_missing_folder_columns(&conn).map_err(MailError::storage)?;
        add_missing_draft_columns(&conn).map_err(MailError::storage)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(MailError::storage)?;
        Self::refresh_inspections(&conn).map_err(MailError::storage)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Drops cached results an older detector got wrong so they are inspected again (from the
    /// kept raw message, or downloaded again) the next time they are read or scanned. Version 2:
    /// messages with a calendar invitation (body taken from the invitation, its calendar part no
    /// longer listed as an attachment) or an unnamed attachment (now named after its type).
    fn refresh_inspections(conn: &Connection) -> rusqlite::Result<()> {
        let current: i64 = conn
            .query_row("select value from meta where key = 'inspector'", [], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(1);
        if current >= INSPECTOR_VERSION {
            return Ok(());
        }
        conn.execute(
            "update messages set inspection = null where local_only = 0 and inspection is not null and (inspection like '%\"invite\":\"%' or inspection like '%\"name\":\"attachment\"%')",
            [],
        )?;
        conn.execute(
            "insert into meta (key, value) values ('inspector', ?1) on conflict (key) do update set value = excluded.value",
            params![INSPECTOR_VERSION],
        )?;
        Ok(())
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> MailResult<T> {
        let conn = self.conn.lock().map_err(MailError::storage)?;
        f(&conn).map_err(MailError::storage)
    }

    // ---- accounts --------------------------------------------------------------------------

    /// The account list, in the user's order. A row that cannot be read is an error (accounts
    /// are never dropped silently).
    pub fn load_accounts(&self) -> MailResult<Vec<AccountConfig>> {
        let rows: Vec<String> = self.with(|c| {
            let mut stmt = c.prepare("select config from accounts order by position")?;
            stmt.query_map([], |r| r.get(0))?.collect()
        })?;
        rows.iter()
            .map(|json| serde_json::from_str(json).map_err(MailError::storage))
            .collect()
    }

    /// Replaces the account list (one transaction).
    pub fn save_accounts(&self, accounts: &[AccountConfig]) -> MailResult<()> {
        let rows = accounts
            .iter()
            .map(|a| serde_json::to_string(a).map(|json| (a.id.as_str(), json)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(MailError::storage)?;
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute("delete from accounts", [])?;
            for (position, (id, json)) in rows.iter().enumerate() {
                tx.execute(
                    "insert into accounts (id, position, config) values (?1, ?2, ?3)",
                    params![id, position as i64, json],
                )?;
            }
            tx.commit()
        })
    }

    /// A digest of what the UI shows of the account (its messages' place, flags, verdicts and
    /// local copies; its folders and counts), not of sync bookkeeping: two equal digests mean a
    /// reload would show nothing new.
    pub fn account_fingerprint(&self, account: &str) -> MailResult<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        fn hash_value(value: rusqlite::types::ValueRef<'_>, hasher: &mut DefaultHasher) {
            use rusqlite::types::ValueRef;
            match value {
                ValueRef::Null => 0u8.hash(hasher),
                ValueRef::Integer(i) => (1u8, i).hash(hasher),
                ValueRef::Real(f) => (2u8, f.to_bits()).hash(hasher),
                ValueRef::Text(b) | ValueRef::Blob(b) => (3u8, b).hash(hasher),
            }
        }
        self.with(|c| {
            let mut hasher = DefaultHasher::new();
            let mut stmt = c.prepare(
                "select id, folder_id, uid, remote_id, unread, flagged, local_only, pending,
                        inspection, preview, draft_text, subject, date
                 from messages where account_id = ?1 order by id",
            )?;
            let mut rows = stmt.query(params![account])?;
            while let Some(r) = rows.next()? {
                for i in 0..13 {
                    hash_value(r.get_ref(i)?, &mut hasher);
                }
            }
            let mut stmt = c.prepare(
                "select id, role, remote_id, parent_id, name, selectable, subscribed, unread,
                        total, last_synced_at is null, missing_since is null
                 from mail_folders where account_id = ?1 order by id",
            )?;
            let mut rows = stmt.query(params![account])?;
            while let Some(r) = rows.next()? {
                for i in 0..11 {
                    hash_value(r.get_ref(i)?, &mut hasher);
                }
            }
            Ok(hasher.finish())
        })
    }

    // ---- folders ---------------------------------------------------------------------------

    /// Every folder of every account, by account then id.
    pub fn folders(&self) -> MailResult<Vec<Folder>> {
        self.with(|c| {
            let mut stmt = c.prepare(&format!(
                "select {FOLDER_COLUMNS} from mail_folders order by account_id, id"
            ))?;
            stmt.query_map([], read_folder)?.collect()
        })
    }

    pub fn folder(&self, id: FolderId) -> MailResult<Option<Folder>> {
        self.with(|c| {
            c.query_row(
                &format!("select {FOLDER_COLUMNS} from mail_folders where id = ?1"),
                params![id.0],
                read_folder,
            )
            .optional()
        })
    }

    /// The account's folder with this role, if it has one.
    pub fn role_folder(&self, account: &str, role: FolderRole) -> MailResult<Option<Folder>> {
        self.with(|c| {
            c.query_row(
                &format!(
                    "select {FOLDER_COLUMNS} from mail_folders where account_id = ?1 and role = ?2"
                ),
                params![account, role.as_str()],
                read_folder,
            )
            .optional()
        })
    }

    /// The account's folder with this role, created on this PC when the server has none yet
    /// (local drafts and sent copies need one).
    pub fn ensure_role_folder(&self, account: &str, role: FolderRole) -> MailResult<FolderId> {
        if let Some(folder) = self.role_folder(account, role)? {
            return Ok(folder.id);
        }
        self.with(|c| {
            c.execute(
                "insert into mail_folders (account_id, role, name) values (?1, ?2, ?2)",
                params![account, role.as_str()],
            )?;
            Ok(FolderId(c.last_insert_rowid()))
        })
    }

    /// Makes the account's folders match a server listing (one transaction). Folders are matched
    /// by server id (a Graph id survives a rename); a role folder a complete listing places elsewhere
    /// is adopted (its old copies dropped, synced again); roles and parents are reassigned.
    ///
    /// Deletion is conservative, since a bad listing must never wipe cached mail: a folder a
    /// complete listing leaves out is only marked missing, and deleted with its cached messages
    /// once `MISSING_LISTINGS_BEFORE_DELETE` complete listings in a row, over at least
    /// `MISSING_SECONDS_BEFORE_DELETE`, left it out (its local drafts move to the account's Drafts
    /// first). An incomplete listing, or one that drops too many folders at once, marks nothing
    /// missing; a listing without an inbox changes nothing. `now`: Unix seconds.
    pub fn reconcile_folders(
        &self,
        account: &str,
        listing: &FolderListing,
        now: i64,
    ) -> MailResult<ReconcileReport> {
        let listed = &listing.folders;
        let mut report = ReconcileReport {
            listed: listed.len(),
            ..ReconcileReport::default()
        };
        if !listed.iter().any(|d| d.role == Some(FolderRole::Inbox)) {
            tracing::info!("a folder listing without an inbox was ignored");
            report.deletion_skipped = true;
            return Ok(report);
        }
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let existing: Vec<KnownFolder> = {
                let mut stmt = tx.prepare(
                    "select id, role, remote_id, missing_since from mail_folders where account_id = ?1",
                )?;
                stmt.query_map(params![account], |r| {
                    Ok(KnownFolder {
                        id: r.get(0)?,
                        role: r.get(1)?,
                        remote_id: r.get(2)?,
                        missing_since: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?
            };
            let listed_remote: HashSet<&str> = listed.iter().map(|d| d.remote_id.as_str()).collect();
            // An incomplete listing cannot tell a role folder that moved from one it left out:
            // a role a server folder it did not name holds stays with that folder.
            let held_elsewhere: HashSet<&str> = if listing.complete {
                HashSet::new()
            } else {
                existing
                    .iter()
                    .filter(|f| {
                        f.remote_id
                            .as_deref()
                            .is_some_and(|r| !listed_remote.contains(r))
                    })
                    .filter_map(|f| f.role.as_deref())
                    .collect()
            };
            let role_of = |role: Option<FolderRole>| {
                role.filter(|r| !held_elsewhere.contains(r.as_str()))
            };
            let mut used: HashSet<i64> = HashSet::new();
            let mut ids: HashMap<&str, i64> = HashMap::new();
            for d in listed {
                let by_remote = existing
                    .iter()
                    .find(|f| f.remote_id.as_deref() == Some(d.remote_id.as_str()))
                    .map(|f| f.id);
                let adopted = by_remote.is_none().then(|| {
                    let role = role_of(d.role)?;
                    existing
                        .iter()
                        .find(|f| {
                            !used.contains(&f.id)
                                && f.role.as_deref() == Some(role.as_str())
                                && f.remote_id
                                    .as_deref()
                                    .is_none_or(|old| !listed_remote.contains(old))
                        })
                        .map(|f| (f.id, f.remote_id.is_some()))
                });
                let id = match (by_remote, adopted.flatten()) {
                    (Some(id), _) => id,
                    (None, Some((id, moved))) => {
                        if moved {
                            // Another server folder now: its cached copies and state are stale.
                            tx.execute(
                                "delete from messages where folder_id = ?1 and local_only = 0",
                                params![id],
                            )?;
                            tx.execute(
                                "update mail_folders set uid_validity = null, highest_modseq = null, delta_link = null, last_synced_at = null where id = ?1",
                                params![id],
                            )?;
                        }
                        id
                    }
                    (None, None) => {
                        tx.execute(
                            "insert into mail_folders (account_id, remote_id) values (?1, ?2)",
                            params![account, d.remote_id],
                        )?;
                        tx.last_insert_rowid()
                    }
                };
                tx.execute(
                    "update mail_folders set remote_id = ?2, name = ?3, delimiter = ?4, selectable = ?5, subscribed = ?6,
                       unread = coalesce(?7, unread), total = coalesce(?8, total), missing_since = null, missing_count = 0
                     where id = ?1",
                    params![
                        id,
                        d.remote_id,
                        d.name,
                        d.delimiter,
                        d.selectable,
                        d.subscribed,
                        d.unread,
                        d.total
                    ],
                )?;
                used.insert(id);
                ids.insert(d.remote_id.as_str(), id);
            }
            // Roles: a complete listing says where every role is; an incomplete one only for the
            // folders it names (the others keep theirs).
            if listing.complete {
                tx.execute(
                    "update mail_folders set role = null where account_id = ?1 and remote_id is not null",
                    params![account],
                )?;
            } else {
                for id in ids.values() {
                    tx.execute(
                        "update mail_folders set role = null where id = ?1",
                        params![id],
                    )?;
                }
            }
            for d in listed {
                let id = ids[d.remote_id.as_str()];
                if let Some(role) = role_of(d.role) {
                    // A folder kept only on this PC for this role (local drafts) joins it.
                    let local: Option<i64> = tx
                        .query_row(
                            "select id from mail_folders where account_id = ?1 and role = ?2 and id <> ?3 and remote_id is null",
                            params![account, role.as_str(), id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(local) = local {
                        tx.execute(
                            "update messages set folder_id = ?2 where folder_id = ?1",
                            params![local, id],
                        )?;
                        tx.execute("delete from mail_folders where id = ?1", params![local])?;
                    }
                    // A server folder an earlier incomplete listing left with this role gives it up.
                    tx.execute(
                        "update mail_folders set role = null where account_id = ?1 and role = ?2 and id <> ?3",
                        params![account, role.as_str(), id],
                    )?;
                    tx.execute(
                        "update mail_folders set role = ?2 where id = ?1",
                        params![id, role.as_str()],
                    )?;
                }
                let parent = d
                    .parent_remote_id
                    .as_deref()
                    .and_then(|p| ids.get(p))
                    .copied()
                    .filter(|p| *p != id);
                tx.execute(
                    "update mail_folders set parent_id = ?2 where id = ?1",
                    params![id, parent],
                )?;
            }
            if listing.complete {
                let absent: Vec<&KnownFolder> = existing
                    .iter()
                    .filter(|f| f.remote_id.is_some() && !used.contains(&f.id))
                    .collect();
                let known = existing
                    .iter()
                    .filter(|f| f.remote_id.is_some() && f.missing_since.is_none())
                    .count();
                let dropped = absent.iter().filter(|f| f.missing_since.is_none()).count();
                if drops_too_many(dropped, known) {
                    tracing::info!(
                        dropped,
                        known,
                        "a folder listing that drops too many folders at once marked none missing"
                    );
                    report.deletion_skipped = true;
                } else {
                    for folder in absent {
                        tx.execute(
                            "update mail_folders set missing_since = coalesce(missing_since, ?2), missing_count = missing_count + 1 where id = ?1",
                            params![folder.id, now],
                        )?;
                        if folder.missing_since.is_none() {
                            report.newly_missing += 1;
                        }
                        let (since, count): (i64, i64) = tx.query_row(
                            "select missing_since, missing_count from mail_folders where id = ?1",
                            params![folder.id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        if count >= MISSING_LISTINGS_BEFORE_DELETE
                            && now - since >= MISSING_SECONDS_BEFORE_DELETE
                        {
                            delete_folder_keeping_local(&tx, account, folder.id)?;
                            report.deleted += 1;
                        }
                    }
                }
            } else {
                report.deletion_skipped = true;
            }
            tx.commit()?;
            Ok(report)
        })
    }

    /// Message counts the server reported for a folder.
    pub fn set_folder_counts(&self, id: FolderId, unread: u32, total: u32) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "update mail_folders set unread = ?2, total = ?3 where id = ?1",
                params![id.0, unread, total],
            )
            .map(drop)
        })
    }

    /// The folder's sync state; `None` until its headers were synced once.
    pub fn folder_state(&self, id: FolderId) -> MailResult<Option<FolderState>> {
        self.with(|c| {
            c.query_row(
                "select uid_validity, highest_modseq, delta_link from mail_folders where id = ?1 and last_synced_at is not null",
                params![id.0],
                |r| {
                    Ok(FolderState {
                        uid_validity: r.get(0)?,
                        highest_modseq: r.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                        delta_link: r.get(2)?,
                    })
                },
            )
            .optional()
        })
    }

    /// Records a finished (or resumable) header sync.
    pub fn set_folder_state(&self, id: FolderId, state: &FolderState) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "update mail_folders set uid_validity = ?2, highest_modseq = ?3, delta_link = ?4,
                   last_synced_at = cast(strftime('%s', 'now') as integer) where id = ?1",
                params![
                    id.0,
                    state.uid_validity,
                    state.highest_modseq.map(|v| v as i64),
                    state.delta_link
                ],
            )
            .map(drop)
        })
    }

    /// Forgets a folder's server copies (UIDVALIDITY changed). Local-only rows stay.
    pub fn clear_folder(&self, id: FolderId) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "delete from messages where folder_id = ?1 and local_only = 0",
                params![id.0],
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
        folder: FolderId,
        h: &HeaderRow,
    ) -> MailResult<(i64, bool)> {
        self.with(|c| {
            let existing: Option<i64> = if let Some(uid) = h.uid {
                c.query_row(
                    "select id from messages where folder_id = ?1 and uid = ?2",
                    params![folder.0, uid],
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
                    "update messages set folder_id = ?2, unread = ?3, flagged = ?4, pending = 0 where id = ?1",
                    params![id, folder.0, h.unread, h.flagged],
                )?;
                return Ok((id, false));
            }
            let adopted: Option<i64> = match &h.message_id {
                Some(mid) => c
                    .query_row(
                        "select id from messages where folder_id = ?1 and pending = 1 and message_id = ?2 limit 1",
                        params![folder.0, mid],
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
                "insert into messages (account_id, folder, folder_id, uid, remote_id, message_id, date, from_name, from_email, to_text, cc_text, subject, size, unread, flagged, preview)
                 values (?1, '', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    account,
                    folder.0,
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
        folder: FolderId,
        uid: u32,
        unread: bool,
        flagged: bool,
    ) -> MailResult<bool> {
        self.with(|c| {
            c.execute(
                "update messages set unread = ?3, flagged = ?4 where folder_id = ?1 and uid = ?2",
                params![folder.0, uid, unread, flagged],
            )
            .map(|n| n > 0)
        })
    }

    pub fn uids(&self, folder: FolderId) -> MailResult<Vec<u32>> {
        self.with(|c| {
            let mut stmt =
                c.prepare("select uid from messages where folder_id = ?1 and uid is not null")?;
            stmt.query_map(params![folder.0], |r| r.get(0))?.collect()
        })
    }

    pub fn remove_uids(&self, folder: FolderId, uids: &[u32]) -> MailResult<usize> {
        self.with(|c| {
            let mut stmt = c.prepare("delete from messages where folder_id = ?1 and uid = ?2")?;
            let mut n = 0;
            for uid in uids {
                n += stmt.execute(params![folder.0, uid])?;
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
    pub fn drop_stale_pending(&self, folder: FolderId) -> MailResult<usize> {
        self.with(|c| {
            c.execute(
                "delete from messages where folder_id = ?1 and pending = 1 and local_only = 0",
                params![folder.0],
            )
        })
    }

    // ---- reads -----------------------------------------------------------------------------

    /// Every cached message, newest first.
    pub fn list(&self) -> MailResult<Vec<CachedMessage>> {
        self.with(|c| {
            let mut stmt = c.prepare(&format!("{MESSAGE_SELECT} order by m.date desc"))?;
            stmt.query_map([], read_message)?.collect()
        })
    }

    pub fn get(&self, id: i64) -> MailResult<Option<CachedMessage>> {
        self.with(|c| {
            c.query_row(
                &format!("{MESSAGE_SELECT} where m.id = ?1"),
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

    /// The highest message row id so far (0 when empty): rows inserted later have larger ids.
    pub fn max_message_id(&self) -> MailResult<i64> {
        self.with(|c| {
            c.query_row("select coalesce(max(id), 0) from messages", [], |r| {
                r.get(0)
            })
        })
    }

    /// The newest message date (Unix seconds) in a folder, if it has messages.
    pub fn newest_date(&self, folder: FolderId) -> MailResult<Option<i64>> {
        self.with(|c| {
            c.query_row(
                "select max(date) from messages where folder_id = ?1",
                params![folder.0],
                |r| r.get(0),
            )
        })
    }

    /// A folder's messages whose row id is above `after` (inserted since), oldest row first.
    pub fn inserted_since(&self, folder: FolderId, after: i64) -> MailResult<Vec<CachedMessage>> {
        self.with(|c| {
            let mut stmt = c.prepare(&format!(
                "{MESSAGE_SELECT} where m.folder_id = ?1 and m.id > ?2 order by m.id"
            ))?;
            stmt.query_map(params![folder.0, after], read_message)?
                .collect()
        })
    }

    /// A folder's messages not scanned yet, newest first (the "scanning" stage).
    pub fn unscanned(&self, folder: FolderId, limit: usize) -> MailResult<Vec<CachedMessage>> {
        self.with(|c| {
            let mut stmt = c.prepare(&format!(
                "{MESSAGE_SELECT} where m.folder_id = ?1 and m.inspection is null and m.local_only = 0 and m.size <= ?2 order by m.date desc limit ?3"
            ))?;
            stmt.query_map(
                params![folder.0, MAX_RAW_BYTES as i64, limit as i64],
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
        target: FolderId,
        new_remote_id: Option<&str>,
    ) -> MailResult<()> {
        self.with(|c| {
            match new_remote_id {
                // Graph returns the moved message's id: the row is complete.
                Some(remote) => c.execute(
                    "update messages set folder_id = ?2, uid = null, remote_id = ?3, pending = 0 where id = ?1",
                    params![id, target.0, remote],
                ),
                None => c.execute(
                    "update messages set folder_id = ?2, uid = null, pending = 1 where id = ?1",
                    params![id, target.0],
                ),
            }
            .map(drop)
        })
    }

    /// Moves a local-only row (drafts kept on this PC).
    pub fn move_local(&self, id: i64, target: FolderId) -> MailResult<()> {
        self.with(|c| {
            c.execute(
                "update messages set folder_id = ?2 where id = ?1 and local_only = 1",
                params![id, target.0],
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
                "delete from mail_folders where account_id = ?1",
                params![account],
            )?;
            c.execute("delete from accounts where id = ?1", params![account])?;
            c.execute(
                "delete from trusted_senders where account_id = ?1",
                params![account],
            )?;
            c.execute(
                "delete from draft_attachments where account_id = ?1",
                params![account],
            )?;
            c.execute(
                "delete from signature_defaults where account_id = ?1",
                params![account],
            )?;
            c.execute(
                "delete from signatures where account_id = ?1",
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
        folder: FolderId,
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
                "insert into messages (account_id, folder, folder_id, message_id, date, from_name, from_email, to_text, cc_text, subject, unread, flagged, local_only, pending, preview, draft_text)
                 values (?1, '', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, ?10, ?11, ?12, ?13)",
                params![
                    account,
                    folder.0,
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

/// A file staged in the composer, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    pub id: i64,
    pub name: String,
    pub content_type: String,
    pub size: u64,
    /// Empty when only the description was read.
    pub data: Vec<u8>,
}

/// What a local draft keeps besides its message row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredDraft {
    pub bcc: String,
    pub html: Option<String>,
    pub reply_to: Option<ReplyRef>,
    pub attachments: Vec<i64>,
}

/// Composer attachments and draft content (bcc, HTML), kept in the encrypted store. A staged file
/// belongs to an account; saving a draft links it to that draft (deleted with it), sending
/// deletes it, and files never linked to a draft are purged after a day.
impl Cache {
    pub fn stage_file(
        &self,
        account: &str,
        name: &str,
        content_type: &str,
        data: &[u8],
        now: i64,
    ) -> MailResult<i64> {
        self.with(|c| {
            c.execute(
                "insert into draft_attachments (account_id, name, content_type, size, data, created_at) values (?1, ?2, ?3, ?4, ?5, ?6)",
                params![account, name, content_type, data.len() as i64, data, now],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    /// The staged files with these ids that belong to the account and are free or already linked
    /// to `draft`, in the order asked for. Unknown ids are left out.
    pub fn staged_files(
        &self,
        account: &str,
        draft: Option<i64>,
        ids: &[i64],
        with_data: bool,
    ) -> MailResult<Vec<StagedFile>> {
        self.with(|c| {
            let mut stmt = c.prepare(if with_data {
                "select id, name, content_type, size, data from draft_attachments where id = ?1 and account_id = ?2 and (message_id is null or message_id = ?3)"
            } else {
                "select id, name, content_type, size, x'' from draft_attachments where id = ?1 and account_id = ?2 and (message_id is null or message_id = ?3)"
            })?;
            let mut out = Vec::new();
            for id in ids {
                if let Some(file) = stmt
                    .query_row(params![id, account, draft], |r| {
                        Ok(StagedFile {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            content_type: r.get(2)?,
                            size: r.get::<_, i64>(3)?.max(0) as u64,
                            data: r.get(4)?,
                        })
                    })
                    .optional()?
                {
                    out.push(file);
                }
            }
            Ok(out)
        })
    }

    /// Stores a draft's bcc and HTML and makes `attachments` its files: they are linked to it and
    /// any other file it had is deleted.
    pub fn set_draft_content(
        &self,
        draft: i64,
        account: &str,
        bcc: &str,
        html: Option<&str>,
        reply_to: Option<&ReplyRef>,
        attachments: &[i64],
    ) -> MailResult<()> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "insert into draft_content (message_id, bcc, html, reply_to, reply_kind) values (?1, ?2, ?3, ?4, ?5)
                 on conflict (message_id) do update set bcc = excluded.bcc, html = excluded.html, reply_to = excluded.reply_to, reply_kind = excluded.reply_kind",
                params![
                    draft,
                    bcc,
                    html,
                    reply_to.map(|r| r.message_id.as_str()),
                    reply_to.map(|r| r.kind.as_str())
                ],
            )?;
            let keep: HashSet<i64> = attachments.iter().copied().collect();
            let current: Vec<i64> = {
                let mut stmt =
                    tx.prepare("select id from draft_attachments where message_id = ?1")?;
                stmt.query_map(params![draft], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            for id in current.iter().filter(|id| !keep.contains(id)) {
                tx.execute("delete from draft_attachments where id = ?1", params![id])?;
            }
            for id in attachments {
                tx.execute(
                    "update draft_attachments set message_id = ?1 where id = ?2 and account_id = ?3 and message_id is null",
                    params![draft, id, account],
                )?;
            }
            tx.commit()
        })
    }

    /// A draft's bcc, HTML, original (reply/forward) and file ids (in the order they were
    /// staged).
    pub fn draft_content(&self, draft: i64) -> MailResult<StoredDraft> {
        self.with(|c| {
            let (bcc, html, reply_to, reply_kind) = c
                .query_row(
                    "select bcc, html, reply_to, reply_kind from draft_content where message_id = ?1",
                    params![draft],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                        ))
                    },
                )
                .optional()?
                .unwrap_or_default();
            let reply_to = reply_to
                .zip(reply_kind.as_deref().and_then(ReplyKind::parse))
                .map(|(message_id, kind)| ReplyRef { message_id, kind });
            let mut stmt =
                c.prepare("select id from draft_attachments where message_id = ?1 order by id")?;
            let attachments = stmt
                .query_map(params![draft], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(StoredDraft {
                bcc,
                html,
                reply_to,
                attachments,
            })
        })
    }

    /// Bytes of every file the account has staged (free or kept with a draft).
    pub fn staged_bytes(&self, account: &str) -> MailResult<u64> {
        self.with(|c| {
            c.query_row(
                "select coalesce(sum(size), 0) from draft_attachments where account_id = ?1",
                params![account],
                |r| r.get::<_, i64>(0),
            )
        })
        .map(|n| n.max(0) as u64)
    }

    pub fn delete_staged(&self, ids: &[i64]) -> MailResult<()> {
        self.with(|c| {
            for id in ids {
                c.execute("delete from draft_attachments where id = ?1", params![id])?;
            }
            Ok(())
        })
    }

    /// Clears the results the inspector failed on (`inspectionFailed`), so those messages are
    /// checked again by the next scan: after an update that fixed the fault they get a real
    /// verdict. Returns how many were cleared. A full scan of the table: see
    /// [`Cache::forget_failed_inspections_once`].
    pub fn forget_failed_inspections(&self) -> MailResult<usize> {
        self.with(Self::forget_failed)
    }

    fn forget_failed(c: &Connection) -> rusqlite::Result<usize> {
        c.execute(
            "update messages set inspection = null where inspection like '%\"inspectionFailed\"%'",
            [],
        )
    }

    /// [`Cache::forget_failed_inspections`] once per `build` (the app version): only a new build
    /// can have fixed a fault, so a fault that persists costs one retry per update, and a normal
    /// start skips the scan. The table is walked in id ranges of [`RECHECK_CHUNK`] rows, the
    /// store lock released between them, so mail commands never wait for the whole scan;
    /// `keep_going` is asked before each range (an engine shutting down stops it, and the next
    /// start scans again). `None` when this build already ran it, or it was stopped.
    pub fn forget_failed_inspections_once(
        &self,
        build: &str,
        keep_going: impl Fn() -> bool,
    ) -> MailResult<Option<usize>> {
        let marker = stable_hash(build);
        let done: Option<i64> = self.with(|c| {
            c.query_row(
                "select value from meta where key = 'failed_recheck'",
                [],
                |r| r.get(0),
            )
            .optional()
        })?;
        if done == Some(marker) {
            return Ok(None);
        }
        let mut after = 0i64;
        let mut cleared = 0usize;
        loop {
            if !keep_going() {
                return Ok(None);
            }
            let (last, count) = self.with(|c| Self::forget_failed_after(c, after))?;
            cleared += count;
            match last {
                Some(last) => after = last,
                None => break,
            }
        }
        self.with(|c| {
            c.execute(
                "insert into meta (key, value) values ('failed_recheck', ?1) on conflict (key) do update set value = excluded.value",
                params![marker],
            )
        })?;
        Ok(Some(cleared))
    }

    /// One range of [`Cache::forget_failed_inspections_once`]: the next [`RECHECK_CHUNK`] rows
    /// with an id above `after`. Returns the last id seen (`None` past the end) and how many
    /// results were cleared.
    fn forget_failed_after(c: &Connection, after: i64) -> rusqlite::Result<(Option<i64>, usize)> {
        let rows: Vec<(i64, bool)> = {
            let mut stmt = c.prepare(
                "select id, coalesce(inspection like '%\"inspectionFailed\"%', 0) from messages where id > ?1 order by id limit ?2",
            )?;
            stmt.query_map(params![after, RECHECK_CHUNK], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut cleared = 0;
        for (id, failed) in &rows {
            if *failed {
                cleared += c.execute(
                    "update messages set inspection = null where id = ?1",
                    params![id],
                )?;
            }
        }
        Ok((rows.last().map(|(id, _)| *id), cleared))
    }

    /// Deletes files staged before `before` (Unix seconds) that no draft kept.
    pub fn purge_staged(&self, before: i64) -> MailResult<usize> {
        self.with(|c| {
            c.execute(
                "delete from draft_attachments where message_id is null and created_at < ?1",
                params![before],
            )
        })
    }
}

/// A signature as stored: its HTML is sanitized before it is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSignature {
    pub id: i64,
    pub account_id: String,
    pub name: String,
    pub html: String,
}

/// An account's default signatures (each may be none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignatureDefaults {
    pub account_id: String,
    pub new_message: Option<i64>,
    pub reply: Option<i64>,
}

/// Email signatures: several named ones per account, and per account a default for new messages
/// and one for replies and forwards.
impl Cache {
    /// Every signature, by account and creation.
    pub fn signatures(&self) -> MailResult<Vec<StoredSignature>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "select id, account_id, name, html from signatures order by account_id, id",
            )?;
            stmt.query_map([], |r| {
                Ok(StoredSignature {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    name: r.get(2)?,
                    html: r.get(3)?,
                })
            })?
            .collect()
        })
    }

    pub fn signature(&self, id: i64) -> MailResult<Option<StoredSignature>> {
        Ok(self.signatures()?.into_iter().find(|s| s.id == id))
    }

    pub fn signature_count(&self, account: &str) -> MailResult<usize> {
        self.with(|c| {
            c.query_row(
                "select count(*) from signatures where account_id = ?1",
                params![account],
                |r| r.get::<_, i64>(0),
            )
        })
        .map(|n| n.max(0) as usize)
    }

    /// Creates a signature (`id` `None`) or updates one of the same account; returns its id, or
    /// `None` when `id` names no signature of that account.
    pub fn save_signature(
        &self,
        id: Option<i64>,
        account: &str,
        name: &str,
        html: &str,
        now: i64,
    ) -> MailResult<Option<i64>> {
        self.with(|c| match id {
            None => {
                c.execute(
                    "insert into signatures (account_id, name, html, created_at) values (?1, ?2, ?3, ?4)",
                    params![account, name, html, now],
                )?;
                Ok(Some(c.last_insert_rowid()))
            }
            Some(id) => {
                let changed = c.execute(
                    "update signatures set name = ?3, html = ?4 where id = ?1 and account_id = ?2",
                    params![id, account, name, html],
                )?;
                Ok((changed > 0).then_some(id))
            }
        })
    }

    /// Deletes a signature; a default that named it becomes none.
    pub fn delete_signature(&self, id: i64) -> MailResult<bool> {
        self.with(|c| {
            c.execute("delete from signatures where id = ?1", params![id])
                .map(|n| n > 0)
        })
    }

    /// Every account's defaults (accounts without any are left out).
    pub fn signature_defaults(&self) -> MailResult<Vec<SignatureDefaults>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "select account_id, new_message, reply from signature_defaults order by account_id",
            )?;
            stmt.query_map([], |r| {
                Ok(SignatureDefaults {
                    account_id: r.get(0)?,
                    new_message: r.get(1)?,
                    reply: r.get(2)?,
                })
            })?
            .collect()
        })
    }

    /// Sets an account's defaults. Returns false (and changes nothing) when one of them is not a
    /// signature of that account.
    pub fn set_signature_defaults(&self, defaults: &SignatureDefaults) -> MailResult<bool> {
        self.with(|c| {
            for id in [defaults.new_message, defaults.reply].into_iter().flatten() {
                let owned: bool = c.query_row(
                    "select exists (select 1 from signatures where id = ?1 and account_id = ?2)",
                    params![id, defaults.account_id],
                    |r| r.get(0),
                )?;
                if !owned {
                    return Ok(false);
                }
            }
            c.execute(
                "insert into signature_defaults (account_id, new_message, reply) values (?1, ?2, ?3)
                 on conflict (account_id) do update set new_message = excluded.new_message, reply = excluded.reply",
                params![defaults.account_id, defaults.new_message, defaults.reply],
            )?;
            Ok(true)
        })
    }
}

/// Opens `path` keyed with the raw 256-bit key (no passphrase derivation) and checks the key by
/// reading the schema: a wrong key or an unencrypted file fails with `SQLITE_NOTADB`.
fn open_encrypted(path: &Path, key: &StoreKey) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    // Defense against a build without SQLCipher, where `PRAGMA key` is silently ignored and the
    // store would be written in plain text.
    let cipher: Option<String> = conn
        .query_row("pragma cipher_version", [], |r| r.get(0))
        .optional()?;
    if cipher.is_none_or(|v| v.is_empty()) {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISUSE),
            Some("SQLite was built without SQLCipher".into()),
        ));
    }
    let hex = Zeroizing::new(key.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let pragma = Zeroizing::new(format!("pragma key = \"x'{}'\";", hex.as_str()));
    conn.execute_batch(&pragma)?;
    conn.query_row("select count(*) from sqlite_schema", [], |r| {
        r.get::<_, i64>(0)
    })?;
    Ok(conn)
}

fn is_not_a_database(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase)
}

fn starts_with_plain_header(path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok()
        && &header == PLAIN_SQLITE_HEADER
}

/// Deletes the store and its companion files, overwriting them first (best effort).
fn remove_store_files(dir: &Path) {
    at_rest::remove_file_scrubbed(&dir.join(CACHE_FILE));
    for suffix in COMPANION_SUFFIXES {
        at_rest::remove_file_scrubbed(&dir.join(format!("{CACHE_FILE}{suffix}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_of_the_previous_detector_with_invites_or_unnamed_attachments_are_dropped() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        let rows = [
            (r#"{"invite":"BEGIN:VCALENDAR","attachments":[]}"#, 0),
            (
                r#"{"invite":null,"attachments":[{"name":"attachment"}]}"#,
                0,
            ),
            (
                r#"{"invite":null,"attachments":[{"name":"report.pdf"}]}"#,
                0,
            ),
            (r#"{"invite":"BEGIN:VCALENDAR","attachments":[]}"#, 1),
        ];
        for (inspection, local_only) in rows {
            conn.execute(
                "insert into messages (account_id, folder, date, inspection, local_only) values ('acc', 'inbox', 1, ?1, ?2)",
                params![inspection, local_only],
            )
            .unwrap();
        }
        let cache = Cache::from_connection(conn).unwrap();
        let kept = |cache: &Cache| -> Vec<bool> {
            cache
                .with(|c| {
                    let mut stmt =
                        c.prepare("select inspection is not null from messages order by id")?;
                    stmt.query_map([], |r| r.get(0))?.collect()
                })
                .unwrap()
        };
        assert_eq!(vec![false, false, true, true], kept(&cache));

        // Once only: results stored by this version stay.
        cache
            .with(|c| {
                c.execute(
                    "update messages set inspection = '{\"invite\":\"x\"}' where id = 1",
                    [],
                )
            })
            .unwrap();
        let conn = cache.conn.into_inner().unwrap();
        let cache = Cache::from_connection(conn).unwrap();
        assert_eq!(vec![true, false, true, true], kept(&cache));
    }

    #[test]
    fn staged_files_follow_their_draft() {
        let cache = Cache::in_memory().unwrap();
        let drafts = rf(&cache, "acc", FolderRole::Drafts);
        let draft = cache
            .save_local(
                None,
                "acc",
                drafts,
                1,
                ("", "you@example.com"),
                "",
                "",
                "s",
                "",
                Some("t"),
                None,
                false,
            )
            .unwrap();
        let a = cache
            .stage_file("acc", "a.pdf", "application/pdf", b"%PDF", 100)
            .unwrap();
        let b = cache
            .stage_file("acc", "b.txt", "text/plain", b"bb", 100)
            .unwrap();
        let other = cache
            .stage_file("other", "c.txt", "text/plain", b"c", 100)
            .unwrap();

        // Only the account's free files (or the draft's own) are found, in the order asked.
        let found = cache
            .staged_files("acc", None, &[b, other, a], true)
            .unwrap();
        assert_eq!(found.iter().map(|f| f.id).collect::<Vec<_>>(), [b, a]);
        assert_eq!(found[1].data, b"%PDF");
        assert_eq!(found[1].size, 4);
        assert!(
            cache.staged_files("acc", None, &[a], false).unwrap()[0]
                .data
                .is_empty()
        );

        cache
            .set_draft_content(
                draft,
                "acc",
                "x@example.org",
                Some("<p>t</p>"),
                Some(&ReplyRef {
                    message_id: "42".into(),
                    kind: ReplyKind::ReplyAll,
                }),
                &[a, b, other],
            )
            .unwrap();
        assert_eq!(
            cache.draft_content(draft).unwrap(),
            StoredDraft {
                bcc: "x@example.org".into(),
                html: Some("<p>t</p>".into()),
                reply_to: Some(ReplyRef {
                    message_id: "42".into(),
                    kind: ReplyKind::ReplyAll,
                }),
                attachments: vec![a, b],
            }
        );
        assert_eq!(cache.staged_bytes("acc").unwrap(), 4 + 2);
        // Linked files are no longer free for another draft, but still found for this one.
        assert_eq!(
            cache
                .staged_files("acc", Some(draft), &[a], true)
                .unwrap()
                .len(),
            1
        );
        assert!(
            cache
                .staged_files("acc", Some(draft + 1), &[a], true)
                .unwrap()
                .is_empty()
        );

        // Saving again without a file deletes it.
        cache
            .set_draft_content(draft, "acc", "", None, None, &[b])
            .unwrap();
        assert_eq!(
            cache.draft_content(draft).unwrap(),
            StoredDraft {
                attachments: vec![b],
                ..StoredDraft::default()
            }
        );
        assert!(
            cache
                .staged_files("acc", Some(draft), &[a], true)
                .unwrap()
                .is_empty()
        );

        // Old free files are purged; deleting the draft deletes its files and content.
        assert_eq!(
            cache.purge_staged(101).unwrap(),
            1,
            "the other account's free file"
        );
        cache.delete(&[draft]).unwrap();
        assert_eq!(cache.draft_content(draft).unwrap(), StoredDraft::default());
        assert!(
            cache
                .staged_files("acc", Some(draft), &[b], true)
                .unwrap()
                .is_empty()
        );
    }

    /// The account's folder with this role (created when missing).
    fn rf(cache: &Cache, account: &str, role: FolderRole) -> FolderId {
        cache.ensure_role_folder(account, role).unwrap()
    }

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
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
                &header(1, "<1@example.com>"),
            )
            .unwrap();
        let (b, _) = cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
                &header(2, "<2@example.com>"),
            )
            .unwrap();
        assert!(new_a);
        let (again, new_again) = cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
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
        assert_eq!(
            cache
                .uids(rf(&cache, "acc", FolderRole::Inbox))
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_moved_message_keeps_its_id_when_the_server_copy_arrives() {
        let cache = Cache::in_memory().unwrap();
        let (id, _) = cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
                &header(7, "<m@example.com>"),
            )
            .unwrap();
        cache
            .mark_moved(id, rf(&cache, "acc", FolderRole::Archive), None)
            .unwrap();
        let (adopted, new) = cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Archive),
                &header(70, "<m@example.com>"),
            )
            .unwrap();
        assert_eq!((adopted, new), (id, false));
        let m = cache.get(id).unwrap().unwrap();
        assert_eq!((m.role, m.uid), (Some(FolderRole::Archive), Some(70)));
    }

    #[test]
    fn uid_validity_reset_keeps_local_drafts() {
        let cache = Cache::in_memory().unwrap();
        cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Drafts),
                &header(1, "<1@example.com>"),
            )
            .unwrap();
        let local = cache
            .save_local(
                None,
                "acc",
                rf(&cache, "acc", FolderRole::Drafts),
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
        cache
            .clear_folder(rf(&cache, "acc", FolderRole::Drafts))
            .unwrap();
        let ids: Vec<_> = cache.list().unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![local]);
    }

    #[test]
    fn failed_inspections_are_forgotten_so_they_are_checked_again() {
        let cache = Cache::in_memory().unwrap();
        let inbox = rf(&cache, "acc", FolderRole::Inbox);
        let (failed, _) = cache
            .upsert_header("acc", inbox, &header(1, "<1@example.com>"))
            .unwrap();
        let (fine, _) = cache
            .upsert_header("acc", inbox, &header(2, "<2@example.com>"))
            .unwrap();
        let failure =
            serde_json::to_string(&tabellarius_mail_security::Inspection::unchecked_failure())
                .unwrap();
        cache.store_body(failed, b"x", &failure, "").unwrap();
        cache.store_body(fine, b"y", "{}", "").unwrap();
        assert_eq!(cache.forget_failed_inspections().unwrap(), 1);
        assert_eq!(cache.get(failed).unwrap().unwrap().inspection, None);
        assert_eq!(
            cache.get(fine).unwrap().unwrap().inspection.as_deref(),
            Some("{}")
        );
    }

    #[test]
    fn failed_inspections_are_rechecked_once_per_build() {
        let cache = Cache::in_memory().unwrap();
        let inbox = rf(&cache, "acc", FolderRole::Inbox);
        let (failed, _) = cache
            .upsert_header("acc", inbox, &header(1, "<1@example.com>"))
            .unwrap();
        let failure =
            serde_json::to_string(&tabellarius_mail_security::Inspection::unchecked_failure())
                .unwrap();
        cache.store_body(failed, b"x", &failure, "").unwrap();
        assert_eq!(
            cache
                .forget_failed_inspections_once("1.0.0", || true)
                .unwrap(),
            Some(1)
        );
        // The same build failing on it again keeps the result: no scan on the next start.
        cache.store_body(failed, b"x", &failure, "").unwrap();
        assert_eq!(
            cache
                .forget_failed_inspections_once("1.0.0", || true)
                .unwrap(),
            None
        );
        assert!(cache.get(failed).unwrap().unwrap().inspection.is_some());
        // A new build checks it again.
        assert_eq!(
            cache
                .forget_failed_inspections_once("1.0.1", || true)
                .unwrap(),
            Some(1)
        );
        assert_eq!(cache.get(failed).unwrap().unwrap().inspection, None);
    }

    #[test]
    fn the_recheck_walks_the_table_in_ranges_and_can_be_stopped() {
        let cache = Cache::in_memory().unwrap();
        let inbox = rf(&cache, "acc", FolderRole::Inbox);
        let failure =
            serde_json::to_string(&tabellarius_mail_security::Inspection::unchecked_failure())
                .unwrap();
        let total = RECHECK_CHUNK as u32 * 2 + 7;
        for n in 0..total {
            let (id, _) = cache
                .upsert_header("acc", inbox, &header(n + 1, &format!("<{n}@example.com>")))
                .unwrap();
            let json = if n % 2 == 0 { failure.as_str() } else { "{}" };
            cache.store_body(id, b"x", json, "").unwrap();
        }
        // Stopped before the end: nothing marked, so the next start scans again.
        let asked = std::cell::Cell::new(0);
        let stop_after_one = || {
            asked.set(asked.get() + 1);
            asked.get() <= 1
        };
        assert_eq!(
            cache
                .forget_failed_inspections_once("2.0.0", stop_after_one)
                .unwrap(),
            None
        );
        assert_eq!(
            cache
                .forget_failed_inspections_once("2.0.0", || true)
                .unwrap(),
            Some((total as usize).div_ceil(2) - RECHECK_CHUNK as usize / 2)
        );
        assert_eq!(
            cache
                .forget_failed_inspections_once("2.0.0", || true)
                .unwrap(),
            None
        );
    }

    #[test]
    fn bodies_over_the_cap_keep_the_result_but_not_the_raw_bytes() {
        let cache = Cache::in_memory().unwrap();
        let (id, _) = cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
                &header(1, "<1@example.com>"),
            )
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
            .upsert_header(
                "a",
                rf(&cache, "a", FolderRole::Inbox),
                &header(1, "<1@example.com>"),
            )
            .unwrap();
        cache
            .upsert_header(
                "b",
                rf(&cache, "b", FolderRole::Inbox),
                &header(1, "<1@example.com>"),
            )
            .unwrap();
        cache
            .set_folder_state(
                rf(&cache, "a", FolderRole::Inbox),
                &FolderState {
                    uid_validity: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        cache.trust_sender("a", "x@example.com", 1).unwrap();
        cache.trust_sender("b", "x@example.com", 1).unwrap();
        cache.delete_account("a").unwrap();
        assert!(cache.list().unwrap().iter().all(|m| m.account_id == "b"));
        assert!(cache.role_folder("a", FolderRole::Inbox).unwrap().is_none());
        assert!(cache.folders().unwrap().iter().all(|f| f.account_id == "b"));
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

    // ---- folder reconcile ------------------------------------------------------------------

    use crate::model::DiscoveredFolder;

    const NOW: i64 = 1_800_000_000;
    const HOUR: i64 = 60 * 60;

    impl Cache {
        /// Reconciles a complete listing at `NOW`.
        fn reconcile_listed(
            &self,
            account: &str,
            folders: &[DiscoveredFolder],
        ) -> MailResult<ReconcileReport> {
            self.reconcile_at(account, folders, true, NOW)
        }

        fn reconcile_at(
            &self,
            account: &str,
            folders: &[DiscoveredFolder],
            complete: bool,
            now: i64,
        ) -> MailResult<ReconcileReport> {
            let listing = FolderListing {
                folders: folders.to_vec(),
                complete,
                subscriptions_known: true,
            };
            self.reconcile_folders(account, &listing, now)
        }

        fn missing_count(&self, id: FolderId) -> i64 {
            self.with(|c| {
                c.query_row(
                    "select missing_count from mail_folders where id = ?1",
                    params![id.0],
                    |r| r.get(0),
                )
            })
            .unwrap()
        }
    }

    fn listed(remote: &str, parent: Option<&str>, role: Option<FolderRole>) -> DiscoveredFolder {
        DiscoveredFolder {
            remote_id: remote.into(),
            parent_remote_id: parent.map(str::to_string),
            name: remote.rsplit('/').next().unwrap().into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            subscribed: true,
            unread: None,
            total: None,
        }
    }

    fn by_remote(cache: &Cache, account: &str, remote: &str) -> Option<Folder> {
        cache
            .folders()
            .unwrap()
            .into_iter()
            .find(|f| f.account_id == account && f.remote_id.as_deref() == Some(remote))
    }

    #[test]
    fn reconcile_adds_updates_and_marks_vanished_folders_missing_without_losing_mail() {
        let cache = Cache::in_memory().unwrap();
        let first = [
            listed("INBOX", None, Some(FolderRole::Inbox)),
            listed("Clients", None, None),
            listed("Clients/Acme", Some("Clients"), None),
            listed("Old", None, None),
        ];
        cache.reconcile_listed("acc", &first).unwrap();
        cache.reconcile_listed("other", &first[..1]).unwrap();
        let acme = by_remote(&cache, "acc", "Clients/Acme").unwrap();
        let clients = by_remote(&cache, "acc", "Clients").unwrap();
        assert_eq!(acme.parent, Some(clients.id));
        assert_eq!(acme.name, "Acme");
        assert_eq!(
            cache
                .role_folder("acc", FolderRole::Inbox)
                .unwrap()
                .unwrap()
                .remote_id
                .as_deref(),
            Some("INBOX")
        );
        let old = by_remote(&cache, "acc", "Old").unwrap();
        cache
            .upsert_header("acc", old.id, &header(1, "<1@example.com>"))
            .unwrap();
        cache
            .upsert_header("acc", acme.id, &header(1, "<2@example.com>"))
            .unwrap();
        cache.set_folder_counts(acme.id, 3, 10).unwrap();

        // "Old" is not listed, "Clients/Acme" got a sibling; ids stay, counts are kept.
        let second = [
            listed("INBOX", None, Some(FolderRole::Inbox)),
            listed("Clients", None, None),
            listed("Clients/Acme", Some("Clients"), None),
            listed("Clients/Beta", Some("Clients"), None),
        ];
        let report = cache.reconcile_listed("acc", &second).unwrap();
        assert_eq!(
            report,
            ReconcileReport {
                listed: 4,
                newly_missing: 1,
                deleted: 0,
                deletion_skipped: false
            }
        );
        let acme_again = by_remote(&cache, "acc", "Clients/Acme").unwrap();
        assert_eq!(acme_again.id, acme.id);
        assert_eq!((acme_again.unread, acme_again.total), (Some(3), Some(10)));
        assert_eq!(
            cache.missing_count(old.id),
            1,
            "only marked missing for now"
        );
        assert_eq!(cache.list().unwrap().len(), 2, "no cached mail was lost");
        assert!(
            by_remote(&cache, "other", "INBOX").is_some(),
            "other accounts untouched"
        );

        // Listed again: no longer missing.
        cache.reconcile_listed("acc", &first).unwrap();
        assert_eq!(cache.missing_count(old.id), 0);
    }

    #[test]
    fn a_folder_is_deleted_only_after_three_absent_listings_over_a_day() {
        let cache = Cache::in_memory().unwrap();
        let with_old = [
            listed("INBOX", None, Some(FolderRole::Inbox)),
            listed("Keep", None, None),
            listed("Old", None, None),
        ];
        let without = &with_old[..2];
        cache.reconcile_at("acc", &with_old, true, NOW).unwrap();
        let old = by_remote(&cache, "acc", "Old").unwrap();
        cache
            .upsert_header("acc", old.id, &header(1, "<1@example.com>"))
            .unwrap();

        // Three absences within minutes: kept (a day has not passed).
        for minutes in [0, 10, 20, 30] {
            let report = cache
                .reconcile_at("acc", without, true, NOW + minutes * 60)
                .unwrap();
            assert_eq!(report.deleted, 0);
        }
        assert!(by_remote(&cache, "acc", "Old").is_some());
        assert_eq!(cache.missing_count(old.id), 4);

        // A day after it first went missing: deleted with its cached copies.
        let report = cache
            .reconcile_at("acc", without, true, NOW + 24 * HOUR)
            .unwrap();
        assert_eq!(report.deleted, 1);
        assert!(by_remote(&cache, "acc", "Old").is_none());
        assert!(cache.list().unwrap().is_empty());
    }

    #[test]
    fn a_day_of_absence_alone_is_not_enough_without_three_listings() {
        let cache = Cache::in_memory().unwrap();
        let with_old = [
            listed("INBOX", None, Some(FolderRole::Inbox)),
            listed("Old", None, None),
        ];
        cache.reconcile_at("acc", &with_old, true, NOW).unwrap();
        cache
            .reconcile_at("acc", &with_old[..1], true, NOW)
            .unwrap();
        cache
            .reconcile_at("acc", &with_old[..1], true, NOW + 48 * HOUR)
            .unwrap();
        assert!(
            by_remote(&cache, "acc", "Old").is_some(),
            "two listings only"
        );
        cache
            .reconcile_at("acc", &with_old[..1], true, NOW + 49 * HOUR)
            .unwrap();
        assert!(by_remote(&cache, "acc", "Old").is_none());
    }

    #[test]
    fn an_incomplete_or_empty_listing_never_deletes() {
        let cache = Cache::in_memory().unwrap();
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Sent", None, Some(FolderRole::Sent)),
                    listed("Projects", None, None),
                ],
            )
            .unwrap();
        let projects = by_remote(&cache, "acc", "Projects").unwrap();
        cache
            .upsert_header("acc", projects.id, &header(1, "<1@example.com>"))
            .unwrap();
        // A truncated listing, or one whose inbox was added because the server did not list it.
        let only_inbox = [listed("INBOX", None, Some(FolderRole::Inbox))];
        for day in 0..5 {
            let report = cache
                .reconcile_at("acc", &only_inbox, false, NOW + day * 24 * HOUR)
                .unwrap();
            assert!(report.deletion_skipped);
            assert_eq!((report.newly_missing, report.deleted), (0, 0));
        }
        // An empty listing changes nothing at all.
        let report = cache.reconcile_at("acc", &[], true, NOW).unwrap();
        assert!(report.deletion_skipped);
        assert_eq!(cache.missing_count(projects.id), 0);
        assert_eq!(cache.list().unwrap().len(), 1);
        assert_eq!(
            cache
                .role_folder("acc", FolderRole::Sent)
                .unwrap()
                .and_then(|f| f.remote_id)
                .as_deref(),
            Some("Sent"),
            "roles of folders it did not name are kept"
        );
    }

    #[test]
    fn a_listing_that_drops_too_many_folders_marks_none_missing() {
        let cache = Cache::in_memory().unwrap();
        let mut all = vec![listed("INBOX", None, Some(FolderRole::Inbox))];
        for n in 0..10 {
            all.push(listed(&format!("F{n}"), None, None));
        }
        cache.reconcile_listed("acc", &all).unwrap();
        let ids: Vec<FolderId> = (0..10)
            .map(|n| by_remote(&cache, "acc", &format!("F{n}")).unwrap().id)
            .collect();

        // Six at once (more than five): a glitch, nothing marked.
        let report = cache.reconcile_listed("acc", &all[..5]).unwrap();
        assert!(report.deletion_skipped);
        assert!(ids.iter().all(|id| cache.missing_count(*id) == 0));

        // More than half of a small tree at once: also refused.
        let small = Cache::in_memory().unwrap();
        small.reconcile_listed("acc", &all[..4]).unwrap();
        let report = small.reconcile_listed("acc", &all[..1]).unwrap();
        assert!(report.deletion_skipped, "3 of 4 folders dropped");

        // A few at a time is normal housekeeping.
        let report = cache.reconcile_listed("acc", &all[..9]).unwrap();
        assert_eq!((report.deletion_skipped, report.newly_missing), (false, 2));
    }

    #[test]
    fn local_drafts_in_a_deleted_folder_move_to_drafts() {
        let cache = Cache::in_memory().unwrap();
        let with_old = [
            listed("INBOX", None, Some(FolderRole::Inbox)),
            listed("Drafts", None, Some(FolderRole::Drafts)),
            listed("Old", None, None),
        ];
        cache.reconcile_at("acc", &with_old, true, NOW).unwrap();
        let old = by_remote(&cache, "acc", "Old").unwrap();
        let draft = cache
            .save_local(
                None,
                "acc",
                old.id,
                1,
                ("You", "you@example.com"),
                "",
                "",
                "Kept draft",
                "",
                Some("text"),
                None,
                false,
            )
            .unwrap();
        cache
            .upsert_header("acc", old.id, &header(1, "<1@example.com>"))
            .unwrap();
        for hours in [0, 12, 24] {
            cache
                .reconcile_at("acc", &with_old[..2], true, NOW + hours * HOUR)
                .unwrap();
        }
        assert!(by_remote(&cache, "acc", "Old").is_none());
        let drafts = cache
            .role_folder("acc", FolderRole::Drafts)
            .unwrap()
            .unwrap();
        let kept = cache.get(draft).unwrap().expect("the local draft survives");
        assert_eq!(kept.folder, drafts.id);
        assert_eq!(cache.list().unwrap().len(), 1, "server copies went");

        // Without a Drafts folder, one is kept on this PC for it.
        let lone = Cache::in_memory().unwrap();
        let listing = [
            listed("INBOX", None, Some(FolderRole::Inbox)),
            listed("Old", None, None),
        ];
        lone.reconcile_at("acc", &listing, true, NOW).unwrap();
        let old = by_remote(&lone, "acc", "Old").unwrap();
        let draft = lone
            .save_local(
                None,
                "acc",
                old.id,
                1,
                ("You", "you@example.com"),
                "",
                "",
                "Kept draft",
                "",
                Some("text"),
                None,
                false,
            )
            .unwrap();
        for hours in [0, 12, 24] {
            lone.reconcile_at("acc", &listing[..1], true, NOW + hours * HOUR)
                .unwrap();
        }
        let kept = lone.get(draft).unwrap().expect("the local draft survives");
        assert_eq!(kept.role, Some(FolderRole::Drafts));
    }

    #[test]
    fn reconcile_moves_roles_and_merges_a_local_only_role_folder() {
        let cache = Cache::in_memory().unwrap();
        // A local draft saved before the server's Drafts folder was known.
        let local_drafts = rf(&cache, "acc", FolderRole::Drafts);
        let draft = cache
            .save_local(
                None,
                "acc",
                local_drafts,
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
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Drafts", None, Some(FolderRole::Drafts)),
                    listed("Sent", None, Some(FolderRole::Sent)),
                    listed("Sent Items", None, None),
                ],
            )
            .unwrap();
        let drafts = cache
            .role_folder("acc", FolderRole::Drafts)
            .unwrap()
            .unwrap();
        assert_eq!(drafts.id, local_drafts, "the local folder was adopted");
        assert_eq!(drafts.remote_id.as_deref(), Some("Drafts"));
        assert_eq!(cache.get(draft).unwrap().unwrap().folder, drafts.id);

        // The server now marks "Sent Items" as \Sent: the role moves, "Sent" becomes custom.
        let sent = by_remote(&cache, "acc", "Sent").unwrap();
        cache
            .upsert_header("acc", sent.id, &header(1, "<s@example.com>"))
            .unwrap();
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Drafts", None, Some(FolderRole::Drafts)),
                    listed("Sent", None, None),
                    listed("Sent Items", None, Some(FolderRole::Sent)),
                ],
            )
            .unwrap();
        assert_eq!(by_remote(&cache, "acc", "Sent").unwrap().role, None);
        assert_eq!(
            cache
                .role_folder("acc", FolderRole::Sent)
                .unwrap()
                .unwrap()
                .remote_id
                .as_deref(),
            Some("Sent Items")
        );
        let moved = cache
            .list()
            .unwrap()
            .into_iter()
            .find(|m| m.subject == "Message 1")
            .unwrap();
        assert_eq!(
            (moved.folder, moved.role),
            (sent.id, None),
            "kept, now in a custom folder"
        );
    }

    #[test]
    fn a_renamed_role_folder_is_adopted_and_synced_again() {
        let cache = Cache::in_memory().unwrap();
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Trash", None, Some(FolderRole::Trash)),
                ],
            )
            .unwrap();
        let trash = cache
            .role_folder("acc", FolderRole::Trash)
            .unwrap()
            .unwrap();
        cache
            .upsert_header("acc", trash.id, &header(4, "<t@example.com>"))
            .unwrap();
        cache.set_folder_state(trash.id, &inbox()).unwrap();
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Deleted", None, Some(FolderRole::Trash)),
                ],
            )
            .unwrap();
        let renamed = cache
            .role_folder("acc", FolderRole::Trash)
            .unwrap()
            .unwrap();
        assert_eq!(renamed.id, trash.id);
        assert_eq!(renamed.remote_id.as_deref(), Some("Deleted"));
        assert_eq!(cache.folder_state(trash.id).unwrap(), None);
        assert!(
            cache.list().unwrap().is_empty(),
            "old copies dropped, synced again"
        );
    }

    #[test]
    fn an_incomplete_listing_never_moves_a_role_folder_or_drops_its_mail() {
        let cache = Cache::in_memory().unwrap();
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Sent", None, Some(FolderRole::Sent)),
                ],
            )
            .unwrap();
        let sent = by_remote(&cache, "acc", "Sent").unwrap();
        cache
            .upsert_header("acc", sent.id, &header(1, "<s@example.com>"))
            .unwrap();
        cache.set_folder_state(sent.id, &inbox()).unwrap();

        // A partial listing leaves out "Sent" but names another folder mapped to Sent.
        let report = cache
            .reconcile_at(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Sent Messages", None, Some(FolderRole::Sent)),
                ],
                false,
                NOW,
            )
            .unwrap();
        assert_eq!((report.newly_missing, report.deleted), (0, 0));
        let kept = cache.role_folder("acc", FolderRole::Sent).unwrap().unwrap();
        assert_eq!(kept.id, sent.id, "the stored Sent folder keeps its role");
        assert_eq!(kept.remote_id.as_deref(), Some("Sent"));
        assert!(cache.folder_state(sent.id).unwrap().is_some());
        let other = by_remote(&cache, "acc", "Sent Messages").expect("a plain folder");
        assert_ne!(other.id, sent.id);
        assert_eq!(other.role, None);
        let cached = cache.list().unwrap();
        assert_eq!(cached.len(), 1, "the cached copy survives");
        assert_eq!(cached[0].folder, sent.id);

        // A complete listing then adopts the new folder for the role.
        cache
            .reconcile_listed(
                "acc",
                &[
                    listed("INBOX", None, Some(FolderRole::Inbox)),
                    listed("Sent Messages", None, Some(FolderRole::Sent)),
                ],
            )
            .unwrap();
        assert_eq!(
            cache
                .role_folder("acc", FolderRole::Sent)
                .unwrap()
                .unwrap()
                .remote_id
                .as_deref(),
            Some("Sent Messages")
        );
    }

    #[test]
    fn a_listing_without_an_inbox_changes_nothing() {
        let cache = Cache::in_memory().unwrap();
        cache
            .reconcile_listed("acc", &[listed("INBOX", None, Some(FolderRole::Inbox))])
            .unwrap();
        cache.reconcile_listed("acc", &[]).unwrap();
        cache
            .reconcile_listed("acc", &[listed("Other", None, None)])
            .unwrap();
        let folders = cache.folders().unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].remote_id.as_deref(), Some("INBOX"));
    }

    // ---- schema 2 → 3 --------------------------------------------------------------------

    /// The version 2 schema, frozen as it shipped.
    const V2_SCHEMA: &str = include_str!("../tests/fixtures/cache-v2-schema.sql");

    /// A version 2 store: an IMAP account with synced Inbox and Archive, a Graph account with a
    /// delta link, a local draft of an account without a Drafts folder, trusted senders.
    fn v2_store() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V2_SCHEMA).unwrap();
        conn.execute_batch(
            "insert into folders values ('imap', 'inbox', 'INBOX', 7, 99, null);
             insert into folders values ('imap', 'archive', 'Archive', 8, null, null);
             insert into folders values ('ms', 'inbox', 'AAMkInbox=', null, null, 'https://graph.example.com/delta?token=1');
             insert into messages (id, account_id, folder, uid, message_id, date, subject, inspection, raw, raw_size)
                 values (5, 'imap', 'inbox', 11, 'a@example.com', 100, 'Inbox one', '{\"preview\":\"kept\"}', x'6869', 2);
             insert into messages (id, account_id, folder, uid, message_id, date, subject)
                 values (9, 'imap', 'archive', 3, 'b@example.com', 50, 'Archived');
             insert into messages (id, account_id, folder, remote_id, date, subject)
                 values (12, 'ms', 'inbox', 'AAMkMsg=', 70, 'Graph one');
             insert into messages (id, account_id, folder, date, subject, local_only, draft_text)
                 values (20, 'imap', 'drafts', 80, 'Local draft', 1, 'text');
             insert into trusted_senders values ('imap', 'ana@example.org', 1);
             insert into accounts values ('imap', 0, '{}');
             insert into meta values ('inspector', 2);
             pragma user_version = 2;",
        )
        .unwrap();
        conn
    }

    #[test]
    fn a_version_2_store_keeps_message_ids_results_trust_and_sync_state() {
        let cache = Cache::from_connection(v2_store()).unwrap();
        let version: i32 = cache
            .with(|c| c.pragma_query_value(None, "user_version", |r| r.get(0)))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);

        let messages = cache.list().unwrap();
        let by_id = |id: i64| messages.iter().find(|m| m.id == id).unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(by_id(5).role, Some(FolderRole::Inbox));
        assert_eq!(by_id(5).uid, Some(11));
        assert_eq!(
            by_id(5).inspection.as_deref(),
            Some("{\"preview\":\"kept\"}")
        );
        assert_eq!(cache.raw(5).unwrap().as_deref(), Some(&b"hi"[..]));
        assert_eq!(by_id(9).role, Some(FolderRole::Archive));
        assert_eq!(by_id(12).role, Some(FolderRole::Inbox));
        assert_ne!(by_id(12).folder, by_id(5).folder, "one inbox per account");
        assert_eq!(by_id(20).role, Some(FolderRole::Drafts));
        assert_eq!(by_id(20).folder_key(), FolderKey::Role(FolderRole::Drafts));

        // No resync: the folders keep their state and server ids.
        let inbox = cache
            .role_folder("imap", FolderRole::Inbox)
            .unwrap()
            .unwrap();
        assert_eq!(inbox.remote_id.as_deref(), Some("INBOX"));
        assert_eq!(
            cache.folder_state(inbox.id).unwrap(),
            Some(FolderState {
                uid_validity: Some(7),
                highest_modseq: Some(99),
                delta_link: None,
            })
        );
        let graph_inbox = cache.role_folder("ms", FolderRole::Inbox).unwrap().unwrap();
        assert_eq!(graph_inbox.remote_id.as_deref(), Some("AAMkInbox="));
        assert_eq!(
            cache
                .folder_state(graph_inbox.id)
                .unwrap()
                .unwrap()
                .delta_link
                .as_deref(),
            Some("https://graph.example.com/delta?token=1")
        );
        // The local draft's folder exists only on this PC.
        let drafts = cache
            .role_folder("imap", FolderRole::Drafts)
            .unwrap()
            .unwrap();
        assert_eq!(
            (drafts.remote_id, cache.folder_state(drafts.id).unwrap()),
            (None, None)
        );

        assert_eq!(cache.trusted_senders().unwrap().len(), 1);
        let (tables, old_indexes): (Vec<String>, i64) = cache
            .with(|c| {
                let mut stmt = c.prepare("select name from sqlite_schema where type = 'table'")?;
                let tables = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
                let old = c.query_row(
                    "select count(*) from sqlite_schema where name in ('messages_list', 'messages_uid')",
                    [],
                    |r| r.get(0),
                )?;
                Ok((tables, old))
            })
            .unwrap();
        assert!(!tables.iter().any(|t| t == "folders"), "{tables:?}");
        assert_eq!(old_indexes, 0);

        // New rows go next to the old ones; reopening changes nothing.
        let (id, new) = cache
            .upsert_header("imap", inbox.id, &header(12, "<c@example.com>"))
            .unwrap();
        assert!(new && id > 20);
        let conn = cache.conn.into_inner().unwrap();
        let cache = Cache::from_connection(conn).unwrap();
        assert_eq!(cache.list().unwrap().len(), 5);
        assert_eq!(cache.folders().unwrap().len(), 4);
    }

    #[test]
    fn a_pre_release_version_3_store_gets_the_absence_columns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "create table mail_folders (id integer primary key autoincrement, account_id text not null, role text,
                 remote_id text, parent_id integer, name text not null default '', delimiter text,
                 selectable integer not null default 1, subscribed integer not null default 1,
                 uid_validity integer, highest_modseq integer, delta_link text, unread integer,
                 total integer, last_synced_at integer);
             insert into mail_folders (account_id, role, remote_id, name) values ('acc', 'inbox', 'INBOX', 'Inbox');
             pragma user_version = 3;",
        )
        .unwrap();
        let cache = Cache::from_connection(conn).unwrap();
        let inbox = cache
            .role_folder("acc", FolderRole::Inbox)
            .unwrap()
            .unwrap();
        assert_eq!(cache.missing_count(inbox.id), 0);
        // Idempotent on the next open.
        let cache = Cache::from_connection(cache.conn.into_inner().unwrap()).unwrap();
        assert_eq!(cache.missing_count(inbox.id), 0);
    }

    /// The tables of a 0.3.0 store (schema version 3, before the composer and signatures).
    const V0_3_0_TABLES: &str = "
        create table mail_folders (id integer primary key autoincrement, account_id text not null, role text,
            remote_id text, parent_id integer, name text not null default '', delimiter text,
            selectable integer not null default 1, subscribed integer not null default 1,
            uid_validity integer, highest_modseq integer, delta_link text, unread integer,
            total integer, last_synced_at integer, missing_since integer, missing_count integer not null default 0);
        create table messages (id integer primary key autoincrement, account_id text not null,
            folder text not null default '', folder_id integer references mail_folders (id) on delete cascade,
            uid integer, remote_id text, message_id text, date integer not null,
            from_name text not null default '', from_email text not null default '',
            to_text text not null default '', cc_text text not null default '',
            subject text not null default '', size integer not null default 0,
            unread integer not null default 0, flagged integer not null default 0,
            local_only integer not null default 0, pending integer not null default 0,
            preview text not null default '', inspection text, draft_text text, raw blob,
            raw_size integer not null default 0);
        create table meta (key text primary key, value integer not null);
        create table accounts (id text primary key, position integer not null, config text not null);
        create table trusted_senders (account_id text not null, address text not null,
            added_at integer not null, primary key (account_id, address));
        insert into mail_folders (account_id, role, remote_id, name) values ('acc', 'drafts', 'Drafts', 'Drafts');
        insert into messages (account_id, folder_id, date, subject, local_only, draft_text)
            values ('acc', 1, 1700000000, 'Old draft', 1, 'Kept text');
        insert into trusted_senders values ('acc', 'ana@example.org', 1700000000);
        insert into meta values ('inspector', 2);
        pragma user_version = 3;";

    #[test]
    fn a_0_3_0_store_opens_with_the_composer_and_signature_tables() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V0_3_0_TABLES).unwrap();
        let cache = Cache::from_connection(conn).unwrap();
        // Its data is kept.
        let list = cache.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "Old draft");
        let draft = list[0].id;
        assert_eq!(cache.trusted_senders().unwrap().len(), 1);
        // The new tables work.
        let file = cache
            .stage_file("acc", "a.txt", "text/plain", b"hi", 1)
            .unwrap();
        cache
            .set_draft_content(draft, "acc", "", Some("<p>x</p>"), None, &[file])
            .unwrap();
        assert_eq!(cache.draft_content(draft).unwrap().attachments, vec![file]);
        let sig = cache
            .save_signature(None, "acc", "Work", "<p>Ana</p>", 1)
            .unwrap()
            .unwrap();
        assert!(
            cache
                .set_signature_defaults(&SignatureDefaults {
                    account_id: "acc".into(),
                    new_message: Some(sig),
                    reply: None,
                })
                .unwrap()
        );
        // The version stays 3, so a 0.3 build (an update rolled back) still opens the store.
        let version: i32 = cache
            .with(|c| c.pragma_query_value(None, "user_version", |r| r.get(0)))
            .unwrap();
        assert_eq!(version, 3);
        // Reopening is idempotent and keeps everything.
        let cache = Cache::from_connection(cache.conn.into_inner().unwrap()).unwrap();
        assert_eq!(cache.signatures().unwrap().len(), 1);
        assert_eq!(
            cache.draft_content(draft).unwrap().html.as_deref(),
            Some("<p>x</p>")
        );
    }

    #[test]
    fn signatures_belong_to_their_account_and_defaults_follow_deletes() {
        let cache = Cache::in_memory().unwrap();
        let work = cache
            .save_signature(None, "acc", "Work", "<p>Ana, work</p>", 1)
            .unwrap()
            .unwrap();
        let short = cache
            .save_signature(None, "acc", "Short", "<p>A.</p>", 2)
            .unwrap()
            .unwrap();
        let other = cache
            .save_signature(None, "other", "Home", "<p>Ana</p>", 3)
            .unwrap()
            .unwrap();
        assert_eq!(cache.signature_count("acc").unwrap(), 2);

        // Renaming keeps the id; another account's id is not touched.
        assert_eq!(
            cache
                .save_signature(Some(work), "acc", "Office", "<p>Ana, office</p>", 4)
                .unwrap(),
            Some(work)
        );
        assert_eq!(
            cache
                .save_signature(Some(other), "acc", "Stolen", "<p>x</p>", 5)
                .unwrap(),
            None
        );
        assert_eq!(cache.signature(other).unwrap().unwrap().name, "Home");
        assert_eq!(cache.signature(work).unwrap().unwrap().name, "Office");

        let defaults = SignatureDefaults {
            account_id: "acc".into(),
            new_message: Some(work),
            reply: Some(short),
        };
        assert!(cache.set_signature_defaults(&defaults).unwrap());
        // A default must be one of the account's own signatures.
        assert!(
            !cache
                .set_signature_defaults(&SignatureDefaults {
                    reply: Some(other),
                    ..defaults.clone()
                })
                .unwrap()
        );
        assert_eq!(cache.signature_defaults().unwrap(), vec![defaults]);

        // Deleting a signature clears the default that named it.
        assert!(cache.delete_signature(short).unwrap());
        assert_eq!(
            cache.signature_defaults().unwrap()[0],
            SignatureDefaults {
                account_id: "acc".into(),
                new_message: Some(work),
                reply: None,
            }
        );
        // Removing the account removes its signatures and defaults.
        cache.delete_account("acc").unwrap();
        assert_eq!(cache.signatures().unwrap().len(), 1);
        assert!(cache.signature_defaults().unwrap().is_empty());
    }

    #[test]
    fn a_store_from_a_newer_version_is_refused() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        let err = Cache::from_connection(conn).err().unwrap();
        assert_eq!(err.code, crate::error::codes::STORAGE);
    }

    #[test]
    fn a_new_store_starts_without_folders_and_creates_role_folders_on_demand() {
        let cache = Cache::in_memory().unwrap();
        assert!(cache.folders().unwrap().is_empty());
        let drafts = cache.ensure_role_folder("acc", FolderRole::Drafts).unwrap();
        assert_eq!(
            cache.ensure_role_folder("acc", FolderRole::Drafts).unwrap(),
            drafts
        );
        assert_ne!(
            cache
                .ensure_role_folder("other", FolderRole::Drafts)
                .unwrap(),
            drafts
        );
        assert_eq!(cache.folder_state(drafts).unwrap(), None);
    }

    // ---- encryption at rest ----------------------------------------------------------------

    use crate::at_rest::testing::FakeProtector;

    const SUBJECT: &str = "Quarterly board minutes";

    fn inbox() -> FolderState {
        FolderState {
            uid_validity: Some(1),
            ..Default::default()
        }
    }

    /// A store in `dir` with one message (subject + raw body) and a folder state.
    fn fill(dir: &Path, protector: &FakeProtector) {
        let (cache, start) = Cache::open(dir, protector).unwrap();
        assert_eq!(start, CacheStart::Created);
        let (id, _) = cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
                &HeaderRow {
                    subject: SUBJECT.into(),
                    ..header(1, "<1@example.com>")
                },
            )
            .unwrap();
        let raw = format!("Subject: {SUBJECT}\r\n\r\nbody");
        cache
            .store_body(id, raw.as_bytes(), "{}", "preview")
            .unwrap();
        cache
            .set_folder_state(rf(&cache, "acc", FolderRole::Inbox), &inbox())
            .unwrap();
    }

    fn any_file_contains(dir: &Path, needle: &[u8]) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            std::fs::read(entry.unwrap().path())
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false)
        })
    }

    #[test]
    fn a_new_encrypted_store_has_the_whole_current_schema() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, start) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        assert_eq!(start, CacheStart::Created);
        let (tables, version, inspector) = cache
            .with(|c| {
                let mut stmt =
                    c.prepare("select name from sqlite_schema where type = 'table' order by name")?;
                let tables: Vec<String> = stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                let version: i32 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
                let inspector: i64 =
                    c.query_row("select value from meta where key = 'inspector'", [], |r| {
                        r.get(0)
                    })?;
                Ok((tables, version, inspector))
            })
            .unwrap();
        for table in [
            "accounts",
            "mail_folders",
            "messages",
            "meta",
            "trusted_senders",
        ] {
            assert!(
                tables.iter().any(|t| t == table),
                "{table} missing: {tables:?}"
            );
        }
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(inspector, INSPECTOR_VERSION);
        assert!(cache.trust_sender("acc", "x@example.com", 1).unwrap());
        drop(cache);
        // Reopened with its key: the trusted sender is still there.
        let (cache, start) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        assert_eq!(start, CacheStart::Opened);
        assert_eq!(cache.trusted_senders().unwrap().len(), 1);
    }

    #[test]
    fn the_store_is_encrypted_and_unreadable_without_its_key() {
        let dir = tempfile::tempdir().unwrap();
        fill(dir.path(), &FakeProtector(1));
        let path = dir.path().join(CACHE_FILE);
        assert!(path.exists());
        assert!(!any_file_contains(dir.path(), SUBJECT.as_bytes()));
        assert!(!starts_with_plain_header(&path));

        // Plain SQLite (no key) and a wrong key both fail.
        let plain = Connection::open(&path).unwrap();
        let err = plain
            .query_row("select count(*) from sqlite_schema", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_err();
        assert!(is_not_a_database(&err), "{err}");
        drop(plain);
        let wrong: StoreKey = Zeroizing::new([9u8; at_rest::KEY_LEN]);
        let err = open_encrypted(&path, &wrong).unwrap_err();
        assert!(is_not_a_database(&err), "{err}");

        // The right key opens it.
        let (cache, start) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        assert_eq!(start, CacheStart::Opened);
        assert_eq!(cache.list().unwrap()[0].subject, SUBJECT);
        assert_eq!(
            cache
                .folder_state(rf(&cache, "acc", FolderRole::Inbox))
                .unwrap(),
            Some(inbox())
        );
    }

    #[test]
    fn another_windows_user_gets_an_empty_store_and_a_full_resync() {
        let dir = tempfile::tempdir().unwrap();
        fill(dir.path(), &FakeProtector(1));
        let (cache, start) = Cache::open(dir.path(), &FakeProtector(2)).unwrap();
        assert_eq!(start, CacheStart::Rebuilt(RebuildReason::KeyUnavailable));
        assert!(cache.list().unwrap().is_empty());
        assert!(cache.load_accounts().unwrap().is_empty());
        // No folder state left: the next sync is a full first sync.
        assert!(cache.folders().unwrap().is_empty());
        drop(cache);
        // The new key belongs to the new user; the old one is gone.
        let (_, start) = Cache::open(dir.path(), &FakeProtector(2)).unwrap();
        assert_eq!(start, CacheStart::Opened);
        let (_, start) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        assert_eq!(start, CacheStart::Rebuilt(RebuildReason::KeyUnavailable));
    }

    #[test]
    fn a_damaged_store_is_rebuilt_with_the_same_key() {
        let dir = tempfile::tempdir().unwrap();
        fill(dir.path(), &FakeProtector(1));
        std::fs::write(dir.path().join(CACHE_FILE), vec![0x5a; 8192]).unwrap();
        let (cache, start) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        assert_eq!(start, CacheStart::Rebuilt(RebuildReason::Unreadable));
        assert!(cache.list().unwrap().is_empty());
    }

    #[test]
    fn an_unencrypted_cache_from_an_earlier_version_is_deleted_and_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE);
        {
            let legacy = Connection::open(&path).unwrap();
            legacy.execute_batch(SCHEMA).unwrap();
            legacy
                .execute(
                    "insert into messages (account_id, folder, date, subject) values ('acc', 'inbox', 1, ?1)",
                    params![SUBJECT],
                )
                .unwrap();
        }
        // Companion files an unclean shutdown would leave behind.
        for suffix in ["-wal", "-shm"] {
            std::fs::write(
                dir.path().join(format!("{CACHE_FILE}{suffix}")),
                format!("leftover {SUBJECT}"),
            )
            .unwrap();
        }
        assert!(starts_with_plain_header(&path));

        let (cache, start) = Cache::open(dir.path(), &FakeProtector(1)).unwrap();
        assert_eq!(start, CacheStart::Rebuilt(RebuildReason::Unencrypted));
        assert!(cache.list().unwrap().is_empty());
        cache
            .upsert_header(
                "acc",
                rf(&cache, "acc", FolderRole::Inbox),
                &header(1, "<1@example.com>"),
            )
            .unwrap();
        drop(cache);
        assert!(!starts_with_plain_header(&path));
        assert!(!any_file_contains(dir.path(), SUBJECT.as_bytes()));
    }

    #[test]
    fn accounts_keep_their_order_and_leave_with_their_mail() {
        let cache = Cache::in_memory().unwrap();
        let a = |id: &str| AccountConfig {
            id: id.into(),
            label: id.into(),
            email: format!("{id}@example.com"),
            display_name: String::new(),
            color: String::new(),
            kind: crate::model::AccountKind::Microsoft {
                granted_scopes: vec![],
                broker_account_id: None,
            },
        };
        cache.save_accounts(&[a("b"), a("a"), a("c")]).unwrap();
        let ids = |c: &Cache| -> Vec<String> {
            c.load_accounts()
                .unwrap()
                .into_iter()
                .map(|x| x.id)
                .collect()
        };
        assert_eq!(ids(&cache), ["b", "a", "c"]);
        cache.delete_account("a").unwrap();
        assert_eq!(ids(&cache), ["b", "c"]);
    }
}
