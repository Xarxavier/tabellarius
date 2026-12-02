//! The little of iCalendar (RFC 5545) the MIME layer needs: the scheduling method of a calendar
//! part and the event's DESCRIPTION, shown as the body of a message that has no other text (an
//! Outlook invitation sent as a single `text/calendar` part). The full, defensive parsing of the
//! invitation happens in the UI (`calendar/ics.ts`).

/// Scheduling methods kept as invitations: a request, its cancellation or an attendee's reply.
const METHODS: [&str; 3] = ["REQUEST", "CANCEL", "REPLY"];

/// Lines read at most (the UI enforces the same bound).
const MAX_LINES: usize = 5000;

/// Unfolded content lines (CRLF or LF followed by a space or tab continues a line), bounded.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n').take(MAX_LINES) {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match raw.strip_prefix([' ', '\t']) {
            Some(rest) if !lines.is_empty() => {
                if let Some(last) = lines.last_mut() {
                    last.push_str(rest);
                }
            }
            _ if !raw.is_empty() => lines.push(raw.to_string()),
            _ => {}
        }
    }
    lines
}

/// Property name (upper-cased) and value of a content line; the first ':' outside a quoted
/// parameter value ends the parameters.
fn split(line: &str) -> Option<(String, &str)> {
    let mut quoted = false;
    for (at, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                let head = &line[..at];
                let name = head.split(';').next().unwrap_or_default();
                return Some((name.trim().to_ascii_uppercase(), &line[at + 1..]));
            }
            _ => {}
        }
    }
    None
}

/// The calendar's METHOD when it is one kept as an invitation.
pub(crate) fn method(text: &str) -> Option<&'static str> {
    let mut depth = 0usize;
    for line in unfold(text) {
        let Some((name, value)) = split(&line) else {
            continue;
        };
        match name.as_str() {
            "BEGIN" => depth += 1,
            "END" => depth = depth.saturating_sub(1),
            "METHOD" if depth == 1 => {
                let value = value.trim().to_ascii_uppercase();
                return METHODS.iter().copied().find(|m| *m == value);
            }
            _ => {}
        }
    }
    None
}

/// TEXT unescaping (RFC 5545 3.3.11): `\n`, `\N`, `\,`, `\;`, `\\`.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The DESCRIPTION of the invitation's event (the master: the first VEVENT without a
/// RECURRENCE-ID, else the first VEVENT), unescaped; never one of a nested VALARM. `X-ALT-DESC`
/// (an HTML copy) is ignored.
pub(crate) fn description(text: &str) -> Option<String> {
    let mut depth = 0usize;
    let mut in_event = false;
    let mut current: (Option<String>, bool) = (None, false);
    let mut first: Option<Option<String>> = None;
    for line in unfold(text) {
        let Some((name, value)) = split(&line) else {
            continue;
        };
        match name.as_str() {
            "BEGIN" => {
                depth += 1;
                if depth == 2 && value.trim().eq_ignore_ascii_case("VEVENT") {
                    in_event = true;
                    current = (None, false);
                }
            }
            "END" => {
                if depth == 2 && in_event {
                    in_event = false;
                    let (description, exception) = std::mem::take(&mut current);
                    if !exception {
                        return description;
                    }
                    first.get_or_insert(description);
                }
                depth = depth.saturating_sub(1);
            }
            "DESCRIPTION" if in_event && depth == 2 && current.0.is_none() => {
                current.0 = Some(unescape(value));
            }
            "RECURRENCE-ID" if in_event && depth == 2 => current.1 = true,
            _ => {}
        }
    }
    first.flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTLOOK: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Example//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nDESCRIPTION;LANGUAGE=en-US:Agenda:\\n1. Budget\\, plan\\; notes \\\\ end\r\n  folded\r\nBEGIN:VALARM\r\nDESCRIPTION:REMINDER\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn the_method_is_read_at_the_calendar_level_only() {
        assert_eq!(Some("REQUEST"), method(OUTLOOK));
        assert_eq!(
            Some("CANCEL"),
            method("BEGIN:VCALENDAR\nmethod:cancel\nEND:VCALENDAR")
        );
        assert_eq!(
            None,
            method("BEGIN:VCALENDAR\nMETHOD:PUBLISH\nEND:VCALENDAR")
        );
        assert_eq!(
            None,
            method("BEGIN:VCALENDAR\nBEGIN:VEVENT\nMETHOD:REQUEST\nEND:VEVENT\nEND:VCALENDAR")
        );
    }

    #[test]
    fn the_description_is_unfolded_and_unescaped() {
        assert_eq!(
            Some("Agenda:\n1. Budget, plan; notes \\ end folded".to_string()),
            description(OUTLOOK)
        );
    }

    #[test]
    fn the_master_event_wins_over_exceptions() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nRECURRENCE-ID:20261216T073000Z\nDESCRIPTION:moved\nEND:VEVENT\nBEGIN:VEVENT\nDESCRIPTION:series\nEND:VEVENT\nEND:VCALENDAR";
        assert_eq!(Some("series".to_string()), description(text));
        let only_exception = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nRECURRENCE-ID:20261216T073000Z\nDESCRIPTION:moved\nEND:VEVENT\nEND:VCALENDAR";
        assert_eq!(Some("moved".to_string()), description(only_exception));
    }
}
