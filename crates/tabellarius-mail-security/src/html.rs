//! Splits an HTML body into what a mail client shows and what it hides, on the tree html5ever
//! builds (so misnesting, implied end tags and self-closing tags behave as in a browser).
//!
//! Hidden means: inside an element hidden by its tag (`template`, `noscript`, `title`, media and
//! `object` fallback content, a closed `details` outside its summary, a `dialog` without `open`), by
//! an attribute (`hidden`, `aria-hidden="true"`) or by its style, inline or from `<style>` rules
//! anywhere in the document. The style is evaluated three ways and text hidden by any of them
//! counts as hidden: inline only (clients that drop `<style>`), with the unconditional rules, and
//! with every rule (`@media` included). So a rule can never un-hide text another reading hides.
//! Comments with text count as hidden too. When something cannot be evaluated the text is treated
//! as hidden or the message is flagged: hidden text is an injection channel, better to flag than to
//! miss.

use std::collections::HashMap;

use scraper::node::Element;
use scraper::{Html, Node};

use crate::model::HidingTechnique;
use crate::style::{self, BudgetExceeded, Color, Computed, Declaration, StyleSheet, Styled};
use crate::text;

/// Open elements tracked. Text inside deeper elements cannot be checked: it counts as hidden.
pub(crate) const MAX_DEPTH: usize = 256;

/// Rough nesting (start tags the parser cannot close implicitly) at which the source is cut before
/// parsing: deeper documents make the tree builder's scope checks quadratic. The cut part is not
/// shown and the message is flagged.
const MAX_SOURCE_NESTING: usize = 1024;

pub(crate) const MAX_LINKS: usize = 200;
const MAX_CLASS_TOKENS: usize = 32;
const MAX_STYLE_BLOCK_CHARS: usize = 200_000;
const MAX_LINK_TEXT: usize = 300;
const MAX_IMAGES: usize = 100;

/// Hidden text kept per technique for display.
const MAX_HIDDEN_KEPT: usize = 600;

/// Selector compound checks for a whole document; past it the rest of the document is hidden.
pub(crate) const MAX_MATCH_WORK: i64 = 4_000_000;

const VOID_FOR_SCAN: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Start tags the parser closes implicitly (or that never nest): not counted by the pre-scan.
const SELF_CLOSING_FOR_SCAN: &[&str] = &[
    "p", "li", "dt", "dd", "tr", "td", "th", "thead", "tbody", "tfoot", "option", "optgroup", "rp",
    "rt", "colgroup", "caption",
];

/// Elements whose start and end make a paragraph boundary in the visible text.
const BLOCK_ELEMENTS: &[&str] = &[
    "p",
    "div",
    "li",
    "tr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "blockquote",
    "hr",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "aside",
    "main",
    "address",
    "fieldset",
    "figure",
    "figcaption",
    "details",
    "summary",
    "pre",
    "form",
    "center",
    "caption",
];

/// Elements whose content a mail client does not render as text (fallback content included).
const HIDDEN_ELEMENTS: &[&str] = &[
    "template", "noscript", "title", "canvas", "video", "audio", "object", "iframe", "select",
    "datalist", "desc", "metadata", "noframes", "noembed", "rp",
];

const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

/// A link as written in the HTML: where it goes and what it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MailLink {
    pub href: String,
    pub text: String,
}

/// A piece of the visible body, before it is assembled into paragraphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BodyEvent {
    Text(String),
    Link(usize, String),
    LineBreak,
    /// A soft separator between table cells.
    Space,
    Block,
    /// Inside `pre`: line breaks in the text are kept.
    PreText(String),
}

/// Hidden text of one technique.
#[derive(Default, Debug)]
pub(crate) struct HiddenText {
    pub chunks: u32,
    pub words: u32,
    pub invisible: u32,
    pub kept: String,
}

/// The text a reader of an HTML email sees, what it hides from them, and its links.
#[derive(Default, Debug)]
pub(crate) struct HtmlBodyText {
    pub events: Vec<BodyEvent>,
    pub hidden: Vec<(HidingTechnique, HiddenText)>,
    pub comments: u32,
    pub links: Vec<MailLink>,
    pub images: Vec<String>,
    /// Part of the document could not be checked; that part is hidden or dropped, never visible.
    pub unparsed: bool,
    /// More links than the cap: the ones past it were not checked.
    pub links_truncated: bool,
    /// A style rule that could hide text could not be applied.
    pub unchecked_css: bool,
}

impl HtmlBodyText {
    #[cfg(test)]
    pub fn hidden_of(&self, technique: HidingTechnique) -> Option<&HiddenText> {
        self.hidden
            .iter()
            .find(|(t, _)| *t == technique)
            .map(|(_, h)| h)
    }
}

pub(crate) fn extract(html: &str) -> HtmlBodyText {
    let (source, cut) = bound_nesting(html);
    let document = Html::parse_document(source);

    let mut sheet = StyleSheet::default();
    // Rules anywhere in the document apply to every element: collect them all first.
    for node in document.tree.nodes() {
        if let Node::Element(element) = node.value()
            && element.name() == "style"
        {
            let mut css = String::new();
            for child in node.children() {
                if let Node::Text(text) = child.value()
                    && css.len() < MAX_STYLE_BLOCK_CHARS
                {
                    css.push_str(text);
                }
            }
            sheet.add(&css);
        }
    }

    let mut walker = Walker::new(&sheet);
    walker.run(&document);
    let mut result = walker.result;
    result.unparsed |= cut;
    result.unchecked_css = sheet.unchecked;
    result
}

/// The source up to the point where its rough nesting exceeds [`MAX_SOURCE_NESTING`], and whether
/// it was cut. A linear scan that only estimates nesting: an overestimate cuts early (fail closed),
/// an underestimate only costs parsing time.
fn bound_nesting(html: &str) -> (&str, bool) {
    let bytes = html.as_bytes();
    let mut depth = 0usize;
    let mut foreign = 0usize;
    let mut i = 0;
    while let Some(offset) = memchr(b'<', &bytes[i..]) {
        let start = i + offset;
        i = start + 1;
        if bytes[i..].starts_with(b"!--") {
            i = find(bytes, i + 3, b"-->").map_or(bytes.len(), |end| end + 3);
            continue;
        }
        let closing = bytes.get(i) == Some(&b'/');
        let name_start = if closing { i + 1 } else { i };
        let mut name_end = name_start;
        while name_end < bytes.len() && bytes[name_end].is_ascii_alphanumeric() {
            name_end += 1;
        }
        if name_end == name_start || !bytes[name_start].is_ascii_alphabetic() {
            continue;
        }
        let name = html[name_start..name_end].to_ascii_lowercase();
        let tag_end = memchr(b'>', &bytes[name_end..]).map_or(bytes.len(), |p| name_end + p);
        let self_closing = tag_end > 0 && bytes.get(tag_end - 1) == Some(&b'/');
        i = (tag_end + 1).min(bytes.len());
        if closing {
            if name == "svg" || name == "math" {
                foreign = foreign.saturating_sub(1);
            }
            if !VOID_FOR_SCAN.contains(&name.as_str())
                && !SELF_CLOSING_FOR_SCAN.contains(&name.as_str())
            {
                depth = depth.saturating_sub(1);
            }
            continue;
        }
        if matches!(
            name.as_str(),
            "script" | "style" | "textarea" | "title" | "xmp" | "iframe" | "noembed" | "noframes"
        ) && !self_closing
        {
            // Raw text: skip to its end tag.
            let close = format!("</{name}");
            i = find_ignore_case(bytes, i, close.as_bytes()).unwrap_or(bytes.len());
            continue;
        }
        if name == "svg" || name == "math" {
            foreign += 1;
        }
        if VOID_FOR_SCAN.contains(&name.as_str())
            || SELF_CLOSING_FOR_SCAN.contains(&name.as_str())
            || (self_closing && foreign > 0)
        {
            continue;
        }
        depth += 1;
        if depth > MAX_SOURCE_NESTING {
            return (&html[..start], true);
        }
    }
    (html, false)
}

fn memchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().position(|&b| b == needle)
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn find_ignore_case(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map(|p| p + from)
}

/// Colors and opacity of an element in one way of reading its styles.
#[derive(Clone, Debug)]
struct WorldState {
    text: Color,
    background: Color,
    opacity: f64,
}

impl WorldState {
    /// The document default: black text on the white background mail clients use.
    fn default_state() -> Self {
        WorldState {
            text: Color::BLACK,
            background: Color::WHITE,
            opacity: 1.0,
        }
    }

    fn hides(&self) -> Option<HidingTechnique> {
        if self.text.is_transparent() || self.opacity <= style::MAX_HIDDEN_OPACITY {
            Some(HidingTechnique::Transparent)
        } else if self.text.near(&self.background) {
            Some(HidingTechnique::WhiteOnWhite)
        } else {
            None
        }
    }
}

/// Inline only, unconditional rules, all rules.
const WORLDS: usize = 3;

struct Frame {
    name: String,
    id: Option<String>,
    classes: Vec<String>,
    foreign: bool,
    /// Link id and the text collected for it.
    link: Option<(usize, String, String)>,
    /// Hidden with everything inside it, and how.
    hidden: Option<HidingTechnique>,
    /// Its own text is unreadable (colored like its background, transparent, faded out). Not
    /// inherited as such: children inherit the colors and may set readable ones.
    color_hidden: Option<HidingTechnique>,
    world: [WorldState; WORLDS],
    /// A `details` without `open`: only its first `summary` shows.
    closed_details: bool,
    summary_seen: bool,
    summary_hidden: Option<HidingTechnique>,
    pre: bool,
    raw_text: bool,
}

impl Styled for Frame {
    fn name(&self) -> &str {
        &self.name
    }
    fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
    fn classes(&self) -> &[String] {
        &self.classes
    }
}

impl Frame {
    fn root() -> Self {
        Frame {
            name: "#root".into(),
            id: None,
            classes: Vec::new(),
            foreign: false,
            link: None,
            hidden: None,
            color_hidden: None,
            world: [
                WorldState::default_state(),
                WorldState::default_state(),
                WorldState::default_state(),
            ],
            closed_details: false,
            summary_seen: false,
            summary_hidden: None,
            pre: false,
            raw_text: false,
        }
    }
}

struct Walker<'s> {
    sheet: &'s StyleSheet,
    stack: Vec<Frame>,
    result: HtmlBodyText,
    hidden: HashMap<HidingTechnique, HiddenText>,
    overflow: usize,
    fail_closed: bool,
    budget: i64,
    next_link: usize,
}

impl<'s> Walker<'s> {
    fn new(sheet: &'s StyleSheet) -> Self {
        Walker {
            sheet,
            stack: vec![Frame::root()],
            result: HtmlBodyText::default(),
            hidden: HashMap::new(),
            overflow: 0,
            fail_closed: false,
            budget: MAX_MATCH_WORK,
            next_link: 0,
        }
    }

    fn run(&mut self, document: &Html) {
        for edge in document.tree.root().traverse() {
            match edge {
                ego_tree::iter::Edge::Open(node) => match node.value() {
                    Node::Element(element) => self.open(element, node.parent()),
                    Node::Text(text) => self.text(text),
                    Node::Comment(comment) => self.comment(comment),
                    _ => {}
                },
                ego_tree::iter::Edge::Close(node) => {
                    if node.value().is_element() {
                        self.close();
                    }
                }
            }
        }
        let mut hidden: Vec<_> = std::mem::take(&mut self.hidden).into_iter().collect();
        hidden.sort_by_key(|(technique, _)| *technique);
        self.result.hidden = hidden;
    }

    fn hidden_now(&self) -> Option<HidingTechnique> {
        let top = self.stack.last().expect("the root frame stays");
        top.hidden.or(top.color_hidden).or_else(|| {
            (self.overflow > 0 || self.fail_closed).then_some(HidingTechnique::NotDisplayed)
        })
    }

    fn emit(&mut self, event: BodyEvent) {
        if self.hidden_now().is_none() {
            self.result.events.push(event);
        }
    }

    fn open(&mut self, element: &Element, parent: Option<ego_tree::NodeRef<'_, Node>>) {
        if self.overflow > 0 {
            self.overflow += 1;
            return;
        }
        if self.stack.len() > MAX_DEPTH {
            // Too deep to evaluate: everything inside counts as hidden and the message is flagged.
            self.overflow = 1;
            self.result.unparsed = true;
            return;
        }
        let name = element.name().to_ascii_lowercase();
        if name == "img" {
            self.image(element.attr("src"));
        }
        if matches!(name.as_str(), "body" | "table" | "td" | "th") {
            self.image(element.attr("background"));
        }
        if BLOCK_ELEMENTS.contains(&name.as_str()) {
            self.emit(BodyEvent::Block);
        }
        if name == "br" {
            self.emit(BodyEvent::LineBreak);
        }
        if name == "td" || name == "th" {
            self.emit(BodyEvent::Space);
        }
        // The document title is metadata, not content: dropped like scripts and styles.
        let head_title = name == "title"
            && parent.is_some_and(|p| p.value().as_element().is_some_and(|e| e.name() == "head"));
        let frame = self.frame(name, element, head_title);
        self.stack.push(frame);
    }

    fn close(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        if self.stack.len() <= 1 {
            return;
        }
        let Some(frame) = self.stack.pop() else {
            return;
        };
        if let Some((_, href, text)) = frame.link {
            if self.result.links.len() >= MAX_LINKS {
                self.result.links_truncated = true;
            } else {
                self.result.links.push(MailLink { href, text });
            }
        }
        if BLOCK_ELEMENTS.contains(&frame.name.as_str()) {
            self.emit(BodyEvent::Block);
        }
    }

    fn image(&mut self, source: Option<&str>) {
        let Some(source) = source.map(str::trim) else {
            return;
        };
        let lower = source.to_ascii_lowercase();
        let rest = if let Some(rest) = lower.strip_prefix("https://") {
            &source[source.len() - rest.len()..]
        } else if let Some(rest) = lower.strip_prefix("http://") {
            &source[source.len() - rest.len()..]
        } else if let Some(rest) = lower.strip_prefix("//") {
            &source[source.len() - rest.len()..]
        } else {
            return;
        };
        let end = rest.find(['?', '#']).unwrap_or(rest.len());
        let shown = text::truncate_chars(&text::strip_invisible(&rest[..end]), 120);
        if !shown.is_empty()
            && self.result.images.len() < MAX_IMAGES
            && !self.result.images.contains(&shown)
        {
            self.result.images.push(shown);
        }
    }

    fn text(&mut self, text: &str) {
        let top = self.stack.last().expect("the root frame stays");
        if top.raw_text {
            return;
        }
        let pre = top.pre;
        match self.hidden_now() {
            Some(technique) => {
                if !text.trim().is_empty() {
                    self.keep(technique, text);
                }
            }
            None => {
                let link = self
                    .stack
                    .iter()
                    .rev()
                    .find_map(|f| f.link.as_ref().map(|(id, _, _)| *id));
                let event = match (link, pre) {
                    (Some(id), _) => BodyEvent::Link(id, text.to_string()),
                    (None, true) => BodyEvent::PreText(text.to_string()),
                    (None, false) => BodyEvent::Text(text.to_string()),
                };
                self.result.events.push(event);
            }
        }
        // Text of a link (visible or not), for comparing what it shows with where it goes.
        if let Some((_, _, link_text)) = self.stack.iter_mut().rev().find_map(|f| f.link.as_mut())
            && link_text.len() < MAX_LINK_TEXT
        {
            link_text.push_str(text::floor_boundary(text, MAX_LINK_TEXT));
        }
    }

    fn comment(&mut self, comment: &str) {
        if comment.chars().any(char::is_alphabetic) {
            self.result.comments += 1;
            self.keep(HidingTechnique::HtmlComment, comment);
        }
    }

    fn keep(&mut self, technique: HidingTechnique, text: &str) {
        let entry = self.hidden.entry(technique).or_default();
        entry.chunks += 1;
        entry.words = entry.words.saturating_add(word_count(text));
        entry.invisible = entry.invisible.saturating_add(
            text.chars()
                .filter(|&c| crate::text::is_invisible(c))
                .count() as u32,
        );
        if entry.kept.len() < MAX_HIDDEN_KEPT {
            let room = MAX_HIDDEN_KEPT - entry.kept.len();
            entry.kept.push_str(text::floor_boundary(text, room));
            entry.kept.push(' ');
        }
    }

    fn frame(&mut self, name: String, element: &Element, head_title: bool) -> Frame {
        let parent = self.stack.last().expect("the root frame stays");
        let foreign = &*element.name.ns != HTML_NAMESPACE;
        let mut id = None;
        let mut classes: Vec<String> = Vec::new();
        let mut inline_style = None;
        let mut href = None;
        let mut background_hint = None;
        let mut color_hint = None;
        let mut hidden_attribute = false;
        let mut open = false;
        // html5ever keeps the first of duplicate attributes, like a browser.
        for (attribute, value) in element.attrs() {
            match attribute.to_ascii_lowercase().as_str() {
                "id" => {
                    let value = value.trim().to_lowercase();
                    id = (!value.is_empty()).then_some(value);
                }
                "class" => {
                    for class in value.to_lowercase().split_ascii_whitespace() {
                        if classes.len() < MAX_CLASS_TOKENS && !classes.iter().any(|c| c == class) {
                            classes.push(class.to_string());
                        }
                    }
                }
                "style" => inline_style = Some(value),
                "hidden" => hidden_attribute = true,
                "aria-hidden" if value.trim().eq_ignore_ascii_case("true") => {
                    hidden_attribute = true
                }
                "href" if name == "a" => href = Some(value.trim().to_string()),
                "bgcolor" => background_hint = Some(value),
                "color" if name == "font" => color_hint = Some(value),
                "text" if name == "body" => color_hint = Some(value),
                "open" if name == "details" || name == "dialog" => open = true,
                _ => {}
            }
        }

        let link = href.map(|href| {
            self.next_link += 1;
            (self.next_link, href, String::new())
        });
        let mut frame = Frame {
            name,
            id,
            classes,
            foreign: foreign || parent.foreign,
            link,
            hidden: None,
            color_hidden: None,
            world: parent.world.clone(),
            closed_details: false,
            summary_seen: false,
            summary_hidden: None,
            pre: parent.pre,
            raw_text: false,
        };
        frame.pre |= frame.name == "pre" || frame.name == "textarea";
        frame.raw_text = matches!(frame.name.as_str(), "style" | "script") || head_title;

        let inline = inline_style
            .map(style::parse_declarations)
            .unwrap_or_default();
        let mut matched = Vec::new();
        if !self.fail_closed {
            match self.sheet.matches(&frame, &self.stack, &mut self.budget) {
                Ok(found) => matched = found,
                Err(BudgetExceeded) => {
                    // Not evaluated: everything from here on counts as hidden, and it is flagged.
                    self.fail_closed = true;
                    self.result.unparsed = true;
                }
            }
        }

        let parent = self.stack.last().expect("the root frame stays");
        let mut style_hidden = None;
        let mut color_hidden = None;
        let hinted_color =
            Color::parse_attribute(color_hint).or_else(|| frame.link.as_ref().map(|_| Color::LINK));
        let hinted_background = Color::parse_attribute(background_hint);
        for world in 0..WORLDS {
            let computed = cascade(&inline, &matched, world);
            style_hidden = style_hidden.or_else(|| style::hiding(&computed));
            let state = colors(
                &computed,
                &parent.world[world],
                hinted_color.as_ref(),
                hinted_background.as_ref(),
            );
            // World 0 ignores <style>, so its colors would be wrong for any designed mail: only
            // hiding counts there.
            if world > 0 {
                color_hidden = color_hidden.or_else(|| state.hides());
            }
            frame.world[world] = state;
        }

        let mut base_hidden = parent.hidden;
        let parent_closed_details = parent.closed_details;
        let parent_summary_seen = parent.summary_seen;
        let parent_summary_hidden = parent.summary_hidden;
        if parent_closed_details {
            if frame.name == "summary" && !parent_summary_seen {
                if let Some(parent) = self.stack.last_mut() {
                    parent.summary_seen = true;
                }
                base_hidden = parent_summary_hidden;
            } else {
                base_hidden = Some(HidingTechnique::NotDisplayed);
            }
        }

        // A dialog without "open" is display:none in every browser's user-agent stylesheet.
        let tag_hidden = (HIDDEN_ELEMENTS.contains(&frame.name.as_str())
            || (frame.name == "dialog" && !open)
            || hidden_attribute)
            .then_some(HidingTechnique::NotDisplayed);
        let hidden = base_hidden.or(tag_hidden).or(style_hidden);
        frame.closed_details = frame.name == "details" && !open;
        frame.summary_hidden = hidden;
        frame.hidden = hidden.or_else(|| {
            frame
                .closed_details
                .then_some(HidingTechnique::NotDisplayed)
        });
        frame.color_hidden = color_hidden;
        frame
    }
}

/// Whitespace-separated tokens with a letter or digit.
pub(crate) fn word_count(text: &str) -> u32 {
    text.split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count()
        .min(u32::MAX as usize) as u32
}

/// The winning value per property: `!important` first, then inline over rules, then specificity,
/// then source order. World 0 has no rules, world 1 only unconditional ones, world 2 all of them.
fn cascade<'a>(
    inline: &'a [Declaration],
    matched: &[style::Matched<'a>],
    world: usize,
) -> Computed {
    type Key = (bool, u8, u32, u64);
    let from_rules = matched
        .iter()
        .filter(|selector| world > 0 && !(world == 1 && selector.conditional))
        .flat_map(|selector| {
            selector
                .declarations
                .iter()
                .enumerate()
                .map(move |(i, declaration)| {
                    let order = selector.order as u64 * 1024 + i as u64;
                    let key: Key = (declaration.important, 1, selector.specificity, order);
                    (declaration, key)
                })
        });
    let from_inline = inline.iter().enumerate().map(|(i, declaration)| {
        let key: Key = (declaration.important, 2, 0, i as u64);
        (declaration, key)
    });
    let mut winners: HashMap<&'a str, (&'a str, Key)> = HashMap::new();
    for (declaration, key) in from_rules.chain(from_inline) {
        let wins = winners
            .get(declaration.property.as_str())
            .is_none_or(|(_, current)| key > *current);
        if wins {
            winners.insert(&declaration.property, (&declaration.value, key));
        }
    }
    winners
        .into_iter()
        .map(|(property, (value, _))| (property.to_string(), value.to_string()))
        .collect()
}

/// Text and background color and opacity, inherited from the parent where the element sets none.
fn colors(
    style: &Computed,
    parent: &WorldState,
    color_hint: Option<&Color>,
    background_hint: Option<&Color>,
) -> WorldState {
    let value = |property: &str, current: &Color| -> Option<Color> {
        let value = style.get(property)?;
        if value == "currentcolor" || value == "inherit" {
            Some(current.clone())
        } else {
            Color::parse(value)
        }
    };
    let color = value("color", &parent.text)
        .or_else(|| color_hint.cloned())
        .unwrap_or_else(|| parent.text.clone());
    let text = value("-webkit-text-fill-color", &color).unwrap_or_else(|| color.clone());
    let own = value("background-color", &color).or_else(|| background_hint.cloned());
    let background = match own {
        Some(solid) if !solid.is_transparent() => solid,
        _ => parent.background.clone(),
    };
    let factor = style
        .get("opacity")
        .and_then(|raw| style::length(Some(raw)))
        .map_or(1.0, |(v, unit)| {
            (if unit == "%" { v / 100.0 } else { v }).clamp(0.0, 1.0)
        });
    WorldState {
        text,
        background,
        opacity: parent.opacity * factor,
    }
}
