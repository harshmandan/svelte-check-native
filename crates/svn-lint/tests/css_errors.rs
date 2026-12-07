//! The compile errors reading and analysing the `<style>` raises, where
//! they stand among the component's other errors, and what svelte-check
//! shows of them.
//!
//! The compiler reads the stylesheet where the `<style>` stands in the
//! template, so a template parse error before it comes first and one
//! after it never comes. The analysis errors come after the template
//! is analysed, so they replace its warnings.

use std::path::Path;
use svn_lint::{CompatFeatures, LintOptions};

fn lint(source: &str, options: LintOptions) -> Vec<(String, String, (u32, u32))> {
    svn_lint::lint_file_with_options(
        source,
        Path::new("T.svelte"),
        options,
        CompatFeatures::MODERN,
    )
    .into_iter()
    .map(|w| {
        (
            w.code.as_str().to_string(),
            w.message,
            (w.start_line, w.start_column),
        )
    })
    .collect()
}

fn codes(source: &str, options: LintOptions) -> Vec<String> {
    lint(source, options).into_iter().map(|w| w.0).collect()
}

#[test]
fn style_errors_come_where_the_style_is_read() {
    // `<svelte:options>` is checked once the whole component is read.
    assert_eq!(
        codes(
            "<svelte:options runes={5} />\n<style>a{color:}</style>",
            LintOptions::default()
        ),
        ["css_empty_declaration"]
    );
    // An analysis error replaces the template's warnings.
    assert_eq!(
        codes(
            "<img src=\"a\"><style>.x :global(.a, .b) {}</style>",
            LintOptions::default()
        ),
        ["css_global_invalid_selector"]
    );
}

#[test]
fn a_rule_runs_on_past_the_close_tag() {
    // Reading ahead to the `{` of the template's expression, the
    // declaration looks like a nested rule, whose `color:` pseudo-class
    // has no name.
    let found = lint(
        "<style>a { color: red </style>\n<p>{x}</p>",
        LintOptions::default(),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "css_expected_identifier");
    assert_eq!(found[0].2, (1, 17));
}

#[test]
fn expected_errors_are_hidden_for_components_naming_a_language() {
    let source = "<script lang=\"ts\">let a = 1;</script><img src={a}><style>.1a{}</style>";
    // No preprocessor: the language server takes the syntax for another
    // preprocessor's and shows nothing, and the compile still threw.
    assert!(lint(source, LintOptions::default()).is_empty());
    // With one, the error shows, with the hint for styles.
    let found = lint(
        source,
        LintOptions {
            preprocess_configured: true,
            ..LintOptions::default()
        },
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "css_expected_identifier");
    assert!(
        found[0]
            .1
            .contains("did you add `lang=\"scss\"`/`lang=\"less\"` to your `style` tag?")
    );
}

#[test]
fn preprocessed_styles_are_not_read() {
    let source = "<style lang=\"scss\">a { b: }</style>";
    assert!(
        codes(
            source,
            LintOptions {
                preprocess_configured: true,
                ..LintOptions::default()
            }
        )
        .is_empty()
    );
    // Without a preprocessor the compiler reads it as CSS.
    assert_eq!(
        codes(source, LintOptions::default()),
        ["css_empty_declaration"]
    );
}

#[test]
fn a_second_style_is_read_then_refused() {
    let found = lint(
        "<p>a</p><style>p{}</style>\n<style>a{}</style>",
        LintOptions::default(),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "style_duplicate");
    assert_eq!(found[0].2, (2, 0));
    // An error reading the second stylesheet comes first.
    assert_eq!(
        codes(
            "<style>a{}</style>\n<style>.1x{}</style>",
            LintOptions::default()
        ),
        ["css_expected_identifier"]
    );
    // A template error before the tags comes before both.
    assert_eq!(
        codes(
            "<p>{#if}</p><style>a{}</style><style>b{}</style>",
            LintOptions::default()
        ),
        ["expected_whitespace"]
    );
}

#[test]
fn review_cases_match_the_compiler() {
    let unused = |src: &str| -> Vec<String> {
        lint(src, LintOptions::default())
            .into_iter()
            .filter(|w| w.0 == "css_unused_selector")
            .map(|w| w.1.lines().next().unwrap_or("").to_string())
            .collect()
    };
    // The parser takes `this` out of `<svelte:element>`'s attributes.
    assert_eq!(
        unused("<svelte:element this={x}></svelte:element><style>[this] {}</style>"),
        ["Unused CSS selector \"[this]\""]
    );
    // `*|span` is a type selector for `span`.
    assert_eq!(
        unused("<div></div><style>*|span {}</style>"),
        ["Unused CSS selector \"*|span\""]
    );
    // The tag's attributes are read before its stylesheet.
    assert_eq!(
        codes(
            "<div></div>\n<style foo=\"a\" foo=\"b\">.1a{}</style>",
            LintOptions::default()
        ),
        ["attribute_duplicate"]
    );
    // A self-closing `<style />` lacks its `>`.
    let found = lint("<div></div>\n<style />", LintOptions::default());
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].0.as_str(), found[0].2),
        ("expected_token", (2, 7))
    );
}

#[test]
fn other_script_languages_show_only_accessibility_warnings() {
    let source = "<script lang=\"js\"></script><img src=\"a\"><style>.b {}</style>";
    // svelte-check without a preprocessor: only `a11y_*` warnings.
    assert_eq!(
        codes(source, LintOptions::default()),
        ["a11y_missing_attribute"]
    );
    // With one, everything shows.
    let configured = LintOptions {
        preprocess_configured: true,
        ..LintOptions::default()
    };
    assert_eq!(
        codes(source, configured),
        ["a11y_missing_attribute", "css_unused_selector"]
    );
    // TypeScript is not another language.
    assert_eq!(
        codes(
            "<script lang=\"ts\"></script><img src=\"a\"><style>.b {}</style>",
            LintOptions::default()
        ),
        ["a11y_missing_attribute", "css_unused_selector"]
    );
}

#[test]
fn the_style_ends_where_the_compiler_reads_it_to() {
    // Unclosed: read to the end of the component.
    let found = lint(
        "<div></div>\n<style>\ndiv { color: red }\n",
        LintOptions::default(),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].0.as_str(), found[0].2),
        ("expected_token", (3, 18))
    );
    assert_eq!(
        codes("<div></div>\n<style>\n.1a {}\n", LintOptions::default()),
        ["css_expected_identifier"]
    );
    // A `</style>` in a comment or a string doesn't end it.
    for css in ["/* </style> */", ".a::after { content: \"</style>\" }"] {
        let found = lint(
            &format!(
                "<p class=\"a\">x</p>\n<style>\n{css}\n.a {{ color: red }}\n.b {{ color: blue }}\n</style>\n"
            ),
            LintOptions::default(),
        );
        let found: Vec<_> = found.iter().map(|w| (w.0.as_str(), w.2)).collect();
        assert_eq!(found, [("css_unused_selector", (5, 0))], "{css}");
    }
}
