//! Calendar mapping between Microsoft Graph and the desktop UI model (RFC 5545-shaped
//! `CalendarEvent`, see docs/ARCHITECTURE.md "Calendar"). Every Graph request that returns an
//! event asks for times in UTC (`EVENT_PREFER`), so events reach the UI as concrete,
//! non-recurring occurrences in UTC plus the event's own zone (`originalTimeZone`), which the UI
//! uses to show and edit the wall clock the organizer chose. Writes send wall-clock times with
//! the Windows zone name Graph documents (IANA → Windows through CLDR), and changes are sent as
//! a minimal PATCH: fields the user did not change (notes with their HTML and join links,
//! attendees with their types, location) are never rewritten.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::error::{MailError, MailResult, codes};
use crate::windows_zones::{base_offset_minutes, windows_zone};

/// `Prefer` header of every Graph event request that returns events: times in UTC, body as text.
pub const EVENT_PREFER: &str = "outlook.timezone=\"UTC\", outlook.body-content-type=\"text\"";

/// Event fields read from Graph (calendar view and single-event reads).
pub const EVENT_FIELDS: &str = "id,iCalUId,subject,isAllDay,start,end,location,organizer,attendees,body,bodyPreview,isReminderOn,reminderMinutesBeforeStart,responseStatus,isOrganizer,originalStartTimeZone,type,seriesMasterId";

/// The longest notes kept (characters); longer notes are shown cut and cannot be edited here.
const MAX_NOTES: usize = 10_000;
/// The longest title or location kept, read and written alike (characters).
const MAX_FIELD: usize = 2000;
/// The most attendees shown; events with more cannot have their attendees edited here.
const MAX_ATTENDEES: usize = 200;
/// Graph's own limit for numbered recurrences in Outlook (the UI caps at the same value).
pub const MAX_OCCURRENCES: u32 = 999;

/// Ids the UI sees are `<accountId>|<graph id>` so they never collide across accounts.
pub fn scoped(account: &str, id: &str) -> String {
    format!("{account}|{id}")
}

pub fn unscope(value: &str) -> MailResult<(&str, &str)> {
    value
        .split_once('|')
        .filter(|(a, i)| !a.is_empty() && !i.is_empty())
        .ok_or_else(|| MailError::invalid("Unknown calendar item."))
}

fn wall_clock(value: &Value) -> Option<String> {
    // "2026-12-01T10:00:00.0000000" → "2026-12-01T10:00"
    let text = value.get("dateTime")?.as_str()?;
    (text.len() >= 16 && text.is_char_boundary(16)).then(|| text[..16].to_string())
}

/// The base UTC offset (minutes) of the zone an event was written in, when it is known.
fn event_offset(e: &Value) -> Option<i32> {
    e.get("originalStartTimeZone")
        .and_then(Value::as_str)
        .map(str::trim)
        .and_then(|z| {
            if is_utc(z) {
                Some(0)
            } else {
                base_offset_minutes(z)
            }
        })
}

/// The date of an all-day boundary. Graph keeps all-day events at midnight in their own zone;
/// read in UTC they come back shifted by that zone's offset (23:00 the day before for Madrid in
/// winter, 11:00 the day before for Auckland in summer). Moved by the zone's base offset, the
/// time is within an hour (daylight saving) of local midnight, so the nearest midnight is exact.
/// Without a known zone the UTC value is rounded the same way (exact under 12 hours from UTC).
fn all_day_date(wall: &str, offset_minutes: Option<i32>) -> Option<String> {
    let at = chrono::NaiveDateTime::parse_from_str(wall, "%Y-%m-%dT%H:%M").ok()?
        + chrono::Duration::minutes(i64::from(offset_minutes.unwrap_or(0)));
    let date = if chrono::Timelike::hour(&at) >= 12 {
        at.date().succ_opt()?
    } else {
        at.date()
    };
    Some(format!("{}T00:00", date.format("%Y-%m-%d")))
}

/// The attendees exactly as the UI gets them, and whether that is the whole list (at most
/// `MAX_ATTENDEES`, every one with an address).
fn ui_attendees(e: &Value) -> (Vec<Value>, bool) {
    let list = e
        .get("attendees")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let shown: Vec<Value> = list
        .iter()
        .take(MAX_ATTENDEES)
        .filter_map(|a| {
            let mut p = person(a, a.pointer("/status/response").and_then(Value::as_str))?;
            p["role"] = json!(role(a.get("type").and_then(Value::as_str)));
            Some(p)
        })
        .collect();
    let complete = shown.len() == list.len();
    (shown, complete)
}

fn partstat(response: Option<&str>) -> &'static str {
    match response {
        Some("accepted") | Some("organizer") => "ACCEPTED",
        Some("tentativelyAccepted") => "TENTATIVE",
        Some("declined") => "DECLINED",
        _ => "NEEDS-ACTION",
    }
}

fn role(kind: Option<&str>) -> &'static str {
    match kind {
        Some("optional") => "optional",
        Some("resource") => "resource",
        _ => "required",
    }
}

fn person(value: &Value, response: Option<&str>) -> Option<Value> {
    let address = value.get("emailAddress")?;
    let email = address.get("address")?.as_str()?.to_string();
    let name = address
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty());
    let mut out = json!({ "email": email, "partstat": partstat(response) });
    if let Some(name) = name {
        out["name"] = json!(name);
    }
    Some(out)
}

fn text(value: &Value, key: &str, max: usize) -> String {
    crate::headers::clean(value.get(key).and_then(Value::as_str).unwrap_or(""), max)
}

/// Multi-line text (notes): line breaks and tabs kept, other control characters removed; and
/// whether all of it fit in `MAX_NOTES`.
fn clean_notes_full(value: &str) -> (String, bool) {
    let mut chars = value
        .replace("\r\n", "\n")
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect::<Vec<char>>();
    let complete = chars.len() <= MAX_NOTES;
    chars.truncate(MAX_NOTES);
    (
        chars.into_iter().collect::<String>().trim().to_string(),
        complete,
    )
}

fn clean_notes(value: &str) -> String {
    clean_notes_full(value).0
}

/// The notes as plain text, and whether they are the whole body: the full text body when Graph
/// sent it as text (`EVENT_PREFER`) and it fits, else the preview (incomplete). Only complete
/// notes can be edited: saving a cut copy would delete the rest.
fn notes_of(e: &Value) -> (String, bool) {
    let body = e.get("body");
    let is_text = body
        .and_then(|b| b.get("contentType"))
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("text"));
    match body.and_then(|b| b.get("content")).and_then(Value::as_str) {
        Some(content) if is_text => clean_notes_full(content),
        _ => (
            clean_notes(e.get("bodyPreview").and_then(Value::as_str).unwrap_or("")),
            false,
        ),
    }
}

/// The ETag of an event as read (`@odata.etag`), for a conditional write.
pub fn etag(e: &Value) -> Option<&str> {
    e.get("@odata.etag")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
}

fn is_utc(zone: &str) -> bool {
    matches!(zone, "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT" | "Z")
}

/// Graph event (read with `EVENT_PREFER`, times in UTC) → UI `CalendarEvent`.
pub fn event_from_graph(account: &str, calendar_id: &str, e: &Value) -> Option<Value> {
    let id = e.get("id")?.as_str()?;
    let all_day = e.get("isAllDay").and_then(Value::as_bool).unwrap_or(false);
    let mut start = wall_clock(e.get("start")?)?;
    let mut end = wall_clock(e.get("end")?)?;
    if all_day {
        let offset = event_offset(e);
        start = all_day_date(&start, offset)?;
        end = all_day_date(&end, offset)?;
        if end <= start {
            end = all_day_date(&format!("{}T12:00", &start[..10]), None)?;
        }
    }
    // Times are read in UTC; a zone label other than UTC can only be an IANA name Graph echoed.
    let label = e
        .pointer("/start/timeZone")
        .and_then(Value::as_str)
        .unwrap_or("UTC");
    let tzid = if all_day {
        Value::Null
    } else if !is_utc(label) && label.contains('/') && windows_zone(label).is_some() {
        json!(label)
    } else {
        json!("UTC")
    };
    let response = e
        .pointer("/responseStatus/response")
        .and_then(Value::as_str);
    let is_organizer = e
        .get("isOrganizer")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (attendees, attendees_complete) = ui_attendees(e);
    let (notes, notes_complete) = notes_of(e);
    let reminders: Vec<i64> = if e
        .get("isReminderOn")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        e.get("reminderMinutesBeforeStart")
            .and_then(Value::as_i64)
            .into_iter()
            .collect()
    } else {
        Vec::new()
    };
    let in_series = matches!(
        e.get("type").and_then(Value::as_str),
        Some("occurrence") | Some("exception")
    );
    let series = e
        .get("seriesMasterId")
        .and_then(Value::as_str)
        .filter(|s| in_series && !s.is_empty())
        .map(|s| json!(scoped(account, s)))
        .unwrap_or(Value::Null);
    let original_zone = e
        .get("originalStartTimeZone")
        .and_then(Value::as_str)
        .map(|z| crate::headers::clean(z, 100))
        .filter(|z| !z.is_empty())
        .map(Value::String)
        .unwrap_or(Value::Null);
    Some(json!({
        "uid": scoped(account, id),
        "calendarId": scoped(account, calendar_id),
        "title": text(e, "subject", MAX_FIELD),
        "allDay": all_day,
        "start": start,
        "end": end,
        "tzid": tzid,
        "originalTimeZone": original_zone,
        "rrule": Value::Null,
        "seriesUid": series,
        "exdates": [],
        "overrides": {},
        "location": e.pointer("/location/displayName").and_then(Value::as_str).map(|l| crate::headers::clean(l, MAX_FIELD)).unwrap_or_default(),
        "organizer": e.get("organizer").and_then(|o| person(o, Some("accepted"))).unwrap_or(Value::Null),
        "attendees": attendees,
        "attendeesComplete": attendees_complete,
        "reminders": reminders,
        "notes": notes,
        "notesComplete": notes_complete,
        "sequence": 0,
        "myResponse": if is_organizer { Value::Null } else { json!(partstat(response)) },
    }))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendeeInput {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    /// required / optional / resource (Graph attendee type); required when absent.
    #[serde(default)]
    pub role: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceInput {
    pub freq: String,
    #[serde(default = "one")]
    pub interval: u32,
    #[serde(default)]
    pub by_day: Option<Vec<String>>,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub until: Option<String>,
}

fn one() -> u32 {
    1
}

/// The UI's `EventDraft`, plus the instants of a timed event (`startUtc`/`endUtc`, RFC 3339)
/// computed by the UI from `tzid`, used when the zone has no Windows name.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDraftInput {
    #[serde(default)]
    pub calendar_id: String,
    pub title: String,
    pub all_day: bool,
    pub start: String,
    pub end: String,
    /// IANA zone of `start`/`end`; for an all-day event, the zone its midnights belong to.
    #[serde(default)]
    pub tzid: Option<String>,
    #[serde(default)]
    pub start_utc: Option<String>,
    #[serde(default)]
    pub end_utc: Option<String>,
    #[serde(default)]
    pub rrule: Option<RecurrenceInput>,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub attendees: Vec<AttendeeInput>,
    #[serde(default)]
    pub reminders: Vec<i64>,
    #[serde(default)]
    pub notes: String,
}

/// Moving/resizing an event: new wall-clock times in `tzid` (the event's own zone).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventMoveInput {
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub tzid: Option<String>,
    #[serde(default)]
    pub start_utc: Option<String>,
    #[serde(default)]
    pub end_utc: Option<String>,
    #[serde(default)]
    pub calendar_id: String,
}

fn valid_wall_clock(value: &str) -> bool {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M").is_ok()
}

fn day_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "MO" => "monday",
        "TU" => "tuesday",
        "WE" => "wednesday",
        "TH" => "thursday",
        "FR" => "friday",
        "SA" => "saturday",
        "SU" => "sunday",
        _ => return None,
    })
}

fn recurrence(rule: &RecurrenceInput, start: &str) -> MailResult<Value> {
    let date = chrono::NaiveDateTime::parse_from_str(start, "%Y-%m-%dT%H:%M")
        .map_err(|_| MailError::invalid("The event start is not valid."))?
        .date();
    let interval = rule.interval.clamp(1, 999);
    let pattern = match rule.freq.as_str() {
        "DAILY" => json!({ "type": "daily", "interval": interval }),
        "WEEKLY" => {
            let days: Vec<&str> = match &rule.by_day {
                Some(days) if !days.is_empty() => days.iter().filter_map(|d| day_name(d)).collect(),
                _ => vec![
                    day_name(&chrono::Datelike::weekday(&date).to_string()[..2].to_uppercase())
                        .unwrap_or("monday"),
                ],
            };
            json!({ "type": "weekly", "interval": interval, "daysOfWeek": days, "firstDayOfWeek": "monday" })
        }
        "MONTHLY" => {
            json!({ "type": "absoluteMonthly", "interval": interval, "dayOfMonth": chrono::Datelike::day(&date) })
        }
        "YEARLY" => {
            json!({ "type": "absoluteYearly", "interval": interval, "dayOfMonth": chrono::Datelike::day(&date), "month": chrono::Datelike::month(&date) })
        }
        _ => return Err(MailError::invalid("Unsupported repetition.")),
    };
    let start_date = date.format("%Y-%m-%d").to_string();
    let range = if let Some(count) = rule.count {
        if count == 0 || count > MAX_OCCURRENCES {
            return Err(MailError::invalid(format!(
                "A series can have at most {MAX_OCCURRENCES} occurrences."
            )));
        }
        json!({ "type": "numbered", "startDate": start_date, "numberOfOccurrences": count })
    } else if let Some(until) = &rule.until {
        let end = until.get(..10).unwrap_or(&start_date).to_string();
        json!({ "type": "endDate", "startDate": start_date, "endDate": end })
    } else {
        json!({ "type": "noEnd", "startDate": start_date })
    };
    Ok(json!({ "pattern": pattern, "range": range }))
}

/// What a time change needs: wall clocks, the IANA zone and the instants the UI computed.
#[derive(Debug, Clone, Copy, Default)]
pub struct TimesInput<'a> {
    pub start: &'a str,
    pub end: &'a str,
    pub all_day: bool,
    pub tzid: Option<&'a str>,
    pub start_utc: Option<&'a str>,
    pub end_utc: Option<&'a str>,
    /// The event's current zone as Graph names it (`originalStartTimeZone`): all-day events keep
    /// their midnights in it.
    pub keep_zone: Option<&'a str>,
}

fn utc_wall(instant: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(instant)
        .ok()
        .map(|d| d.to_utc().format("%Y-%m-%dT%H:%M:%S").to_string())
}

/// A zone name Graph accepts for an IANA zone: its Windows name (CLDR), "UTC" for UTC.
fn graph_zone(tzid: Option<&str>) -> Option<&'static str> {
    let zone = tzid.map(str::trim).filter(|z| !z.is_empty())?;
    if is_utc(zone) {
        return Some("UTC");
    }
    windows_zone(zone)
}

/// Start/end (and `isAllDay`) for Graph. Timed events: the wall clock with the zone's Windows
/// name; a zone without one (or none at all) is sent as the UTC instants the UI computed, so a
/// valid IANA zone never produces a 400. All-day events: midnights (end exclusive) in one zone.
pub fn graph_times(t: &TimesInput) -> MailResult<Value> {
    if !valid_wall_clock(t.start) || !valid_wall_clock(t.end) || t.end <= t.start {
        return Err(MailError::invalid("An event must end after it starts."));
    }
    let at = |wall: String, zone: &str| json!({ "dateTime": wall, "timeZone": zone });
    if t.all_day {
        if !t.start.ends_with("T00:00") || !t.end.ends_with("T00:00") {
            return Err(MailError::invalid(
                "An all-day event must start and end at midnight.",
            ));
        }
        let zone = t
            .keep_zone
            .map(str::trim)
            .filter(|z| !z.is_empty() && z.len() <= 100 && !z.starts_with("tzone:"))
            .map(str::to_string)
            .or_else(|| graph_zone(t.tzid).map(str::to_string))
            .unwrap_or_else(|| "UTC".to_string());
        return Ok(json!({
            "isAllDay": true,
            "start": at(format!("{}:00", t.start), &zone),
            "end": at(format!("{}:00", t.end), &zone),
        }));
    }
    if let Some(zone) = graph_zone(t.tzid) {
        return Ok(json!({
            "isAllDay": false,
            "start": at(format!("{}:00", t.start), zone),
            "end": at(format!("{}:00", t.end), zone),
        }));
    }
    let tzid = t.tzid.map(str::trim).filter(|z| !z.is_empty());
    match (t.start_utc.and_then(utc_wall), t.end_utc.and_then(utc_wall)) {
        (Some(start), Some(end)) if end > start => Ok(json!({
            "isAllDay": false,
            "start": at(start, "UTC"),
            "end": at(end, "UTC"),
        })),
        (Some(_), Some(_)) => Err(MailError::invalid("An event must end after it starts.")),
        // No zone and no instants: the wall clock is UTC (older callers).
        _ if tzid.is_none() => Ok(json!({
            "isAllDay": false,
            "start": at(format!("{}:00", t.start), "UTC"),
            "end": at(format!("{}:00", t.end), "UTC"),
        })),
        _ => Err(MailError::invalid("Unknown time zone.")),
    }
}

fn draft_times(draft: &EventDraftInput) -> TimesInput<'_> {
    TimesInput {
        start: &draft.start,
        end: &draft.end,
        all_day: draft.all_day,
        tzid: draft.tzid.as_deref(),
        start_utc: draft.start_utc.as_deref(),
        end_utc: draft.end_utc.as_deref(),
        keep_zone: None,
    }
}

fn attendee_json(a: &AttendeeInput, kind: &str) -> Value {
    json!({
        "emailAddress": { "address": a.email.trim(), "name": a.name.clone().unwrap_or_default() },
        "type": kind,
    })
}

fn reminder_fields(body: &mut Map<String, Value>, reminder: Option<i64>) {
    body.insert("isReminderOn".into(), json!(reminder.is_some()));
    if let Some(minutes) = reminder {
        body.insert(
            "reminderMinutesBeforeStart".into(),
            json!(minutes.clamp(0, 40_320)),
        );
    }
}

fn text_body(notes: &str) -> Value {
    json!({ "contentType": "text", "content": clean_notes(notes) })
}

/// A repeating timed event needs a zone Graph knows: anchored to UTC instead, every occurrence
/// after a daylight-saving change would move by an hour.
fn series_zone(draft: &EventDraftInput) -> MailResult<()> {
    let zoned = draft
        .tzid
        .as_deref()
        .map(str::trim)
        .filter(|z| !z.is_empty());
    if draft.rrule.is_some() && !draft.all_day && zoned.is_some() && graph_zone(zoned).is_none() {
        return Err(MailError::invalid(
            "This time zone cannot be used for a repeating event; choose another one.",
        ));
    }
    Ok(())
}

/// UI draft → Graph event body for a new event.
pub fn graph_event(draft: &EventDraftInput) -> MailResult<Value> {
    series_zone(draft)?;
    let Value::Object(mut body) = graph_times(&draft_times(draft))? else {
        unreachable!("graph_times returns an object")
    };
    body.insert(
        "subject".into(),
        json!(crate::headers::clean(&draft.title, MAX_FIELD)),
    );
    body.insert(
        "location".into(),
        json!({ "displayName": crate::headers::clean(&draft.location, MAX_FIELD) }),
    );
    body.insert(
        "attendees".into(),
        json!(
            draft
                .attendees
                .iter()
                .take(MAX_ATTENDEES)
                .map(|a| attendee_json(a, role(a.role.as_deref())))
                .collect::<Vec<_>>()
        ),
    );
    reminder_fields(&mut body, draft.reminders.first().copied());
    if !clean_notes(&draft.notes).is_empty() {
        body.insert("body".into(), text_body(&draft.notes));
    }
    if let Some(rule) = &draft.rrule {
        body.insert("recurrence".into(), recurrence(rule, &draft.start)?);
    }
    Ok(Value::Object(body))
}

/// Only the organizer's copy can be changed (an invitee's change would not reach anyone else
/// and Graph refuses most of them).
pub fn ensure_organizer(current: &Value) -> MailResult<()> {
    if current.get("isOrganizer").and_then(Value::as_bool) == Some(false) {
        return Err(MailError::new(
            codes::READ_ONLY,
            "Only the organizer can change this event.",
        ));
    }
    Ok(())
}

fn same_instant(utc: Option<&str>, current_utc_wall: &str) -> bool {
    utc.and_then(utc_wall)
        .is_some_and(|w| w.get(..16) == Some(current_utc_wall))
}

fn email_key(email: &str) -> String {
    email.trim().to_lowercase()
}

/// An all-day event whose zone is unknown shows dates that may be a day off (zones 12 hours or
/// more from UTC); writing them back would move the event, so its dates cannot be changed here.
fn ensure_known_all_day_zone(current: &Value) -> MailResult<()> {
    let all_day = current
        .get("isAllDay")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if all_day && event_offset(current).is_none() {
        return Err(MailError::invalid(
            "The dates of this all-day event cannot be changed here (its time zone is unknown).",
        ));
    }
    Ok(())
}

/// UI draft + the event as Graph has it now (read with `EVENT_PREFER`) → the PATCH body with
/// only what changed, compared with exactly what the UI was given. Unchanged notes are never
/// rewritten (their HTML and join links stay); notes or attendees the UI only got in part
/// (`notesComplete`/`attendeesComplete` false) cannot be changed; attendees keep their types;
/// an event in a series cannot get its own repetition.
pub fn graph_patch(draft: &EventDraftInput, current: &Value) -> MailResult<Value> {
    ensure_organizer(current)?;
    let now = event_from_graph("-", "-", current)
        .ok_or_else(|| MailError::protocol("the event is unreadable"))?;
    let mut patch = Map::new();

    let title = crate::headers::clean(&draft.title, MAX_FIELD);
    if title != now["title"].as_str().unwrap_or("") {
        patch.insert("subject".into(), json!(title));
    }

    let now_all_day = now["allDay"].as_bool().unwrap_or(false);
    let now_start = now["start"].as_str().unwrap_or("");
    let now_end = now["end"].as_str().unwrap_or("");
    let times_changed = if draft.all_day != now_all_day {
        true
    } else if draft.all_day {
        draft.start != now_start || draft.end != now_end
    } else if draft.start_utc.is_some() && draft.end_utc.is_some() {
        !same_instant(draft.start_utc.as_deref(), now_start)
            || !same_instant(draft.end_utc.as_deref(), now_end)
    } else {
        let utc = draft.tzid.as_deref().is_none_or(is_utc);
        !(utc && draft.start == now_start && draft.end == now_end)
    };
    if times_changed {
        ensure_known_all_day_zone(current)?;
        let mut times = draft_times(draft);
        times.keep_zone = current
            .get("originalStartTimeZone")
            .and_then(Value::as_str)
            .filter(|_| draft.all_day && now_all_day);
        if let Value::Object(fields) = graph_times(&times)? {
            patch.extend(fields);
        }
    } else {
        graph_times(&draft_times(draft))?; // still validated
    }

    let location = crate::headers::clean(&draft.location, MAX_FIELD);
    if location != now["location"].as_str().unwrap_or("") {
        patch.insert("location".into(), json!({ "displayName": location }));
    }

    let mut wanted: Vec<String> = draft
        .attendees
        .iter()
        .map(|a| email_key(&a.email))
        .collect();
    let (shown, attendees_complete) = ui_attendees(current);
    let mut received: Vec<String> = shown
        .iter()
        .filter_map(|a| a["email"].as_str())
        .map(email_key)
        .collect();
    wanted.sort();
    wanted.dedup();
    received.sort();
    received.dedup();
    if wanted != received {
        if !attendees_complete {
            return Err(MailError::invalid(
                "This event has too many attendees to change them here.",
            ));
        }
        let existing: Vec<&Value> = current
            .get("attendees")
            .and_then(Value::as_array)
            .map(|l| l.iter().collect())
            .unwrap_or_default();
        let list: Vec<Value> = draft
            .attendees
            .iter()
            .take(MAX_ATTENDEES)
            .map(|wanted| {
                let key = email_key(&wanted.email);
                existing
                    .iter()
                    .find(|e| {
                        e.pointer("/emailAddress/address")
                            .and_then(Value::as_str)
                            .is_some_and(|x| email_key(x) == key)
                    })
                    .map(|e| {
                        json!({
                            "emailAddress": e.get("emailAddress").cloned().unwrap_or(Value::Null),
                            "type": role(e.get("type").and_then(Value::as_str)),
                        })
                    })
                    .unwrap_or_else(|| attendee_json(wanted, role(wanted.role.as_deref())))
            })
            .collect();
        patch.insert("attendees".into(), json!(list));
    }

    let reminder = draft.reminders.first().copied();
    if reminder != now["reminders"].get(0).and_then(Value::as_i64) {
        reminder_fields(&mut patch, reminder);
    }

    if clean_notes(&draft.notes) != now["notes"].as_str().unwrap_or("") {
        if now["notesComplete"] != json!(true) {
            return Err(MailError::invalid(
                "These notes are too long or only partly available; change them in Outlook.",
            ));
        }
        patch.insert("body".into(), text_body(&draft.notes));
    }

    let kind = current.get("type").and_then(Value::as_str).unwrap_or("");
    if let Some(rule) = &draft.rrule {
        if matches!(kind, "occurrence" | "exception") {
            return Err(MailError::invalid(
                "This is one occurrence of a series; its repetition cannot be changed here.",
            ));
        }
        series_zone(draft)?;
        patch.insert("recurrence".into(), recurrence(rule, &draft.start)?);
    }
    // No rule in the draft never removes a series' repetition: events reach the UI as instances
    // without their rule, so "none" there means "not shown", not "stop repeating".
    Ok(Value::Object(patch))
}

/// Moving/resizing the event as Graph has it now: only its times, in its own zone.
pub fn graph_move(input: &EventMoveInput, current: &Value) -> MailResult<Value> {
    ensure_organizer(current)?;
    ensure_known_all_day_zone(current)?;
    let all_day = current
        .get("isAllDay")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    graph_times(&TimesInput {
        start: &input.start,
        end: &input.end,
        all_day,
        tzid: input.tzid.as_deref(),
        start_utc: input.start_utc.as_deref(),
        end_utc: input.end_utc.as_deref(),
        keep_zone: current.get("originalStartTimeZone").and_then(Value::as_str),
    })
}

pub fn response_action(response: &str) -> MailResult<&'static str> {
    match response {
        "ACCEPTED" => Ok("accept"),
        "TENTATIVE" => Ok("tentativelyAccept"),
        "DECLINED" => Ok("decline"),
        _ => Err(MailError::invalid("Unknown response.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(value: Value) -> EventDraftInput {
        serde_json::from_value(value).unwrap()
    }

    /// A Madrid event as Graph returns it in UTC (Prefer outlook.timezone="UTC").
    fn madrid_event() -> Value {
        json!({
            "id": "ev1", "subject": "Review", "isAllDay": false, "type": "singleInstance",
            "start": { "dateTime": "2026-12-01T09:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-01T10:00:00.0000000", "timeZone": "UTC" },
            "originalStartTimeZone": "Romance Standard Time",
            "location": { "displayName": "Room 2" },
            "attendees": [
                { "emailAddress": { "name": "Ana", "address": "ana@example.com" }, "type": "required" },
                { "emailAddress": { "address": "room@example.com" }, "type": "resource" },
                { "emailAddress": { "address": "bo@example.com" }, "type": "optional" }
            ],
            "isReminderOn": true, "reminderMinutesBeforeStart": 15,
            "body": { "contentType": "text", "content": "Agenda\r\nJoin: https://teams.example.com/l/meetup" },
            "bodyPreview": "Agenda", "isOrganizer": true
        })
    }

    fn madrid_draft() -> Value {
        json!({
            "calendarId": "a|cal", "title": "Review", "allDay": false,
            "start": "2026-12-01T10:00", "end": "2026-12-01T11:00", "tzid": "Europe/Madrid",
            "startUtc": "2026-12-01T09:00:00.000Z", "endUtc": "2026-12-01T10:00:00.000Z",
            "location": "Room 2",
            "attendees": [
                { "email": "ana@example.com", "name": "Ana", "partstat": "NEEDS-ACTION", "role": "required" },
                { "email": "room@example.com", "partstat": "NEEDS-ACTION", "role": "resource" },
                { "email": "bo@example.com", "partstat": "NEEDS-ACTION", "role": "optional" }
            ],
            "reminders": [15], "notes": "Agenda\nJoin: https://teams.example.com/l/meetup"
        })
    }

    #[test]
    fn maps_a_graph_instance_to_the_ui_model() {
        let e = json!({
            "id": "AAMk=", "subject": "Review", "isAllDay": false,
            "start": { "dateTime": "2026-12-01T10:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-01T11:00:00.0000000", "timeZone": "UTC" },
            "location": { "displayName": "Room 2" },
            "organizer": { "emailAddress": { "name": "Lead", "address": "lead@example.com" } },
            "attendees": [{ "emailAddress": { "address": "you@example.com" }, "status": { "response": "tentativelyAccepted" }, "type": "optional" }],
            "isReminderOn": true, "reminderMinutesBeforeStart": 15,
            "responseStatus": { "response": "tentativelyAccepted" }, "isOrganizer": false, "bodyPreview": "Agenda",
            "type": "occurrence", "seriesMasterId": "MASTER", "originalStartTimeZone": "Romance Standard Time"
        });
        let ui = event_from_graph("acc", "cal", &e).unwrap();
        assert_eq!(ui["uid"], "acc|AAMk=");
        assert_eq!(ui["calendarId"], "acc|cal");
        assert_eq!(ui["start"], "2026-12-01T10:00");
        assert_eq!(ui["tzid"], "UTC");
        assert_eq!(ui["originalTimeZone"], "Romance Standard Time");
        assert_eq!(ui["seriesUid"], "acc|MASTER");
        assert_eq!(ui["myResponse"], "TENTATIVE");
        assert_eq!(ui["attendees"][0]["partstat"], "TENTATIVE");
        assert_eq!(ui["attendees"][0]["role"], "optional");
        assert_eq!(ui["reminders"], json!([15]));
        assert_eq!(ui["organizer"]["name"], "Lead");
        assert_eq!(ui["notes"], "Agenda");
    }

    #[test]
    fn notes_are_the_full_text_body_with_line_breaks() {
        let ui = event_from_graph("a", "c", &madrid_event()).unwrap();
        assert_eq!(
            ui["notes"],
            "Agenda\nJoin: https://teams.example.com/l/meetup"
        );
        // An HTML body (no text Prefer honoured) falls back to the preview, never markup.
        let mut html = madrid_event();
        html["body"] = json!({ "contentType": "html", "content": "<p>Agenda</p>" });
        assert_eq!(
            event_from_graph("a", "c", &html).unwrap()["notes"],
            "Agenda"
        );
    }

    #[test]
    fn all_day_events_are_floating_dates() {
        let e = json!({ "id": "x", "isAllDay": true,
            "start": { "dateTime": "2026-12-24T00:00:00.0000000" }, "end": { "dateTime": "2026-12-26T00:00:00.0000000" } });
        let ui = event_from_graph("a", "c", &e).unwrap();
        assert_eq!(ui["tzid"], Value::Null);
        assert_eq!(ui["start"], "2026-12-24T00:00");
        assert_eq!(ui["end"], "2026-12-26T00:00");
    }

    #[test]
    fn all_day_events_of_a_madrid_calendar_read_in_utc_keep_their_dates() {
        // Midnight in Madrid is 23:00 UTC the day before in winter and 22:00 in summer (DST).
        let winter = json!({ "id": "x", "isAllDay": true,
            "start": { "dateTime": "2026-12-23T23:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-24T23:00:00.0000000", "timeZone": "UTC" } });
        let ui = event_from_graph("a", "c", &winter).unwrap();
        assert_eq!(
            (ui["start"].as_str(), ui["end"].as_str()),
            (Some("2026-12-24T00:00"), Some("2026-12-25T00:00"))
        );
        // The day clocks go forward (2026-03-29): starts at 23:00 UTC, ends at 22:00 UTC.
        let dst = json!({ "id": "y", "isAllDay": true,
            "start": { "dateTime": "2026-03-28T23:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-03-29T22:00:00.0000000", "timeZone": "UTC" } });
        let ui = event_from_graph("a", "c", &dst).unwrap();
        assert_eq!(
            (ui["start"].as_str(), ui["end"].as_str()),
            (Some("2026-03-29T00:00"), Some("2026-03-30T00:00"))
        );
        // West of UTC (New York): midnight is 05:00 UTC the same day.
        let ny = json!({ "id": "z", "isAllDay": true,
            "start": { "dateTime": "2026-12-24T05:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-25T05:00:00.0000000", "timeZone": "UTC" } });
        assert_eq!(
            event_from_graph("a", "c", &ny).unwrap()["start"],
            "2026-12-24T00:00"
        );
    }

    #[test]
    fn iana_zones_map_to_windows_names() {
        assert_eq!(windows_zone("Europe/Madrid"), Some("Romance Standard Time"));
        assert_eq!(windows_zone("Europe/Paris"), Some("Romance Standard Time"));
        assert_eq!(
            windows_zone("America/New_York"),
            Some("Eastern Standard Time")
        );
        assert_eq!(windows_zone("Asia/Kolkata"), Some("India Standard Time"));
        assert_eq!(windows_zone("Asia/Calcutta"), Some("India Standard Time"));
        assert_eq!(windows_zone("Europe/Kyiv"), Some("FLE Standard Time"));
        assert_eq!(
            windows_zone("Australia/Sydney"),
            Some("AUS Eastern Standard Time")
        );
        assert_eq!(windows_zone("Mars/Olympus_Mons"), None);
        assert!(
            crate::windows_zones::IANA_TO_WINDOWS
                .windows(2)
                .all(|w| w[0].0 < w[1].0),
            "the table must stay sorted for binary search"
        );
    }

    #[test]
    fn madrid_drafts_are_sent_with_the_windows_zone_name() {
        let g = graph_event(&draft(madrid_draft())).unwrap();
        assert_eq!(
            g["start"],
            json!({ "dateTime": "2026-12-01T10:00:00", "timeZone": "Romance Standard Time" })
        );
        assert_eq!(g["end"]["dateTime"], "2026-12-01T11:00:00");
        assert_eq!(g["isAllDay"], false);
        assert_eq!(g["attendees"][1]["type"], "resource");
        assert_eq!(g["attendees"][2]["type"], "optional");
        assert_eq!(g["body"]["contentType"], "text");
        // A summer date across the DST change keeps its wall clock; Graph applies the offset.
        let mut summer = madrid_draft();
        summer["start"] = json!("2026-03-29T09:00");
        summer["end"] = json!("2026-03-29T10:00");
        let g = graph_event(&draft(summer)).unwrap();
        assert_eq!(
            g["start"],
            json!({ "dateTime": "2026-03-29T09:00:00", "timeZone": "Romance Standard Time" })
        );
    }

    #[test]
    fn a_zone_without_a_windows_name_is_sent_as_utc_instants() {
        let mut d = madrid_draft();
        d["tzid"] = json!("America/Ciudad_Juarez_Unknown");
        d["startUtc"] = json!("2026-12-01T09:00:00.000Z");
        d["endUtc"] = json!("2026-12-01T10:00:00+00:00");
        let g = graph_event(&draft(d.clone())).unwrap();
        assert_eq!(
            g["start"],
            json!({ "dateTime": "2026-12-01T09:00:00", "timeZone": "UTC" })
        );
        assert_eq!(g["end"]["timeZone"], "UTC");
        // Without the instants an unknown zone is refused here, never sent to Graph.
        d["startUtc"] = Value::Null;
        assert!(graph_event(&draft(d)).is_err());
    }

    #[test]
    fn all_day_drafts_are_midnights_in_the_given_zone() {
        let d = draft(
            json!({ "calendarId": "a|c", "title": "Holiday", "allDay": true,
            "start": "2026-12-24T00:00", "end": "2026-12-26T00:00", "tzid": "Europe/Madrid" }),
        );
        let g = graph_event(&d).unwrap();
        assert_eq!(g["isAllDay"], true);
        assert_eq!(
            g["start"],
            json!({ "dateTime": "2026-12-24T00:00:00", "timeZone": "Romance Standard Time" })
        );
        assert_eq!(
            g["end"],
            json!({ "dateTime": "2026-12-26T00:00:00", "timeZone": "Romance Standard Time" })
        );
        assert!(g.get("body").is_none(), "no empty body is written");
        // Round trip: Graph answers in UTC (23:00 the day before) and the dates come back exact.
        let answered = json!({ "id": "h", "isAllDay": true,
            "start": { "dateTime": "2026-12-23T23:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-25T23:00:00.0000000", "timeZone": "UTC" } });
        let ui = event_from_graph("a", "c", &answered).unwrap();
        assert_eq!(
            (ui["start"].as_str(), ui["end"].as_str()),
            (Some("2026-12-24T00:00"), Some("2026-12-26T00:00"))
        );
        let not_midnight = draft(
            json!({ "title": "x", "allDay": true, "start": "2026-12-24T10:00", "end": "2026-12-25T00:00" }),
        );
        assert!(graph_event(&not_midnight).is_err());
    }

    #[test]
    fn drafts_become_graph_events_with_recurrence() {
        let d = draft(json!({
            "calendarId": "a|c", "title": "Standup", "allDay": false, "start": "2026-12-07T09:00", "end": "2026-12-07T09:15",
            "tzid": "Europe/Madrid", "rrule": { "freq": "WEEKLY", "interval": 1, "byDay": ["MO", "WE"], "count": 10 },
            "location": "", "attendees": [{ "email": "a@example.com", "partstat": "NEEDS-ACTION" }], "reminders": [10], "notes": "n"
        }));
        let g = graph_event(&d).unwrap();
        assert_eq!(g["start"]["timeZone"], "Romance Standard Time");
        assert_eq!(g["start"]["dateTime"], "2026-12-07T09:00:00");
        assert_eq!(
            g["recurrence"]["pattern"]["daysOfWeek"],
            json!(["monday", "wednesday"])
        );
        assert_eq!(g["recurrence"]["range"]["numberOfOccurrences"], 10);
        assert_eq!(g["reminderMinutesBeforeStart"], 10);
        assert_eq!(g["attendees"][0]["type"], "required");
        let bad = draft(
            json!({ "title": "x", "allDay": false, "start": "2026-12-07T10:00", "end": "2026-12-07T09:00" }),
        );
        assert!(graph_event(&bad).is_err());
    }

    #[test]
    fn occurrence_counts_above_the_limit_are_refused_not_silently_cut() {
        let mut d = madrid_draft();
        d["rrule"] = json!({ "freq": "DAILY", "interval": 1, "count": MAX_OCCURRENCES });
        assert!(graph_event(&draft(d.clone())).is_ok());
        d["rrule"]["count"] = json!(MAX_OCCURRENCES + 1);
        assert!(graph_event(&draft(d)).is_err());
    }

    #[test]
    fn an_unchanged_draft_patches_nothing() {
        let patch = graph_patch(&draft(madrid_draft()), &madrid_event()).unwrap();
        assert_eq!(patch, json!({}));
    }

    #[test]
    fn a_time_change_patches_only_the_times_in_the_event_zone() {
        let mut d = madrid_draft();
        d["start"] = json!("2026-12-01T12:00");
        d["end"] = json!("2026-12-01T13:00");
        d["startUtc"] = json!("2026-12-01T11:00:00.000Z");
        d["endUtc"] = json!("2026-12-01T12:00:00.000Z");
        let patch = graph_patch(&draft(d), &madrid_event()).unwrap();
        assert_eq!(
            patch,
            json!({
                "isAllDay": false,
                "start": { "dateTime": "2026-12-01T12:00:00", "timeZone": "Romance Standard Time" },
                "end": { "dateTime": "2026-12-01T13:00:00", "timeZone": "Romance Standard Time" },
            })
        );
    }

    #[test]
    fn changed_notes_and_attendees_are_sent_with_types_kept() {
        let mut d = madrid_draft();
        d["notes"] = json!("New agenda");
        // Ana removed, a new guest added; the room and the optional guest keep their types even
        // when the UI sends no role.
        d["attendees"] = json!([
            { "email": "ROOM@example.com", "partstat": "NEEDS-ACTION" },
            { "email": "bo@example.com", "partstat": "NEEDS-ACTION" },
            { "email": "new@example.com", "partstat": "NEEDS-ACTION" }
        ]);
        let patch = graph_patch(&draft(d), &madrid_event()).unwrap();
        assert_eq!(
            patch["body"],
            json!({ "contentType": "text", "content": "New agenda" })
        );
        let types: Vec<&str> = patch["attendees"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["resource", "optional", "required"]);
        assert_eq!(
            patch["attendees"][0]["emailAddress"]["address"],
            "room@example.com"
        );
        assert!(
            patch.get("start").is_none()
                && patch.get("subject").is_none()
                && patch.get("location").is_none()
        );
    }

    #[test]
    fn invitees_cannot_change_or_move_an_event() {
        let mut e = madrid_event();
        e["isOrganizer"] = json!(false);
        let err = graph_patch(&draft(madrid_draft()), &e).unwrap_err();
        assert_eq!(err.code, codes::READ_ONLY);
        let input = EventMoveInput {
            start: "2026-12-01T11:00".into(),
            end: "2026-12-01T12:00".into(),
            tzid: Some("Europe/Madrid".into()),
            ..Default::default()
        };
        assert_eq!(graph_move(&input, &e).unwrap_err().code, codes::READ_ONLY);
    }

    #[test]
    fn an_occurrence_cannot_get_its_own_repetition() {
        let mut e = madrid_event();
        e["type"] = json!("occurrence");
        let mut d = madrid_draft();
        d["rrule"] = json!({ "freq": "DAILY", "interval": 1 });
        assert!(graph_patch(&draft(d), &e).is_err());
        assert_eq!(graph_patch(&draft(madrid_draft()), &e).unwrap(), json!({}));
    }

    #[test]
    fn moves_keep_the_zone_and_all_day_events_keep_their_own_zone() {
        let input = EventMoveInput {
            start: "2026-03-29T09:00".into(),
            end: "2026-03-29T10:00".into(),
            tzid: Some("Europe/Madrid".into()),
            ..Default::default()
        };
        let patch = graph_move(&input, &madrid_event()).unwrap();
        assert_eq!(
            patch["start"],
            json!({ "dateTime": "2026-03-29T09:00:00", "timeZone": "Romance Standard Time" })
        );
        let mut all_day = madrid_event();
        all_day["isAllDay"] = json!(true);
        let input = EventMoveInput {
            start: "2026-12-02T00:00".into(),
            end: "2026-12-03T00:00".into(),
            ..Default::default()
        };
        let patch = graph_move(&input, &all_day).unwrap();
        assert_eq!(patch["isAllDay"], true);
        assert_eq!(
            patch["start"],
            json!({ "dateTime": "2026-12-02T00:00:00", "timeZone": "Romance Standard Time" })
        );
    }

    /// An all-day event as Graph answers it in UTC: local midnights of `zone` shifted by `hours`.
    fn all_day_in(zone: &str, start_utc: &str, end_utc: &str) -> Value {
        json!({ "id": "d", "isAllDay": true, "originalStartTimeZone": zone,
            "start": { "dateTime": start_utc, "timeZone": "UTC" },
            "end": { "dateTime": end_utc, "timeZone": "UTC" }, "isOrganizer": true })
    }

    fn dates(e: &Value) -> (String, String) {
        let ui = event_from_graph("a", "c", e).unwrap();
        (
            ui["start"].as_str().unwrap().into(),
            ui["end"].as_str().unwrap().into(),
        )
    }

    #[test]
    fn all_day_dates_are_exact_in_zones_twelve_hours_or_more_from_utc() {
        let day = |a: &str, b: &str| (a.to_string(), b.to_string());
        // Auckland in summer (UTC+13): 24 December starts at 11:00 UTC on the 23rd.
        let summer = all_day_in(
            "New Zealand Standard Time",
            "2026-12-23T11:00:00.0000000",
            "2026-12-24T11:00:00.0000000",
        );
        assert_eq!(dates(&summer), day("2026-12-24T00:00", "2026-12-25T00:00"));
        // Auckland in winter (UTC+12), named the IANA way: 1 July starts at 12:00 UTC on 30 June.
        let winter = all_day_in(
            "Pacific/Auckland",
            "2026-06-30T12:00:00.0000000",
            "2026-07-01T12:00:00.0000000",
        );
        assert_eq!(dates(&winter), day("2026-07-01T00:00", "2026-07-02T00:00"));
        // Kiritimati (UTC+14) and Tonga (UTC+13).
        let kiritimati = all_day_in(
            "Line Islands Standard Time",
            "2026-12-23T10:00:00.0000000",
            "2026-12-24T10:00:00.0000000",
        );
        assert_eq!(
            dates(&kiritimati),
            day("2026-12-24T00:00", "2026-12-25T00:00")
        );
        let tonga = all_day_in(
            "Tonga Standard Time",
            "2026-12-23T11:00:00.0000000",
            "2026-12-24T11:00:00.0000000",
        );
        assert_eq!(dates(&tonga), day("2026-12-24T00:00", "2026-12-25T00:00"));
        // UTC-12 (Baker Island): 24 December starts at 12:00 UTC the same day.
        let baker = all_day_in(
            "Dateline Standard Time",
            "2026-12-24T12:00:00.0000000",
            "2026-12-25T12:00:00.0000000",
        );
        assert_eq!(dates(&baker), day("2026-12-24T00:00", "2026-12-25T00:00"));
        // A move keeps the dates the user saw and the event's own zone.
        let input = EventMoveInput {
            start: "2026-12-25T00:00".into(),
            end: "2026-12-26T00:00".into(),
            ..Default::default()
        };
        let patch = graph_move(&input, &summer).unwrap();
        assert_eq!(
            patch["start"],
            json!({ "dateTime": "2026-12-25T00:00:00", "timeZone": "New Zealand Standard Time" })
        );
    }

    #[test]
    fn all_day_events_in_an_unknown_zone_keep_their_dates() {
        let custom = all_day_in(
            "tzone://Microsoft/Custom",
            "2026-12-23T23:00:00.0000000",
            "2026-12-24T23:00:00.0000000",
        );
        assert_eq!(dates(&custom).0, "2026-12-24T00:00", "rounded as before");
        let input = EventMoveInput {
            start: "2026-12-25T00:00".into(),
            end: "2026-12-26T00:00".into(),
            ..Default::default()
        };
        assert!(
            graph_move(&input, &custom).is_err(),
            "never written back a day off"
        );
        let same = draft(
            json!({ "title": "", "allDay": true, "start": "2026-12-24T00:00", "end": "2026-12-25T00:00" }),
        );
        assert!(
            graph_patch(&same, &custom).is_ok(),
            "other changes are still possible"
        );
        let moved = draft(
            json!({ "title": "", "allDay": true, "start": "2026-12-25T00:00", "end": "2026-12-26T00:00" }),
        );
        assert!(graph_patch(&moved, &custom).is_err());
    }

    #[test]
    fn events_with_more_attendees_than_shown_never_lose_any() {
        let mut e = madrid_event();
        e["attendees"] = json!((0..201).map(|i| json!({ "emailAddress": { "address": format!("p{i}@example.com") }, "type": "required" })).collect::<Vec<_>>());
        let ui = event_from_graph("a", "c", &e).unwrap();
        assert_eq!(ui["attendees"].as_array().unwrap().len(), 200);
        assert_eq!(ui["attendeesComplete"], false);
        // A title-only edit sends the title, never the cut list.
        let mut d = madrid_draft();
        d["title"] = json!("Renamed");
        d["attendees"] = ui["attendees"].clone();
        let patch = graph_patch(&draft(d.clone()), &e).unwrap();
        assert_eq!(patch, json!({ "subject": "Renamed" }));
        // Changing the cut list is refused.
        d["attendees"].as_array_mut().unwrap().pop();
        assert!(graph_patch(&draft(d), &e).is_err());
        assert_eq!(
            event_from_graph("a", "c", &madrid_event()).unwrap()["attendeesComplete"],
            true
        );
    }

    #[test]
    fn partial_notes_are_never_written_back() {
        // HTML (the text Prefer not honoured): only the preview is known.
        let mut html = madrid_event();
        html["body"] = json!({ "contentType": "html", "content": "<p>Agenda</p><a href='https://teams.example.com'>Join</a>" });
        let ui = event_from_graph("a", "c", &html).unwrap();
        assert_eq!(ui["notesComplete"], false);
        let mut d = madrid_draft();
        d["notes"] = ui["notes"].clone();
        d["start"] = json!("2026-12-01T12:00");
        d["end"] = json!("2026-12-01T13:00");
        d["startUtc"] = json!("2026-12-01T11:00:00Z");
        d["endUtc"] = json!("2026-12-01T12:00:00Z");
        let patch = graph_patch(&draft(d.clone()), &html).unwrap();
        assert!(patch.get("body").is_none() && patch.get("start").is_some());
        d["notes"] = json!("Agenda, edited");
        assert!(graph_patch(&draft(d.clone()), &html).is_err());
        // Longer than the notes limit: cut on read, not editable.
        let mut long = madrid_event();
        long["body"] = json!({ "contentType": "text", "content": "x".repeat(MAX_NOTES + 1) });
        let ui = event_from_graph("a", "c", &long).unwrap();
        assert_eq!(
            (ui["notes"].as_str().unwrap().len(), &ui["notesComplete"]),
            (MAX_NOTES, &json!(false))
        );
        d["notes"] = json!("short");
        assert!(graph_patch(&draft(d), &long).is_err());
        assert_eq!(
            event_from_graph("a", "c", &madrid_event()).unwrap()["notesComplete"],
            true
        );
    }

    #[test]
    fn long_titles_and_locations_untouched_are_not_rewritten() {
        let mut e = madrid_event();
        e["subject"] = json!("T".repeat(300));
        e["location"] = json!({ "displayName": "L".repeat(300) });
        let ui = event_from_graph("a", "c", &e).unwrap();
        let mut d = madrid_draft();
        d["title"] = ui["title"].clone();
        d["location"] = ui["location"].clone();
        d["start"] = json!("2026-12-01T12:00");
        d["end"] = json!("2026-12-01T13:00");
        d["startUtc"] = json!("2026-12-01T11:00:00Z");
        d["endUtc"] = json!("2026-12-01T12:00:00Z");
        let patch = graph_patch(&draft(d), &e).unwrap();
        assert_eq!(
            patch.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["end", "isAllDay", "start"]
        );
    }

    #[test]
    fn repeating_events_need_a_zone_graph_knows() {
        assert_eq!(
            windows_zone("Africa/Asmara"),
            Some("E. Africa Standard Time")
        );
        for alias in [
            "Asia/Calcutta",
            "Asia/Katmandu",
            "America/Buenos_Aires",
            "Europe/Kiev",
            "Asia/Saigon",
            "Asia/Rangoon",
            "Asia/Ulaanbaatar",
            "Asia/Dhaka",
        ] {
            assert!(windows_zone(alias).is_some(), "{alias}");
        }
        let mut d = madrid_draft();
        d["tzid"] = json!("Antarctica/Troll");
        assert!(
            graph_event(&draft(d.clone())).is_ok(),
            "a single event is sent in UTC"
        );
        d["rrule"] = json!({ "freq": "WEEKLY", "interval": 1 });
        assert!(
            graph_event(&draft(d.clone())).is_err(),
            "a series is never anchored to UTC"
        );
        assert!(graph_patch(&draft(d), &madrid_event()).is_err());
    }

    #[test]
    fn zone_tables_are_sorted_without_duplicates() {
        use crate::windows_zones::{IANA_TO_WINDOWS, WINDOWS_BASE_OFFSETS};
        assert!(IANA_TO_WINDOWS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(WINDOWS_BASE_OFFSETS.windows(2).all(|w| w[0].0 < w[1].0));
        // Every Windows name the mapping produces has a base offset.
        assert!(
            IANA_TO_WINDOWS
                .iter()
                .all(|(_, w)| base_offset_minutes(w).is_some())
        );
        assert_eq!(base_offset_minutes("Europe/Madrid"), Some(60));
        assert_eq!(base_offset_minutes("Asia/Kathmandu"), Some(345));
    }

    #[test]
    fn events_without_organizer_flag_or_attendees_stay_editable() {
        for flag in [Value::Null, json!(true)] {
            let mut e = madrid_event();
            e["isOrganizer"] = flag;
            e.as_object_mut().unwrap().remove("attendees");
            let ui = event_from_graph("a", "c", &e).unwrap();
            assert_eq!(ui["myResponse"], Value::Null);
            assert_eq!(ui["attendeesComplete"], true);
            let mut d = madrid_draft();
            d["attendees"] = json!([]);
            d["title"] = json!("Mine");
            assert_eq!(
                graph_patch(&draft(d), &e).unwrap(),
                json!({ "subject": "Mine" })
            );
        }
        let mut missing = madrid_event();
        missing.as_object_mut().unwrap().remove("isOrganizer");
        let input = EventMoveInput {
            start: "2026-12-01T11:00".into(),
            end: "2026-12-01T12:00".into(),
            tzid: Some("Europe/Madrid".into()),
            ..Default::default()
        };
        assert!(graph_move(&input, &missing).is_ok());
    }

    #[test]
    fn scoped_ids_round_trip() {
        assert_eq!(unscope(&scoped("a", "b|c")).unwrap(), ("a", "b|c"));
        assert!(unscope("nobar").is_err());
    }
}
