//! acorn's reads of template JavaScript.
//!
//! The Svelte compiler hands parts of a tag to acorn (acorn-typescript in
//! a TypeScript component) at a position, and acorn reads the longest
//! expression it can from there: `parseExpressionAt`. Where that read
//! stops decides where the compiler's own character-level reading
//! carries on, so both our parser (to split a tag the way the compiler
//! does) and the lint (to report the compiler's errors) need the same
//! read.
//!
//! [`read_expression`] is that read, made by the port of acorn in
//! `acorn-rs`. The helpers around it look inside what was read (an
//! assignment's `=`, a sequence's first expression, the comments) with
//! oxc, on text acorn has already accepted.

use oxc_allocator::Allocator;
use oxc_ast::ast::Expression;
use oxc_span::{GetSpan, SourceType};

/// What acorn's `parseExpressionAt` does with the text at the start of a
/// string, in that string's positions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// It read an expression ending at `end`, having looked ahead to the
    /// token at `lookahead`: the comments before that token are among
    /// those it collected.
    Expression { end: u32, lookahead: u32 },
    /// It threw `message` at `at`, having collected the comments before
    /// it. `column_of` marks an error acorn-typescript places at a column
    /// number taken for an offset.
    Error {
        at: u32,
        message: String,
        column_of: bool,
    },
}

fn source_type(ts: bool) -> SourceType {
    SourceType::default().with_module(true).with_typescript(ts)
}

std::thread_local! {
    /// Set while [`crate::parse_all_template_runs_as_typescript`] runs.
    static FLOW_CASTS_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with every TypeScript read that succeeds also read by oxc,
/// so that a Flow-style cast (`(x: T)`), which acorn-typescript reads as
/// `TSTypeCastExpression` but isn't TypeScript, fails. The compiler's
/// TypeScript retry for its missing-`lang="ts"` hint rules those out.
pub(crate) fn with_flow_casts_failing<R>(f: impl FnOnce() -> R) -> R {
    let previous = FLOW_CASTS_FAIL.with(|flag| flag.replace(true));
    let result = f();
    FLOW_CASTS_FAIL.with(|flag| flag.set(previous));
    result
}

/// acorn's read of the expression at the start of `text`.
pub fn read_expression(text: &str, ts: bool) -> Read {
    let language = if ts {
        acorn_rs::Language::TypeScript
    } else {
        acorn_rs::Language::JavaScript
    };
    match acorn_rs::read_expression(text, language) {
        Ok((end, _))
            if ts && FLOW_CASTS_FAIL.with(std::cell::Cell::get) && {
                let alloc = Allocator::default();
                let read = text.get(..end as usize).unwrap_or(text);
                oxc_parser::Parser::new(&alloc, read, source_type(true))
                    .parse_expression()
                    .is_err()
            } =>
        {
            Read::Error {
                at: 0,
                column_of: false,
                message: "Flow-style type cast".to_string(),
            }
        }
        Ok((end, lookahead)) => Read::Expression { end, lookahead },
        Err(error) => Read::Error {
            at: error_offset(&error),
            column_of: matches!(error.position, acorn_rs::Position::ColumnOf(_)),
            message: error.message,
        },
    }
}

/// The offset an acorn error names: for one placed at a column number,
/// the offset that column was taken from; 0 for one with no position,
/// which the compiler reports at the start of the file.
pub fn error_offset(error: &acorn_rs::SyntaxError) -> u32 {
    match error.position {
        acorn_rs::Position::Offset(at) | acorn_rs::Position::ColumnOf(at) => at,
        _ => 0,
    }
}

/// Where acorn throws for a template literal in `text` that does not
/// close before the text ends, and its message. `from` is where oxc
/// reports it: the opening backtick, or the `}` that ends a `${…}` when
/// the chunk after it is the one left open.
///
/// acorn reads a template one chunk at a time. A chunk that the text
/// ends inside is `Unterminated template`, at the chunk's start. When
/// the text ends right after a `${…}`, there is no chunk to start, and
/// the parser throws `Unterminated template literal` at the end. An
/// error inside a `${…}` that does not close is that expression's own.
pub fn unterminated_template(text: &str, tick: u32, ts: bool) -> (u32, String) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let after_interpolation = bytes.get(tick as usize) == Some(&b'}');
    let mut chunk = tick as usize + 1;
    let mut i = chunk;
    while i < len {
        match bytes[i] {
            b'\\' => i += 2,
            b'$' if bytes.get(i + 1) == Some(&b'{') => match match_bracket(text, i as u32 + 1) {
                Ok(end) => {
                    i = end as usize;
                    chunk = i;
                }
                Err(_) => {
                    let inner = i + 2;
                    return match read_expression(&text[inner..], ts) {
                        Read::Error { at, message, .. } => (inner as u32 + at, message),
                        // acorn then expects the `}` and meets the end.
                        Read::Expression { .. } => (len as u32, "Unexpected token".to_string()),
                    };
                }
            },
            _ => i += 1,
        }
    }
    if chunk == len && (after_interpolation || chunk > tick as usize + 1) {
        (len as u32, "Unterminated template literal".to_string())
    } else {
        (chunk as u32, "Unterminated template".to_string())
    }
}

/// The comments acorn lexes in `text` before `to`, in order, as
/// `(start, end)` (strings and template literals hold no comments).
pub fn comments_before(text: &str, to: u32, ts: bool) -> Vec<(u32, u32)> {
    let Some(text) = text.get(..to as usize) else {
        return Vec::new();
    };
    if !text.contains("//") && !text.contains("/*") {
        return Vec::new();
    }
    // An opening parenthesis keeps the text in expression position; oxc
    // keeps the comments it lexed even when it then fails.
    let wrapped = format!("({text}");
    let alloc = Allocator::default();
    let parsed = oxc_parser::Parser::new(&alloc, &wrapped, source_type(ts)).parse();
    parsed
        .program
        .comments
        .iter()
        .map(|c| (c.span.start - 1, c.span.end - 1))
        .filter(|&(_, end)| end <= to)
        .collect()
}

/// The start of the first token at or after `at`: whitespace and
/// comments skipped.
pub fn next_token_start(text: &str, mut at: u32) -> u32 {
    loop {
        let Some(rest) = text.get(at as usize..) else {
            return at;
        };
        let trimmed = rest.trim_start();
        at += (rest.len() - trimmed.len()) as u32;
        if let Some(line) = trimmed.strip_prefix("//") {
            let len = line
                .find(['\n', '\r', '\u{2028}', '\u{2029}'])
                .unwrap_or(line.len());
            at += 2 + len as u32;
        } else if let Some(block) = trimmed.strip_prefix("/*") {
            match block.find("*/") {
                Some(end) => at += 2 + end as u32 + 2,
                None => return text.len() as u32,
            }
        } else {
            return at;
        }
    }
}

/// An error the compiler's `match_bracket()` throws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BracketError {
    /// `expected_token`: a closing bracket that is not the partner of
    /// the open one, at `at`.
    Mismatch { at: u32, expected: char },
    /// `unexpected_eof`, at the end of the text.
    Eof { at: u32 },
    /// `unterminated_string_constant`, at the start of the string's body.
    UnterminatedString { at: u32 },
}

/// `match_bracket()` from the `{` / `[` / `(` at `start` in `text`: the
/// position after its partner. Strings are skipped, comments are not.
pub fn match_bracket(text: &str, start: u32) -> Result<u32, BracketError> {
    match_brackets(text, start, &[(b'(', b')'), (b'[', b']'), (b'{', b'}')])
}

/// `match_bracket()` with its `brackets` argument: only these pairs
/// count (a snippet's type parameters use `<` / `>` alone).
pub fn match_brackets(text: &str, start: u32, pairs: &[(u8, u8)]) -> Result<u32, BracketError> {
    let bytes = text.as_bytes();
    let mut stack: Vec<u8> = Vec::new();
    let mut i = start as usize;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        match c {
            b'\'' | b'"' | b'`' => i = match_quote(text, i, c)?,
            // The `>` of an arrow function type (`T extends () => void`)
            // doesn't close a type parameter list.
            b'>' if i >= 2
                && bytes[i - 2] == b'='
                && pairs.iter().any(|&(_, close)| close == b'>') => {}
            _ if pairs.iter().any(|&(open, _)| open == c) => stack.push(c),
            _ if pairs.iter().any(|&(_, close)| close == c) => {
                let open = stack.pop();
                let expected = pairs
                    .iter()
                    .find(|&&(o, _)| Some(o) == open)
                    .map_or(b'}', |&(_, close)| close);
                if c != expected {
                    return Err(BracketError::Mismatch {
                        at: i as u32 - 1,
                        expected: char::from(expected),
                    });
                }
                if stack.is_empty() {
                    return Ok(i as u32);
                }
            }
            _ => {}
        }
    }
    Err(BracketError::Eof {
        at: bytes.len() as u32,
    })
}

/// `match_quote()`: the position after the string whose body starts at
/// `start`.
fn match_quote(text: &str, start: usize, quote: u8) -> Result<usize, BracketError> {
    let bytes = text.as_bytes();
    let mut escaped = false;
    let mut i = start;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if escaped {
            escaped = false;
            continue;
        }
        if c == quote {
            return Ok(i);
        }
        if c == b'\\' {
            escaped = true;
        }
        if quote == b'`' && c == b'$' && bytes.get(i) == Some(&b'{') {
            i = match_bracket(text, i as u32)? as usize;
        }
    }
    Err(BracketError::UnterminatedString { at: start as u32 })
}

/// The compiler's read of a pattern's type annotation (TypeScript only),
/// from the text after its colon.
pub struct AnnotationRead {
    /// What acorn reads: `_ as ` and the text after the colon, in which
    /// the `?` of each `?:` became a space so that function parameters
    /// read as a sequence do not fail on optional ones. It keeps the
    /// length, so positions after the first five line up with the
    /// template.
    pub text: String,
    /// Where the annotation ends in `text`, or the error acorn throws.
    pub read: Read,
}

/// The length of the `_ as ` the compiler writes over the five characters
/// before a type annotation.
pub const ANNOTATION_PREFIX_LEN: u32 = 5;

pub fn read_type_annotation(after_colon: &str) -> AnnotationRead {
    let text = format!("_ as {}", blank_optional_marks(after_colon));
    let mut read = read_expression(&text, true);
    // `foo: bar = baz` reads as an assignment: read again up to its `=`.
    if let Read::Expression { end, .. } = read
        && let Some(eq) = assignment_operator(&text[..end as usize])
    {
        read = read_expression(&text[..eq as usize], true);
    }
    // `as item: string, index` reads `string, index` as a sequence: its
    // first expression is the annotation.
    if let Read::Expression { end, lookahead } = read
        && let Some(first_end) = sequence_first_end(&text[..end as usize])
    {
        read = Read::Expression {
            end: first_end,
            lookahead,
        };
    }
    AnnotationRead { text, read }
}

/// When `text` is an assignment, the position of its `=`.
fn assignment_operator(text: &str) -> Option<u32> {
    let alloc = Allocator::default();
    let expression = oxc_parser::Parser::new(&alloc, text, source_type(true))
        .parse_expression()
        .ok()?;
    let Expression::AssignmentExpression(assignment) = expression.without_parentheses() else {
        return None;
    };
    let right = assignment.right.span().start as usize;
    text.get(..right)?.rfind('=').map(|eq| eq as u32)
}

/// When `text` is a sequence, where its first expression ends.
fn sequence_first_end(text: &str) -> Option<u32> {
    let alloc = Allocator::default();
    let expression = oxc_parser::Parser::new(&alloc, text, source_type(true))
        .parse_expression()
        .ok()?;
    match expression.without_parentheses() {
        Expression::SequenceExpression(sequence) => Some(sequence.expressions.first()?.span().end),
        _ => None,
    }
}

/// The compiler's `.replace(/\?\s*:/g, ':')`.
fn blank_optional_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(q) = rest.find('?') {
        out.push_str(&rest[..q]);
        let after = &rest[q + 1..];
        let trimmed = after.trim_start_matches(crate::scanner::is_svelte_whitespace);
        out.push(if trimmed.starts_with(':') { ' ' } else { '?' });
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_marks_blank_across_javascript_white_space_only() {
        assert_eq!(
            blank_optional_marks("(b?\u{feff}: string)"),
            "(b \u{feff}: string)"
        );
        assert_eq!(
            blank_optional_marks("(b?\u{85}: string)"),
            "(b?\u{85}: string)"
        );
        assert_eq!(blank_optional_marks("{ a?: string }"), "{ a : string }");
    }

    #[test]
    fn stops_where_the_expression_ends() {
        assert_eq!(
            read_expression("a b", false),
            Read::Expression {
                end: 1,
                lookahead: 2
            }
        );
        assert_eq!(
            read_expression("[] as q q", true),
            Read::Expression {
                end: 7,
                lookahead: 8
            }
        );
        // Without TypeScript, at the first `as`.
        assert_eq!(
            read_expression("[] as q", false),
            Read::Expression {
                end: 2,
                lookahead: 3
            }
        );
    }

    #[test]
    fn throws_inside_an_unfinished_expression() {
        assert_eq!(
            read_expression("[] as {a b}", true),
            Read::Error {
                at: 9,
                message: "Unexpected token".to_string(),
                column_of: false
            }
        );
        assert_eq!(
            read_expression("f(x as any) as q", false),
            Read::Error {
                at: 4,
                message: "Unexpected token".to_string(),
                column_of: false
            }
        );
        assert_eq!(
            read_expression("[] as q = 1", true),
            Read::Error {
                at: 0,
                message: "Assigning to rvalue".to_string(),
                column_of: false
            }
        );
    }

    #[test]
    fn tokenizer_errors_are_thrown_where_the_token_starts() {
        assert_eq!(
            read_expression("(/* ) => {}", false),
            Read::Error {
                at: 1,
                message: "Unterminated comment".to_string(),
                column_of: false
            }
        );
        assert_eq!(
            read_expression("(a = \") => {}", false),
            Read::Error {
                at: 5,
                message: "Unterminated string constant".to_string(),
                column_of: false
            }
        );
        assert_eq!(
            read_expression("(a = `) => {}", false),
            Read::Error {
                at: 6,
                message: "Unterminated template".to_string(),
                column_of: false
            }
        );
    }

    #[test]
    fn type_annotation_ends_with_its_type() {
        let end = |after: &str| match read_type_annotation(after).read {
            Read::Expression { end, .. } => Some(end - ANNOTATION_PREFIX_LEN),
            Read::Error { .. } => None,
        };
        assert_eq!(end(" Map<string, number>"), Some(20));
        assert_eq!(end(" (a: string) => void, i"), Some(20));
        assert_eq!(end(" string = 1"), Some(7));
        assert_eq!(end(" string string"), Some(7));
        assert_eq!(end(" "), None);
    }

    #[test]
    fn bracket_errors() {
        assert_eq!(
            match_bracket("{a]}", 0),
            Err(BracketError::Mismatch {
                at: 2,
                expected: '}'
            })
        );
        assert_eq!(match_bracket("[a, {b}] x", 0), Ok(8));
        assert_eq!(match_bracket("{a", 0), Err(BracketError::Eof { at: 2 }));
        assert_eq!(
            match_bracket("{'a}", 0),
            Err(BracketError::UnterminatedString { at: 2 })
        );
    }
}
