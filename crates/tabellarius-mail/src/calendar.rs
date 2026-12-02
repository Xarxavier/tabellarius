//! Calendar mapping between Microsoft Graph and the desktop UI model (RFC 5545-shaped
//! `CalendarEvent`, see docs/ARCHITECTURE.md "Calendar"). Graph's calendar view returns expanded
//! instances in UTC, so events reach the UI as concrete, non-recurring occurrences.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{MailError, MailResult};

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
    (text.len() >= 16).then(|| text[..16].to_string())
}

fn partstat(response: Option<&str>) -> &'static str {
    match response {
        Some("accepted") | Some("organizer") => "ACCEPTED",
        Some("tentativelyAccepted") => "TENTATIVE",
        Some("declined") => "DECLINED",
        _ => "NEEDS-ACTION",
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

/// Graph event (calendar view, UTC) → UI `CalendarEvent`.
pub fn event_from_graph(account: &str, calendar_id: &str, e: &Value) -> Option<Value> {
    let id = e.get("id")?.as_str()?;
    let all_day = e.get("isAllDay").and_then(Value::as_bool).unwrap_or(false);
    let mut start = wall_clock(e.get("start")?)?;
    let mut end = wall_clock(e.get("end")?)?;
    if all_day {
        start = format!("{}T00:00", &start[..10]);
        end = format!("{}T00:00", &end[..10]);
    }
    let response = e
        .pointer("/responseStatus/response")
        .and_then(Value::as_str);
    let is_organizer = e
        .get("isOrganizer")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let attendees: Vec<Value> = e
        .get("attendees")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .take(200)
                .filter_map(|a| person(a, a.pointer("/status/response").and_then(Value::as_str)))
                .collect()
        })
        .unwrap_or_default();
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
    Some(json!({
        "uid": scoped(account, id),
        "calendarId": scoped(account, calendar_id),
        "title": text(e, "subject", 2000),
        "allDay": all_day,
        "start": start,
        "end": end,
        "tzid": if all_day { Value::Null } else { json!("UTC") },
        "rrule": Value::Null,
        "exdates": [],
        "overrides": {},
        "location": e.pointer("/location/displayName").and_then(Value::as_str).map(|l| crate::headers::clean(l, 2000)).unwrap_or_default(),
        "organizer": e.get("organizer").and_then(|o| person(o, Some("accepted"))).unwrap_or(Value::Null),
        "attendees": attendees,
        "reminders": reminders,
        "notes": text(e, "bodyPreview", 10_000),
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

/// The UI's `EventDraft`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDraftInput {
    #[serde(default)]
    pub calendar_id: String,
    pub title: String,
    pub all_day: bool,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub tzid: Option<String>,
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
        json!({ "type": "numbered", "startDate": start_date, "numberOfOccurrences": count.clamp(1, 999) })
    } else if let Some(until) = &rule.until {
        let end = until.get(..10).unwrap_or(&start_date).to_string();
        json!({ "type": "endDate", "startDate": start_date, "endDate": end })
    } else {
        json!({ "type": "noEnd", "startDate": start_date })
    };
    Ok(json!({ "pattern": pattern, "range": range }))
}

/// UI draft → Graph event body (create or full update).
pub fn graph_event(draft: &EventDraftInput) -> MailResult<Value> {
    if !valid_wall_clock(&draft.start) || !valid_wall_clock(&draft.end) || draft.end <= draft.start
    {
        return Err(MailError::invalid("An event must end after it starts."));
    }
    let zone = if draft.all_day {
        "UTC".to_string()
    } else {
        draft
            .tzid
            .clone()
            .filter(|z| !z.is_empty())
            .unwrap_or_else(|| "UTC".to_string())
    };
    let at = |wall: &str| json!({ "dateTime": format!("{wall}:00"), "timeZone": zone });
    let reminder = draft.reminders.first().copied();
    let mut body = json!({
        "subject": crate::headers::clean(&draft.title, 255),
        "isAllDay": draft.all_day,
        "start": at(&draft.start),
        "end": at(&draft.end),
        "location": { "displayName": crate::headers::clean(&draft.location, 255) },
        "attendees": draft.attendees.iter().take(200).map(|a| json!({
            "emailAddress": { "address": a.email, "name": a.name.clone().unwrap_or_default() },
            "type": "required"
        })).collect::<Vec<_>>(),
        "isReminderOn": reminder.is_some(),
        "body": { "contentType": "text", "content": draft.notes.chars().take(10_000).collect::<String>() },
    });
    if let Some(minutes) = reminder {
        body["reminderMinutesBeforeStart"] = json!(minutes.clamp(0, 40_320));
    }
    if let Some(rule) = &draft.rrule {
        body["recurrence"] = recurrence(rule, &draft.start)?;
    }
    Ok(body)
}

/// Moving/resizing: new wall-clock times in the given zone.
pub fn graph_times(start: &str, end: &str, zone: Option<&str>) -> MailResult<Value> {
    if !valid_wall_clock(start) || !valid_wall_clock(end) || end <= start {
        return Err(MailError::invalid("An event must end after it starts."));
    }
    let zone = zone.filter(|z| !z.is_empty()).unwrap_or("UTC");
    Ok(json!({
        "start": { "dateTime": format!("{start}:00"), "timeZone": zone },
        "end": { "dateTime": format!("{end}:00"), "timeZone": zone },
    }))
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

    #[test]
    fn maps_a_graph_instance_to_the_ui_model() {
        let e = json!({
            "id": "AAMk=", "subject": "Review", "isAllDay": false,
            "start": { "dateTime": "2026-12-01T10:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-12-01T11:00:00.0000000", "timeZone": "UTC" },
            "location": { "displayName": "Room 2" },
            "organizer": { "emailAddress": { "name": "Lead", "address": "lead@example.com" } },
            "attendees": [{ "emailAddress": { "address": "you@example.com" }, "status": { "response": "tentativelyAccepted" } }],
            "isReminderOn": true, "reminderMinutesBeforeStart": 15,
            "responseStatus": { "response": "tentativelyAccepted" }, "isOrganizer": false, "bodyPreview": "Agenda"
        });
        let ui = event_from_graph("acc", "cal", &e).unwrap();
        assert_eq!(ui["uid"], "acc|AAMk=");
        assert_eq!(ui["calendarId"], "acc|cal");
        assert_eq!(ui["start"], "2026-12-01T10:00");
        assert_eq!(ui["tzid"], "UTC");
        assert_eq!(ui["myResponse"], "TENTATIVE");
        assert_eq!(ui["attendees"][0]["partstat"], "TENTATIVE");
        assert_eq!(ui["reminders"], json!([15]));
        assert_eq!(ui["organizer"]["name"], "Lead");
    }

    #[test]
    fn all_day_events_are_floating_dates() {
        let e = json!({ "id": "x", "isAllDay": true,
            "start": { "dateTime": "2026-12-24T00:00:00.0000000" }, "end": { "dateTime": "2026-12-26T00:00:00.0000000" } });
        let ui = event_from_graph("a", "c", &e).unwrap();
        assert_eq!(ui["tzid"], Value::Null);
        assert_eq!(ui["end"], "2026-12-26T00:00");
    }

    #[test]
    fn drafts_become_graph_events_with_recurrence() {
        let draft: EventDraftInput = serde_json::from_value(json!({
            "calendarId": "a|c", "title": "Standup", "allDay": false, "start": "2026-12-07T09:00", "end": "2026-12-07T09:15",
            "tzid": "Europe/Madrid", "rrule": { "freq": "WEEKLY", "interval": 1, "byDay": ["MO", "WE"], "count": 10 },
            "location": "", "attendees": [{ "email": "a@example.com", "partstat": "NEEDS-ACTION" }], "reminders": [10], "notes": "n"
        })).unwrap();
        let g = graph_event(&draft).unwrap();
        assert_eq!(g["start"]["timeZone"], "Europe/Madrid");
        assert_eq!(g["start"]["dateTime"], "2026-12-07T09:00:00");
        assert_eq!(
            g["recurrence"]["pattern"]["daysOfWeek"],
            json!(["monday", "wednesday"])
        );
        assert_eq!(g["recurrence"]["range"]["numberOfOccurrences"], 10);
        assert_eq!(g["reminderMinutesBeforeStart"], 10);
        let bad: EventDraftInput = serde_json::from_value(json!({ "title": "x", "allDay": false, "start": "2026-12-07T10:00", "end": "2026-12-07T09:00" })).unwrap();
        assert!(graph_event(&bad).is_err());
    }

    #[test]
    fn scoped_ids_round_trip() {
        assert_eq!(unscope(&scoped("a", "b|c")).unwrap(), ("a", "b|c"));
        assert!(unscope("nobar").is_err());
    }
}
