//! The compiler parses every JavaScript comment it meets into one list
//! (`parser.root.comments`): comments in template expressions, in start
//! tags and in `<script>` bodies, in source order. A `<script>` is
//! parsed with only the comments from its own start on, so a
//! `svelte-ignore` written in the template, a start tag or the other
//! script before it silences nothing in it. An HTML comment right
//! before the `<script>` tag is attached to the script by another path
//! and still does. Each case here was measured against svelte 5.60.2.

use std::path::Path;
use svn_lint::{CompatFeatures, Warning};

fn lint(source: &str) -> Vec<Warning> {
    svn_lint::lint_file(
        source,
        Path::new("t.svelte"),
        Some(true),
        CompatFeatures::MODERN,
    )
}

fn codes(source: &str) -> Vec<&'static str> {
    lint(source).iter().map(|w| w.code.as_str()).collect()
}

const IGNORE: &str = "/* svelte-ignore state_referenced_locally */";
const SCRIPT: &str = "<script>let count = $state(0), b = count; count++;</script>";

fn warned_after(before: &str) {
    let src = format!("{before}\n{SCRIPT}");
    assert_eq!(codes(&src), ["state_referenced_locally"], "{src}");
}

#[test]
fn control_warns() {
    warned_after("{b}");
}

#[test]
fn an_html_comment_before_the_script_tag_silences_it() {
    let src = format!("<!-- svelte-ignore state_referenced_locally -->\n{SCRIPT}");
    assert!(codes(&src).is_empty(), "{src}: {:?}", codes(&src));
}

#[test]
fn a_comment_in_a_mustache_before_the_script() {
    warned_after(&format!("{{{IGNORE} b}}"));
    warned_after("{b // svelte-ignore state_referenced_locally\n}");
}

#[test]
fn a_comment_in_an_attribute_expression() {
    warned_after(&format!("<div title={{{IGNORE} b}}></div>"));
    warned_after(&format!("<div title=\"{{{IGNORE} b}}\"></div>"));
    warned_after(&format!("<input bind:value={{{IGNORE} count}}>"));
    warned_after(&format!("<div style:color={{{IGNORE} 'red'}}></div>"));
    warned_after(&format!("<div {{...{IGNORE} {{}}}}></div>"));
}

#[test]
fn a_comment_in_a_start_tag() {
    warned_after(&format!("<div {IGNORE}></div>"));
    warned_after("<div // svelte-ignore state_referenced_locally\n></div>");
}

#[test]
fn a_comment_in_a_block_or_tag() {
    warned_after(&format!("{{#if {IGNORE} b}}{{/if}}"));
    warned_after(&format!("{{#each [{IGNORE}] as q}}{{q}}{{/each}}"));
    warned_after(&format!("{{#each [] as q (q {IGNORE})}}{{q}}{{/each}}"));
    warned_after(&format!("{{#await {IGNORE} null}}{{/await}}"));
    warned_after(&format!("{{#key {IGNORE} 1}}{{/key}}"));
    warned_after(&format!("{{@html {IGNORE} 'a'}}"));
    warned_after(&format!("{{#snippet s({IGNORE} x)}}{{x}}{{/snippet}}"));
    warned_after(&format!(
        "{{#if true}}{{@const z = {IGNORE} 1}}{{z}}{{/if}}"
    ));
}

#[test]
fn a_comment_in_an_earlier_module_script() {
    warned_after(
        "<script module>// svelte-ignore state_referenced_locally\nexport const q = 1;</script>",
    );
    warned_after(
        "<script module>export const q = 1; // svelte-ignore state_referenced_locally\n</script>",
    );
}
