//! svelte 5.60.2's custom renderers, and the compile errors that came
//! with that release.
//!
//! A component renders with a custom renderer when its
//! `<svelte:options customRenderer>` names a module, or when it has none
//! and the `experimental.customRenderer` compiler option does. The
//! compiler then skips the checks that only make sense for the DOM
//! (accessibility, HTML nesting, `is`, React-style attribute names,
//! self-closing tags, `<textarea>` content) and rejects what needs a
//! DOM. Each case lists everything svelte 5.60.2's `compile()` reports
//! for the component with that option: the one error it throws, or its
//! warnings, as `(code, start, end, is_error)`.

use std::path::Path;
use std::sync::Arc;
use svn_lint::{CompatFeatures, LintOptions, OptionValue, check_compile_options};

enum Config {
    None,
    Value(OptionValue),
}

type Reported = (&'static str, u32, u32, bool);

fn report(src: &str, config: Config) -> Vec<(String, u32, u32, bool)> {
    let user = match config {
        Config::None => Vec::new(),
        Config::Value(value) => vec![(
            "experimental".to_string(),
            OptionValue::Object(vec![("customRenderer".to_string(), value)]),
        )],
    };
    let options = LintOptions {
        compile_options: Some(Arc::new(check_compile_options(&user))),
        ..LintOptions::default()
    };
    let warnings = svn_lint::lint_file_with_options(
        src,
        Path::new("T.svelte"),
        options,
        CompatFeatures::MODERN,
    );
    match warnings.iter().find(|w| w.is_error) {
        Some(error) => vec![(
            error.code.as_str().to_string(),
            error.range.start,
            error.range.end,
            true,
        )],
        None => warnings
            .iter()
            .map(|w| {
                (
                    w.code.as_str().to_string(),
                    w.range.start,
                    w.range.end,
                    false,
                )
            })
            .collect(),
    }
}

#[test]
fn lint_reports_what_the_compiler_reports() {
    let cases: Vec<(&str, Config, &str, Vec<Reported>)> = vec![
        (
            "off_module",
            Config::None,
            "<svelte:options customRenderer=\"r\" />\n<p>x</p>",
            vec![("svelte_options_customrenderer_disabled", 16, 34, true)],
        ),
        (
            "off_null",
            Config::None,
            "<svelte:options customRenderer={null} />\n<p>x</p>",
            vec![("svelte_options_customrenderer_disabled", 16, 37, true)],
        ),
        (
            "bare",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:options customRenderer />\n<p>x</p>",
            vec![("svelte_options_invalid_attribute_value", 16, 30, true)],
        ),
        (
            "dom_checks",
            Config::Value(OptionValue::Bool(true)),
            "<div is=\"x\" className=\"b\" onclick={() => {}}></div><span/><textarea value=\"v\">t</textarea>",
            vec![("textarea_invalid_content", 58, 90, true)],
        ),
        (
            "module_checks",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<div is=\"x\" className=\"b\" onclick={() => {}}></div><span/><textarea value=\"v\">t</textarea>",
            vec![],
        ),
        (
            "module_nesting",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<table>text</table><table><div>x</div></table>",
            vec![],
        ),
        (
            "dom_nesting",
            Config::Value(OptionValue::Bool(true)),
            "<table>text</table>",
            vec![("node_invalid_placement", 7, 11, true)],
        ),
        (
            "dom_element_nesting",
            Config::Value(OptionValue::Bool(true)),
            "<table><div>x</div></table>",
            vec![("node_invalid_placement", 7, 19, true)],
        ),
        (
            "module_html",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "{@html \"x\"}",
            vec![("incompatible_with_custom_renderer", 0, 11, true)],
        ),
        (
            "module_bind",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<script>let v = $state(1);</script><input bind:value={v} />",
            vec![("incompatible_with_custom_renderer", 42, 56, true)],
        ),
        (
            "module_bind_this",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<script>let v = $state();</script><div bind:this={v}></div>",
            vec![],
        ),
        (
            "module_on",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<div on:click={() => {}}></div>",
            vec![("incompatible_with_custom_renderer", 5, 24, true)],
        ),
        (
            "module_transition",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<script>import { fade } from \"svelte/transition\";</script><div transition:fade></div>",
            vec![("incompatible_with_custom_renderer", 63, 78, true)],
        ),
        (
            "module_in",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<script>import { fade } from \"svelte/transition\";</script><div in:fade></div>",
            vec![("incompatible_with_custom_renderer", 63, 70, true)],
        ),
        (
            "module_out",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<script>import { fade } from \"svelte/transition\";</script><div out:fade></div>",
            vec![("incompatible_with_custom_renderer", 63, 71, true)],
        ),
        (
            "module_css",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:options css=\"injected\" />\n<p>x</p>",
            vec![("incompatible_with_custom_renderer", 16, 30, true)],
        ),
        (
            "module_head",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:head><title>x</title></svelte:head>",
            vec![("incompatible_with_custom_renderer", 0, 43, true)],
        ),
        (
            "module_window",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:window />",
            vec![("incompatible_with_custom_renderer", 0, 17, true)],
        ),
        (
            "module_document",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:document />",
            vec![("incompatible_with_custom_renderer", 0, 19, true)],
        ),
        (
            "module_body",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:body />",
            vec![("incompatible_with_custom_renderer", 0, 15, true)],
        ),
        (
            "module_optout",
            Config::Value(OptionValue::Str("renderer-pkg".to_string())),
            "<svelte:options customRenderer={null} />\n<div is=\"x\"></div>",
            vec![("attribute_avoid_is", 46, 52, false)],
        ),
        (
            "dom_optin",
            Config::Value(OptionValue::Bool(true)),
            "<svelte:options customRenderer=\"r\" />\n<div is=\"x\"></div>",
            vec![],
        ),
        (
            "fn_optin",
            Config::Value(OptionValue::Function),
            "<svelte:options customRenderer=\"r\" />\n<div is=\"x\"></div>",
            vec![],
        ),
        (
            "fn_nothing",
            Config::Value(OptionValue::Function),
            "<div is=\"x\"></div>",
            vec![("attribute_avoid_is", 5, 11, false)],
        ),
        (
            "transition_modifier",
            Config::None,
            "<script>import { fade } from \"svelte/transition\";</script><div transition:fade|foo></div>",
            vec![("transition_invalid_modifier", 63, 82, true)],
        ),
        (
            "inspect_bad",
            Config::None,
            "<script>let a = $state(0); const b = $inspect(a);</script>{b}",
            vec![("inspect_invalid_placement", 37, 48, true)],
        ),
        (
            "inspect_ok",
            Config::None,
            "<script>let a = $state(0); $inspect(a); $inspect(a).with(console.log);</script>{$inspect(a)}",
            vec![],
        ),
        (
            "inspect_attr",
            Config::None,
            "<script>let a = $state(0);</script><p title={$inspect(a)}>x</p>",
            vec![("inspect_invalid_placement", 45, 56, true)],
        ),
        (
            "inspect_in_table",
            Config::None,
            "<script>let a = $state(0);</script><table>{$inspect(a)}</table>",
            vec![],
        ),
        (
            "expr_in_table",
            Config::None,
            "<script>let a = $state(0);</script><table>{a}</table>",
            vec![("node_invalid_placement", 42, 45, true)],
        ),
        (
            "render_call",
            Config::None,
            "{#snippet s()}x{/snippet}{@render s.call(null)}",
            vec![],
        ),
        (
            "cfg_relative",
            Config::Value(OptionValue::Str("./r".to_string())),
            "<p>x</p>",
            vec![("options_invalid_value", 0, 0, true)],
        ),
        (
            "cfg_false",
            Config::Value(OptionValue::Bool(false)),
            "<p>x</p>",
            vec![("options_invalid_value", 0, 0, true)],
        ),
    ];
    let mut failures = Vec::new();
    for (name, config, src, expected) in cases {
        let got = report(src, config);
        let want: Vec<(String, u32, u32, bool)> = expected
            .iter()
            .map(|&(code, start, end, error)| (code.to_string(), start, end, error))
            .collect();
        if got != want {
            failures.push(format!(
                "{name}: {src:?}\n  got:  {got:?}\n  want: {want:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
