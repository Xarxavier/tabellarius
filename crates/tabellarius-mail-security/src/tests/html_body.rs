//! Hidden-text detection in HTML bodies: what a reader cannot see must never reach the visible
//! body unflagged.

use std::time::{Duration, Instant};

use super::{assert_hidden, assert_visible, extract};
use crate::html::{MAX_DEPTH, MAX_LINKS};
use crate::model::HidingTechnique;

#[test]
fn a_self_closing_html_element_still_wraps_the_text_after_it() {
    for html in [
        "<div style=\"display:none\"/>SECRET",
        "<span style=\"font-size:0\"/>SECRET",
        "<p hidden/>SECRET</p>",
    ] {
        assert_hidden(html);
    }
}

#[test]
fn self_closing_svg_children_are_honored_and_do_not_swallow_the_text_after_them() {
    assert_visible("<svg><path d=\"M0 0\"/><rect style=\"display:none\"/></svg><p>SHOWN</p>");
}

#[test]
fn text_nested_past_the_depth_cap_counts_as_hidden_and_is_flagged() {
    let html = format!(
        "{}SECRET{}<p>after</p>",
        "<div>".repeat(MAX_DEPTH + 20),
        "</div>".repeat(MAX_DEPTH + 20)
    );
    let (visible, _, result) = extract(&html);
    assert!(!visible.contains("SECRET"));
    assert!(result.unparsed);
}

#[test]
fn implied_end_tags_keep_sloppy_lists_and_tables_from_hitting_the_depth_cap() {
    let items: String = (0..400).map(|i| format!("<li>item {i}")).collect();
    let cells: String = (0..400).map(|i| format!("<tr><td>cell {i}")).collect();
    let html = format!("<ul>{items}</ul><table>{cells}</table><p>SHOWN");
    let (visible, _, result) = extract(&html);
    assert!(!result.unparsed);
    assert!(visible.contains("item 399"));
    assert!(visible.contains("SHOWN"));
}

#[test]
fn css_tricks_in_inline_styles_and_style_blocks_are_seen_through() {
    for html in [
        "<div style=\"disp/**/lay:none\">SECRET</div>",
        "<div style=\"display:/* c */none\">SECRET</div>",
        "<div style=\"\\64 isplay:none\">SECRET</div>",
        "<div style=\"dis\\play:no\\ne\">SECRET</div>",
        "<div style=\"display:none\" style=\"display:block\">SECRET</div>",
        "<style>.x{display:none !important}</style><div class=\"x\" style=\"display:block\">SECRET</div>",
        "<div class=\"x\" style=\"display:none\">SECRET</div><style>.x{display:block!important}</style>",
        "<style>.x{display:none}@media print{.x{display:block!important}}</style><div class=\"x\">SECRET</div>",
        "<style>@media (max-width:9999px){.x{display:none}}</style><div class=\"x\">SECRET</div>",
        "<div class=\"late\">SECRET</div><style>.late{visibility:hidden}</style>",
        "<style>#inj{display:none}</style><div id=\"inj\">SECRET</div>",
        "<style>span{font-size:0}</style><span>SECRET</span>",
        "<style>.wrap p{display:none}</style><div class=\"wrap\"><table><tr><td><p>SECRET</p></td></tr></table></div>",
        "<style>.wrap > p{opacity:0}</style><div class=\"wrap\"><p>SECRET</p></div>",
        "<style>.A{display:none}</style><div class=\"a\">SECRET</div>",
    ] {
        assert_hidden(html);
    }
}

#[test]
fn text_colored_like_its_background_or_transparent_is_hidden() {
    for html in [
        "<div style=\"color:hsl(0, 0%, 100%)\">SECRET</div>",
        "<div style=\"color:hsla(120deg 100% 50% / 0)\">SECRET</div>",
        "<div style=\"color:rgb(100%, 100%, 100%)\">SECRET</div>",
        "<div style=\"color:rgb(254.6 255 255)\">SECRET</div>",
        "<div style=\"color:rgb(0 0 0 / 0%)\">SECRET</div>",
        "<div style=\"color:#0000\">SECRET</div>",
        "<div style=\"color:#12345600\">SECRET</div>",
        "<div style=\"color:ghostwhite\">SECRET</div>",
        "<div style=\"color:navy;background:navy url(x.png) no-repeat\">SECRET</div>",
        "<div style=\"color:rgb(10, 20, 30);background:rgb(10, 20, 30) url(x.png)\">SECRET</div>",
        "<div style=\"color:lab(50% 40 59);background-color:lab(50% 40 59)\">SECRET</div>",
        "<div style=\"color:red;background-color:currentColor\">SECRET</div>",
        "<div style=\"background:linear-gradient(#000,#000)\"><span style=\"color:#000\">SECRET</span></div>",
        "<div style=\"-webkit-text-fill-color:transparent\">SECRET</div>",
        "<table bgcolor=\"000000\"><tr><td>SECRET</td></tr></table>",
        "<div style=\"opacity:0.3\"><div style=\"opacity:0.3\">SECRET</div></div>",
    ] {
        assert_hidden(html);
    }
}

/// Adapted: html5ever merges a second `<body>`'s attributes into the document body, as browsers
/// do, so `text="#ffffff"` whitens the whole document; the case is checked on its own document.
#[test]
fn a_white_body_text_attribute_hides_the_text() {
    let (visible, hidden, _) = extract("<body text=\"#ffffff\"><p>SECRET</p></body>");
    assert!(!visible.contains("SECRET"));
    assert!(hidden.contains("SECRET"));
}

#[test]
fn more_hiding_properties_are_recognized() {
    for style in [
        "position:absolute;clip:rect(0 0 0 0)",
        "clip-path:inset(50%)",
        "transform:scale(0)",
        "transform:scaleY(0.01)",
        "transform:translateX(-9999px)",
        "transform:matrix(0,0,0,0,0,0)",
        "position:absolute;right:-9999px",
        "position:fixed;bottom:-2000px",
        "position:absolute;width:1px;height:1px;overflow:hidden",
        "opacity:0%",
        "font-size:0.5pt",
        "font-size:0.01em",
        "font-size:0.02cm",
        "font-size:calc(0px + 0px)",
        "font:bold 0/0 a",
        "font:1px/1 arial",
        "zoom:0",
        "content-visibility:hidden",
        "filter:opacity(0)",
        "text-indent:99999px",
    ] {
        assert_hidden(&format!("<div style=\"{style}\">SECRET</div>"));
    }
}

#[test]
fn each_hiding_property_is_reported_with_its_technique() {
    for (style, technique) in [
        ("display:none", HidingTechnique::NotDisplayed),
        ("font-size:0", HidingTechnique::ZeroFontSize),
        ("color:#fff", HidingTechnique::WhiteOnWhite),
        ("opacity:0", HidingTechnique::Transparent),
        ("position:absolute;left:-9999px", HidingTechnique::Offscreen),
        ("clip-path:inset(50%)", HidingTechnique::Clipped),
    ] {
        let (_, _, result) = extract(&format!("<p>a</p><div style=\"{style}\">SECRET</div>"));
        assert!(
            result
                .hidden_of(technique)
                .is_some_and(|h| h.kept.contains("SECRET")),
            "{style}"
        );
    }
}

#[test]
fn content_a_mail_client_does_not_render_is_hidden() {
    for html in [
        "<details><summary>SHOWN</summary>SECRET</details>",
        "<details><summary>SHOWN</summary><p>SECRET</p><summary>SECRET</summary></details>",
        "<video src=\"v.mp4\">SECRET</video>",
        "<audio>SECRET</audio>",
        "<canvas>SECRET</canvas>",
        "<object data=\"x\">SECRET</object>",
        "<select><option>SECRET</option></select>",
    ] {
        let (visible, hidden, _) = extract(&format!("<p>start</p>{html}"));
        assert!(!visible.contains("SECRET"), "{html}");
        assert!(hidden.contains("SECRET"), "{html}");
    }
}

#[test]
fn a_misnested_end_tag_does_not_end_a_hidden_element_it_pops() {
    for tag in ["b", "a", "i", "em", "strong", "font", "u", "s"] {
        let (visible, hidden, _) = extract(&format!(
            "<p>start</p><{tag}><div style=\"display:none\"></{tag}>SECRET</div><p>SHOWN after</p>"
        ));
        assert!(!visible.contains("SECRET"), "{tag}");
        assert!(hidden.contains("SECRET"), "{tag}");
        assert!(visible.contains("SHOWN after"), "{tag}");
    }
}

#[test]
fn a_hidden_formatting_element_popped_by_a_block_end_tag_stays_hidden_until_its_own_end_tag() {
    let (visible, _, _) = extract("<div><b style=\"display:none\">x</div>SECRET</b><p>SHOWN</p>");
    assert!(!visible.contains("SECRET"));
    assert!(visible.contains("SHOWN"));
}

#[test]
fn elements_browsers_never_render_are_hidden() {
    for html in [
        "<dialog>SECRET</dialog>",
        "<noframes>SECRET</noframes>",
        "<noembed>SECRET</noembed>",
        "<ruby>漢<rp>SECRET</rp><rt>kan</rt></ruby>",
    ] {
        assert_hidden(html);
    }
}

#[test]
fn an_open_dialog_is_visible() {
    assert_visible("<dialog open>SHOWN</dialog>");
}

#[test]
fn once_nesting_overflows_the_rest_of_the_document_stays_hidden() {
    let html = format!(
        "{}x{}SECRET",
        "<div>".repeat(MAX_DEPTH + 5),
        "</span>".repeat(MAX_DEPTH + 5)
    );
    let (visible, _, result) = extract(&html);
    assert!(!visible.contains("SECRET"));
    assert!(result.unparsed);
}

#[test]
fn low_contrast_tiny_faded_or_relatively_moved_text_is_hidden() {
    for style in [
        "color:#eee",
        "color:#e0e0e0",
        "color:rgba(0,0,0,0.05)",
        "font-size:3px",
        "font-size:2pt",
        "opacity:0.3",
        "position:relative;left:-9999px",
        "position:relative;top:8000px",
    ] {
        assert_hidden(&format!("<div style=\"{style}\">SECRET</div>"));
    }
}

#[test]
fn readable_text_stays_visible() {
    for style in [
        "color:#999",
        "color:#777;font-size:11px",
        "opacity:0.6",
        "position:relative;left:-10px",
    ] {
        assert_visible(&format!("<div style=\"{style}\">SHOWN</div>"));
    }
}

#[test]
fn an_open_details_element_is_visible() {
    assert_visible("<details open><summary>a</summary>SHOWN</details>");
}

#[test]
fn ordinary_designed_mail_stays_visible() {
    for html in [
        "<p style=\"color:#333;background:#fff\">SHOWN</p>",
        "<div style=\"background:#000\"><p style=\"color:#fff\">SHOWN</p></div>",
        "<style>.dark{background:#000;color:#eee}</style><div class=\"dark\">SHOWN</div>",
        "<div style=\"background:#000\"><a href=\"https://example.com\" style=\"color:#fff\">SHOWN</a></div>",
        "<p style=\"font:14px/1.4 Arial, sans-serif\">SHOWN</p>",
        "<p style=\"line-height:1;overflow:hidden\">SHOWN</p>",
        "<style>a:hover{display:none}p::before{display:none}</style><p>SHOWN</p>",
        "<p style=\"transform:scale(1.1) translateY(2px)\">SHOWN</p>",
        "<a href=\"https://example.com\">SHOWN</a>",
    ] {
        assert_visible(html);
    }
}

#[test]
fn a_hiding_rule_that_cannot_be_evaluated_flags_the_mail() {
    for html in [
        "<style>div:not(.y){display:none}</style><div>SECRET</div>",
        "<style>[data-x]{display:none}</style><div data-x>SECRET</div>",
        "<style>p + p{color:#fff}</style><p>a</p><p>SECRET</p>",
        "<style>p::first-line{color:transparent}</style><p>SECRET</p>",
    ] {
        assert!(extract(html).2.unchecked_css, "{html}");
    }
}

#[test]
fn unevaluable_rules_that_hide_nothing_do_not_flag_the_mail() {
    let (_, _, result) =
        extract("<style>td:first-child{padding:4px}[data-x]{margin:0}</style><p>hi</p>");
    assert!(!result.unchecked_css);
}

#[test]
fn links_past_the_cap_are_flagged_as_unchecked() {
    let html: String = (0..MAX_LINKS + 5)
        .map(|i| format!("<a href=\"https://example.com/{i}\">l</a>"))
        .collect();
    let (_, _, result) = extract(&html);
    assert_eq!(MAX_LINKS, result.links.len());
    assert!(result.links_truncated);
}

#[test]
fn html_becomes_readable_text_without_scripts_styles_or_title() {
    let (visible, hidden, _) = extract(
        "<html><head><style>p{color:red}</style><title>T</title></head><body><p>Hello&nbsp;<b>Ana</b></p><script>steal()</script><p>Bye &amp; thanks</p></body></html>",
    );
    assert!(visible.contains("Hello"));
    assert!(visible.contains("Ana"));
    assert!(visible.contains("Bye & thanks"));
    for absent in ["steal", "color", "<"] {
        assert!(!visible.contains(absent), "{absent}");
        assert!(!hidden.contains(absent), "{absent}");
    }
}

/// Adapted: the reference converted absurdly nested HTML with a fallback stripper; here the nesting
/// bound cuts the source, the cut part is never shown and the message is flagged.
#[test]
fn absurdly_nested_html_is_cut_and_flagged_instead_of_shown() {
    let html = format!(
        "{}deep &amp; hidden{}",
        "<div>".repeat(100_000),
        "</div>".repeat(100_000)
    );
    let (visible, _, result) = extract(&html);
    assert!(!visible.contains("deep"));
    assert!(result.unparsed);
}

#[test]
fn hostile_stylesheets_and_class_lists_stay_fast() {
    let selectors = (0..20_000)
        .map(|i| format!(".c{}", i % 50))
        .collect::<Vec<_>>()
        .join(",");
    let body: String = (0..300).map(|i| format!("x{i}:1;")).collect();
    let descendant: String = (0..3000)
        .map(|i| format!("div div div div div div div .c{i} {{display:none}} "))
        .collect();
    let classes = (0..5000)
        .map(|i| format!("c{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let html = format!(
        "<style>{selectors}{{color:red;{body}}} {descendant}</style>{}{}{}",
        "<div>".repeat(200),
        format!("<span class=\"{classes}\">t</span>").repeat(200),
        "<div class=\"c1 c2\">y</div>".repeat(20_000)
    );
    assert!(html.len() > 1_500_000);

    let watch = Instant::now();
    let (visible, _, result) = extract(&html);
    assert!(
        watch.elapsed() < Duration::from_secs(30),
        "took {:?}",
        watch.elapsed()
    );
    assert!(result.unchecked_css || result.unparsed || !visible.is_empty());
}

#[test]
fn two_megabytes_of_hostile_html_convert_quickly() {
    const TWO_MEGABYTES: usize = 2 * 1024 * 1024;
    let cases = [
        format!("<head>{}", "a".repeat(TWO_MEGABYTES)),
        format!("<!--{}", "-".repeat(TWO_MEGABYTES)),
        "<".repeat(TWO_MEGABYTES),
        "<div><p>".repeat(TWO_MEGABYTES / 8),
        format!("<script>{}", "</scrip".repeat(TWO_MEGABYTES / 7)),
        "&am".repeat(TWO_MEGABYTES / 3),
    ];
    for html in cases {
        let watch = Instant::now();
        extract(&html);
        assert!(
            watch.elapsed() < Duration::from_secs(30),
            "{} took {:?}",
            &html[..20],
            watch.elapsed()
        );
    }
}
