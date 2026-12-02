//! Assembles the visible text into paragraphs of inert inlines.

use crate::html::BodyEvent;
use crate::model::{BodyInline, BodyParagraph};
use crate::text;

/// Shown instead of an HTML body nothing of which could be checked: unchecked text is never shown.
pub(crate) const UNCHECKED_BODY: &str =
    "[The HTML body could not be checked for hidden text, so it is not shown.]";

#[derive(PartialEq, Eq)]
enum Kind {
    Text,
    Link(usize),
}

/// Builds paragraphs while folding whitespace the way a browser does: runs become one space, no
/// space at the start or end of a line.
#[derive(Default)]
struct Builder {
    paragraphs: Vec<BodyParagraph>,
    current: Vec<(Kind, String)>,
    breaks: Vec<usize>,
    pending_space: bool,
}

impl Builder {
    fn line_is_empty(&self) -> bool {
        let start = self.breaks.last().copied().unwrap_or(0);
        self.current[start..].iter().all(|(_, t)| t.is_empty())
    }

    fn push_text(&mut self, kind: Kind, raw: &str) {
        let visible = text::strip_invisible(raw);
        for c in visible.chars() {
            if c.is_whitespace() {
                self.pending_space = true;
                continue;
            }
            if self.pending_space && !self.line_is_empty() {
                // A space between text and a link belongs to the text ("Pay at " + "the bank").
                let after_link = matches!(self.current.last(), Some((Kind::Link(_), _)));
                if after_link && kind == Kind::Text {
                    self.push_char(&kind, ' ');
                } else if let Some((_, last)) = self.current.last_mut() {
                    last.push(' ');
                }
            }
            self.pending_space = false;
            self.push_char(&kind, c);
        }
    }

    fn push_char(&mut self, kind: &Kind, c: char) {
        let start = self.breaks.last().copied().unwrap_or(0);
        let in_line = self.current.len() > start;
        match self.current.last_mut() {
            Some((last, text)) if last == kind && in_line => text.push(c),
            _ => self.current.push((
                match kind {
                    Kind::Text => Kind::Text,
                    Kind::Link(id) => Kind::Link(*id),
                },
                c.to_string(),
            )),
        }
    }

    fn line_break(&mut self) {
        self.pending_space = false;
        self.breaks.push(self.current.len());
    }

    fn end_paragraph(&mut self) {
        self.pending_space = false;
        let breaks = std::mem::take(&mut self.breaks);
        let items = std::mem::take(&mut self.current);
        let mut inlines = Vec::new();
        let mut consecutive_breaks = 0usize;
        let mut next_break = breaks.iter().peekable();
        for (index, (kind, text)) in items.into_iter().enumerate() {
            while next_break.peek().is_some_and(|&&b| b == index) {
                next_break.next();
                if !inlines.is_empty() && consecutive_breaks < 2 {
                    inlines.push(BodyInline::LineBreak);
                    consecutive_breaks += 1;
                }
            }
            if text.is_empty() {
                continue;
            }
            consecutive_breaks = 0;
            inlines.push(match kind {
                Kind::Text => BodyInline::Text { text },
                Kind::Link(_) => BodyInline::BlockedLink { text },
            });
        }
        while inlines.last() == Some(&BodyInline::LineBreak) {
            inlines.pop();
        }
        if !inlines.is_empty() {
            self.paragraphs.push(BodyParagraph { inlines });
        }
    }
}

/// Paragraphs of the visible HTML text.
pub(crate) fn from_events(events: &[BodyEvent]) -> Vec<BodyParagraph> {
    let mut builder = Builder::default();
    for event in events {
        match event {
            BodyEvent::Text(text) => builder.push_text(Kind::Text, text),
            BodyEvent::Link(id, text) => builder.push_text(Kind::Link(*id), text),
            BodyEvent::PreText(text) => {
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        builder.line_break();
                    }
                    builder.push_text(Kind::Text, line);
                }
            }
            BodyEvent::Space => builder.pending_space = true,
            BodyEvent::LineBreak => builder.line_break(),
            BodyEvent::Block => builder.end_paragraph(),
        }
    }
    builder.end_paragraph();
    builder.paragraphs
}

/// Paragraphs of a plain-text body: split on blank lines, lines on line breaks.
pub(crate) fn from_plain(plain: &str) -> Vec<BodyParagraph> {
    let normalized = text::normalize(&text::strip_invisible(plain));
    normalized
        .split("\n\n")
        .filter(|block| !block.is_empty())
        .map(|block| {
            let mut inlines = Vec::new();
            for (i, line) in block.split('\n').enumerate() {
                if i > 0 {
                    inlines.push(BodyInline::LineBreak);
                }
                inlines.push(BodyInline::Text {
                    text: line.to_string(),
                });
            }
            BodyParagraph { inlines }
        })
        .collect()
}

/// The body as plain text: paragraphs separated by a blank line.
pub(crate) fn to_text(body: &[BodyParagraph]) -> String {
    body.iter()
        .map(|paragraph| {
            paragraph
                .inlines
                .iter()
                .map(|inline| match inline {
                    BodyInline::Text { text } | BodyInline::BlockedLink { text } => text.as_str(),
                    BodyInline::LineBreak => "\n",
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn unchecked() -> Vec<BodyParagraph> {
    vec![BodyParagraph {
        inlines: vec![BodyInline::Text {
            text: UNCHECKED_BODY.to_string(),
        }],
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_folds_and_links_stay_separate_inlines() {
        let events = vec![
            BodyEvent::Text("  Pay \n at ".into()),
            BodyEvent::Link(1, " the bank ".into()),
            BodyEvent::Text(" now".into()),
            BodyEvent::LineBreak,
            BodyEvent::Text("  next".into()),
            BodyEvent::Block,
            BodyEvent::Block,
            BodyEvent::Text("second".into()),
        ];
        let body = from_events(&events);
        assert_eq!(2, body.len());
        assert_eq!(
            vec![
                BodyInline::Text {
                    text: "Pay at ".into()
                },
                BodyInline::BlockedLink {
                    text: "the bank".into()
                },
                BodyInline::Text {
                    text: " now".into()
                },
                BodyInline::LineBreak,
                BodyInline::Text {
                    text: "next".into()
                },
            ],
            body[0].inlines
        );
        assert_eq!("Pay at the bank now\nnext\n\nsecond", to_text(&body));
    }

    #[test]
    fn plain_text_splits_on_blank_lines() {
        let body = from_plain("Hi Ana,\r\nsee below.\r\n\r\n\r\nBye");
        assert_eq!("Hi Ana,\nsee below.\n\nBye", to_text(&body));
    }
}
