//! svelte 5.60's hint at a missing `lang="ts"`.
//!
//! When a component that doesn't say it's TypeScript fails to parse with
//! `js_parse_error` or `expected_token`, the compiler parses it once more
//! as TypeScript. If the whole component then parses (and it isn't only a
//! Flow-style cast, which isn't TypeScript), the original error is thrown
//! as `js_parse_error` with ` (did you forget to add \`lang="ts"\`?)`
//! after its first line. Without TypeScript the compiler no longer reads a
//! `: Type` after an `{#each}` context or a snippet parameter at all.
//! Each case is what svelte 5.60.2's `compile()` throws: code, first line
//! of the message, start, end.

use std::path::Path;
use svn_lint::CompatFeatures;

fn first_error(src: &str) -> Option<(String, String, u32, u32)> {
    svn_lint::lint_file(src, Path::new("T.svelte"), None, CompatFeatures::MODERN)
        .into_iter()
        .find(|w| w.is_error)
        .map(|w| {
            (
                w.code.as_str().to_string(),
                w.message.split('\n').next().unwrap_or_default().to_string(),
                w.range.start,
                w.range.end,
            )
        })
}

const HINTED: &str = "Unexpected token (did you forget to add `lang=\"ts\"`?)";

#[test]
fn lint_reports_what_the_compiler_reports() {
    let cases: &[(&str, &str, &str, u32)] = &[
        (
            "<script>let x: number = 1;</script>{x}",
            "js_parse_error",
            HINTED,
            13,
        ),
        (
            "<script>let x = 1;</script>{x as number}",
            "js_parse_error",
            HINTED,
            30,
        ),
        (
            "<script>let items = [1];</script>{#each items as item: number}{item}{/each}",
            "js_parse_error",
            HINTED,
            53,
        ),
        (
            "{#snippet s(a: string)}{a}{/snippet}",
            "js_parse_error",
            HINTED,
            13,
        ),
        (
            "<script>let x = 1;</script>{x: number}",
            "expected_token",
            "Expected token }",
            29,
        ),
        (
            "<script>let y = 1; let x = (y: number);</script>{x}",
            "js_parse_error",
            "Unexpected token",
            29,
        ),
        (
            "<script>let x: number = 1;</script>{x}{#if}",
            "js_parse_error",
            "Unexpected token",
            13,
        ),
        (
            "<script module>export const a: number = 1;</script>",
            "js_parse_error",
            HINTED,
            29,
        ),
        (
            "<script>function f(){} </script>{f<string>()}",
            "js_parse_error",
            HINTED,
            43,
        ),
        ("{const n: number = 1}{n}", "js_parse_error", HINTED, 8),
        (
            "<script>let = ;</script>",
            "js_parse_error",
            "The keyword 'let' is reserved",
            8,
        ),
        (
            "<script>let x = 1;</script>{(x: number)}",
            "js_parse_error",
            "Unexpected token",
            30,
        ),
        (
            "<script>let x = 1;</script><p title={(x: number)}>a</p>",
            "js_parse_error",
            "Unexpected token",
            39,
        ),
    ];
    let mut failures = Vec::new();
    for &(src, code, message, at) in cases {
        let got = first_error(src);
        let want = Some((code.to_string(), message.to_string(), at, at));
        if got != want {
            failures.push(format!("{src:?}\n  got:  {got:?}\n  want: {want:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Errors JavaScript raises but TypeScript leaves to a later pass: the
/// component then parses as TypeScript without any TypeScript in it,
/// and the compiler throws the error unchanged.
#[test]
fn no_hint_without_typescript_syntax() {
    let cases: &[(&str, &str, u32)] = &[
        (
            "<script>export default 1; export default 2;</script>",
            "Duplicate export 'default'",
            33,
        ),
        (
            "<script>export const a = 1; export { a };</script>",
            "Duplicate export 'a'",
            37,
        ),
    ];
    let mut failures = Vec::new();
    for &(src, message, at) in cases {
        let got = first_error(src);
        let want = Some(("js_parse_error".to_string(), message.to_string(), at, at));
        if got != want {
            failures.push(format!("{src:?}\n  got:  {got:?}\n  want: {want:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
