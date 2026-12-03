//! A scripted, in-memory IMAP server for tests (plain TCP on loopback, no network). It speaks
//! the subset the engine uses: CAPABILITY, LOGIN, LIST, LSUB, STATUS, SELECT/EXAMINE, UID SEARCH/FETCH/STORE/
//! MOVE/COPY/EXPUNGE, EXPUNGE, APPEND, IDLE, NOOP, LOGOUT.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Clone, Debug)]
pub struct Stored {
    pub uid: u32,
    pub flags: BTreeSet<String>,
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub special: Option<&'static str>,
    pub uid_validity: u32,
    pub next_uid: u32,
    pub messages: Vec<Stored>,
}

#[derive(Default)]
pub struct State {
    pub folders: BTreeMap<String, Folder>,
    pub user: String,
    pub password: String,
    /// Commands received (tags stripped), for assertions.
    pub log: Vec<String>,
    pub capabilities: String,
    /// Folders LSUB leaves out.
    pub unsubscribed: BTreeSet<String>,
    /// Names LIST shows as `\Noselect` parents (they hold no messages).
    pub noselect: BTreeSet<String>,
    /// Header fetches answered before the connection drops on the next one (`None`: never).
    pub header_fetches_left: Option<usize>,
    /// LSUB answers BAD (a server without subscriptions).
    pub refuse_lsub: bool,
    /// The connection drops on LIST.
    pub refuse_list: bool,
    /// Raising it drops every open connection at its next command (a server restart).
    pub generation: u64,
}

impl State {
    /// Adds an empty custom folder.
    pub fn create(&mut self, name: &str) {
        self.folders.insert(
            name.to_string(),
            Folder {
                special: None,
                uid_validity: 1,
                next_uid: 1,
                messages: Vec::new(),
            },
        );
    }

    pub fn add(&mut self, folder: &str, raw: &str, seen: bool) -> u32 {
        let f = self.folders.get_mut(folder).expect("folder");
        let uid = f.next_uid;
        f.next_uid += 1;
        let mut flags = BTreeSet::new();
        if seen {
            flags.insert("\\Seen".to_string());
        }
        f.messages.push(Stored {
            uid,
            flags,
            raw: raw
                .replace('\n', "\r\n")
                .replace("\r\r\n", "\r\n")
                .into_bytes(),
        });
        uid
    }

    pub fn uids(&self, folder: &str) -> Vec<u32> {
        self.folders[folder]
            .messages
            .iter()
            .map(|m| m.uid)
            .collect()
    }

    pub fn flags(&self, folder: &str, uid: u32) -> BTreeSet<String> {
        self.folders[folder]
            .messages
            .iter()
            .find(|m| m.uid == uid)
            .map(|m| m.flags.clone())
            .unwrap_or_default()
    }
}

pub struct FakeImap {
    pub port: u16,
    pub state: Arc<Mutex<State>>,
}

pub fn standard_folders() -> BTreeMap<String, Folder> {
    let folder = |special| Folder {
        special,
        uid_validity: 1,
        next_uid: 1,
        messages: Vec::new(),
    };
    let mut f = BTreeMap::new();
    f.insert("INBOX".to_string(), folder(None));
    f.insert("Sent".to_string(), folder(Some("\\Sent")));
    f.insert("Drafts".to_string(), folder(Some("\\Drafts")));
    f.insert("Archive".to_string(), folder(Some("\\Archive")));
    f.insert("Junk".to_string(), folder(Some("\\Junk")));
    f.insert("Trash".to_string(), folder(Some("\\Trash")));
    f
}

impl FakeImap {
    pub async fn start(user: &str, password: &str) -> FakeImap {
        let state = Arc::new(Mutex::new(State {
            folders: standard_folders(),
            user: user.into(),
            password: password.into(),
            log: Vec::new(),
            capabilities: "IMAP4rev1 MOVE UIDPLUS IDLE".into(),
            unsubscribed: BTreeSet::new(),
            noselect: BTreeSet::new(),
            header_fetches_left: None,
            refuse_lsub: false,
            refuse_list: false,
            generation: 0,
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let state = shared.clone();
                tokio::spawn(async move {
                    let _ = serve(stream, state).await;
                });
            }
        });
        FakeImap { port, state }
    }
}

fn parse_set(set: &str, all: &[u32]) -> Vec<u32> {
    let max = all.iter().copied().max().unwrap_or(0);
    let mut out = BTreeSet::new();
    for part in set.split(',') {
        let (a, b) = part.split_once(':').unwrap_or((part, part));
        let num = |v: &str| {
            if v == "*" {
                max
            } else {
                v.parse().unwrap_or(0)
            }
        };
        let (lo, hi) = (num(a).min(num(b)), num(a).max(num(b)));
        for uid in all {
            if *uid >= lo && *uid <= hi {
                out.insert(*uid);
            }
        }
    }
    out.into_iter().collect()
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        s.to_string()
    }
}

fn flags_text(flags: &BTreeSet<String>) -> String {
    flags.iter().cloned().collect::<Vec<_>>().join(" ")
}

fn header_of(raw: &[u8]) -> Vec<u8> {
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| p + 4)
        .unwrap_or(raw.len());
    raw[..end].to_vec()
}

async fn serve(stream: tokio::net::TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let caps = state.lock().unwrap().capabilities.clone();
    write
        .write_all(format!("* OK [CAPABILITY {caps}] fake ready\r\n").as_bytes())
        .await?;
    let mut selected: Option<String> = None;
    let generation = state.lock().unwrap().generation;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        if state.lock().unwrap().generation != generation {
            return Ok(());
        }
        let line = line.trim_end().to_string();
        let (tag, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let tag = tag.to_string();
        let upper = rest.to_ascii_uppercase();
        state.lock().unwrap().log.push(rest.to_string());
        let mut out: Vec<u8> = Vec::new();
        let ok = |out: &mut Vec<u8>, text: &str| {
            out.extend_from_slice(format!("{tag} OK {text}\r\n").as_bytes())
        };

        if upper.starts_with("CAPABILITY") {
            out.extend_from_slice(format!("* CAPABILITY {caps}\r\n").as_bytes());
            ok(&mut out, "done");
        } else if upper.starts_with("LOGIN") {
            let args: Vec<String> = rest[6..].split(' ').map(unquote).collect();
            let s = state.lock().unwrap();
            if args.len() == 2 && args[0] == s.user && args[1] == s.password {
                ok(&mut out, "logged in");
            } else {
                out.extend_from_slice(
                    format!("{tag} NO [AUTHENTICATIONFAILED] invalid\r\n").as_bytes(),
                );
            }
        } else if upper.starts_with("LIST") || upper.starts_with("LSUB") {
            let lsub = upper.starts_with("LSUB");
            let verb = if lsub { "LSUB" } else { "LIST" };
            let refused = {
                let s = state.lock().unwrap();
                if lsub { s.refuse_lsub } else { s.refuse_list }
            };
            if refused && !lsub {
                // The connection drops while listing.
                return Ok(());
            }
            if refused {
                out.extend_from_slice(format!("{tag} NO {verb} refused\r\n").as_bytes());
                write.write_all(&out).await?;
                continue;
            }
            let s = state.lock().unwrap();
            for (name, f) in &s.folders {
                if lsub && s.unsubscribed.contains(name) {
                    continue;
                }
                let attrs = match f.special {
                    Some(sp) => format!("\\HasNoChildren {sp}"),
                    None => "\\HasNoChildren".to_string(),
                };
                out.extend_from_slice(
                    format!("* {verb} ({attrs}) \"/\" \"{name}\"\r\n").as_bytes(),
                );
            }
            if !lsub {
                for name in &s.noselect {
                    out.extend_from_slice(
                        format!("* LIST (\\Noselect \\HasChildren) \"/\" \"{name}\"\r\n")
                            .as_bytes(),
                    );
                }
            }
            ok(&mut out, "done");
        } else if upper.starts_with("STATUS") {
            let args = &rest["STATUS ".len()..];
            let name = unquote(args.rsplit_once(" (").map(|x| x.0).unwrap_or(args));
            let s = state.lock().unwrap();
            match s.folders.get(&name) {
                Some(f) => {
                    let unseen = f
                        .messages
                        .iter()
                        .filter(|m| !m.flags.contains("\\Seen"))
                        .count();
                    out.extend_from_slice(
                        format!(
                            "* STATUS \"{name}\" (MESSAGES {} UNSEEN {unseen})\r\n",
                            f.messages.len()
                        )
                        .as_bytes(),
                    );
                    ok(&mut out, "STATUS done");
                }
                None => out.extend_from_slice(format!("{tag} NO no such folder\r\n").as_bytes()),
            }
        } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
            let name = unquote(
                rest.split_once(' ')
                    .map(|x| x.1)
                    .unwrap_or("")
                    .trim_end_matches(" (CONDSTORE)"),
            );
            let s = state.lock().unwrap();
            match s.folders.get(&name) {
                Some(f) => {
                    out.extend_from_slice(
                        b"* FLAGS (\\Seen \\Flagged \\Deleted \\Draft \\Answered)\r\n",
                    );
                    out.extend_from_slice(
                        format!("* {} EXISTS\r\n* 0 RECENT\r\n", f.messages.len()).as_bytes(),
                    );
                    out.extend_from_slice(
                        format!(
                            "* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {}] ok\r\n",
                            f.uid_validity, f.next_uid
                        )
                        .as_bytes(),
                    );
                    selected = Some(name.clone());
                    ok(&mut out, "[READ-WRITE] selected");
                }
                None => out.extend_from_slice(format!("{tag} NO no such folder\r\n").as_bytes()),
            }
        } else if upper.starts_with("UID SEARCH") {
            let s = state.lock().unwrap();
            let folder = selected.as_ref().map(|n| &s.folders[n]);
            // `HEADER Message-ID "<id>"` (substring match) or ALL.
            let needle = rest.split_once("Message-ID ").map(|(_, v)| unquote(v));
            let uids: Vec<u32> = folder
                .map(|f| {
                    f.messages
                        .iter()
                        .filter(|m| {
                            needle.as_ref().is_none_or(|n| {
                                String::from_utf8_lossy(&m.raw).contains(n.as_str())
                            })
                        })
                        .map(|m| m.uid)
                        .collect()
                })
                .unwrap_or_default();
            let list = uids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            out.extend_from_slice(format!("* SEARCH {list}").trim_end().as_bytes());
            out.extend_from_slice(b"\r\n");
            ok(&mut out, "SEARCH done");
        } else if upper.starts_with("UID FETCH") {
            let args = &rest["UID FETCH ".len()..];
            let (set, query) = args.split_once(' ').unwrap_or((args, ""));
            let query = query.to_ascii_uppercase();
            let failed = query.contains("BODY.PEEK[HEADER]") && {
                let mut s = state.lock().unwrap();
                match s.header_fetches_left {
                    Some(0) => true,
                    Some(n) => {
                        s.header_fetches_left = Some(n - 1);
                        false
                    }
                    None => false,
                }
            };
            if failed {
                // The connection drops mid-sync.
                return Ok(());
            }
            let s = state.lock().unwrap();
            let folder = &s.folders[selected.as_ref().unwrap()];
            let all: Vec<u32> = folder.messages.iter().map(|m| m.uid).collect();
            for uid in parse_set(set, &all) {
                let (seq, m) = folder
                    .messages
                    .iter()
                    .enumerate()
                    .find(|(_, m)| m.uid == uid)
                    .map(|(i, m)| (i + 1, m))
                    .unwrap();
                let mut item = format!("* {seq} FETCH (UID {uid} FLAGS ({})", flags_text(&m.flags))
                    .into_bytes();
                if query.contains("INTERNALDATE") {
                    item.extend_from_slice(b" INTERNALDATE \"01-Dec-2026 10:00:00 +0000\"");
                }
                if query.contains("RFC822.SIZE") {
                    item.extend_from_slice(format!(" RFC822.SIZE {}", m.raw.len()).as_bytes());
                }
                if query.contains("BODY.PEEK[HEADER]") {
                    let h = header_of(&m.raw);
                    item.extend_from_slice(format!(" BODY[HEADER] {{{}}}\r\n", h.len()).as_bytes());
                    item.extend_from_slice(&h);
                } else if query.contains("BODY.PEEK[]") {
                    item.extend_from_slice(format!(" BODY[] {{{}}}\r\n", m.raw.len()).as_bytes());
                    item.extend_from_slice(&m.raw);
                }
                item.extend_from_slice(b")\r\n");
                out.extend_from_slice(&item);
            }
            ok(&mut out, "FETCH done");
        } else if upper.starts_with("UID STORE") {
            let args: Vec<&str> = rest.splitn(5, ' ').collect();
            let (set, op, flags) = (
                args[2],
                args[3].to_ascii_uppercase(),
                args[4].trim_matches(|c| c == '(' || c == ')'),
            );
            let mut s = state.lock().unwrap();
            let folder = s.folders.get_mut(selected.as_ref().unwrap()).unwrap();
            let all: Vec<u32> = folder.messages.iter().map(|m| m.uid).collect();
            for uid in parse_set(set, &all) {
                let m = folder.messages.iter_mut().find(|m| m.uid == uid).unwrap();
                for flag in flags.split(' ').filter(|f| !f.is_empty()) {
                    if op.starts_with('+') {
                        m.flags.insert(flag.to_string());
                    } else {
                        m.flags.remove(flag);
                    }
                }
            }
            ok(&mut out, "STORE done");
        } else if upper.starts_with("UID MOVE") || upper.starts_with("UID COPY") {
            let is_move = upper.starts_with("UID MOVE");
            let args = &rest[9..];
            let (set, target) = args.split_once(' ').unwrap();
            let target = unquote(target);
            let mut s = state.lock().unwrap();
            let source = selected.clone().unwrap();
            let all = s.uids(&source);
            let picked = parse_set(set, &all);
            let moving: Vec<Stored> = s.folders[&source]
                .messages
                .iter()
                .filter(|m| picked.contains(&m.uid))
                .cloned()
                .collect();
            for m in moving {
                let t = s.folders.get_mut(&target).unwrap();
                let uid = t.next_uid;
                t.next_uid += 1;
                let mut flags = m.flags.clone();
                flags.remove("\\Deleted");
                t.messages.push(Stored {
                    uid,
                    flags,
                    raw: m.raw.clone(),
                });
            }
            if is_move {
                s.folders
                    .get_mut(&source)
                    .unwrap()
                    .messages
                    .retain(|m| !picked.contains(&m.uid));
            }
            ok(&mut out, "done");
        } else if upper.starts_with("UID EXPUNGE") || upper.starts_with("EXPUNGE") {
            let mut s = state.lock().unwrap();
            let folder = s.folders.get_mut(selected.as_ref().unwrap()).unwrap();
            let limit: Option<Vec<u32>> = upper.starts_with("UID EXPUNGE").then(|| {
                let all: Vec<u32> = folder.messages.iter().map(|m| m.uid).collect();
                parse_set(&rest[12..], &all)
            });
            folder.messages.retain(|m| {
                !(m.flags.contains("\\Deleted")
                    && limit.as_ref().is_none_or(|l| l.contains(&m.uid)))
            });
            ok(&mut out, "EXPUNGE done");
        } else if upper.starts_with("APPEND") {
            let size: usize = rest
                .rsplit_once('{')
                .unwrap()
                .1
                .trim_end_matches('}')
                .parse()
                .unwrap();
            let name = unquote(rest[7..].split(" (").next().unwrap());
            write.write_all(b"+ go ahead\r\n").await?;
            let mut buf = vec![0u8; size + 2];
            reader.read_exact(&mut buf).await?;
            buf.truncate(size);
            let mut s = state.lock().unwrap();
            let t = s.folders.get_mut(&name).unwrap();
            let uid = t.next_uid;
            t.next_uid += 1;
            t.messages.push(Stored {
                uid,
                flags: BTreeSet::from(["\\Seen".to_string()]),
                raw: buf,
            });
            ok(&mut out, "APPEND done");
        } else if upper.starts_with("IDLE") {
            write.write_all(b"+ idling\r\n").await?;
            let mut done = String::new();
            reader.read_line(&mut done).await?;
            ok(&mut out, "IDLE done");
        } else if upper.starts_with("NOOP") {
            ok(&mut out, "NOOP done");
        } else if upper.starts_with("LOGOUT") {
            out.extend_from_slice(b"* BYE bye\r\n");
            ok(&mut out, "LOGOUT done");
            write.write_all(&out).await?;
            return Ok(());
        } else {
            out.extend_from_slice(format!("{tag} BAD unknown command\r\n").as_bytes());
        }
        write.write_all(&out).await?;
    }
}
