//! IMAP adapter: folder discovery, UIDVALIDITY/CONDSTORE-aware incremental sync into the cache,
//! on-demand bodies (BODY.PEEK, never sets \Seen), user actions, and IDLE on the inbox.

pub mod conn;
pub mod folders;

use std::collections::HashSet;
use std::time::Duration;

use async_imap::types::{Fetch, Flag, NameAttribute};
use futures::TryStreamExt;
use tokio::sync::Mutex;

pub use conn::{ImapSession, MailStream, login, timed};

use crate::cache::{Cache, FolderState};
use crate::error::{MailError, MailResult};
use crate::headers::parse_header_block;
use crate::model::{FolderId, FolderListing, ImapAccountSettings};
pub use folders::{ListEntry, decode_mailbox_name, discover};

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

/// Bound for reading a whole message (it may be large): slow but moving downloads finish, a
/// server that stopped answering mid-message fails instead of stalling the sync.
const RAW_FETCH_TIMEOUT: Duration = Duration::from_secs(300);

/// Sends a command and reads its whole streamed answer within `limit`. `timed` alone bounds
/// only the command being sent: a server that stops answering mid-response (the connection
/// still alive, so TCP keepalive never fails it) would otherwise stall the caller forever.
async fn collect_within<T, S>(
    limit: Duration,
    command: impl std::future::Future<Output = async_imap::error::Result<S>>,
) -> MailResult<Vec<T>>
where
    S: futures::Stream<Item = async_imap::error::Result<T>>,
{
    tokio::time::timeout(limit, async {
        command
            .await
            .map_err(imap_err)?
            .try_collect()
            .await
            .map_err(imap_err)
    })
    .await
    .map_err(|_| MailError::connect("the mail server stopped answering"))?
}

/// `collect_within` with the command timeout.
async fn collect<T, S>(
    command: impl std::future::Future<Output = async_imap::error::Result<S>>,
) -> MailResult<Vec<T>>
where
    S: futures::Stream<Item = async_imap::error::Result<T>>,
{
    collect_within(conn::COMMAND_TIMEOUT, command).await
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

/// A LIST attribute as `discover` reads it (lower case, with the backslash).
fn attribute_text(attribute: &NameAttribute<'_>) -> String {
    match attribute {
        NameAttribute::NoInferiors => r"\noinferiors".into(),
        NameAttribute::NoSelect => r"\noselect".into(),
        NameAttribute::Marked => r"\marked".into(),
        NameAttribute::Unmarked => r"\unmarked".into(),
        NameAttribute::All => r"\all".into(),
        NameAttribute::Archive => r"\archive".into(),
        NameAttribute::Drafts => r"\drafts".into(),
        NameAttribute::Flagged => r"\flagged".into(),
        NameAttribute::Junk => r"\junk".into(),
        NameAttribute::Sent => r"\sent".into(),
        NameAttribute::Trash => r"\trash".into(),
        NameAttribute::Extension(other) => other.to_lowercase(),
        _ => String::new(),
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
}

impl ImapClient {
    pub fn new(settings: ImapAccountSettings, password: zeroize::Zeroizing<String>) -> Self {
        Self {
            settings,
            password,
            command: Mutex::new(None),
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

    /// Every folder of the account (`LIST "" "*"`, subscriptions from `LSUB "" "*"`).
    pub async fn list_folders(&self) -> MailResult<FolderListing> {
        self.with_session(async |c| {
            let names: Vec<_> = collect(c.session.list(Some(""), Some("*"))).await?;
            let entries: Vec<ListEntry> = names
                .iter()
                .map(|n| ListEntry {
                    name: n.name().to_string(),
                    delimiter: n.delimiter().map(str::to_string),
                    attributes: n.attributes().iter().map(attribute_text).collect(),
                })
                .collect();
            // Every account has an INBOX: an empty answer is a refused or broken LIST (the
            // library reports a NO, or a connection closed mid-answer, as no entries).
            if entries.is_empty() {
                return Err(MailError::protocol("the server listed no folders"));
            }
            // Subscriptions are a display hint: a server that refuses LSUB (or answers it with
            // nothing, which is how a refusal reaches us) shows every folder.
            let subscribed: Option<HashSet<String>> = collect(c.session.lsub(Some(""), Some("*")))
                .await
                .ok()
                .map(|names| names.iter().map(|n| n.name().to_string()).collect())
                .filter(|names: &HashSet<String>| !names.is_empty());
            Ok(discover(&entries, subscribed.as_ref()))
        })
        .await
    }

    /// Unread and total messages of each mailbox (STATUS); folders the server refuses are left
    /// out, and so are those left when `budget` runs out.
    pub async fn folder_counts(
        &self,
        names: &[String],
        budget: Duration,
    ) -> MailResult<Vec<(String, u32, u32)>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let deadline = std::time::Instant::now() + budget;
        self.with_session(async |c| {
            let mut out = Vec::new();
            for name in names {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                if let Ok(status) =
                    timed(c.session.status(quoted(name)?, "(MESSAGES UNSEEN)")).await?
                {
                    out.push((name.clone(), status.unseen.unwrap_or(0), status.exists));
                }
            }
            Ok(out)
        })
        .await
    }

    /// Syncs one folder's headers and flags into the cache (`name`: its mailbox path; `limit`:
    /// headers kept on the first sync, newest first).
    pub async fn sync_folder(
        &self,
        cache: &Cache,
        account: &str,
        folder: FolderId,
        name: &str,
        limit: usize,
        mut progress: impl FnMut(usize, usize) + Send,
    ) -> MailResult<FolderSync> {
        let name = name.to_string();
        self.with_session(async |c| {
            let condstore = c.capabilities.contains("CONDSTORE");
            let mailbox = if condstore {
                timed(c.session.select_condstore(quoted(&name)?)).await?
            } else {
                timed(c.session.select(quoted(&name)?)).await?
            }
            .map_err(imap_err)?;
            c.selected = Some(name.clone());
            let previous = cache.folder_state(folder)?;
            let validity_changed = previous
                .as_ref()
                .is_some_and(|p| p.uid_validity != mailbox.uid_validity);
            if validity_changed {
                cache.clear_folder(folder)?;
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
            let local: HashSet<u32> = cache.uids(folder)?.into_iter().collect();
            let gone: Vec<u32> = local.difference(&server).copied().collect();
            cache.remove_uids(folder, &gone)?;

            // New messages, newest first: whatever the cache lacks among the server's newest
            // `limit` (so a first sync that was cut short is completed next time), plus everything
            // that arrived since (UIDs only grow); never older ones beyond the first sync's cap.
            let newest_known = local.iter().copied().max();
            let mut by_age: Vec<u32> = server.iter().copied().collect();
            by_age.sort_unstable_by(|a, b| b.cmp(a));
            let new: Vec<u32> = by_age
                .iter()
                .enumerate()
                .filter(|(rank, uid)| {
                    !local.contains(uid)
                        && (*rank < limit || newest_known.is_some_and(|known| **uid > known))
                })
                .map(|(_, uid)| *uid)
                .collect();
            let total = new.len();
            let mut added = 0;
            progress(0, total);
            for (i, chunk) in new.chunks(FETCH_CHUNK).enumerate() {
                let fetches: Vec<Fetch> =
                    collect(c.session.uid_fetch(uid_set(chunk), HEADER_QUERY)).await?;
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
                    if cache.upsert_header(account, folder, &header)?.1 {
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
                    let fetches: Vec<Fetch> =
                        collect(c.session.uid_fetch(uid_set(chunk), &query)).await?;
                    for fetch in &fetches {
                        let Some(uid) = fetch.uid else { continue };
                        let flags: Vec<Flag<'_>> = fetch.flags().collect();
                        cache.set_flags_by_uid(
                            folder,
                            uid,
                            !flags.contains(&Flag::Seen),
                            flags.contains(&Flag::Flagged),
                        )?;
                    }
                }
            }
            cache.drop_stale_pending(folder)?;
            cache.set_folder_state(
                folder,
                &FolderState {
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
    pub async fn find_uid(&self, name: &str, message_id: &str) -> MailResult<Option<u32>> {
        if message_id.is_empty()
            || message_id
                .chars()
                .any(|c| c.is_control() || matches!(c, '"' | '\\'))
        {
            return Ok(None);
        }
        self.with_session(async |c| {
            Self::select(c, name).await?;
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
    pub async fn fetch_raw(&self, name: &str, uid: u32) -> MailResult<Vec<u8>> {
        self.with_session(async |c| {
            Self::select(c, name).await?;
            let fetches: Vec<Fetch> = collect_within(
                RAW_FETCH_TIMEOUT,
                c.session.uid_fetch(uid.to_string(), "(UID BODY.PEEK[])"),
            )
            .await?;
            fetches
                .iter()
                .find(|f| f.uid == Some(uid))
                .and_then(|f| f.body())
                .map(<[u8]>::to_vec)
                .ok_or_else(|| MailError::not_found("The message"))
        })
        .await
    }

    async fn store(&self, name: &str, uids: &[u32], query: &str) -> MailResult<()> {
        if uids.is_empty() {
            return Ok(());
        }
        self.with_session(async |c| {
            Self::select(c, name).await?;
            let _: Vec<Fetch> = collect(c.session.uid_store(uid_set(uids), query)).await?;
            Ok(())
        })
        .await
    }

    pub async fn set_seen(&self, name: &str, uids: &[u32], seen: bool) -> MailResult<()> {
        let op = if seen {
            "+FLAGS.SILENT (\\Seen)"
        } else {
            "-FLAGS.SILENT (\\Seen)"
        };
        self.store(name, uids, op).await
    }

    pub async fn set_flagged(&self, name: &str, uids: &[u32], flagged: bool) -> MailResult<()> {
        let op = if flagged {
            "+FLAGS.SILENT (\\Flagged)"
        } else {
            "-FLAGS.SILENT (\\Flagged)"
        };
        self.store(name, uids, op).await
    }

    /// MOVE when the server has it; otherwise COPY + \Deleted + (UID) EXPUNGE.
    pub async fn move_to(&self, source: &str, uids: &[u32], target: &str) -> MailResult<()> {
        if uids.is_empty() {
            return Ok(());
        }
        self.with_session(async |c| {
            Self::select(c, source).await?;
            let set = uid_set(uids);
            if c.capabilities.contains("MOVE") {
                timed(c.session.uid_mv(&set, quoted(target)?))
                    .await?
                    .map_err(imap_err)?;
            } else {
                timed(c.session.uid_copy(&set, quoted(target)?))
                    .await?
                    .map_err(imap_err)?;
                Self::expunge(c, &set).await?;
            }
            Ok(())
        })
        .await
    }

    async fn expunge(c: &mut CommandSession, set: &str) -> MailResult<()> {
        let _: Vec<Fetch> = collect(c.session.uid_store(set, "+FLAGS.SILENT (\\Deleted)")).await?;
        if c.capabilities.contains("UIDPLUS") {
            let _: Vec<u32> = collect(c.session.uid_expunge(set)).await?;
        } else {
            let _: Vec<u32> = collect(c.session.expunge()).await?;
        }
        Ok(())
    }

    /// Removes messages for good (deleting from Trash).
    pub async fn delete_permanently(&self, name: &str, uids: &[u32]) -> MailResult<()> {
        if uids.is_empty() {
            return Ok(());
        }
        self.with_session(async |c| {
            Self::select(c, name).await?;
            Self::expunge(c, &uid_set(uids)).await
        })
        .await
    }

    /// Files a sent message in the Sent folder (\Seen).
    pub async fn append_sent(&self, name: &str, raw: &[u8]) -> MailResult<()> {
        self.with_session(async |c| {
            timed(c.session.append(quoted(name)?, Some("(\\Seen)"), None, raw))
                .await?
                .map_err(imap_err)
        })
        .await
    }

    /// Opens a separate connection IDLEing on the inbox, or `None` when the server has no IDLE
    /// (the periodic background sync then covers the account).
    pub async fn idle_inbox(&self) -> MailResult<Option<IdleFeed>> {
        let mut session = login(
            &self.settings.imap,
            &self.settings.username,
            self.password.as_str(),
        )
        .await?;
        let caps = timed(session.capabilities()).await?.map_err(imap_err)?;
        if !caps.has_str("IDLE") {
            let _ = timed(session.logout()).await;
            return Ok(None);
        }
        timed(session.select("INBOX")).await?.map_err(imap_err)?;
        Ok(Some(IdleFeed {
            session: Some(session),
        }))
    }
}

/// An IDLE connection on the inbox. Each round issues IDLE, waits, and ends it with DONE on the
/// same connection: a connection that died silently (sleep, network change, a NAT dropping it)
/// fails the DONE within the command timeout instead of waiting forever.
pub struct IdleFeed {
    /// `None` once a round failed half-way (the connection is then unusable).
    session: Option<ImapSession>,
}

#[async_trait::async_trait]
impl crate::watch::ChangeFeed for IdleFeed {
    async fn next_change(&mut self, max: Duration) -> MailResult<bool> {
        let session = self
            .session
            .take()
            .ok_or_else(|| MailError::connect("the IDLE connection was lost"))?;
        let mut idle = session.idle();
        timed(idle.init()).await?.map_err(imap_err)?;
        let (wait, stop) = idle.wait_with_timeout(max);
        // The library's own timeout restarts on every server keepalive: bound the round here.
        let outcome = tokio::time::timeout(max, wait).await;
        drop(stop);
        let changed = match outcome {
            Ok(Ok(response)) => Ok(matches!(
                response,
                async_imap::extensions::idle::IdleResponse::NewData(_)
            )),
            Ok(Err(e)) => Err(imap_err(e)),
            Err(_) => Ok(false),
        };
        let session = timed(idle.done()).await?.map_err(imap_err)?;
        match changed {
            Ok(changed) => {
                self.session = Some(session);
                Ok(changed)
            }
            Err(e) => {
                // The round failed but the connection still answers: log out (bounded) rather
                // than leave a session open on the server, which counts against its limit.
                let mut session = session;
                let _ = timed(session.logout()).await;
                Err(e)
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
    fn quotes_mailbox_names() {
        assert_eq!(quoted("Sent").unwrap(), "Sent");
        assert!(quoted("bad\r\nname").is_err());
    }
}
