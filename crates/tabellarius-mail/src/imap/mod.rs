//! IMAP adapter: folder discovery, UIDVALIDITY/CONDSTORE-aware incremental sync into the cache,
//! on-demand bodies (BODY.PEEK, never sets \Seen), user actions, and IDLE on the inbox.

pub mod conn;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_imap::types::{Fetch, Flag, NameAttribute};
use futures::TryStreamExt;
use tokio::sync::Mutex;

pub use conn::{ImapSession, MailStream, login, timed};

use crate::cache::{Cache, FolderState};
use crate::error::{MailError, MailResult};
use crate::headers::parse_header_block;
use crate::model::{FolderRole, ImapAccountSettings};

/// Headers kept per folder on the first sync (newest first). Later syncs add every new message.
pub const MAX_HEADERS_INBOX: usize = 5000;
pub const MAX_HEADERS_OTHER: usize = 2000;
const FETCH_CHUNK: usize = 200;
const HEADER_QUERY: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER])";

fn imap_err(e: async_imap::error::Error) -> MailError {
    match e {
        async_imap::error::Error::Io(io) => MailError::connect(io),
        other => MailError::protocol(other),
    }
}

/// Compact UID set ("1:5,9,12:13").
pub fn uid_set(uids: &[u32]) -> String {
    let mut sorted: Vec<u32> = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        out.push(if start == end {
            start.to_string()
        } else {
            format!("{start}:{end}")
        });
        i += 1;
    }
    out.join(",")
}

/// IMAP mailbox names are quoted strings here; reject anything that would need a literal.
fn quoted(name: &str) -> MailResult<String> {
    if name.chars().any(|c| c.is_control()) {
        return Err(MailError::protocol("mailbox name with control characters"));
    }
    // async-imap quotes and escapes mailbox arguments itself.
    Ok(name.to_string())
}

/// Maps a LIST entry to a folder role: SPECIAL-USE attributes first, then common names.
pub fn role_for(
    name: &str,
    delimiter: Option<&str>,
    attributes: &[NameAttribute<'_>],
) -> Option<FolderRole> {
    if name.eq_ignore_ascii_case("INBOX") {
        return Some(FolderRole::Inbox);
    }
    for attribute in attributes {
        match attribute {
            NameAttribute::Sent => return Some(FolderRole::Sent),
            NameAttribute::Drafts => return Some(FolderRole::Drafts),
            NameAttribute::Archive => return Some(FolderRole::Archive),
            NameAttribute::Junk => return Some(FolderRole::Spam),
            NameAttribute::Trash => return Some(FolderRole::Trash),
            _ => {}
        }
    }
    let leaf = delimiter
        .filter(|d| !d.is_empty())
        .and_then(|d| name.rsplit(d).next())
        .unwrap_or(name)
        .to_lowercase();
    match leaf.as_str() {
        "sent" | "sent items" | "sent messages" | "sent mail" | "gesendet" | "enviados"
        | "envoyés" | "elementos enviados" => Some(FolderRole::Sent),
        "drafts" | "draft" | "entwürfe" | "borradores" | "brouillons" => Some(FolderRole::Drafts),
        "archive" | "archives" | "archiv" | "archivo" => Some(FolderRole::Archive),
        "spam" | "junk" | "junk e-mail" | "junk email" | "bulk mail" | "correo no deseado" => {
            Some(FolderRole::Spam)
        }
        "trash"
        | "deleted items"
        | "deleted messages"
        | "bin"
        | "papelera"
        | "papierkorb"
        | "corbeille"
        | "elementos eliminados" => Some(FolderRole::Trash),
        _ => None,
    }
}

/// What one folder sync did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FolderSync {
    pub added: usize,
    pub total: usize,
}

struct CommandSession {
    session: ImapSession,
    selected: Option<String>,
    capabilities: HashSet<String>,
}

/// One IMAP account: settings, password (in memory only while the app runs) and a reusable
/// command connection.
pub struct ImapClient {
    settings: ImapAccountSettings,
    password: zeroize::Zeroizing<String>,
    command: Mutex<Option<CommandSession>>,
    folders: Mutex<Option<HashMap<FolderRole, String>>>,
}

impl ImapClient {
    pub fn new(settings: ImapAccountSettings, password: zeroize::Zeroizing<String>) -> Self {
        Self {
            settings,
            password,
            command: Mutex::new(None),
            folders: Mutex::new(None),
        }
    }

    pub fn settings(&self) -> &ImapAccountSettings {
        &self.settings
    }

    pub(crate) fn password(&self) -> &str {
        &self.password
    }

    /// Logs in and out once (account setup).
    pub async fn test_login(&self) -> MailResult<()> {
        let mut session = login(
            &self.settings.imap,
            &self.settings.username,
            self.password.as_str(),
        )
        .await?;
        let _ = timed(session.logout()).await;
        Ok(())
    }

    async fn open(&self) -> MailResult<CommandSession> {
        let mut session = login(
            &self.settings.imap,
            &self.settings.username,
            self.password.as_str(),
        )
        .await?;
        let capabilities = timed(session.capabilities())
            .await?
            .map_err(imap_err)?
            .iter()
            .filter_map(|c| match c {
                async_imap::types::Capability::Atom(a) => Some(a.to_ascii_uppercase()),
                _ => None,
            })
            .collect();
        Ok(CommandSession {
            session,
            selected: None,
            capabilities,
        })
    }

    /// Runs `f` on the shared command connection (opened on demand); a failed connection is
    /// dropped so the next call reconnects.
    async fn with_session<T>(
        &self,
        f: impl AsyncFnOnce(&mut CommandSession) -> MailResult<T>,
    ) -> MailResult<T> {
        let mut guard = self.command.lock().await;
        if guard.is_none() {
            *guard = Some(self.open().await?);
        }
        let result = f(guard.as_mut().expect("session")).await;
        if result.is_err() {
            *guard = None;
        }
        result
    }

    /// Folder names by role (LIST, cached).
    pub async fn folders(&self) -> MailResult<HashMap<FolderRole, String>> {
        if let Some(known) = self.folders.lock().await.clone() {
            return Ok(known);
        }
        let found = self
            .with_session(async |c| {
                let names: Vec<_> = timed(c.session.list(Some(""), Some("*")))
                    .await?
                    .map_err(imap_err)?
                    .try_collect()
                    .await
                    .map_err(imap_err)?;
                let mut roles = HashMap::new();
                // SPECIAL-USE wins over name matches: two passes.
                for special in [true, false] {
                    for n in &names {
                        if n.attributes()
                            .iter()
                            .any(|a| matches!(a, NameAttribute::NoSelect))
                        {
                            continue;
                        }
                        let attrs: &[NameAttribute<'_>] =
                            if special { n.attributes() } else { &[] };
                        if let Some(role) = role_for(n.name(), n.delimiter(), attrs) {
                            roles.entry(role).or_insert_with(|| n.name().to_string());
                        }
                    }
                }
                // Gmail-style "All Mail" archives by removing from the inbox.
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    roles.entry(FolderRole::Archive)
                    && let Some(all) = names.iter().find(|n| {
                        n.attributes()
                            .iter()
                            .any(|a| matches!(a, NameAttribute::All))
                    })
                {
                    slot.insert(all.name().to_string());
                }
                roles
                    .entry(FolderRole::Inbox)
                    .or_insert_with(|| "INBOX".to_string());
                Ok(roles)
            })
            .await?;
        *self.folders.lock().await = Some(found.clone());
        Ok(found)
    }

    async fn folder_name(&self, role: FolderRole) -> MailResult<String> {
        self.folders().await?.get(&role).cloned().ok_or_else(|| {
            MailError::invalid(format!(
                "This account has no {} folder on the server.",
                role.as_str()
            ))
        })
    }

    /// Syncs one folder's headers and flags into the cache.
    pub async fn sync_folder(
        &self,
        cache: &Cache,
        account: &str,
        role: FolderRole,
        mut progress: impl FnMut(usize, usize) + Send,
    ) -> MailResult<FolderSync> {
        let name = self.folder_name(role).await?;
        let limit = if role == FolderRole::Inbox {
            MAX_HEADERS_INBOX
        } else {
            MAX_HEADERS_OTHER
        };
        self.with_session(async |c| {
            let condstore = c.capabilities.contains("CONDSTORE");
            let mailbox = if condstore {
                timed(c.session.select_condstore(quoted(&name)?)).await?
            } else {
                timed(c.session.select(quoted(&name)?)).await?
            }
            .map_err(imap_err)?;
            c.selected = Some(name.clone());
            let previous = cache.folder_state(account, role)?;
            let validity_changed = previous
                .as_ref()
                .is_some_and(|p| p.uid_validity != mailbox.uid_validity);
            if validity_changed {
                cache.clear_folder(account, role)?;
            }
            let known_modseq = previous
                .as_ref()
                .filter(|_| !validity_changed)
                .and_then(|p| p.highest_modseq);

            // Expunged messages: what the server no longer lists.
            let server: HashSet<u32> = if mailbox.exists == 0 {
                HashSet::new()
            } else {
                timed(c.session.uid_search("ALL"))
                    .await?
                    .map_err(imap_err)?
            };
            let local: HashSet<u32> = cache.uids(account, role)?.into_iter().collect();
            let gone: Vec<u32> = local.difference(&server).copied().collect();
            cache.remove_uids(account, role, &gone)?;

            // New messages, newest first, bounded on the first sync.
            let mut new: Vec<u32> = server.difference(&local).copied().collect();
            new.sort_unstable_by(|a, b| b.cmp(a));
            let budget = if local.is_empty() {
                limit
            } else {
                limit.max(new.len())
            };
            new.truncate(budget);
            let total = new.len();
            let mut added = 0;
            progress(0, total);
            for (i, chunk) in new.chunks(FETCH_CHUNK).enumerate() {
                let fetches: Vec<Fetch> = timed(c.session.uid_fetch(uid_set(chunk), HEADER_QUERY))
                    .await?
                    .map_err(imap_err)?
                    .try_collect()
                    .await
                    .map_err(imap_err)?;
                for fetch in &fetches {
                    let Some(uid) = fetch.uid else { continue };
                    let internal = fetch.internal_date().map(|d| d.timestamp()).unwrap_or(0);
                    let mut header =
                        parse_header_block(fetch.header().unwrap_or_default(), internal);
                    header.uid = Some(uid);
                    header.size = u64::from(fetch.size.unwrap_or(0));
                    let flags: Vec<Flag<'_>> = fetch.flags().collect();
                    header.unread = !flags.contains(&Flag::Seen);
                    header.flagged = flags.contains(&Flag::Flagged);
                    if cache.upsert_header(account, role, &header)?.1 {
                        added += 1;
                    }
                }
                progress(((i + 1) * FETCH_CHUNK).min(total), total);
            }

            // Flag changes on messages we already had.
            if !local.is_empty() {
                let query = match known_modseq {
                    Some(modseq) if condstore => format!("(UID FLAGS) (CHANGEDSINCE {modseq})"),
                    _ => "(UID FLAGS)".to_string(),
                };
                let known: Vec<u32> = local.intersection(&server).copied().collect();
                for chunk in known.chunks(2000) {
                    let fetches: Vec<Fetch> = timed(c.session.uid_fetch(uid_set(chunk), &query))
                        .await?
                        .map_err(imap_err)?
                        .try_collect()
                        .await
                        .map_err(imap_err)?;
                    for fetch in &fetches {
                        let Some(uid) = fetch.uid else { continue };
                        let flags: Vec<Flag<'_>> = fetch.flags().collect();
                        cache.set_flags_by_uid(
                            account,
                            role,
                            uid,
                            !flags.contains(&Flag::Seen),
                            flags.contains(&Flag::Flagged),
                        )?;
                    }
                }
            }
            cache.drop_stale_pending(account, role)?;
            cache.set_folder_state(
                account,
                role,
                &FolderState {
                    remote_id: name.clone(),
                    uid_validity: mailbox.uid_validity,
                    highest_modseq: mailbox.highest_modseq,
                    delta_link: None,
                },
            )?;
            Ok(FolderSync {
                added,
                total: server.len(),
            })
        })
        .await
    }

    async fn select(c: &mut CommandSession, name: &str) -> MailResult<()> {
        if c.selected.as_deref() != Some(name) {
            timed(c.session.select(quoted(name)?))
                .await?
                .map_err(imap_err)?;
            c.selected = Some(name.to_string());
        }
        Ok(())
    }

    /// UID of a message that was moved or appended by this app and has not been synced since,
    /// found by its Message-ID.
    pub async fn find_uid(&self, role: FolderRole, message_id: &str) -> MailResult<Option<u32>> {
        if message_id.is_empty()
            || message_id
                .chars()
                .any(|c| c.is_control() || matches!(c, '"' | '\\'))
        {
            return Ok(None);
        }
        let name = self.folder_name(role).await?;
        self.with_session(async |c| {
            Self::select(c, &name).await?;
            let found = timed(
                c.session
                    .uid_search(format!("HEADER Message-ID \"{message_id}\"")),
            )
            .await?
            .map_err(imap_err)?;
            Ok(found.into_iter().max())
        })
        .await
    }

    /// The whole message (BODY.PEEK[]: reading it does not mark it as read).
    pub async fn fetch_raw(&self, role: FolderRole, uid: u32) -> MailResult<Vec<u8>> {
        let name = self.folder_name(role).await?;
        self.with_session(async |c| {
            Self::select(c, &name).await?;
            let fetches: Vec<Fetch> =
                timed(c.session.uid_fetch(uid.to_string(), "(UID BODY.PEEK[])"))
                    .await?
                    .map_err(imap_err)?
                    .try_collect()
                    .await
                    .map_err(imap_err)?;
            fetches
                .iter()
                .find(|f| f.uid == Some(uid))
                .and_then(|f| f.body())
                .map(<[u8]>::to_vec)
                .ok_or_else(|| MailError::not_found("The message"))
        })
        .await
    }

    async fn store(&self, role: FolderRole, uids: &[u32], query: &str) -> MailResult<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let name = self.folder_name(role).await?;
        self.with_session(async |c| {
            Self::select(c, &name).await?;
            let _: Vec<Fetch> = timed(c.session.uid_store(uid_set(uids), query))
                .await?
                .map_err(imap_err)?
                .try_collect()
                .await
                .map_err(imap_err)?;
            Ok(())
        })
        .await
    }

    pub async fn set_seen(&self, role: FolderRole, uids: &[u32], seen: bool) -> MailResult<()> {
        let op = if seen {
            "+FLAGS.SILENT (\\Seen)"
        } else {
            "-FLAGS.SILENT (\\Seen)"
        };
        self.store(role, uids, op).await
    }

    pub async fn set_flagged(
        &self,
        role: FolderRole,
        uids: &[u32],
        flagged: bool,
    ) -> MailResult<()> {
        let op = if flagged {
            "+FLAGS.SILENT (\\Flagged)"
        } else {
            "-FLAGS.SILENT (\\Flagged)"
        };
        self.store(role, uids, op).await
    }

    /// MOVE when the server has it; otherwise COPY + \Deleted + (UID) EXPUNGE.
    pub async fn move_to(&self, from: FolderRole, uids: &[u32], to: FolderRole) -> MailResult<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let source = self.folder_name(from).await?;
        let target = self.folder_name(to).await?;
        self.with_session(async |c| {
            Self::select(c, &source).await?;
            let set = uid_set(uids);
            if c.capabilities.contains("MOVE") {
                timed(c.session.uid_mv(&set, quoted(&target)?))
                    .await?
                    .map_err(imap_err)?;
            } else {
                timed(c.session.uid_copy(&set, quoted(&target)?))
                    .await?
                    .map_err(imap_err)?;
                Self::expunge(c, &set).await?;
            }
            Ok(())
        })
        .await
    }

    async fn expunge(c: &mut CommandSession, set: &str) -> MailResult<()> {
        let _: Vec<Fetch> = timed(c.session.uid_store(set, "+FLAGS.SILENT (\\Deleted)"))
            .await?
            .map_err(imap_err)?
            .try_collect()
            .await
            .map_err(imap_err)?;
        if c.capabilities.contains("UIDPLUS") {
            let _: Vec<u32> = timed(c.session.uid_expunge(set))
                .await?
                .map_err(imap_err)?
                .try_collect()
                .await
                .map_err(imap_err)?;
        } else {
            let _: Vec<u32> = timed(c.session.expunge())
                .await?
                .map_err(imap_err)?
                .try_collect()
                .await
                .map_err(imap_err)?;
        }
        Ok(())
    }

    /// Removes messages for good (deleting from Trash).
    pub async fn delete_permanently(&self, role: FolderRole, uids: &[u32]) -> MailResult<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let name = self.folder_name(role).await?;
        self.with_session(async |c| {
            Self::select(c, &name).await?;
            Self::expunge(c, &uid_set(uids)).await
        })
        .await
    }

    /// Files a sent message in the Sent folder (\Seen).
    pub async fn append_sent(&self, raw: &[u8]) -> MailResult<()> {
        let name = self.folder_name(FolderRole::Sent).await?;
        self.with_session(async |c| {
            timed(
                c.session
                    .append(quoted(&name)?, Some("(\\Seen)"), None, raw),
            )
            .await?
            .map_err(imap_err)
        })
        .await
    }

    /// Waits for inbox changes with IDLE (re-issued every 25 minutes); returns when something
    /// changed. Without IDLE support, sleeps `poll` and returns. Uses its own connection.
    pub async fn wait_for_inbox_change(&self, poll: Duration) -> MailResult<()> {
        let mut session = login(
            &self.settings.imap,
            &self.settings.username,
            self.password.as_str(),
        )
        .await?;
        let caps = timed(session.capabilities()).await?.map_err(imap_err)?;
        if !caps.has_str("IDLE") {
            let _ = timed(session.logout()).await;
            tokio::time::sleep(poll).await;
            return Ok(());
        }
        timed(session.select("INBOX")).await?.map_err(imap_err)?;
        loop {
            let mut idle = session.idle();
            timed(idle.init()).await?.map_err(imap_err)?;
            let (wait, _stop) = idle.wait_with_timeout(Duration::from_secs(25 * 60));
            let outcome = wait.await.map_err(imap_err)?;
            session = timed(idle.done()).await?.map_err(imap_err)?;
            if let async_imap::extensions::idle::IdleResponse::NewData(_) = outcome {
                let _ = timed(session.logout()).await;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_uid_sets() {
        assert_eq!(uid_set(&[5, 1, 2, 3, 9, 12, 13, 2]), "1:3,5,9,12:13");
        assert_eq!(uid_set(&[7]), "7");
    }

    #[test]
    fn maps_folders_by_special_use_then_name() {
        assert_eq!(role_for("INBOX", Some("/"), &[]), Some(FolderRole::Inbox));
        assert_eq!(
            role_for("Whatever", Some("/"), &[NameAttribute::Junk]),
            Some(FolderRole::Spam)
        );
        assert_eq!(
            role_for("[Gmail]/Sent Mail", Some("/"), &[]),
            Some(FolderRole::Sent)
        );
        assert_eq!(
            role_for("INBOX.Trash", Some("."), &[]),
            Some(FolderRole::Trash)
        );
        assert_eq!(role_for("Projects", Some("/"), &[]), None);
    }

    #[test]
    fn quotes_mailbox_names() {
        assert_eq!(quoted("Sent").unwrap(), "Sent");
        assert!(quoted("bad\r\nname").is_err());
    }
}
