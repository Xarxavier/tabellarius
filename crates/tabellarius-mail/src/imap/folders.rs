//! IMAP folder discovery: turns a `LIST "" "*"` answer (and the subscribed names from `LSUB`)
//! into the folders the local store keeps: roles, display names (modified UTF-7 decoded),
//! hierarchy and selectability. Pure, so every server quirk is a unit test.

use std::collections::{BTreeMap, HashSet};

use base64::Engine as _;

use crate::model::{DiscoveredFolder, FolderListing, FolderRole};

/// One LIST entry as received: the raw (encoded) mailbox name, its hierarchy delimiter and its
/// attributes in lower case with the backslash (`\noselect`, `\sent`, `\haschildren`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    pub name: String,
    pub delimiter: Option<String>,
    pub attributes: Vec<String>,
}

impl ListEntry {
    fn has(&self, attribute: &str) -> bool {
        self.attributes.iter().any(|a| a == attribute)
    }
}

/// SPECIAL-USE attribute (RFC 6154) of a role; `\All` is handled apart (Archive fallback).
fn special_use(attribute: &str) -> Option<FolderRole> {
    match attribute {
        "\\sent" => Some(FolderRole::Sent),
        "\\drafts" => Some(FolderRole::Drafts),
        "\\archive" => Some(FolderRole::Archive),
        "\\junk" => Some(FolderRole::Spam),
        "\\trash" => Some(FolderRole::Trash),
        _ => None,
    }
}

/// The role a folder's name suggests (common names in a few languages).
pub fn role_by_name(name: &str, delimiter: Option<&str>) -> Option<FolderRole> {
    if name.eq_ignore_ascii_case("INBOX") {
        return Some(FolderRole::Inbox);
    }
    let leaf = leaf(name, delimiter).to_lowercase();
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

fn leaf<'a>(name: &'a str, delimiter: Option<&str>) -> &'a str {
    delimiter
        .filter(|d| !d.is_empty())
        .and_then(|d| name.rsplit(d).next())
        .unwrap_or(name)
}

fn parent_of(name: &str, delimiter: Option<&str>) -> Option<String> {
    let delimiter = delimiter.filter(|d| !d.is_empty())?;
    let (parent, _) = name.rsplit_once(delimiter)?;
    (!parent.is_empty()).then(|| parent.to_string())
}

/// Decodes a modified UTF-7 mailbox name (RFC 3501 §5.1.3). Anything malformed is shown as
/// received rather than guessed.
pub fn decode_mailbox_name(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('-') else {
            return name.to_string();
        };
        let encoded = &after[..end];
        if encoded.is_empty() {
            out.push('&');
        } else {
            let Ok(bytes) =
                base64::engine::general_purpose::STANDARD_NO_PAD.decode(encoded.replace(',', "/"))
            else {
                return name.to_string();
            };
            if bytes.len() % 2 != 0 {
                return name.to_string();
            }
            let units: Vec<u16> = bytes
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            match String::from_utf16(&units) {
                Ok(text) => out.push_str(&text),
                Err(_) => return name.to_string(),
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Display name of an encoded mailbox name: decoded first, so a control or bidi character
/// hidden in modified UTF-7 is removed too.
fn folder_label(encoded: &str) -> String {
    crate::headers::display_name(&decode_mailbox_name(encoded), 200)
}

/// The folders of a LIST answer. `subscribed`: the LSUB names, `None` when the server did not
/// answer them (then every folder counts as subscribed). `\NonExistent` entries are skipped;
/// `\Noselect` ones are tree nodes without messages; a parent the server did not list is added
/// as such a node. Each role goes to one folder: SPECIAL-USE attributes win over names, `\All`
/// archives when nothing else does, and INBOX always exists. The listing is complete only when
/// the server itself listed INBOX (an empty or cut answer must never make folders look deleted).
pub fn discover(entries: &[ListEntry], subscribed: Option<&HashSet<String>>) -> FolderListing {
    let mut folders: BTreeMap<String, DiscoveredFolder> = BTreeMap::new();
    let mut listed: Vec<&ListEntry> = Vec::new();
    for entry in entries {
        if entry.name.is_empty()
            || entry.has("\\nonexistent")
            || entry.name.chars().any(char::is_control)
            || folders.contains_key(&entry.name)
        {
            continue;
        }
        let inbox = entry.name.eq_ignore_ascii_case("INBOX");
        let name = if inbox {
            "Inbox".to_string()
        } else {
            folder_label(leaf(&entry.name, entry.delimiter.as_deref()))
        };
        folders.insert(
            entry.name.clone(),
            DiscoveredFolder {
                remote_id: entry.name.clone(),
                parent_remote_id: parent_of(&entry.name, entry.delimiter.as_deref()),
                name,
                delimiter: entry.delimiter.clone(),
                role: None,
                selectable: !entry.has("\\noselect"),
                subscribed: inbox || subscribed.is_none_or(|s| s.contains(&entry.name)),
                unread: None,
                total: None,
            },
        );
        listed.push(entry);
    }
    let inbox_listed = folders.keys().any(|n| n.eq_ignore_ascii_case("INBOX"));
    if !inbox_listed {
        folders.insert(
            "INBOX".into(),
            DiscoveredFolder {
                remote_id: "INBOX".into(),
                name: "Inbox".into(),
                selectable: true,
                subscribed: true,
                ..DiscoveredFolder::default()
            },
        );
    }
    // Parents the server did not list (allowed by RFC 3501): non-selectable nodes.
    let mut missing: Vec<(String, Option<String>)> = folders
        .values()
        .filter_map(|f| f.parent_remote_id.clone().map(|p| (p, f.delimiter.clone())))
        .collect();
    while let Some((parent, delimiter)) = missing.pop() {
        if folders.contains_key(&parent) {
            continue;
        }
        let grandparent = parent_of(&parent, delimiter.as_deref());
        if let Some(g) = &grandparent {
            missing.push((g.clone(), delimiter.clone()));
        }
        folders.insert(
            parent.clone(),
            DiscoveredFolder {
                remote_id: parent.clone(),
                parent_remote_id: grandparent,
                name: folder_label(leaf(&parent, delimiter.as_deref())),
                delimiter,
                role: None,
                selectable: false,
                subscribed: true,
                unread: None,
                total: None,
            },
        );
    }

    // Roles: INBOX, then SPECIAL-USE, then names, then `\All` as the archive.
    let mut taken: HashSet<FolderRole> = HashSet::new();
    let mut assign = |folders: &mut BTreeMap<String, DiscoveredFolder>, name: &str, role| {
        if taken.contains(&role) {
            return;
        }
        if let Some(f) = folders.get_mut(name)
            && f.selectable
            && f.role.is_none()
        {
            f.role = Some(role);
            taken.insert(role);
        }
    };
    let inbox_name = folders
        .keys()
        .find(|n| n.eq_ignore_ascii_case("INBOX"))
        .cloned()
        .expect("inbox added above");
    assign(&mut folders, &inbox_name, FolderRole::Inbox);
    for entry in &listed {
        if let Some(role) = entry.attributes.iter().find_map(|a| special_use(a)) {
            assign(&mut folders, &entry.name, role);
        }
    }
    for entry in &listed {
        if let Some(role) = role_by_name(&entry.name, entry.delimiter.as_deref()) {
            assign(&mut folders, &entry.name, role);
        }
    }
    if let Some(all) = listed.iter().find(|e| e.has("\\all")) {
        assign(&mut folders, &all.name, FolderRole::Archive);
    }
    FolderListing {
        folders: folders.into_values().collect(),
        complete: inbox_listed,
        subscriptions_known: subscribed.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, attributes: &[&str]) -> ListEntry {
        ListEntry {
            name: name.into(),
            delimiter: Some("/".into()),
            attributes: attributes.iter().map(|a| a.to_lowercase()).collect(),
        }
    }

    fn find<'a>(folders: &'a [DiscoveredFolder], remote: &str) -> &'a DiscoveredFolder {
        folders
            .iter()
            .find(|f| f.remote_id == remote)
            .unwrap_or_else(|| panic!("{remote} missing: {folders:?}"))
    }

    fn role_of(folders: &[DiscoveredFolder], role: FolderRole) -> Option<&str> {
        folders
            .iter()
            .find(|f| f.role == Some(role))
            .map(|f| f.remote_id.as_str())
    }

    #[test]
    fn decodes_modified_utf7_names() {
        assert_eq!(decode_mailbox_name("Projects"), "Projects");
        assert_eq!(decode_mailbox_name("Entw&APw-rfe"), "Entwürfe");
        assert_eq!(decode_mailbox_name("&ZeVnLIqe-"), "日本語");
        assert_eq!(decode_mailbox_name("Tom &- Jerry"), "Tom & Jerry");
        assert_eq!(decode_mailbox_name("Caf&AOk-s"), "Cafés");
        // Malformed input is shown as received.
        assert_eq!(decode_mailbox_name("Bad&AOk"), "Bad&AOk");
        assert_eq!(decode_mailbox_name("Bad&!!-"), "Bad&!!-");
    }

    #[test]
    fn special_use_wins_over_names_and_all_archives_only_as_a_fallback() {
        let folders = discover(
            &[
                entry("INBOX", &[]),
                entry("Sent", &[]),
                entry("Sent Items", &["\\Sent"]),
                entry("[Gmail]", &["\\Noselect", "\\HasChildren"]),
                entry("[Gmail]/All Mail", &["\\All"]),
                entry("[Gmail]/Spam", &["\\Junk"]),
                entry("Trash", &[]),
            ],
            None,
        )
        .folders;
        assert_eq!(role_of(&folders, FolderRole::Inbox), Some("INBOX"));
        assert_eq!(role_of(&folders, FolderRole::Sent), Some("Sent Items"));
        assert_eq!(
            find(&folders, "Sent").role,
            None,
            "a plain custom folder now"
        );
        assert_eq!(
            role_of(&folders, FolderRole::Archive),
            Some("[Gmail]/All Mail")
        );
        assert_eq!(role_of(&folders, FolderRole::Spam), Some("[Gmail]/Spam"));
        assert_eq!(role_of(&folders, FolderRole::Trash), Some("Trash"));
        assert_eq!(role_of(&folders, FolderRole::Drafts), None);

        let with_archive = discover(
            &[entry("Archive", &["\\Archive"]), entry("All", &["\\All"])],
            None,
        )
        .folders;
        assert_eq!(role_of(&with_archive, FolderRole::Archive), Some("Archive"));
        assert_eq!(find(&with_archive, "All").role, None);
    }

    #[test]
    fn builds_the_hierarchy_with_noselect_parents_and_missing_ones() {
        let folders = discover(
            &[
                entry("INBOX", &["\\HasChildren"]),
                entry("Clients", &["\\Noselect", "\\HasChildren"]),
                entry("Clients/Acme", &["\\HasNoChildren"]),
                // "Work" and "Work/2026" are not listed.
                entry("Work/2026/Q1", &[]),
                entry("Gone", &["\\NonExistent", "\\Noselect"]),
            ],
            None,
        )
        .folders;
        let acme = find(&folders, "Clients/Acme");
        assert_eq!(
            (acme.name.as_str(), acme.parent_remote_id.as_deref()),
            ("Acme", Some("Clients"))
        );
        assert!(acme.selectable);
        assert!(!find(&folders, "Clients").selectable);
        assert_eq!(find(&folders, "Clients").parent_remote_id, None);
        let q1 = find(&folders, "Work/2026/Q1");
        assert_eq!(q1.parent_remote_id.as_deref(), Some("Work/2026"));
        let year = find(&folders, "Work/2026");
        assert_eq!(
            (year.selectable, year.parent_remote_id.as_deref()),
            (false, Some("Work"))
        );
        assert!(!find(&folders, "Work").selectable);
        assert!(folders.iter().all(|f| f.remote_id != "Gone"));
        assert_eq!(find(&folders, "INBOX").name, "Inbox");
    }

    #[test]
    fn inbox_children_with_a_dot_delimiter() {
        let dot = |name: &str, attrs: &[&str]| ListEntry {
            name: name.into(),
            delimiter: Some(".".into()),
            attributes: attrs.iter().map(|a| a.to_lowercase()).collect(),
        };
        let folders = discover(
            &[
                dot("INBOX", &[]),
                dot("INBOX.Trash", &[]),
                dot("INBOX.Projects", &[]),
            ],
            None,
        )
        .folders;
        assert_eq!(role_of(&folders, FolderRole::Trash), Some("INBOX.Trash"));
        let projects = find(&folders, "INBOX.Projects");
        assert_eq!(
            (projects.name.as_str(), projects.parent_remote_id.as_deref()),
            ("Projects", Some("INBOX"))
        );
    }

    #[test]
    fn subscriptions_and_a_missing_inbox() {
        let subscribed: HashSet<String> = ["Projects".to_string()].into();
        let folders = discover(
            &[entry("Projects", &[]), entry("Old", &[])],
            Some(&subscribed),
        )
        .folders;
        assert!(find(&folders, "Projects").subscribed);
        assert!(!find(&folders, "Old").subscribed);
        let inbox = find(&folders, "INBOX");
        assert!(inbox.subscribed && inbox.selectable);
        assert_eq!(inbox.role, Some(FolderRole::Inbox));
        // Without LSUB every folder counts as subscribed.
        assert!(
            discover(&[entry("Old", &[])], None)
                .folders
                .iter()
                .all(|f| f.subscribed)
        );
    }

    #[test]
    fn decoded_names_cannot_smuggle_line_breaks_or_bidi_controls() {
        // `&AAo-` is a line feed and `&IC4-` a right-to-left override once decoded.
        let folders = discover(
            &[
                entry("INBOX", &[]),
                entry("Evil&AAo-Line", &[]),
                entry("Invoice&IC4-fdp.exe", &[]),
                entry("Zero&IAs-Width/Child", &[]),
            ],
            None,
        )
        .folders;
        assert_eq!(find(&folders, "Evil&AAo-Line").name, "EvilLine");
        assert_eq!(find(&folders, "Invoice&IC4-fdp.exe").name, "Invoicefdp.exe");
        assert_eq!(
            find(&folders, "Zero&IAs-Width").name,
            "ZeroWidth",
            "an unlisted parent too"
        );
    }

    #[test]
    fn only_a_listing_that_names_the_inbox_is_complete() {
        assert!(discover(&[entry("INBOX", &[]), entry("Projects", &[])], None).complete);
        assert!(discover(&[entry("inbox", &[])], None).complete);
        // An empty answer still yields an inbox to sync, but cannot prove anything is gone.
        let empty = discover(&[], None);
        assert!(!empty.complete);
        assert_eq!(empty.folders.len(), 1);
        assert_eq!(empty.folders[0].role, Some(FolderRole::Inbox));
        assert!(!discover(&[entry("Projects", &[])], None).complete);
        assert!(!discover(&[entry("INBOX", &["\\NonExistent"])], None).complete);
    }

    #[test]
    fn a_noselect_folder_never_takes_a_role() {
        let folders = discover(
            &[entry("INBOX", &[]), entry("Trash", &["\\Noselect"])],
            None,
        )
        .folders;
        assert_eq!(role_of(&folders, FolderRole::Trash), None);
    }
}
