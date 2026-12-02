//! Meeting invitations as Outlook/Exchange, Google Calendar and Apple Calendar send them
//! (synthetic messages modelled on their MIME structure; example.com data only).

use super::{base64, body_text};
use crate::{InspectLimits, Inspection, attachment_bytes, inspect};

const OUTLOOK_ICS: &str = "BEGIN:VCALENDAR\r\n\
METHOD:REQUEST\r\n\
PRODID:-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN\r\n\
VERSION:2.0\r\n\
BEGIN:VTIMEZONE\r\n\
TZID:Romance Standard Time\r\n\
BEGIN:STANDARD\r\n\
DTSTART:16011028T030000\r\n\
RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\n\
TZOFFSETFROM:+0200\r\n\
TZOFFSETTO:+0100\r\n\
END:STANDARD\r\n\
BEGIN:DAYLIGHT\r\n\
DTSTART:16010325T020000\r\n\
RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\n\
TZOFFSETFROM:+0100\r\n\
TZOFFSETTO:+0200\r\n\
END:DAYLIGHT\r\n\
END:VTIMEZONE\r\n\
BEGIN:VEVENT\r\n\
ORGANIZER;CN=\"Someone\":mailto:someone@example.com\r\n\
ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=you@example.com:mailto:you@example.com\r\n\
DESCRIPTION;LANGUAGE=en-US:Quarterly planning.\\n\\nAgenda: budget\\, hiring\\; risks.\\n\r\n\
UID:040000008200E00074C5B7101A82E00800000000A1B2C3D4E5F6A7B8C9D0E1F2A3B4C5D6\r\n\
SUMMARY;LANGUAGE=en-US:Planning\r\n\
DTSTART;TZID=\"Romance Standard Time\":20261215T073000\r\n\
DTEND;TZID=\"Romance Standard Time\":20261215T083000\r\n\
CLASS:PUBLIC\r\n\
PRIORITY:5\r\n\
DTSTAMP:20261201T101500Z\r\n\
TRANSP:OPAQUE\r\n\
STATUS:CONFIRMED\r\n\
SEQUENCE:0\r\n\
LOCATION;LANGUAGE=en-US:Room 4\r\n\
X-MICROSOFT-CDO-APPT-SEQUENCE:0\r\n\
X-MICROSOFT-CDO-BUSYSTATUS:TENTATIVE\r\n\
X-MICROSOFT-CDO-ALLDAYEVENT:FALSE\r\n\
X-MICROSOFT-DONOTFORWARDMEETING:FALSE\r\n\
X-MS-OLK-AUTOFILLLOCATION:FALSE\r\n\
X-MS-OLK-CONFTYPE:0\r\n\
X-MS-OLK-SENDER;CN=\"Someone\":mailto:someone@example.com\r\n\
X-ALT-DESC;FMTTYPE=text/html:<html><body><p>Quarterly planning.</p><p style=\"display:none\">hidden</p></body></html>\r\n\
BEGIN:VALARM\r\n\
END:VALARM\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

const GOOGLE_ICS: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Google Inc//Google Calendar 70.9054//EN\r\nVERSION:2.0\r\nCALSCALE:GREGORIAN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nDTSTART:20261215T063000Z\r\nDTEND:20261215T073000Z\r\nDTSTAMP:20261201T101500Z\r\nORGANIZER;CN=organizer@example.com:mailto:organizer@example.com\r\nUID:abc123def456@example.com\r\nATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=\r\n TRUE;CN=you@example.com;X-NUM-GUESTS=0:mailto:you@example.com\r\nDESCRIPTION:Weekly sync\r\nSEQUENCE:0\r\nSTATUS:CONFIRMED\r\nSUMMARY:Sync\r\nTRANSP:OPAQUE\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const APPLE_ICS: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nPRODID:-//Apple Inc.//macOS 15.0//EN\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Custom/Office\r\nBEGIN:DAYLIGHT\r\nDTSTART:19810329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nTZNAME:CEST\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nEND:DAYLIGHT\r\nBEGIN:STANDARD\r\nDTSTART:19961027T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nTZNAME:CET\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:9F0E1D2C-3B4A-5968-7766-554433221100\r\nDTSTART;TZID=Custom/Office:20260710T090000\r\nDTEND;TZID=Custom/Office:20260710T100000\r\nSUMMARY:Design re\r\n view\r\nDESCRIPTION:Bring the\r\n  mockups.\r\nORGANIZER;CN=\"Organizer, Example\":mailto:organizer@example.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:you@example.com\r\nSEQUENCE:0\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn headers(content_type: &str) -> String {
    format!(
        "From: Someone <someone@example.com>\r\nTo: You <you@example.com>\r\nSubject: Planning\r\nMIME-Version: 1.0\r\nContent-Type: {content_type}\r\n"
    )
}

fn b64_part(content_type: &str, extra: &str, body: &[u8]) -> String {
    format!(
        "Content-Type: {content_type}\r\n{extra}Content-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        base64(body)
    )
}

const PLAIN: &str = "Quarterly planning.\r\nAgenda: budget, hiring, risks.\r\n";
const HTML: &str =
    "<html><body><p>Quarterly planning.</p><p>Agenda: budget, hiring, risks.</p></body></html>";

/// Outlook/Exchange: multipart/mixed > multipart/alternative [plain, html, calendar], plus an
/// optional extra part.
fn outlook_mixed(extra: Option<String>) -> Vec<u8> {
    let mut raw = headers("multipart/mixed; boundary=\"_mix_\"");
    raw.push_str("\r\n--_mix_\r\nContent-Type: multipart/alternative; boundary=\"_alt_\"\r\n\r\n");
    for part in [
        b64_part("text/plain; charset=\"utf-8\"", "", PLAIN.as_bytes()),
        b64_part("text/html; charset=\"utf-8\"", "", HTML.as_bytes()),
        b64_part(
            "text/calendar; charset=\"utf-8\"; method=REQUEST",
            "",
            OUTLOOK_ICS.as_bytes(),
        ),
    ] {
        raw.push_str("--_alt_\r\n");
        raw.push_str(&part);
    }
    raw.push_str("--_alt_--\r\n");
    if let Some(extra) = extra {
        raw.push_str("--_mix_\r\n");
        raw.push_str(&extra);
    }
    raw.push_str("--_mix_--\r\n");
    raw.into_bytes()
}

fn run(raw: &[u8]) -> Inspection {
    inspect(raw, &InspectLimits::default())
}

fn names(inspection: &Inspection) -> Vec<&str> {
    inspection
        .attachments
        .iter()
        .map(|a| a.name.as_str())
        .collect()
}

#[test]
fn outlook_single_part_calendar_shows_the_description_as_body() {
    let mut raw = headers("text/calendar; method=REQUEST; charset=\"utf-8\"");
    raw.push_str("Content-Transfer-Encoding: 8bit\r\n\r\n");
    raw.push_str(OUTLOOK_ICS);
    let inspection = run(raw.as_bytes());

    assert_eq!(
        "Quarterly planning.\n\nAgenda: budget, hiring; risks.",
        body_text(&inspection)
    );
    assert!(
        inspection.attachments.is_empty(),
        "{:?}",
        names(&inspection)
    );
    let invite = inspection.invite.as_deref().expect("an invite");
    assert!(invite.contains("DTSTART;TZID=\"Romance Standard Time\":20261215T073000"));
    // X-ALT-DESC is never rendered: its hidden paragraph is not in the body.
    assert!(!body_text(&inspection).contains("hidden"));
    assert_eq!(None, inspection.assessment);
}

#[test]
fn outlook_alternative_keeps_the_html_body_and_hides_the_calendar_part() {
    let inspection = run(&outlook_mixed(None));
    assert_eq!(
        "Quarterly planning.\n\nAgenda: budget, hiring, risks.",
        body_text(&inspection)
    );
    assert!(inspection.invite.is_some());
    assert!(
        inspection.attachments.is_empty(),
        "{:?}",
        names(&inspection)
    );
}

#[test]
fn outlook_with_an_unnamed_ics_copy_lists_it_as_invite_ics() {
    let extra = b64_part("application/ics", "", OUTLOOK_ICS.as_bytes());
    let raw = outlook_mixed(Some(extra));
    let inspection = run(&raw);
    assert!(body_text(&inspection).starts_with("Quarterly planning."));
    assert!(inspection.invite.is_some());
    assert_eq!(vec!["invite.ics"], names(&inspection));
    let (name, bytes) = attachment_bytes(&raw, 0).expect("the copy");
    assert_eq!("invite.ics", name);
    assert!(bytes.starts_with(b"BEGIN:VCALENDAR"));
}

#[test]
fn an_unnamed_ics_attachment_alone_becomes_the_invite() {
    let mut raw = headers("multipart/mixed; boundary=\"m\"");
    raw.push_str("\r\n--m\r\n");
    raw.push_str(&b64_part("text/plain; charset=utf-8", "", PLAIN.as_bytes()));
    raw.push_str("--m\r\n");
    raw.push_str(&b64_part(
        "application/ics",
        "Content-Disposition: attachment\r\n",
        OUTLOOK_ICS.as_bytes(),
    ));
    raw.push_str("--m--\r\n");
    let inspection = run(raw.as_bytes());
    assert!(inspection.invite.is_some());
    assert!(
        inspection.attachments.is_empty(),
        "{:?}",
        names(&inspection)
    );
    assert!(body_text(&inspection).starts_with("Quarterly planning."));
}

#[test]
fn google_invite_keeps_the_body_and_lists_the_named_invite_ics() {
    let mut raw = headers("multipart/mixed; boundary=\"g1\"");
    raw.push_str("\r\n--g1\r\nContent-Type: multipart/alternative; boundary=\"g2\"\r\n\r\n");
    for part in [
        b64_part("text/plain; charset=\"UTF-8\"", "", b"Weekly sync\r\n"),
        b64_part(
            "text/html; charset=\"UTF-8\"",
            "",
            b"<html><body><p>Weekly sync</p></body></html>",
        ),
        b64_part(
            "text/calendar; charset=\"UTF-8\"; method=REQUEST",
            "",
            GOOGLE_ICS.as_bytes(),
        ),
    ] {
        raw.push_str("--g2\r\n");
        raw.push_str(&part);
    }
    raw.push_str("--g2--\r\n--g1\r\n");
    raw.push_str(&b64_part(
        "application/ics; name=\"invite.ics\"",
        "Content-Disposition: attachment; filename=\"invite.ics\"\r\n",
        GOOGLE_ICS.as_bytes(),
    ));
    raw.push_str("--g1--\r\n");
    let inspection = run(raw.as_bytes());
    assert_eq!("Weekly sync", body_text(&inspection));
    assert!(
        inspection
            .invite
            .as_deref()
            .is_some_and(|i| i.contains("DTSTART:20261215T063000Z"))
    );
    assert_eq!(vec!["invite.ics"], names(&inspection));
}

#[test]
fn google_invite_attached_only_as_a_named_file_stays_listed() {
    let mut raw = headers("multipart/mixed; boundary=\"g\"");
    raw.push_str("\r\n--g\r\n");
    raw.push_str(&b64_part(
        "text/plain; charset=UTF-8",
        "",
        b"Weekly sync\r\n",
    ));
    raw.push_str("--g\r\n");
    raw.push_str(&b64_part(
        "application/ics; name=\"invite.ics\"",
        "Content-Disposition: attachment; filename=\"invite.ics\"\r\n",
        GOOGLE_ICS.as_bytes(),
    ));
    raw.push_str("--g--\r\n");
    let inspection = run(raw.as_bytes());
    assert!(inspection.invite.is_some());
    assert_eq!(vec!["invite.ics"], names(&inspection));
}

#[test]
fn apple_invite_with_folded_lines_keeps_the_plain_body() {
    let mut raw = headers("multipart/alternative; boundary=\"Apple-Mail=_1\"");
    raw.push_str("\r\n--Apple-Mail=_1\r\n");
    raw.push_str("Content-Type: text/plain; charset=us-ascii\r\nContent-Transfer-Encoding: 7bit\r\n\r\nBring the mockups.\r\n");
    raw.push_str("--Apple-Mail=_1\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\nContent-Transfer-Encoding: 7bit\r\n\r\n");
    raw.push_str(APPLE_ICS);
    raw.push_str("--Apple-Mail=_1--\r\n");
    let inspection = run(raw.as_bytes());
    assert_eq!("Bring the mockups.", body_text(&inspection));
    assert!(
        inspection
            .invite
            .as_deref()
            .is_some_and(|i| i.contains("TZID:Custom/Office"))
    );
    assert!(inspection.attachments.is_empty());
}

#[test]
fn cancellations_and_replies_are_invites_but_published_calendars_are_attachments() {
    for (method, invite) in [("CANCEL", true), ("REPLY", true), ("PUBLISH", false)] {
        let ics = OUTLOOK_ICS.replace("METHOD:REQUEST", &format!("METHOD:{method}"));
        let mut raw = headers("multipart/mixed; boundary=\"m\"");
        raw.push_str("\r\n--m\r\n");
        raw.push_str(&b64_part("text/plain", "", b"See the event.\r\n"));
        raw.push_str("--m\r\n");
        raw.push_str(&b64_part("text/calendar", "", ics.as_bytes()));
        raw.push_str("--m--\r\n");
        let inspection = run(raw.as_bytes());
        assert_eq!(invite, inspection.invite.is_some(), "{method}");
        let expected: Vec<&str> = if invite { vec![] } else { vec!["invite.ics"] };
        assert_eq!(expected, names(&inspection), "{method}");
    }
}

#[test]
fn unnamed_attachments_are_named_after_their_type() {
    let mut raw = headers("multipart/mixed; boundary=\"m\"");
    raw.push_str("\r\n--m\r\n");
    raw.push_str(&b64_part("text/plain", "", b"Files attached.\r\n"));
    for (content_type, body) in [
        ("application/pdf", b"%PDF-1.7\n".as_slice()),
        ("image/png", b"\x89PNG\r\n\x1a\n".as_slice()),
        ("application/x-unknown-thing", b"data".as_slice()),
    ] {
        raw.push_str("--m\r\n");
        raw.push_str(&b64_part(
            content_type,
            "Content-Disposition: attachment\r\n",
            body,
        ));
    }
    raw.push_str(
        "--m\r\nContent-Type: message/rfc822\r\n\r\nFrom: a@example.com\r\n\r\nforwarded\r\n",
    );
    raw.push_str("--m--\r\n");
    let inspection = run(raw.as_bytes());
    assert_eq!(
        vec![
            "attachment.pdf",
            "attachment.png",
            "attachment.bin",
            "message.eml"
        ],
        names(&inspection)
    );
    assert_eq!(
        "attachment.pdf",
        attachment_bytes(raw.as_bytes(), 0).expect("the pdf").0
    );
}
