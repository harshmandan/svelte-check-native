//! Template input the Svelte compiler's `parse()` rejects outright,
//! beyond the structural errors our own parser reports.
//!
//! `svelte-check --tsgo` converts every component with `svelte2tsx`
//! in strict mode (`emitOnTemplateError: false`), which calls the
//! compiler's `parse()`. When that throws, svelte-check drops the file
//! from the run entirely: no overlay, no TypeScript diagnostics, no
//! compiler diagnostics, and the file does not count toward `<N> FILES`.
//! Two such rejections are detected here:
//!
//! - a template expression that is not valid JavaScript / TypeScript
//!   (`js_parse_error`, e.g. `{a +}`);
//! - the errors `crate::parse_errors` ports (duplicate attributes,
//!   misplaced `<svelte:*>` tags, invalid `<svelte:options>` values,
//!   malformed `{@…}` tags and block tags, …).

use oxc_allocator::Allocator;
use oxc_ast::ast::Expression;
use oxc_parser::Parser;
use oxc_span::SourceType;
use svn_analyze::template_scope::{TemplateScopeVisitor, walk_with_visitor};
use svn_core::Range;
use svn_parser::ast::{AttrValuePart, Attribute, DirectiveValue, Fragment};
use svn_parser::{Component, Element, ScriptLang, SvelteElement};

/// Attributes the compiler reserves on `<script>` (`read/script.js`).
const RESERVED_SCRIPT_ATTRIBUTES: [&str; 5] = ["server", "client", "worker", "test", "default"];

/// True when the compiler's `read_script` rejects an attribute of the
/// component's `<script>` tags: a reserved name, or a `module`
/// attribute given a value. (An unknown `context` value and a
/// duplicate script are parse errors our own parser reports.)
pub fn script_tag_rejected(doc: &svn_parser::Document<'_>) -> bool {
    [doc.module_script.as_ref(), doc.instance_script.as_ref()]
        .into_iter()
        .flatten()
        .any(|script| script_attribute_error(script).is_some())
}

/// The compiler error `read_script` raises for a script's attributes,
/// checked in attribute order.
fn script_attribute_error(
    script: &svn_parser::ScriptSection<'_>,
) -> Option<(crate::Code, String, Range)> {
    use crate::{Code, messages};
    script.attrs.iter().find_map(|attr| {
        if RESERVED_SCRIPT_ATTRIBUTES.contains(&attr.name.as_str()) {
            Some((
                Code::script_reserved_attribute,
                messages::script_reserved_attribute(&attr.name),
                attr.range,
            ))
        } else if attr.name == "module" && attr.value.is_some() {
            Some((
                Code::script_invalid_attribute_value,
                messages::script_invalid_attribute_value(&attr.name),
                attr.range,
            ))
        } else {
            None
        }
    })
}

/// The error the compiler throws reading the attributes of a top-level
/// `<script>` / `<style>` opening tag (`read_static_attribute`, stricter
/// than an element's reading), as the parser reports it: its code,
/// message and position.
pub(crate) fn section_tag_error(
    section_errors: &[svn_parser::ParseError],
) -> Option<(crate::Code, String, Range)> {
    section_errors.iter().find_map(|e| match e {
        svn_parser::ParseError::Compiler {
            code,
            message,
            range,
        } => Some((crate::Code::try_from_str(code)?, message.clone(), *range)),
        svn_parser::ParseError::UnexpectedEof { range } => Some((
            crate::Code::unexpected_eof,
            crate::messages::unexpected_eof(),
            *range,
        )),
        _ => None,
    })
}

/// The first error the compiler raises while reading the component's
/// top-level `<script>` tags: an attribute `read_script` rejects, an
/// invalid `context`, or a second instance / module script. The
/// compiler's `parse()` throws it, so svelte-check drops such a file
/// before any of this is reported; the lint pass still names it.
pub(crate) fn script_tag_error(
    doc: &svn_parser::Document<'_>,
    section_errors: &[svn_parser::ParseError],
) -> Option<(crate::Code, String, Range)> {
    use crate::{Code, messages};
    let attribute_errors = [doc.module_script.as_ref(), doc.instance_script.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(script_attribute_error);
    let section = section_errors.iter().filter_map(|e| match e {
        svn_parser::ParseError::UnknownScriptContext { range, .. } => Some((
            Code::script_invalid_context,
            messages::script_invalid_context(),
            *range,
        )),
        svn_parser::ParseError::DuplicateScript { range, .. } => Some((
            Code::script_duplicate,
            messages::script_duplicate(),
            Range::new(range.start, range.start),
        )),
        _ => None,
    });
    attribute_errors
        .chain(section)
        .min_by_key(|(_, _, range)| range.start)
}

/// Whether the compiler's `parse()` throws on the template's structure
/// (an element or block it rejects, such as `<svelte:element>` without
/// `this`) — the part of [`template_parse_rejected`] that tolerant
/// (`loose`) parsing doesn't recover from, unlike a malformed expression.
///
/// Running out of input (`unexpected_eof`) is recovered from too: the
/// loose reading keeps what it read up to the end. So is an expression
/// acorn can't read (`js_parse_error`): its text is kept as it stands.
pub fn template_structure_rejected(fragment: &Fragment, source: &str) -> bool {
    crate::parse_errors::first_template_parse_error(fragment, source).is_some_and(|finding| {
        !matches!(
            finding.code,
            crate::Code::unexpected_eof | crate::Code::js_parse_error
        )
    })
}

/// True when the compiler's `parse()` would throw on this template for
/// one of the reasons in the module doc.
pub fn template_parse_rejected(fragment: &Fragment, source: &str) -> bool {
    if crate::parse_errors::first_template_parse_error(fragment, source).is_some() {
        return true;
    }
    // The compiler reads every expression of the template in one
    // language: the one its scan for the first `<script lang=…>` finds,
    // whichever script that is.
    let lang = if svn_parser::tag_read::compiler_reads_typescript(source) {
        ScriptLang::Ts
    } else {
        ScriptLang::Js
    };
    let mut finder = InvalidExpressionFinder {
        source,
        lang,
        allocator: Allocator::default(),
        found: false,
    };
    walk_with_visitor(fragment, source, &mut finder);
    finder.found
}

struct InvalidExpressionFinder<'s> {
    source: &'s str,
    lang: ScriptLang,
    allocator: Allocator,
    found: bool,
}

impl InvalidExpressionFinder<'_> {
    fn check(&mut self, range: Range) {
        if self.found {
            return;
        }
        let Some(text) = self.source.get(range.start as usize..range.end as usize) else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        let source_type = SourceType::default()
            .with_module(true)
            .with_typescript(self.lang == ScriptLang::Ts);
        self.allocator.reset();
        let parsed: Result<Expression<'_>, _> =
            Parser::new(&self.allocator, text, source_type).parse_expression();
        if parsed.is_err() {
            self.found = true;
        }
    }

    fn check_attributes(&mut self, attributes: &[Attribute]) {
        for attr in attributes {
            match attr {
                // acorn's own reading decides everywhere else
                // (`first_template_parse_error`). A directive's value is
                // also written into the overlay as a target (`bind:`) or
                // a pattern (`let:`), where an expression only
                // acorn-typescript accepts, such as the bare type
                // parameters `<T>`, cannot stand; svelte2tsx writes
                // unparsable code for it there.
                Attribute::Plain(_)
                | Attribute::Expression(_)
                | Attribute::Spread(_)
                | Attribute::Attach(_) => {}
                Attribute::Directive(d) => match &d.value {
                    Some(DirectiveValue::Expression {
                        expression_range, ..
                    }) => self.check(*expression_range),
                    Some(DirectiveValue::Quoted(v)) => self.check_parts(&v.parts),
                    Some(DirectiveValue::BindPair { .. }) | None => {}
                },
                Attribute::Shorthand(_) | Attribute::Comment(_) => {}
            }
        }
    }

    fn check_parts(&mut self, parts: &[AttrValuePart]) {
        for part in parts {
            if let AttrValuePart::Expression {
                expression_range, ..
            } = part
            {
                self.check(*expression_range);
            }
        }
    }
}

impl TemplateScopeVisitor for InvalidExpressionFinder<'_> {
    fn visit_expr(&mut self, _range: Range) {}

    fn visit_element(&mut self, element: &Element) {
        self.check_attributes(&element.attributes);
    }

    fn visit_component(&mut self, component: &Component) {
        self.check_attributes(&component.attributes);
    }

    fn visit_svelte_element(&mut self, element: &SvelteElement) {
        self.check_attributes(&element.attributes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected(source: &str) -> bool {
        let (doc, _) = svn_parser::parse_sections(source);
        let (fragment, _) = svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
        template_parse_rejected(&fragment, source)
    }

    #[test]
    fn invalid_template_expression_is_rejected() {
        assert!(rejected("<p>{a +}</p>"));
        assert!(rejected("<div title={a +}></div>"));
        assert!(rejected("{#if a +}x{/if}"));
    }

    /// acorn-typescript returns the type parameters it read where a
    /// type assertion has nothing to assert, so the compiler accepts
    /// the tag and the type checker is the one to refuse it.
    #[test]
    fn bare_type_parameters_in_a_typescript_tag_are_left_to_the_type_checker() {
        let ts = "<script lang=\"ts\">let a = 1;</script>";
        assert!(!rejected(&format!("{ts}{{<div>}}{{a}}")));
        assert!(!rejected(&format!("{ts}<p title={{<T>}}>{{a}}</p>")));
        assert!(rejected("<script>let a = 1;</script>{<div>}{a}"));
    }

    #[test]
    fn valid_template_expressions_are_accepted() {
        assert!(!rejected(
            "<p>{a + b}</p><div {...rest} on:click={() => {}}></div>"
        ));
        assert!(!rejected("<script lang=\"ts\"></script>{a as number}"));
        assert!(!rejected("{@debug a, b}{#each xs as x (x.id)}{x}{/each}"));
    }

    #[test]
    fn each_head_read_as_a_sequence_is_rejected_in_typescript() {
        let ts = "<script lang=\"ts\"></script>";
        assert!(rejected(&format!(
            "{ts}{{#each true, [1] as item}}{{/each}}"
        )));
        assert!(rejected(&format!("{ts}{{#each a, b as item, i}}{{/each}}")));
        assert!(rejected(&format!(
            "{ts}{{#each a, b as item (item)}}{{/each}}"
        )));
        assert!(rejected(&format!("{ts}{{#each a, b as [x]}}{{/each}}")));
        assert!(!rejected(&format!(
            "{ts}{{#each a, b as {{x = 1}}}}{{/each}}"
        )));
        assert!(!rejected(&format!("{ts}{{#each f(a, b) as x}}{{/each}}")));
        assert!(!rejected(&format!("{ts}{{#each a, i}}{{/each}}")));
        assert!(!rejected(&format!("{ts}{{#each a as item, i}}{{/each}}")));
        assert!(!rejected("{#each true, [1] as item}{/each}"));
    }

    #[test]
    fn template_errors_of_the_compilers_parser_are_rejected() {
        for source in [
            "<div a=\"1\" a=\"2\"></div>",
            "<input value=\"1\" bind:value={v} />",
            "<div class:a class:a></div>",
            "<div style:color=\"red\" style:color|important=\"red\"></div>",
            "<div on:click=\"foo\"></div>",
            "<div on:click=\"\"></div>",
            "<svelte:element></svelte:element>",
            "<svelte:element this></svelte:element>",
            "<svelte:component></svelte:component>",
            "<svelte:component this=\"x\"></svelte:component>",
            "<div title=\"{@html a}\"></div>",
            "{@debug a.b}",
            "{@render a}",
            "{#if a}{@const b = 1, c = 2}{/if}",
            "{@foo x}",
            "{@attach x}",
            "<svelte:window /><svelte:window />",
            "{#if a}<svelte:window />{/if}",
            "<div><svelte:head></svelte:head></div>",
            "<svelte:options tag=\"my-el\" />",
            "<svelte:options foo />",
            "<svelte:options namespace=\"foo\" />",
            "<svelte:options css=\"external\" />",
            "<svelte:options immutable=\"yes\" />",
            "<svelte:options on:click={() => {}} />",
            "<svelte:options>hi</svelte:options>",
            "<svelte:options customElement />",
            "<svelte:options customElement={42} />",
            "<svelte:options customElement=\"font-face\" />",
            "<svelte:options customElement=\"Invalid\" />",
            "<div. ></div.>",
            "<p>{}</p>",
            "<div title={}></div>",
            "{#snippet s({ class })}x{/snippet}",
            "<div {this}></div>",
            "{#each items as x, default}{x}{/each}",
        ] {
            assert!(rejected(source), "{source}");
        }
    }

    #[test]
    fn templates_the_compilers_parser_accepts_are_kept() {
        for source in [
            "<script>let el;</script><svelte:element this=\"div\" bind:this={el}></svelte:element>",
            "<div class=\"a\" class:a style:color=\"red\" style:a=\"b\"></div>",
            "<div on:click={f} on:click={g}></div>",
            "<svelte:element this={tag}></svelte:element>",
            "<svelte:component this={C}></svelte:component>",
            "{#if a}{@const b = (1, 2)}{b}{/if}",
            "{@debug a, b}{@debug}",
            "{@render a?.()}",
            "<svelte:options customElement={null} />",
            "<svelte:options customElement={{ tag: \"my-el\", props: { a: { type: \"String\" } } }} />",
            "<svelte:options namespace=\"svg\" immutable accessors={false} css=\"injected\" />",
            "<enhanced:img src=\"x\" /><Foo.Bar /><my-element />",
            "<!DOCTYPE html>",
            "{#snippet s({ a, b = 1 }, ...rest)}x{/snippet}",
        ] {
            assert!(!rejected(source), "{source}");
        }
    }

    #[test]
    fn non_boolean_runes_option_is_rejected() {
        assert!(rejected("<svelte:options runes=\"true\" />"));
        assert!(rejected("<svelte:options runes={flag} />"));
        assert!(!rejected("<svelte:options runes={false} />"));
        assert!(!rejected("<svelte:options runes />"));
    }
}
