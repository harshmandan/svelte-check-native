//! Components svelte2tsx can't convert.
//!
//! `svelte-check --tsgo` converts each component with svelte2tsx and
//! deletes the manifest entry of one that throws, so its Svelte pass,
//! which visits only manifest entries, never sees it: the component
//! checks clean, isn't counted, and only the build fails. The default
//! engine reports two errors for such a component, both computed here
//! by the project's own `svelte/compiler`:
//!
//! - its Svelte pass compiles the component with the Svelte config's
//!   `compilerOptions` exactly as given and reports what the compiler
//!   throws (source `svelte`, the compiler's code). The language server
//!   then treats it the way `createParserErrorDiagnostic` does: a
//!   message containing "expected" is dropped when the project has no
//!   `preprocess` of its own and a script or style tag carries a
//!   `lang`/`type` attribute (it is taken to be syntax a preprocessor
//!   would have handled), and otherwise gets a preprocessing hint when
//!   it lies inside the script or style tag;
//!   When the compile doesn't throw, the pass reports its warnings
//!   instead, filtered and placed as the language server does
//!   (`isNoFalsePositive`, `adjustMappings`);
//! - its TypeScript pass reports svelte2tsx's own error unchanged
//!   (source `ts` or `js` by the script's language, code `-1`).

use std::path::{Path, PathBuf};

use svn_core::{Position, PositionMap};
use svn_parser::Document;
use svn_svelte_compiler::CompilerDiagnostic;

/// A component svelte2tsx can't convert, with what svelte-check's
/// default engine reports for it (in its order: Svelte pass first).
pub struct ParseRejection {
    pub file: PathBuf,
    pub diagnostics: Vec<RejectionDiagnostic>,
}

/// One error for a rejected component. Positions are 1-based (line and
/// UTF-16 column), matching the CLI's `CheckDiagnostic`.
pub struct RejectionDiagnostic {
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub kind: RejectionKind,
    pub message: String,
}

pub enum RejectionKind {
    /// The compiler's error from the Svelte pass, with its code.
    Compiler(String),
    /// A warning of the Svelte pass, with its code.
    CompilerWarning(String),
    /// A JavaScript exception the compiler broke with in the Svelte
    /// pass. It has no code.
    Exception,
    /// svelte2tsx's error from the TypeScript pass; `ts` says whether the
    /// component's script is TypeScript (source `ts`, else `js`).
    Conversion { ts: bool },
}

/// What the compiler says of the components our parser expects
/// svelte2tsx to reject.
pub struct ParseRejections {
    /// The ones svelte2tsx does reject.
    pub rejected: Vec<ParseRejection>,
    /// The ones it converts after all: svelte-check type-checks them,
    /// where our parser could not read them.
    pub accepted: Vec<PathBuf>,
}

/// Ask the compiler about `files` (components our parser expects
/// svelte2tsx to reject). `preprocess_configured` says whether the Svelte
/// config governing a file supplies its own `preprocess`. `None` when the
/// compiler couldn't be run: the caller then keeps `--tsgo`'s behaviour.
/// A file the compiler gave no answer for is in neither list.
///
/// `conversion_error` gives svelte2tsx's own error for a file whose
/// template the compiler parses but whose script svelte2tsx throws on
/// (a `$$Props` declared in the module script, say): its byte range in
/// the source and its message. The compiler can't be asked for that
/// one, since the throw is svelte2tsx's.
pub fn parse_rejections(
    workspace: &Path,
    files: &[(PathBuf, String)],
    preprocess_configured: impl Fn(&Path) -> bool,
    conversion_error: impl Fn(&Path) -> Option<(u32, u32, String)>,
) -> Option<ParseRejections> {
    let mut answers = svn_svelte_compiler::rejections(workspace, files, false).ok()?;
    // A JavaScript exception's message is the engine's own wording, and
    // svelte-check runs on Node: the same broken read is "Cannot read
    // properties of undefined" there and "undefined is not an object"
    // on another engine. Where the compiler broke with one and the
    // runtime is not Node, Node is asked again for those components.
    let broke = |r: &svn_svelte_compiler::Rejection| {
        [&r.compile_error, &r.parse_error]
            .into_iter()
            .flatten()
            .any(|e| e.exception)
    };
    if answers.iter().any(|(_, r)| broke(r)) && !svn_svelte_compiler::runtime_is_node() {
        let again: Vec<(PathBuf, String)> = files
            .iter()
            .filter(|(path, _)| answers.iter().any(|(p, r)| p == path && broke(r)))
            .cloned()
            .collect();
        if let Ok(on_node) = svn_svelte_compiler::rejections(workspace, &again, true) {
            for (path, answer) in on_node {
                if let Some(slot) = answers.iter_mut().find(|(p, _)| *p == path) {
                    slot.1 = answer;
                }
            }
        }
    }
    let mut accepted = Vec::new();
    let rejected = answers
        .into_iter()
        .filter_map(|(file, answer)| {
            let source = files.iter().find(|(f, _)| *f == file).map(|(_, s)| s)?;
            // The template's parse error comes first: svelte2tsx parses
            // before it converts anything.
            let thrown = answer.parse_error.or_else(|| {
                let (start, end, message) = conversion_error(&file)?;
                let map = PositionMap::new(source);
                let at = |offset: u32| {
                    let position = map.position_of(offset);
                    svn_svelte_compiler::Position {
                        line: position.line + 1,
                        column: position.character,
                    }
                };
                Some(CompilerDiagnostic {
                    code: String::new(),
                    exception: false,
                    message,
                    severity: svn_svelte_compiler::Severity::Error,
                    start: at(start),
                    end: at(end),
                })
            });
            let Some(parse_error) = thrown else {
                accepted.push(file);
                return None;
            };
            let (doc, section_errors) = svn_parser::parse_sections(source);
            let style = style_content(source, &doc, &section_errors);
            let mut diagnostics = Vec::with_capacity(2);
            if let Some(error) = answer.compile_error {
                diagnostics.extend(svelte_pass_diagnostic(
                    source,
                    &doc,
                    style,
                    error,
                    preprocess_configured(&file),
                ));
            } else {
                diagnostics.extend(svelte_pass_warnings(
                    source,
                    &doc,
                    style,
                    answer.compile_warnings,
                    preprocess_configured(&file),
                ));
            }
            let ts = script_is_ts(&doc);
            diagnostics.push(diagnostic(
                parse_error.start,
                parse_error.end,
                RejectionKind::Conversion { ts },
                parse_error.message,
            ));
            Some(ParseRejection { file, diagnostics })
        })
        .collect();
    Some(ParseRejections { rejected, accepted })
}

/// The style tag's content as the language server finds it: up to the
/// first `</style>`, or to the end of the component when there is none.
fn style_content(
    source: &str,
    doc: &Document<'_>,
    section_errors: &[svn_parser::ParseError],
) -> Option<svn_core::Range> {
    if let Some(style) = &doc.style {
        return Some(style.content_range);
    }
    section_errors.iter().find_map(|e| match e {
        svn_parser::ParseError::UnterminatedTag {
            tag_name: "style",
            range,
        } => Some(svn_core::Range::new(range.end, source.len() as u32)),
        _ => None,
    })
}

/// The Svelte pass's warnings, as the language server shows them.
fn svelte_pass_warnings(
    source: &str,
    doc: &Document<'_>,
    style: Option<svn_core::Range>,
    warnings: Vec<CompilerDiagnostic>,
    preprocess_configured: bool,
) -> Vec<RejectionDiagnostic> {
    let lang = |l: Option<&str>| {
        l.map(|l| l.strip_prefix("text/").unwrap_or(l).to_string())
            .filter(|l| !l.is_empty())
    };
    let (fragment, _) = svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
    // Without a preprocessor, a language the compiler can't read leaves
    // only what can be trusted.
    let (ignore_markup, ignore_style) = if preprocess_configured {
        (false, false)
    } else {
        let template = lang(svn_parser::document::template_language(&fragment, source).as_deref());
        let script = lang(
            doc.main_script()
                .and_then(|s| svn_parser::document::language_attribute(&s.attrs)),
        );
        let style_lang = lang(
            doc.style
                .as_ref()
                .and_then(|s| svn_parser::document::language_attribute(&s.attrs)),
        );
        (
            template.is_some() || script.is_some_and(|l| l != "ts"),
            style_lang.is_some(),
        )
    };
    let map = PositionMap::new(source);
    let style_start = style.map(|r| map.position_of(r.start));
    let in_style = |p: svn_svelte_compiler::Position| {
        style.is_some_and(|r| {
            let (from, to) = map.range_positions(r);
            let at = (p.line.saturating_sub(1), p.column);
            (from.line, from.character) <= at && at <= (to.line, to.character)
        })
    };
    warnings
        .into_iter()
        .filter(|w| !(ignore_markup && !w.code.starts_with("a11y")))
        .filter(|w| !(ignore_style && w.code == "css_unused_selector"))
        .map(|w| {
            let (mut start, mut end) = (w.start, w.end);
            if (start.line, start.column) > (end.line, end.column) {
                start = end;
            }
            // An unused selector outside the style tag the language
            // server found is shown at the tag's content start.
            if w.code == "css_unused_selector"
                && !in_style(start)
                && let Some(at) = style_start
            {
                start = svn_svelte_compiler::Position {
                    line: at.line + 1,
                    column: at.character,
                };
                end = start;
            }
            diagnostic(
                start,
                end,
                RejectionKind::CompilerWarning(w.code),
                w.message,
            )
        })
        .collect()
}

fn svelte_pass_diagnostic(
    source: &str,
    doc: &Document<'_>,
    style: Option<svn_core::Range>,
    error: CompilerDiagnostic,
    preprocess_configured: bool,
) -> Option<RejectionDiagnostic> {
    let mut message = error.message;
    if message.contains("expected") {
        let (fragment, _) = svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
        if !preprocess_configured && doc.has_language_attribute(&fragment) {
            return None;
        }
        // The compiler's lines are 1-based, its columns 0-based UTF-16.
        let at = Position {
            line: error.start.line.saturating_sub(1),
            character: error.start.column,
        };
        let map = PositionMap::new(source);
        let within = |range: svn_core::Range| {
            let (from, to) = map.range_positions(range);
            (from.line, from.character) <= (at.line, at.character)
                && (at.line, at.character) <= (to.line, to.character)
        };
        let in_script = doc.main_script().is_some_and(|s| within(s.content_range));
        let in_style = style.is_some_and(within);
        if in_style || in_script {
            message.push_str(if in_script {
                svn_core::diagnostic::SCRIPT_PREPROCESS_HINT
            } else {
                svn_core::diagnostic::STYLE_PREPROCESS_HINT
            });
        }
    }
    Some(diagnostic(
        error.start,
        error.end,
        if error.exception {
            RejectionKind::Exception
        } else {
            RejectionKind::Compiler(error.code)
        },
        message,
    ))
}

fn diagnostic(
    start: svn_svelte_compiler::Position,
    end: svn_svelte_compiler::Position,
    kind: RejectionKind,
    message: String,
) -> RejectionDiagnostic {
    RejectionDiagnostic {
        line: start.line,
        column: start.column.saturating_add(1),
        end_line: end.line,
        end_column: end.column.saturating_add(1),
        kind,
        message,
    }
}

/// The language server's script kind for the snapshot: TypeScript when
/// either script's `lang`/`type` names TypeScript.
fn script_is_ts(doc: &Document<'_>) -> bool {
    [doc.instance_script.as_ref(), doc.module_script.as_ref()]
        .into_iter()
        .flatten()
        .any(|s| {
            matches!(
                svn_parser::document::language_attribute(&s.attrs),
                Some("ts" | "typescript" | "text/ts" | "text/typescript")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use svn_svelte_compiler::{Position as At, Severity};

    fn error(message: &str, line: u32, column: u32) -> CompilerDiagnostic {
        CompilerDiagnostic {
            code: "js_parse_error".to_string(),
            exception: false,
            message: message.to_string(),
            severity: Severity::Error,
            start: At { line, column },
            end: At { line, column },
        }
    }

    fn svelte_pass(
        source: &str,
        e: CompilerDiagnostic,
        configured: bool,
    ) -> Option<RejectionDiagnostic> {
        let (doc, errors) = svn_parser::parse_sections(source);
        let style = style_content(source, &doc, &errors);
        svelte_pass_diagnostic(source, &doc, style, e, configured)
    }

    #[test]
    fn expected_message_is_dropped_without_preprocess_when_a_tag_has_lang() {
        let source = "<script lang=\"ts\">\n</script>\n{#if a}<div>{/if}\n";
        let e = error("Unexpected block closing tag", 3, 12);
        assert!(svelte_pass(source, e, false).is_none());
    }

    #[test]
    fn expected_message_is_kept_with_a_configured_preprocess() {
        let source = "<script lang=\"ts\">\n</script>\n{#if a}<div>{/if}\n";
        let e = error("Unexpected block closing tag", 3, 12);
        let d = svelte_pass(source, e, true).unwrap();
        assert_eq!((d.line, d.column), (3, 13));
        assert_eq!(d.message, "Unexpected block closing tag");
    }

    #[test]
    fn expected_message_in_the_script_gets_the_hint() {
        let source = "<script>\n  let a = ;\n</script>\n";
        let e = error("Unexpected token", 2, 10);
        let d = svelte_pass(source, e, false).unwrap();
        assert!(d.message.starts_with("Unexpected token\n\nIf you expect"));
        assert!(d.message.contains("`script` tag"));
    }

    #[test]
    fn expected_message_in_the_style_gets_the_style_hint() {
        let source = "<style>\n  p { color: red\n</style>\n";
        let e = error(
            "Expected token }\nhttps://svelte.dev/e/expected_token",
            2,
            16,
        );
        let d = svelte_pass(source, e, false).unwrap();
        assert!(d.message.contains("`style` tag"));
    }

    #[test]
    fn other_messages_pass_through() {
        let source = "<script lang=\"ts\">\n</script>\n<div>\n";
        let e = error("`<div>` was left open", 3, 0);
        let d = svelte_pass(source, e, false).unwrap();
        assert_eq!(d.message, "`<div>` was left open");
        assert_eq!((d.line, d.column, d.end_line, d.end_column), (3, 1, 3, 1));
    }

    #[test]
    fn script_kind_follows_either_script_lang() {
        let ts = |src: &str| script_is_ts(&svn_parser::parse_sections(src).0);
        assert!(ts("<script lang=\"ts\"></script>"));
        assert!(ts(
            "<script module type=\"text/typescript\"></script><script></script>"
        ));
        assert!(!ts("<script></script>"));
        assert!(!ts("<script lang=\"js\"></script>"));
    }
}
