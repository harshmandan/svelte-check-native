//! Svelte 5 parser.
//!
//! ### Current scope
//!
//! Structural-only: identifies top-level `<script>`, `<script context="module">`,
//! and `<style>` sections, plus byte ranges of template content between them.
//! Embedded JS/TS is handed off verbatim to the `analyze` crate (which will
//! invoke `oxc_parser` on it).
//!
//! Template AST — elements, attributes, directives, control-flow blocks —
//! is not yet implemented. [`Template`] carries only byte ranges for now.
//!
//! ### Design mandate
//!
//! Embedded JS/TS is NEVER stored as raw `String` for later character-level
//! scanning. Every expression is parsed through `oxc_parser` exactly once,
//! at the boundary where this crate hands script contents to `analyze`.
//! Working against a real AST eliminates an entire category of fragile
//! identifier-mangling bugs that hand-rolled scanners are prone to.

// Tests are allowed to panic loudly on setup failures.
#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used))]

pub mod acorn;
pub mod ast;
mod attributes;
mod blocks;
pub mod document;
pub mod error;
pub mod html5;
mod mustache;
mod scanner;
mod script;
mod script_tag_expression;
mod sections;
mod tag_pattern;
pub mod tag_read;
mod template;
mod ts_check;

pub use ast::{
    AttachTag, AttrValue, AttrValuePart, Attribute, AwaitBlock, CatchBranch, Comment, Component,
    Directive, DirectiveKind, DirectiveValue, EachAsClause, EachBlock, Element, ElseIfArm,
    ExpressionAttr, Fragment, IfBlock, ImplicitClose, Interpolation, InterpolationKind, KeyBlock,
    Node, PlainAttr, ShorthandAttr, SnippetBlock, SpreadAttr, SvelteElement, SvelteElementKind,
    Text as TemplateText, ThenBranch, is_component_tag, is_void_element, runes_option,
};
pub use document::{
    Document, ScriptAttr, ScriptContext, ScriptLang, ScriptSection, StyleSection, Template,
    is_ts_svelte,
};
pub use error::ParseError;
pub use mustache::find_mustache_end;
pub use scanner::is_svelte_whitespace;
pub use script::{ParsedScript, ScriptKind, ScriptParses, parse_script_body};
pub use script_tag_expression::{
    script_tag_expression_spans, svelte2tsx_script_spans, svelte2tsx_style_spans,
    typescript_regex_end,
};
pub use sections::parse_sections;
pub use tag_pattern::match_attributes_then;
pub use template::{
    parse_all_template_runs, parse_all_template_runs_as_typescript, parse_template,
};
pub use ts_check::{ts_check_directive, ts_check_directives};
