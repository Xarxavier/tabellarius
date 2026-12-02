//! The `<style>` rules of one message and the computed styles that hide text, best effort and
//! bounded. Supported selectors: element, `.class`, `#id` and `*` compounds joined by descendant or
//! child combinators. Selectors outside that subset are skipped, but when such a rule could hide
//! text the stylesheet is marked unchecked so the message is flagged instead of trusted. Every limit
//! below caps the work a hostile body can cause.

use std::collections::HashMap;

use crate::model::HidingTechnique;

/// One CSS declaration, property and value lower-cased, `!important` split off.
#[derive(Clone, Debug)]
pub(crate) struct Declaration {
    pub property: String,
    pub value: String,
    pub important: bool,
}

/// A style rule: its relevant declarations and where it sits.
struct Rule {
    declarations: Vec<Declaration>,
    /// Inside an at-rule (`@media`, `@supports`...): it may or may not apply.
    conditional: bool,
    order: usize,
}

/// One compound selector: optional element name, id and classes (`td#a.b.c`), lower-cased.
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

/// Compounds joined by descendant or child combinators, rightmost last.
struct Selector {
    parts: Vec<Compound>,
    /// `child_of[i]`: part `i` is joined to part `i - 1` with `>`.
    child_of: Vec<bool>,
    specificity: u32,
    rule: usize,
}

/// What a selector is matched against: an element's name, id and classes (all lower-cased).
pub(crate) trait Styled {
    fn name(&self) -> &str;
    fn id(&self) -> Option<&str>;
    fn classes(&self) -> &[String];
}

/// Matching style rules would exceed the work budget of one document.
#[derive(Debug)]
pub(crate) struct BudgetExceeded;

/// A matched selector: the rule's declarations with the selector's specificity.
pub(crate) struct Matched<'a> {
    pub declarations: &'a [Declaration],
    pub conditional: bool,
    pub order: usize,
    pub specificity: u32,
}

pub(crate) const MAX_RULES: usize = 2000;
const MAX_SELECTORS: usize = 5000;
const MAX_SELECTORS_PER_RULE: usize = 128;
const MAX_DECLARATIONS_PER_BLOCK: usize = 64;
const MAX_PARTS_PER_SELECTOR: usize = 8;
const MAX_CLASSES_PER_COMPOUND: usize = 8;
const MAX_CSS: usize = 400_000;
const MAX_AT_RULE_DEPTH: usize = 4;

const GROUPING_AT_RULES: &[&str] = &[
    "media",
    "supports",
    "document",
    "-moz-document",
    "container",
    "layer",
    "scope",
];

/// Pseudo-classes and pseudo-elements that never match or never hide text in a mail being read.
const INERT_PSEUDO: &[&str] = &[
    ":hover",
    ":active",
    ":focus",
    ":focus-within",
    ":focus-visible",
    ":visited",
    "::before",
    "::after",
    ":before",
    ":after",
    "::selection",
    "::placeholder",
    "::marker",
    "::-webkit-",
    "::-moz-",
    ":-ms-",
];

#[derive(Default)]
pub(crate) struct StyleSheet {
    rules: Vec<Rule>,
    selectors: Vec<Selector>,
    by_id: HashMap<String, Vec<usize>>,
    by_class: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, Vec<usize>>,
    universal: Vec<usize>,
    css_chars: usize,
    /// A rule that would hide or recolor text could not be applied (unsupported selector or a cap).
    pub unchecked: bool,
}

impl StyleSheet {
    pub fn is_empty(&self) -> bool {
        self.selectors.is_empty()
    }

    pub fn add(&mut self, css: &str) {
        let mut css = css;
        if self.css_chars + css.len() > MAX_CSS {
            self.unchecked = true;
            css = crate::text::floor_boundary(css, MAX_CSS.saturating_sub(self.css_chars));
        }
        self.css_chars += css.len();
        let text = strip_comments(css);
        let mut position = 0;
        self.parse_rules(&text, &mut position, false, 0);
    }

    /// The selectors whose rightmost compound matches `element` and whose ancestors match
    /// `ancestors` (outermost first; index 0 is the document root and never matches).
    pub fn matches<'a, E: Styled>(
        &'a self,
        element: &E,
        ancestors: &[E],
        budget: &mut i64,
    ) -> Result<Vec<Matched<'a>>, BudgetExceeded> {
        let mut matched = Vec::new();
        if self.is_empty() {
            return Ok(matched);
        }
        let mut candidates: Vec<&[usize]> = Vec::new();
        if let Some(list) = element.id().and_then(|id| self.by_id.get(id)) {
            candidates.push(list);
        }
        for class in element.classes() {
            if let Some(list) = self.by_class.get(class) {
                candidates.push(list);
            }
        }
        if let Some(list) = self.by_tag.get(element.name()) {
            candidates.push(list);
        }
        candidates.push(&self.universal);
        for list in candidates {
            for &index in list {
                let selector = &self.selectors[index];
                if selector_matches(selector, element, ancestors, budget)? {
                    let rule = &self.rules[selector.rule];
                    matched.push(Matched {
                        declarations: &rule.declarations,
                        conditional: rule.conditional,
                        order: rule.order,
                        specificity: selector.specificity,
                    });
                }
            }
        }
        Ok(matched)
    }

    fn parse_rules(&mut self, text: &str, i: &mut usize, conditional: bool, depth: usize) {
        let bytes = text.as_bytes();
        while *i < bytes.len() {
            while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
                *i += 1;
            }
            if *i >= bytes.len() {
                return;
            }
            if bytes[*i] == b'}' {
                *i += 1;
                if depth > 0 {
                    return;
                }
                continue;
            }
            if bytes[*i] == b'@' {
                let Some(end) = find_any(bytes, *i, b"{;") else {
                    *i = bytes.len();
                    return;
                };
                let name = at_rule_name(text, *i + 1, end);
                *i = end + 1;
                if bytes[end] == b';' {
                    continue;
                }
                if GROUPING_AT_RULES.contains(&name.as_str()) && depth < MAX_AT_RULE_DEPTH {
                    self.parse_rules(text, i, true, depth + 1);
                } else {
                    skip_block(bytes, i);
                }
                continue;
            }
            let Some(open) = find_any(bytes, *i, b"{") else {
                *i = bytes.len();
                return;
            };
            if let Some(stray) = find_any(&bytes[..open], *i, b"}") {
                // The block this level was in closes before the next rule: handled at the top.
                *i = stray;
                continue;
            }
            let close = find_any(bytes, open + 1, b"}").unwrap_or(bytes.len());
            let prelude = &text[*i..open];
            let body = &text[open + 1..close];
            *i = (close + 1).min(bytes.len());
            self.add_rule(prelude, body, conditional);
        }
    }

    fn add_rule(&mut self, prelude: &str, body: &str, conditional: bool) {
        let declarations = parse_declarations(body);
        if declarations.is_empty() {
            return;
        }
        let hides = may_hide(&declarations);
        if self.rules.len() >= MAX_RULES {
            self.unchecked |= hides;
            return;
        }
        let rule = self.rules.len();
        self.rules.push(Rule {
            declarations,
            conditional,
            order: rule,
        });
        for (count, raw) in prelude.split(',').enumerate() {
            if count + 1 > MAX_SELECTORS_PER_RULE || self.selectors.len() >= MAX_SELECTORS {
                self.unchecked |= hides;
                return;
            }
            match parse_selector(raw, rule) {
                Some(selector) => self.index(selector),
                None if !is_inert(raw) => self.unchecked |= hides,
                None => {}
            }
        }
    }

    fn index(&mut self, selector: Selector) {
        let position = self.selectors.len();
        let last = selector.parts.last().expect("a selector has parts");
        if let Some(id) = &last.id {
            self.by_id.entry(id.clone()).or_default().push(position);
        } else if let Some(class) = last.classes.first() {
            self.by_class
                .entry(class.clone())
                .or_default()
                .push(position);
        } else if let Some(tag) = &last.tag {
            self.by_tag.entry(tag.clone()).or_default().push(position);
        } else {
            self.universal.push(position);
        }
        self.selectors.push(selector);
    }
}

fn find_any(bytes: &[u8], from: usize, set: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .iter()
        .position(|b| set.contains(b))
        .map(|p| p + from)
}

fn at_rule_name(text: &str, start: usize, end: usize) -> String {
    let bytes = text.as_bytes();
    let mut stop = start;
    while stop < end && (bytes[stop].is_ascii_alphanumeric() || bytes[stop] == b'-') {
        stop += 1;
    }
    text[start..stop].to_ascii_lowercase()
}

/// Past the block that starts at `i` (just after its `{`), nested blocks included.
fn skip_block(bytes: &[u8], i: &mut usize) {
    let mut depth = 1i32;
    while *i < bytes.len() && depth > 0 {
        match bytes[*i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        *i += 1;
    }
}

/// Right to left, greedy for descendant combinators (no backtracking: bounded work, best effort).
fn selector_matches<E: Styled>(
    selector: &Selector,
    element: &E,
    ancestors: &[E],
    budget: &mut i64,
) -> Result<bool, BudgetExceeded> {
    *budget -= 1;
    if *budget < 0 {
        return Err(BudgetExceeded);
    }
    let parts = &selector.parts;
    if !compound_matches(&parts[parts.len() - 1], element) {
        return Ok(false);
    }
    let mut a = ancestors.len() as isize - 1;
    for p in (0..parts.len() - 1).rev() {
        if selector.child_of[p + 1] {
            if a < 1 || !compound_matches(&parts[p], &ancestors[a as usize]) {
                return Ok(false);
            }
            a -= 1;
            continue;
        }
        while a >= 1 && !compound_matches(&parts[p], &ancestors[a as usize]) {
            *budget -= 1;
            if *budget < 0 {
                return Err(BudgetExceeded);
            }
            a -= 1;
        }
        if a < 1 {
            return Ok(false);
        }
        a -= 1;
    }
    Ok(true)
}

fn compound_matches<E: Styled>(compound: &Compound, element: &E) -> bool {
    if compound
        .tag
        .as_deref()
        .is_some_and(|tag| tag != element.name())
    {
        return false;
    }
    if let Some(id) = &compound.id
        && element.id() != Some(id.as_str())
    {
        return false;
    }
    compound
        .classes
        .iter()
        .all(|class| element.classes().contains(class))
}

/// Only matches on interaction (or styles generated content): never hides text being read.
/// Functional forms are not inert.
fn is_inert(selector: &str) -> bool {
    if selector.contains(['(', '[']) {
        return false;
    }
    let lower = selector.to_ascii_lowercase();
    INERT_PSEUDO.iter().any(|pseudo| lower.contains(pseudo))
}

/// The selector, or `None` when it uses anything outside the supported subset.
fn parse_selector(raw: &str, rule: usize) -> Option<Selector> {
    // :link and :any-link match every link: dropped, the selector then matches as if unvisited.
    // Quirks-mode documents (most email) match classes and ids without case: all lower-cased.
    let text = unescape(raw)
        .to_lowercase()
        .replace(":any-link", "")
        .replace(":link", "")
        .replace('>', " > ");
    let text = text.trim();
    if text.is_empty() || text.contains([':', '[', ']', '(', ')', '+', '~', '|', '\\', '"', '\'']) {
        return None;
    }
    let mut parts = Vec::new();
    let mut child_of = Vec::new();
    let mut next_is_child = false;
    let (mut ids, mut classes, mut tags) = (0u32, 0u32, 0u32);
    for token in text.split_ascii_whitespace() {
        if token == ">" {
            if parts.is_empty() || next_is_child {
                return None;
            }
            next_is_child = true;
            continue;
        }
        if parts.len() >= MAX_PARTS_PER_SELECTOR {
            return None;
        }
        let compound = parse_compound(token)?;
        ids += u32::from(compound.id.is_some());
        classes += compound.classes.len() as u32;
        tags += u32::from(compound.tag.is_some());
        parts.push(compound);
        child_of.push(next_is_child);
        next_is_child = false;
    }
    if parts.is_empty() || next_is_child {
        return None;
    }
    Some(Selector {
        parts,
        child_of,
        specificity: ids * 1_000_000 + classes * 1000 + tags,
        rule,
    })
}

fn parse_compound(token: &str) -> Option<Compound> {
    let bytes = token.as_bytes();
    let mut i = 0;
    let mut tag = None;
    if bytes[0] == b'*' {
        i = 1;
    } else {
        while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'#' {
            i += 1;
        }
        if i > 0 {
            tag = Some(token[..i].to_string());
        }
    }
    let mut id: Option<String> = None;
    let mut classes: Vec<String> = Vec::new();
    while i < bytes.len() {
        let kind = bytes[i];
        i += 1;
        let start = i;
        while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'*') {
            i += 1;
        }
        if i == start || (kind != b'.' && kind != b'#') {
            return None;
        }
        let name = token[start..i].to_string();
        if kind == b'#' {
            if id.as_ref().is_some_and(|existing| *existing != name) {
                return None;
            }
            id = Some(name);
        } else if !classes.contains(&name) {
            if classes.len() >= MAX_CLASSES_PER_COMPOUND {
                return None;
            }
            classes.push(name);
        }
    }
    Some(Compound { tag, id, classes })
}

/// Removes `/* ... */` comments (an unterminated one runs to the end, as in CSS).
pub(crate) fn strip_comments(css: &str) -> String {
    if !css.contains("/*") {
        return css.to_string();
    }
    let mut result = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        result.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return result,
        }
    }
    result.push_str(rest);
    result
}

/// Resolves CSS escapes: `\64` (hex, one optional trailing space) and `\x` (the character itself).
pub(crate) fn unescape(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            result.push(c);
            i += 1;
            continue;
        }
        if i + 1 >= chars.len() {
            break;
        }
        let start = i + 1;
        let mut end = start;
        while end < chars.len() && end - start < 6 && chars[end].is_ascii_hexdigit() {
            end += 1;
        }
        if end == start {
            // "\x": the character itself; an escaped newline is removed.
            if !matches!(chars[start], '\n' | '\r' | '\x0C') {
                result.push(chars[start]);
            }
            i = start + 1;
            continue;
        }
        let hex: String = chars[start..end].iter().collect();
        let code = u32::from_str_radix(&hex, 16).unwrap_or(0);
        let decoded = if code == 0 {
            '\u{FFFD}'
        } else {
            char::from_u32(code).unwrap_or('\u{FFFD}')
        };
        result.push(decoded);
        i = end;
        if end < chars.len() && matches!(chars[end], ' ' | '\t' | '\n' | '\r' | '\x0C') {
            i = end + 1;
        }
    }
    result
}

/// `a: b; c: d !important` into the declarations that can hide or recolor text, comments and
/// escapes resolved, lower-cased, in source order, bounded. Shorthands are expanded where they set
/// what matters: `background` also sets `background-color`, `font` also sets `font-size`.
pub(crate) fn parse_declarations(block: &str) -> Vec<Declaration> {
    let mut result = Vec::new();
    let text = strip_comments(block);
    for (count, declaration) in text.split(';').enumerate() {
        if count + 1 > MAX_DECLARATIONS_PER_BLOCK * 4 || result.len() >= MAX_DECLARATIONS_PER_BLOCK
        {
            break;
        }
        let Some(colon) = declaration.find(':').filter(|&c| c > 0) else {
            continue;
        };
        let key = unescape(&declaration[..colon]).trim().to_lowercase();
        if key.is_empty() || key.len() > 40 || !is_relevant(&key) {
            continue;
        }
        let mut value = unescape(&declaration[colon + 1..]).trim().to_lowercase();
        let mut important = false;
        if let Some(bang) = value.rfind('!')
            && value[bang + 1..].trim() == "important"
        {
            important = true;
            value = value[..bang].trim().to_string();
        }
        if value.chars().count() > 500 {
            value = crate::text::truncate_chars(&value, 500);
        }
        let extra = match key.as_str() {
            "background" => Some((
                "background-color",
                color_from_background(&value).unwrap_or_else(|| "transparent".to_string()),
            )),
            "font" => font_size_of(&value).map(|size| ("font-size", size)),
            _ => None,
        };
        result.push(Declaration {
            property: key,
            value,
            important,
        });
        if let Some((property, value)) = extra {
            result.push(Declaration {
                property: property.to_string(),
                value,
                important,
            });
        }
    }
    result
}

/// Splits on whitespace (and commas when asked) outside parentheses: `rgb(0, 0, 0) url(a b)` is two
/// tokens. At most 65 tokens.
pub(crate) fn tokens(value: &str, split_on_comma: bool) -> Vec<String> {
    let mut result = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for c in value.chars().chain(std::iter::once(' ')) {
        match c {
            '(' => {
                depth += 1;
                current.push(c);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                current.push(c);
            }
            c if depth == 0 && (c.is_whitespace() || (split_on_comma && c == ',')) => {
                if !current.is_empty() {
                    result.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
        if result.len() > 64 {
            break;
        }
    }
    result
}

const RELEVANT: &[&str] = &[
    "display",
    "visibility",
    "content-visibility",
    "opacity",
    "filter",
    "font-size",
    "font",
    "height",
    "max-height",
    "width",
    "max-width",
    "line-height",
    "overflow",
    "overflow-x",
    "overflow-y",
    "position",
    "left",
    "top",
    "right",
    "bottom",
    "text-indent",
    "margin-left",
    "margin-top",
    "letter-spacing",
    "mso-hide",
    "color",
    "-webkit-text-fill-color",
    "background",
    "background-color",
    "clip",
    "clip-path",
    "transform",
    "scale",
    "zoom",
];

/// Only these properties are kept from style rules and attributes.
fn is_relevant(property: &str) -> bool {
    RELEVANT.contains(&property)
}

/// Highest opacity that counts as faded out of view (multiplied down through ancestors).
pub(crate) const MAX_HIDDEN_OPACITY: f64 = 0.3;

/// Largest font size (CSS px) that counts as unreadable on purpose.
const MAX_HIDDEN_FONT_PIXELS: f64 = 4.0;

/// A computed style: property to value.
pub(crate) type Computed = HashMap<String, String>;

/// Whether a rule could hide text on its own: by a hiding property, or by a transparent or white
/// (or unparsable) text color.
fn may_hide(declarations: &[Declaration]) -> bool {
    let mut style = Computed::new();
    for declaration in declarations {
        style.insert(declaration.property.clone(), declaration.value.clone());
    }
    if hiding(&style).is_some() {
        return true;
    }
    for key in ["color", "-webkit-text-fill-color"] {
        if let Some(color) = style.get(key).and_then(|v| Color::parse(v))
            && (color.is_transparent() || color.raw.is_some() || color.near(&Color::WHITE))
        {
            return true;
        }
    }
    match (
        style.get("color").and_then(|v| Color::parse(v)),
        style.get("background-color").and_then(|v| Color::parse(v)),
    ) {
        (Some(foreground), Some(background)) => foreground.near(&background),
        _ => false,
    }
}

/// How a computed style hides the element's text (colors aside), or `None` when it does not.
/// When a value is unclear it counts as hiding.
pub(crate) fn hiding(style: &Computed) -> Option<HidingTechnique> {
    let get = |key: &str| style.get(key).map(String::as_str);
    let overflow_hidden =
        clips(get("overflow")) || clips(get("overflow-x")) || clips(get("overflow-y"));
    // Relative and sticky offsets move the text too: far enough, it is off-screen just the same.
    let positioned =
        get("position").is_some_and(|p| !matches!(p, "static" | "initial" | "unset" | "inherit"));

    if get("display").is_some_and(|d| d.split(' ').any(|t| t == "none"))
        || matches!(get("visibility"), Some("hidden" | "collapse"))
        || get("content-visibility") == Some("hidden")
        || get("mso-hide") == Some("all")
    {
        return Some(HidingTechnique::NotDisplayed);
    }
    if fraction(get("opacity")).is_some_and(|o| o <= MAX_HIDDEN_OPACITY)
        || filter_hides(get("filter"))
    {
        return Some(HidingTechnique::Transparent);
    }
    if tiny(get("font-size")) || scaled(get("zoom")) || scale_hides(get("scale")) {
        return Some(HidingTechnique::ZeroFontSize);
    }
    if let Some(technique) = transform_hides(get("transform")) {
        return Some(technique);
    }
    if get("clip").is_some_and(|c| c.starts_with("rect("))
        || get("clip-path").is_some_and(|c| {
            !c.is_empty() && !matches!(c, "none" | "initial" | "unset" | "inherit")
        })
        || (overflow_hidden
            && (small(get("height"))
                || small(get("max-height"))
                || small(get("width"))
                || small(get("max-width"))
                || small_line_height(get("line-height"))))
    {
        return Some(HidingTechnique::Clipped);
    }
    if (positioned
        && (off_screen(get("left"))
            || off_screen(get("top"))
            || off_screen(get("right"))
            || off_screen(get("bottom"))))
        || off_screen(get("text-indent"))
        || far_negative(get("margin-left"))
        || far_negative(get("margin-top"))
        || far_negative(get("letter-spacing"))
    {
        return Some(HidingTechnique::Offscreen);
    }
    None
}

/// The font size of a `font` shorthand (`bold 0/0 a` gives `0`), or `None`.
fn font_size_of(shorthand: &str) -> Option<String> {
    for token in tokens(shorthand, false) {
        let size = token.split('/').next().unwrap_or_default();
        if size.is_empty() {
            continue;
        }
        if size.contains('(') || length(Some(size)).is_some_and(|(v, u)| !u.is_empty() || v == 0.0)
        {
            return Some(size.to_string());
        }
        if matches!(
            size,
            "xx-small"
                | "x-small"
                | "small"
                | "medium"
                | "large"
                | "x-large"
                | "xx-large"
                | "smaller"
                | "larger"
        ) {
            return Some(size.to_string());
        }
    }
    None
}

/// A font size nobody can read: at most about 4px in any unit, 25% or less, or a computed value
/// with such a length.
fn tiny(value: Option<&str>) -> bool {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        return false;
    };
    if value.contains('(') {
        // calc(), clamp(), min(), max(), var(): unsure, so any tiny length inside counts.
        let flat = value.replace(['(', ')'], " ");
        if tokens(&flat, true).iter().any(|t| tiny(Some(t))) {
            return true;
        }
        return value.contains("var(");
    }
    match length(Some(value)) {
        Some((v, unit)) if unit == "%" => v <= 25.0,
        Some(size) => pixels(&size).is_some_and(|px| px <= MAX_HIDDEN_FONT_PIXELS),
        None => false,
    }
}

fn clips(overflow: Option<&str>) -> bool {
    overflow.is_some_and(|o| o.contains("hidden") || o.contains("clip"))
}

/// At most 1px (or 0%): the 1px "visually hidden" box and zero-size boxes.
fn small(value: Option<&str>) -> bool {
    match length(value) {
        Some((v, unit)) if unit == "%" => v <= 0.0,
        Some(size) => pixels(&size).is_some_and(|px| px <= 1.0),
        None => false,
    }
}

/// A unitless line height is a multiple of the font size: only 0 is small then.
fn small_line_height(value: Option<&str>) -> bool {
    match length(value) {
        Some((v, unit)) if unit.is_empty() || unit == "%" => v <= 0.0,
        Some(size) => pixels(&size).is_some_and(|px| px <= 1.0),
        None => false,
    }
}

fn off_screen(value: Option<&str>) -> bool {
    length(value)
        .and_then(|l| pixels(&l))
        .is_some_and(|px| px <= -500.0 || px >= 5000.0)
}

fn far_negative(value: Option<&str>) -> bool {
    length(value)
        .and_then(|l| pixels(&l))
        .is_some_and(|px| px <= -500.0)
}

fn scaled(value: Option<&str>) -> bool {
    fraction(value).is_some_and(|f| f.abs() <= 0.1)
}

fn scale_hides(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        tokens(v, false)
            .iter()
            .any(|t| fraction(Some(t)).is_some_and(|f| f.abs() <= 0.1))
    })
}

fn filter_hides(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let Some(start) = value.find("opacity(") else {
        return false;
    };
    match value[start..].find(')') {
        Some(end) => {
            fraction(Some(&value[start + 8..start + end])).is_some_and(|o| o <= MAX_HIDDEN_OPACITY)
        }
        None => false,
    }
}

/// `scale(0)` and friends or a flattening `matrix()` (shrunk), or a translation far off-screen.
fn transform_hides(value: Option<&str>) -> Option<HidingTechnique> {
    let value = value.filter(|v| !v.is_empty() && *v != "none")?;
    for function in tokens(value, false) {
        let Some(open) = function.find('(').filter(|&o| o > 0) else {
            continue;
        };
        if !function.ends_with(')') {
            continue;
        }
        let name = &function[..open];
        let args = tokens(&function[open + 1..function.len() - 1], true);
        let found = match name {
            "scale" | "scalex" | "scaley" | "scale3d" => args
                .iter()
                .any(|a| fraction(Some(a)).is_some_and(|f| f.abs() <= 0.1))
                .then_some(HidingTechnique::ZeroFontSize),
            "matrix" | "matrix3d" if args.len() >= 4 => {
                let numbers: Vec<f64> = args.iter().map(|a| number(a).unwrap_or(1.0)).collect();
                if (numbers[0].abs() <= 0.1 && numbers[1].abs() <= 0.1)
                    || (numbers[2].abs() <= 0.1 && numbers[3].abs() <= 0.1)
                {
                    Some(HidingTechnique::ZeroFontSize)
                } else {
                    (name == "matrix"
                        && numbers.len() >= 6
                        && numbers[4..].iter().any(|&n| n <= -500.0 || n >= 5000.0))
                    .then_some(HidingTechnique::Offscreen)
                }
            }
            "translate" | "translatex" | "translatey" | "translate3d" => args
                .iter()
                .any(|a| off_screen(Some(a)))
                .then_some(HidingTechnique::Offscreen),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// A number or a percentage as a fraction (`0.5`, `50%`).
pub(crate) fn fraction(value: Option<&str>) -> Option<f64> {
    match length(value)? {
        (v, unit) if unit == "%" => Some(v / 100.0),
        (v, unit) if unit.is_empty() => Some(v),
        _ => None,
    }
}

fn number(value: &str) -> Option<f64> {
    match length(Some(value))? {
        (v, unit) if unit.is_empty() => Some(v),
        _ => None,
    }
}

/// An absolute length in CSS pixels, assuming a 16px font and a 1000px viewport.
fn pixels((value, unit): &(f64, String)) -> Option<f64> {
    let v = *value;
    Some(match unit.as_str() {
        "" | "px" => v,
        "pt" => v * 4.0 / 3.0,
        "pc" => v * 16.0,
        "in" => v * 96.0,
        "cm" => v * 96.0 / 2.54,
        "mm" => v * 96.0 / 25.4,
        "q" => v * 96.0 / 101.6,
        "em" | "rem" | "lh" | "rlh" => v * 16.0,
        "ex" | "ch" | "cap" | "ic" => v * 8.0,
        "vw" | "vh" | "vmin" | "vmax" | "svw" | "svh" | "lvw" | "lvh" | "dvw" | "dvh" => v * 10.0,
        _ if v <= 0.0 => v,
        _ => return None,
    })
}

/// A number with an optional unit (letters or `%`).
pub(crate) fn length(value: Option<&str>) -> Option<(f64, String)> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    let end = text
        .bytes()
        .position(|b| !(b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+')))
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    let number: f64 = text[..end].parse().ok()?;
    if !number.is_finite() {
        return None;
    }
    let unit = text[end..].trim();
    if !unit.is_empty() && !unit.chars().all(|c| c.is_ascii_alphabetic() || c == '%') {
        return None;
    }
    Some((number, unit.to_string()))
}

/// A CSS color, enough to tell "same as the background" apart from readable text. Anything it cannot
/// parse keeps its raw text, so two identical unparsed values still count as the same color.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Color {
    r: f64,
    g: f64,
    b: f64,
    alpha: f64,
    raw: Option<String>,
}

/// WCAG contrast ratio below which text counts as unreadable on purpose (#eee on white is ~1.16).
const MIN_CONTRAST: f64 = 1.5;

impl Color {
    pub const WHITE: Color = Color::rgb(255.0, 255.0, 255.0, 1.0);
    pub const BLACK: Color = Color::rgb(0.0, 0.0, 0.0, 1.0);
    /// The user agent's link color, for `<a href>` without its own color.
    pub const LINK: Color = Color::rgb(0.0, 0.0, 238.0, 1.0);

    const fn rgb(r: f64, g: f64, b: f64, alpha: f64) -> Color {
        Color {
            r,
            g,
            b,
            alpha,
            raw: None,
        }
    }

    pub fn is_transparent(&self) -> bool {
        self.raw.is_none() && self.alpha <= 0.1
    }

    /// This (text) color over `background` has a WCAG contrast ratio under the minimum, a
    /// semi-transparent text color blended over the background first; or both are the same
    /// unparsed text.
    pub fn near(&self, background: &Color) -> bool {
        if self.raw.is_some() || background.raw.is_some() {
            return self.raw.is_some() && self.raw == background.raw;
        }
        let alpha = self.alpha.clamp(0.0, 1.0);
        let blend = |fg: f64, bg: f64| alpha * fg + (1.0 - alpha) * bg;
        let text = luminance(
            blend(self.r, background.r),
            blend(self.g, background.g),
            blend(self.b, background.b),
        );
        let back = luminance(background.r, background.g, background.b);
        (text.max(back) + 0.05) / (text.min(back) + 0.05) < MIN_CONTRAST
    }

    /// A parsed color; `None` for no value or a keyword that defers to something else (`inherit`,
    /// `currentcolor`...). Unknown text gives a color with its raw text kept.
    pub fn parse(value: &str) -> Option<Color> {
        let text = value.trim().to_lowercase();
        if text.is_empty() {
            return None;
        }
        match text.as_str() {
            "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "currentcolor"
            | "auto" | "none" => return None,
            "transparent" => return Some(Color::rgb(0.0, 0.0, 0.0, 0.0)),
            _ => {}
        }
        if let Some(rgb) = named(&text) {
            return Some(Color::rgb(
                f64::from((rgb >> 16) & 0xFF),
                f64::from((rgb >> 8) & 0xFF),
                f64::from(rgb & 0xFF),
                1.0,
            ));
        }
        if let Some(hex) = text.strip_prefix('#') {
            return hex_color(hex).or_else(|| unparsed(&text));
        }
        if let Some(open) = text.find('(').filter(|&o| o > 0)
            && text.ends_with(')')
        {
            let name = text[..open].trim();
            let args: Vec<&str> = text[open + 1..text.len() - 1]
                .split([',', ' ', '/', '\t'])
                .filter(|a| !a.is_empty())
                .collect();
            let parsed = match name {
                "rgb" | "rgba" => rgb_color(&args),
                "hsl" | "hsla" => hsl_color(&args),
                _ => None,
            };
            return parsed.or_else(|| unparsed(&text));
        }
        unparsed(&text)
    }

    /// A legacy HTML attribute color (`bgcolor="ffffff"` works without the `#`).
    pub fn parse_attribute(value: Option<&str>) -> Option<Color> {
        let text = value?.trim();
        if (text.len() == 3 || text.len() == 6) && text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return hex_color(text);
        }
        Color::parse(text)
    }
}

/// WCAG relative luminance of an sRGB color (channels 0..255).
fn luminance(r: f64, g: f64, b: f64) -> f64 {
    let linear = |channel: f64| {
        let c = channel.clamp(0.0, 255.0) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn unparsed(text: &str) -> Option<Color> {
    let length = text.chars().count();
    (1..=100).contains(&length).then(|| Color {
        raw: Some(text.to_string()),
        ..Color::BLACK
    })
}

fn hex_color(hex: &str) -> Option<Color> {
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let full: String = if hex.len() <= 4 {
        hex.chars().flat_map(|c| [c, c]).collect()
    } else {
        hex.to_string()
    };
    let value = u32::from_str_radix(&full, 16).ok()?;
    Some(if full.len() == 8 {
        Color::rgb(
            f64::from(value >> 24),
            f64::from((value >> 16) & 0xFF),
            f64::from((value >> 8) & 0xFF),
            f64::from(value & 0xFF) / 255.0,
        )
    } else {
        Color::rgb(
            f64::from(value >> 16),
            f64::from((value >> 8) & 0xFF),
            f64::from(value & 0xFF),
            1.0,
        )
    })
}

fn rgb_color(args: &[&str]) -> Option<Color> {
    if args.len() < 3 {
        return None;
    }
    let r = channel(args[0], 255.0)?;
    let g = channel(args[1], 255.0)?;
    let b = channel(args[2], 255.0)?;
    let alpha = args.get(3).map_or(1.0, |a| channel(a, 1.0).unwrap_or(1.0));
    Some(Color::rgb(
        r.round_ties_even(),
        g.round_ties_even(),
        b.round_ties_even(),
        alpha,
    ))
}

fn hsl_color(args: &[&str]) -> Option<Color> {
    if args.len() < 3 {
        return None;
    }
    let h = hue(args[0])?;
    let s = channel(args[1], 100.0)? / 100.0;
    let l = channel(args[2], 100.0)? / 100.0;
    let f = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        let a = s * l.min(1.0 - l);
        l - a * (-1f64).max((k - 3.0).min(9.0 - k).min(1.0))
    };
    let alpha = args.get(3).map_or(1.0, |a| channel(a, 1.0).unwrap_or(1.0));
    Some(Color::rgb(
        (f(0.0) * 255.0).round_ties_even(),
        (f(8.0) * 255.0).round_ties_even(),
        (f(4.0) * 255.0).round_ties_even(),
        alpha,
    ))
}

/// A number (in 0..max) or a percentage of max, clamped; `none` is 0.
fn channel(text: &str, max: f64) -> Option<f64> {
    if text == "none" {
        return Some(0.0);
    }
    let (number, percent) = match text.strip_suffix('%') {
        Some(n) => (n, true),
        None => (text, false),
    };
    let value: f64 = number.parse().ok()?;
    if value.is_nan() {
        return None;
    }
    Some((if percent { value * max / 100.0 } else { value }).clamp(0.0, max))
}

fn hue(text: &str) -> Option<f64> {
    if text == "none" {
        return Some(0.0);
    }
    let (number, factor) = if let Some(n) = text.strip_suffix("deg") {
        (n, 1.0)
    } else if let Some(n) = text.strip_suffix("grad") {
        (n, 0.9)
    } else if let Some(n) = text.strip_suffix("rad") {
        (n, 180.0 / std::f64::consts::PI)
    } else if let Some(n) = text.strip_suffix("turn") {
        (n, 360.0)
    } else {
        (text, 1.0)
    };
    let value: f64 = number.parse().ok()?;
    value
        .is_finite()
        .then(|| ((value * factor) % 360.0 + 360.0) % 360.0)
}

/// The color in a `background` shorthand (or the first stop of a gradient), as text.
fn color_from_background(shorthand: &str) -> Option<String> {
    for token in tokens(shorthand, false) {
        if token.starts_with("url(") {
            continue;
        }
        if let Some(open) = token.find('(').filter(|&o| o > 0)
            && token[..open].ends_with("gradient")
            && token.ends_with(')')
        {
            for stop in tokens(&token[open + 1..token.len() - 1], true) {
                if Color::parse(&stop).is_some_and(|c| c.raw.is_none()) {
                    return Some(stop);
                }
            }
            continue;
        }
        if token == "currentcolor" || Color::parse(&token).is_some_and(|c| c.raw.is_none()) {
            return Some(token);
        }
    }
    None
}

const NAMED_COLORS: &str = "aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc bisque ffe4c4 black 000000 \
blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 cadetblue 5f9ea0 chartreuse 7fff00 \
chocolate d2691e coral ff7f50 cornflowerblue 6495ed cornsilk fff8dc crimson dc143c cyan 00ffff darkblue 00008b \
darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 darkgrey a9a9a9 darkkhaki bdb76b \
darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 darksalmon e9967a \
darkseagreen 8fbc8f darkslateblue 483d8b darkslategray 2f4f4f darkslategrey 2f4f4f darkturquoise 00ced1 \
darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dimgrey 696969 dodgerblue 1e90ff \
firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc ghostwhite f8f8ff gold ffd700 \
goldenrod daa520 gray 808080 green 008000 greenyellow adff2f grey 808080 honeydew f0fff0 hotpink ff69b4 \
indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa lavenderblush fff0f5 lawngreen 7cfc00 \
lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff lightgoldenrodyellow fafad2 lightgray d3d3d3 \
lightgreen 90ee90 lightgrey d3d3d3 lightpink ffb6c1 lightsalmon ffa07a lightseagreen 20b2aa lightskyblue 87cefa \
lightslategray 778899 lightslategrey 778899 lightsteelblue b0c4de lightyellow ffffe0 lime 00ff00 limegreen 32cd32 \
linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa mediumblue 0000cd mediumorchid ba55d3 \
mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee mediumspringgreen 00fa9a mediumturquoise 48d1cc \
mediumvioletred c71585 midnightblue 191970 mintcream f5fffa mistyrose ffe4e1 moccasin ffe4b5 navajowhite ffdead \
navy 000080 oldlace fdf5e6 olive 808000 olivedrab 6b8e23 orange ffa500 orangered ff4500 orchid da70d6 \
palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 \
peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 purple 800080 rebeccapurple 663399 red ff0000 \
rosybrown bc8f8f royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 sandybrown f4a460 seagreen 2e8b57 \
seashell fff5ee sienna a0522d silver c0c0c0 skyblue 87ceeb slateblue 6a5acd slategray 708090 slategrey 708090 \
snow fffafa springgreen 00ff7f steelblue 4682b4 tan d2b48c teal 008080 thistle d8bfd8 tomato ff6347 \
turquoise 40e0d0 violet ee82ee wheat f5deb3 white ffffff whitesmoke f5f5f5 yellow ffff00 yellowgreen 9acd32";

fn named(name: &str) -> Option<u32> {
    let mut words = NAMED_COLORS.split_ascii_whitespace();
    while let (Some(key), Some(value)) = (words.next(), words.next()) {
        if key == name {
            return u32::from_str_radix(value, 16).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_parse_in_every_supported_notation() {
        let white = Color::WHITE;
        assert!(Color::parse("hsl(0, 0%, 100%)").unwrap().near(&white));
        assert!(Color::parse("rgb(100%, 100%, 100%)").unwrap().near(&white));
        assert!(Color::parse("rgb(254.6 255 255)").unwrap().near(&white));
        assert!(Color::parse("#0000").unwrap().is_transparent());
        assert!(Color::parse("ghostwhite").unwrap().near(&white));
        assert!(!Color::parse("#999").unwrap().near(&white));
    }

    #[test]
    fn hiding_declarations_survive_comments_and_escapes() {
        for block in [
            "disp/**/lay:none",
            "display:/* c */none",
            "\\64 isplay:none",
            "dis\\play:no\\ne",
        ] {
            let style: Computed = parse_declarations(block)
                .into_iter()
                .map(|d| (d.property, d.value))
                .collect();
            assert_eq!(
                Some(HidingTechnique::NotDisplayed),
                hiding(&style),
                "{block}"
            );
        }
    }
}
