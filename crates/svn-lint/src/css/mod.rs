//! The compiler's handling of a component's top-level `<style>`: the
//! stylesheet reader's errors (`parse`), the analysis errors
//! (`analyze`), and the `css_unused_selector` warning.

pub(crate) mod analyze;
pub(crate) mod ast;
pub(crate) mod parse;
pub(crate) mod prune;
pub(crate) mod template;
pub(crate) mod warn;

use ast::{Node, Rule, StyleSheet};

/// A read stylesheet with its rules indexed by [`Rule::id`].
pub(crate) struct Sheet<'s> {
    pub sheet: &'s StyleSheet,
    rules: Vec<&'s Rule>,
}

impl<'s> Sheet<'s> {
    pub fn new(sheet: &'s StyleSheet) -> Self {
        fn collect<'s>(nodes: &'s [Node], out: &mut Vec<&'s Rule>) {
            for node in nodes {
                match node {
                    Node::Rule(rule) => {
                        out.push(rule);
                        collect(&rule.block.children, out);
                    }
                    Node::Atrule(at) => {
                        if let Some(block) = &at.block {
                            collect(&block.children, out);
                        }
                    }
                    Node::Declaration(_) => {}
                }
            }
        }
        let mut rules = Vec::new();
        collect(&sheet.children, &mut rules);
        rules.sort_by_key(|r| r.id);
        Sheet { sheet, rules }
    }

    pub fn rule(&self, id: usize) -> &'s Rule {
        self.rules[id]
    }
}

/// The top-level `<style>` the compiler reads, and what reading it
/// gives. `None` without one, or when the project's preprocessors turn
/// it into CSS first (a `lang` other than CSS) and the text is not
/// their output: only running them tells what the compiler reads.
pub(crate) fn read<'d>(
    doc: &'d svn_parser::Document<'_>,
    source: &str,
    preprocess_configured: bool,
    styles_preprocessed: bool,
) -> Option<(
    &'d svn_parser::StyleSection<'d>,
    Result<StyleSheet, parse::ParseError>,
)> {
    let style = doc.style.as_ref()?;
    // The compiler wants the tag's `>` before reading on.
    if let Some(slash) = self_closing_slash(style.open_tag_range, source) {
        return Some((
            style,
            Err(parse::ParseError::Error {
                code: crate::codes::Code::expected_token,
                message: crate::messages::expected_token(">"),
                range: svn_core::Range::new(slash, slash),
            }),
        ));
    }
    let lang = svn_parser::document::language_attribute(&style.attrs)
        .map(|l| l.strip_prefix("text/").unwrap_or(l));
    if preprocess_configured
        && !styles_preprocessed
        && lang.is_some_and(|l| !l.is_empty() && l != "css")
    {
        return None;
    }
    Some((style, parse::read_style(source, style.content_range.start)))
}

/// The error reading `style` threw, keyed (like the template's parse
/// errors) by where the parser throws it: on reaching the tag.
///
/// The language server shows nothing for an error whose message (docs
/// link included) says something was "expected" when no preprocessor
/// is configured and the component names a language: it takes the
/// syntax for another preprocessor's. Otherwise such an error inside
/// the style gets its preprocessing hint
/// (`createParserErrorDiagnostic`).
pub(crate) fn parse_error(
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::ast::Fragment,
    style: &svn_parser::StyleSection<'_>,
    error: parse::ParseError,
    preprocess_configured: bool,
) -> (u32, crate::parse_errors::ParseFinding) {
    let mut finding = match error {
        parse::ParseError::Error {
            code,
            message,
            range,
        } => crate::parse_errors::ParseFinding {
            code,
            message,
            range,
            exception: false,
            css: true,
            silent: false,
        },
        parse::ParseError::Exception(message) => crate::parse_errors::ParseFinding {
            code: crate::codes::Code::css_expected_identifier,
            message,
            range: svn_core::Range::new(0, 0),
            exception: true,
            css: true,
            silent: false,
        },
    };
    if !finding.exception && finding.message.contains("expected") {
        if !preprocess_configured && doc.has_language_attribute(fragment) {
            finding.silent = true;
        } else {
            let content = style.content_range;
            let in_script = doc.main_script().is_some_and(|s| {
                s.content_range.start <= finding.range.start
                    && finding.range.start <= s.content_range.end
            });
            if in_script {
                finding
                    .message
                    .push_str(svn_core::diagnostic::SCRIPT_PREPROCESS_HINT);
            } else if content.start <= finding.range.start && finding.range.start <= content.end {
                finding
                    .message
                    .push_str(svn_core::diagnostic::STYLE_PREPROCESS_HINT);
            }
        }
    }
    // Thrown once the tag's attributes are read.
    (style.content_range.start, finding)
}

/// What the compiler throws on a second top-level `<style>`: it reads
/// that stylesheet too, so an error in it comes first, then
/// `style_duplicate` at the tag. Keyed like [`parse_error`].
pub(crate) fn duplicate_style_error(
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::ast::Fragment,
    source: &str,
    errors: &[svn_parser::ParseError],
    preprocess_configured: bool,
) -> Option<(u32, crate::parse_errors::ParseFinding)> {
    let tag = errors.iter().find_map(|e| match e {
        svn_parser::ParseError::DuplicateStyle { range } => Some(*range),
        _ => None,
    })?;
    // A preprocessor may turn the second stylesheet into anything; only
    // the tag is known then.
    let read = match self_closing_slash(tag, source) {
        Some(slash) => Err(parse::ParseError::Error {
            code: crate::codes::Code::expected_token,
            message: crate::messages::expected_token(">"),
            range: svn_core::Range::new(slash, slash),
        }),
        None if preprocess_configured => Ok(()),
        None => parse::read_style(source, tag.end).map(|_| ()),
    };
    if let Err(error) = read {
        let second = svn_parser::StyleSection {
            open_tag_range: tag,
            content_range: svn_core::Range::new(tag.end, tag.end),
            close_tag_range: svn_core::Range::new(tag.end, tag.end),
            content: "",
            attrs: Vec::new(),
        };
        let content_end = source[tag.end as usize..]
            .find("</style")
            .map_or(source.len(), |i| tag.end as usize + i) as u32;
        let second = svn_parser::StyleSection {
            content_range: svn_core::Range::new(tag.end, content_end),
            ..second
        };
        return Some(parse_error(
            doc,
            fragment,
            &second,
            error,
            preprocess_configured,
        ));
    }
    Some((
        tag.end,
        crate::parse_errors::ParseFinding {
            code: crate::codes::Code::style_duplicate,
            message: crate::messages::style_duplicate(),
            range: svn_core::Range::new(tag.start, tag.start),
            exception: false,
            css: false,
            silent: false,
        },
    ))
}

/// Where the `/` of a self-closing `<style ... />` tag is.
fn self_closing_slash(open_tag: svn_core::Range, source: &str) -> Option<u32> {
    let text = source.get(open_tag.start as usize..open_tag.end as usize)?;
    text.ends_with("/>").then(|| open_tag.end - 2)
}

/// The component text to split into sections the way the compiler
/// does, when that differs from where our section parser ends the
/// top-level `<style>`: the compiler reads the stylesheet on past a
/// `</style` inside a comment or string, so each such `</style` gets
/// its `<` blanked (offsets stay the same). `None` when nothing
/// differs. `doc` is our section parse of `source`.
pub(crate) fn compiler_split(doc: &svn_parser::Document<'_>, source: &str) -> Option<String> {
    let style = doc.style.as_ref()?;
    let body_end = parse::read_style(source, style.content_range.start)
        .ok()?
        .body_end as usize;
    let first_close = style.content_range.end as usize;
    if body_end <= first_close {
        return None;
    }
    let mut text = source.to_string();
    let mut at = first_close;
    while let Some(i) = source.get(at..body_end).and_then(|r| r.find("</style")) {
        // Invariant: `<` is one byte, so the slice boundary holds.
        text.replace_range(at + i..at + i + 1, " ");
        at += i + 1;
    }
    Some(text)
}

/// What the compiler throws on an unclosed top-level `<style>`: it reads
/// the stylesheet to the end of the component, so a CSS error, or else
/// `expected_token` for the missing `</style`. Keyed like
/// [`parse_error`].
pub(crate) fn unclosed_style_error(
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::ast::Fragment,
    source: &str,
    errors: &[svn_parser::ParseError],
    preprocess_configured: bool,
) -> Option<(u32, crate::parse_errors::ParseFinding)> {
    let tag = errors.iter().find_map(|e| match e {
        svn_parser::ParseError::UnterminatedTag {
            tag_name: "style",
            range,
        } => Some(*range),
        _ => None,
    })?;
    let error = match self_closing_slash(tag, source) {
        Some(slash) => parse::ParseError::Error {
            code: crate::codes::Code::expected_token,
            message: crate::messages::expected_token(">"),
            range: svn_core::Range::new(slash, slash),
        },
        None => parse::read_style(source, tag.end).err()?,
    };
    let end = source.len() as u32;
    let style = svn_parser::StyleSection {
        open_tag_range: tag,
        content_range: svn_core::Range::new(tag.end, end),
        close_tag_range: svn_core::Range::new(end, end),
        content: "",
        attrs: Vec::new(),
    };
    Some(parse_error(
        doc,
        fragment,
        &style,
        error,
        preprocess_configured,
    ))
}
