//! Parser for tsgo's pretty-printed output.
//!
//! tsgo (and tsc) print diagnostics in this shape (after stripping ANSI):
//!
//! ```text
//! src/Index.ts:5:8 - error TS2322: Type 'string' is not assignable to type 'number'.
//!
//!   5 const x: number = "hi";
//!            ~
//! ```
//!
//! We extract: file, line (1-based), column (1-based), severity, code,
//! message. The `~~~~` underline on a subsequent line gives us the span
//! length so we can report end positions; we look up to 4 lines ahead.

use std::path::PathBuf;

/// One diagnostic recovered from tsgo's stdout.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawDiagnostic {
    /// Filename as printed by tsgo. May be a generated `.svelte.ts` path
    /// inside the cache; the orchestrator maps it back to the source.
    /// Empty (`PathBuf::new()`) for bare-form diagnostics that tsgo
    /// emits without a position prefix (config-level errors like
    /// TS18003). Callers substitute an attribution path before
    /// downstream mapping — see `parse_header` for details.
    pub file: PathBuf,
    /// 1-based line number as printed.
    pub line: u32,
    /// 1-based column.
    pub column: u32,
    pub severity: Severity,
    /// TypeScript error code, numeric (e.g. 2322).
    pub code: u32,
    pub message: String,
    /// Span length recovered from a `~~~~` underline on a following line,
    /// if present. None when no underline could be parsed.
    pub span_length: Option<u32>,
    /// The message chain below `message`: the indented lines the
    /// compiler prints right after the header, indentation kept
    /// (`  ` per level). svelte-check's default mode reports only the
    /// first line; its TypeScript 7 mode flattens the whole chain.
    pub chain: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Severity {
    Error,
    Warning,
    /// Hint-severity diagnostics — TS6133 / 6192 / 6196 (unused
    /// locals, unused imports), TS6385 / 6387 (deprecation hints).
    /// Upstream svelte-check's CLI writers drop these (writers.ts:166-171
    /// only emits ERROR/WARNING types); upstream LS surfaces them via
    /// `getSuggestionDiagnostics`. We keep the variant so the
    /// `--include-suggestions` flag can flow them through the same
    /// machine-output writer the LS-diagnostic test suite consumes.
    Hint,
}

/// Parse tsgo's full stdout into a list of diagnostics. ANSI escape
/// sequences are stripped before parsing.
pub fn parse(stdout: &str) -> Vec<RawDiagnostic> {
    let plain = strip_ansi(stdout);
    let lines: Vec<&str> = plain.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some(mut diagnostic) = parse_header(lines[i]) {
            diagnostic.chain = lines[i + 1..]
                .iter()
                .take_while(|line| line.starts_with("  ") && !line.trim().is_empty())
                .map(|line| line.to_string())
                .collect();
            // No file path => no source context line; keep span = None.
            if !diagnostic.file.as_os_str().is_empty() {
                // Look up to 4 subsequent lines for an underline `~~~~`.
                let upper = (i + 5).min(lines.len());
                for ahead in lines.iter().take(upper).skip(i + 1) {
                    if let Some(len) = parse_underline(ahead) {
                        diagnostic.span_length = Some(len);
                        break;
                    }
                    // The next diagnostic's underline is not this one's.
                    if parse_header(ahead.trim()).is_some() {
                        break;
                    }
                }
            }
            out.push(diagnostic);
        }
        i += 1;
    }
    out
}

/// Where each diagnostic [`parse`] returns ends, by the code excerpts
/// printed under it, as svelte-check's TypeScript 7.1 mode reads them
/// (`parseTypeScriptDiagnostics`): the last underline mark of the last
/// excerpt before any related location, as a 1-based line and the
/// 1-based column just past it. `None` without an excerpt, or when it
/// ends no later than the diagnostic starts. One entry per diagnostic,
/// in [`parse`]'s order.
pub fn excerpt_ends(stdout: &str) -> Vec<Option<(u32, u32)>> {
    let plain = strip_ansi(stdout);
    let lines: Vec<&str> = plain.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(diagnostic) = parse_header(line) else {
            continue;
        };
        let mut end = None;
        let mut body = lines[i + 1..].iter().peekable();
        while let Some(line) = body.next() {
            // The next diagnostic, or text that is no part of this one.
            if parse_header(line).is_some()
                || (!line.is_empty()
                    && !line.starts_with(char::is_whitespace)
                    && !line.starts_with(|c: char| c.is_ascii_digit())
                    && !line.starts_with("http")
                    // The lines a long excerpt leaves out.
                    && line.trim_end() != "...")
            {
                break;
            }
            // A related location: what follows is about another place.
            if line.starts_with(char::is_whitespace)
                && line
                    .split_once(" - ")
                    .is_some_and(|(location, _)| split_location(location.trim()).is_some())
            {
                break;
            }
            // `<line number> <code>` with the marks on the next line.
            let digits = line.trim_start();
            let number: String = digits.chars().take_while(char::is_ascii_digit).collect();
            let gutter = line.len() - digits.len() + number.len() + 1;
            let Some(marks) = body.peek().filter(|marks| {
                !number.is_empty()
                    && marks.contains(['~', '^'])
                    && marks
                        .chars()
                        .all(|c| c.is_whitespace() || matches!(c, '~' | '^' | '|'))
            }) else {
                continue;
            };
            let last = marks
                .char_indices()
                .skip_while(|(at, _)| *at < gutter)
                .filter(|(_, c)| matches!(c, '~' | '^'))
                .last();
            if let (Some((at, _)), Ok(number)) = (last, number.parse::<u32>()) {
                let column = marks[gutter.min(marks.len())..at].chars().count() as u32 + 2;
                if (number, column) > (diagnostic.line, diagnostic.column) {
                    end = Some((number, column));
                }
            }
            body.next();
        }
        out.push(end);
    }
    out
}

/// Whether `stdout` holds a diagnostic a TypeScript 7 content mapper
/// reported, printed with the mapper's source in place of `TS`:
/// `<file>:<line>:<col> - error svelte-1: …`. They aren't parsed: the
/// check reports the compiler's own error for such a file.
pub fn has_content_mapper_diagnostic(stdout: &str) -> bool {
    strip_ansi(stdout).lines().any(|line| {
        line.split_once(" - error ")
            .or_else(|| line.split_once(" - warning "))
            .is_some_and(|(location, rest)| {
                split_location(location).is_some()
                    && rest.split_once(": ").is_some_and(|(code, _)| {
                        code.rsplit_once('-').is_some_and(|(source, number)| {
                            !source.is_empty()
                                && source.chars().all(|c| c.is_ascii_alphanumeric())
                                && number.trim_start_matches('-').parse::<i64>().is_ok()
                        })
                    })
            })
    })
}

/// A diagnostic a content mapper reported for a file it maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapperDiagnostic {
    /// As printed: relative to the compiler's working directory.
    pub file: PathBuf,
    /// 1-based.
    pub line: u32,
    /// 1-based.
    pub column: u32,
    pub message: String,
}

/// The diagnostics a TypeScript 7 content mapper reported
/// (`<file>:<line>:<col> - error svelte-1: …`). A message continues on
/// the next lines that are a URL: the Svelte compiler's errors end with
/// a link to their documentation, printed unindented.
pub fn content_mapper_diagnostics(stdout: &str) -> Vec<MapperDiagnostic> {
    let text = strip_ansi(stdout);
    let mut out: Vec<MapperDiagnostic> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        let header = line.split_once(" - error ").and_then(|(location, rest)| {
            let (file, line, column) = split_location(location)?;
            let (code, message) = rest.split_once(": ")?;
            let (source, number) = code.rsplit_once('-')?;
            let from_mapper = !source.is_empty()
                && source.chars().all(|c| c.is_ascii_alphanumeric())
                && number.trim_start_matches('-').parse::<i64>().is_ok();
            from_mapper.then(|| MapperDiagnostic {
                file: PathBuf::from(file),
                line,
                column,
                message: message.to_string(),
            })
        });
        match header {
            Some(found) => {
                out.push(found);
                open = true;
            }
            None if open && (line.starts_with("https://") || line.starts_with("http://")) => {
                if let Some(last) = out.last_mut() {
                    last.message.push('\n');
                    last.message.push_str(line);
                }
            }
            None => open = false,
        }
    }
    out
}

/// Parse a single header line. Returns `None` if the line doesn't match.
///
/// Two shapes are accepted:
///
/// 1. File-anchored: `<file>:<line>:<col> - <severity> TS<code>: <message>`.
///    The common case — any diagnostic that ties to a source position.
/// 2. Bare/global: `<severity> TS<code>: <message>`. tsgo emits this for
///    config-level errors that can't be tied to a single position (e.g.
///    TS18003 "No inputs were found in config file '...'"). The returned
///    `file` is empty (`PathBuf::new()`); `line` and `column` are 0.
///    `crate::check` reports them on the user's tsconfig at 1:1, as
///    svelte-check's `mapCliDiagnosticsToLsp` falls back to the project
///    tsconfig (`diagnostic.filePath ?? tsconfigPath`).
fn parse_header(line: &str) -> Option<RawDiagnostic> {
    // Find ` - error TS` or ` - warning TS` somewhere in the line.
    if let Some(idx) = line.find(" - error TS") {
        return parse_anchored_header(line, idx, Severity::Error);
    }
    if let Some(idx) = line.find(" - warning TS") {
        return parse_anchored_header(line, idx, Severity::Warning);
    }
    // No location prefix — try the bare form. Must START with
    // `error TS` / `warning TS` so we don't match diagnostic message
    // bodies that happen to mention the substring later.
    if let Some(rest) = line.strip_prefix("error TS") {
        return parse_bare_header(rest, Severity::Error);
    }
    if let Some(rest) = line.strip_prefix("warning TS") {
        return parse_bare_header(rest, Severity::Warning);
    }
    None
}

fn parse_anchored_header(line: &str, sep_idx: usize, severity: Severity) -> Option<RawDiagnostic> {
    // Left of separator: `<file>:<line>:<col>`.
    let location = &line[..sep_idx];
    let (file_str, line_no, col_no) = split_location(location)?;

    // Right of separator: `error TS<code>: <message>` (or warning).
    let after = &line[sep_idx + 3..]; // strip " - "
    let after = after.strip_prefix(match severity {
        Severity::Error => "error TS",
        Severity::Warning => "warning TS",
        // Unreachable: tsgo CLI never prints a "hint TS" header.
        // The Hint variant is only assigned post-parse by callers
        // who reclassify codes (lib.rs's `--include-suggestions`
        // pass).
        Severity::Hint => unreachable!("tsgo never emits a 'hint' header"),
    })?;
    let colon_idx = after.find(": ")?;
    let code: u32 = after[..colon_idx].parse().ok()?;
    let message = after[colon_idx + 2..].trim().to_string();

    Some(RawDiagnostic {
        file: PathBuf::from(file_str),
        line: line_no,
        column: col_no,
        severity,
        code,
        message,
        span_length: None,
        chain: Vec::new(),
    })
}

/// Parse the bare-form tail after the `error TS` / `warning TS` prefix
/// has already been stripped. Returned diagnostic has empty `file` and
/// zero line/column.
fn parse_bare_header(rest: &str, severity: Severity) -> Option<RawDiagnostic> {
    let colon_idx = rest.find(": ")?;
    let code: u32 = rest[..colon_idx].parse().ok()?;
    let message = rest[colon_idx + 2..].trim().to_string();
    Some(RawDiagnostic {
        file: PathBuf::new(),
        line: 0,
        column: 0,
        severity,
        code,
        message,
        span_length: None,
        chain: Vec::new(),
    })
}

/// Split `path/to/file.ts:LINE:COL` into its parts.
///
/// Path may contain colons (e.g. on Windows `C:`), so we anchor on the
/// trailing two `:NUMBER:NUMBER` pieces.
fn split_location(location: &str) -> Option<(&str, u32, u32)> {
    let last_colon = location.rfind(':')?;
    let col: u32 = location[last_colon + 1..].parse().ok()?;
    let middle = &location[..last_colon];
    let prev_colon = middle.rfind(':')?;
    let line: u32 = middle[prev_colon + 1..].parse().ok()?;
    let file = &middle[..prev_colon];
    Some((file, line, col))
}

/// If the line contains an underline (whitespace + `~~~~~~`), return the
/// number of `~` chars. Otherwise None.
fn parse_underline(line: &str) -> Option<u32> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('~') {
        let count = trimmed.chars().take_while(|&c| c == '~').count();
        if trimmed[count..].trim().is_empty() {
            Some(count as u32)
        } else {
            None
        }
    } else {
        None
    }
}

/// Strip ANSI escape sequences (ESC [ ... letter). Conservative: handles
/// CSI sequences which is what tsc/tsgo use for color.
///
/// Byte-indexing is safe: ESC (0x1b), `[` (0x5b), and CSI terminators
/// (0x40..=0x7e) are all ASCII, and in valid UTF-8 an ASCII byte can
/// only appear at a char boundary. Non-ESC runs are copied as string
/// slices so multibyte chars in filenames/messages survive intact.
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut run_start = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            out.push_str(&input[run_start..i]);
            i += 2;
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
            if i < bytes.len() {
                i += 1; // skip terminator
            }
            run_start = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&input[run_start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_error_diagnostic() {
        let stdout =
            "src/Index.ts:5:8 - error TS2322: Type 'string' is not assignable to type 'number'.";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        let d = &diags[0];
        assert_eq!(d.file, PathBuf::from("src/Index.ts"));
        assert_eq!(d.line, 5);
        assert_eq!(d.column, 8);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, 2322);
        assert!(d.message.contains("not assignable"));
        assert_eq!(d.span_length, None);
    }

    #[test]
    fn recovers_span_from_underline() {
        let stdout = "\
src/foo.ts:1:5 - error TS2322: bad
\x20\x20
\x20\x201 const xy = 1;
\x20\x20  ~~~~~~
";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].span_length, Some(6));
    }

    #[test]
    fn parses_warning_severity() {
        let stdout =
            "src/foo.ts:3:1 - warning TS6133: 'x' is declared but its value is never read.";
        let diags = parse(stdout);
        assert_eq!(diags[0].severity, Severity::Warning);
        assert_eq!(diags[0].code, 6133);
    }

    #[test]
    fn parses_multiple_diagnostics_separated_by_blank_lines() {
        let stdout = "\
src/a.ts:1:1 - error TS1000: a
src/b.ts:2:2 - error TS2000: b
src/c.ts:3:3 - warning TS3000: c
";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 3);
        assert_eq!(diags[0].code, 1000);
        assert_eq!(diags[1].code, 2000);
        assert_eq!(diags[2].code, 3000);
    }

    #[test]
    fn ignores_non_diagnostic_lines() {
        let stdout = "\
Found 0 errors. Watching for file changes.

random other tsgo banter
src/x.ts:1:1 - error TS1: actual
also ignored
";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, 1);
    }

    #[test]
    fn split_location_handles_colon_in_windows_path() {
        let (file, line, col) = split_location("C:\\src\\foo.ts:5:8").unwrap();
        assert_eq!(file, "C:\\src\\foo.ts");
        assert_eq!(line, 5);
        assert_eq!(col, 8);
    }

    #[test]
    fn an_excerpt_gives_the_end_of_a_problem_over_several_lines() {
        let stdout = "\
src/a.svelte:8:22 - error TS2558: Expected 0 type arguments, but got 1.

 8   const x = make<{
                    ~
 9     a: string
   ~~~~~~~~~~~~~
...
12   }>()
   ~

  src/b.ts:3:1
    3 export function make() {}
      ~~~~~~
    declared here.

src/c.ts:1:7 - error TS2322: Type 'string' is not assignable to type 'number'.

1 const n: number = 'x';
        ~
";
        assert_eq!(parse(stdout).len(), 2);
        // The first ends past the `}` of line 12; the second at its
        // own one-character underline.
        assert_eq!(excerpt_ends(stdout), vec![Some((12, 2)), Some((1, 8))]);
    }

    #[test]
    fn strips_ansi_color_codes() {
        let stripped = strip_ansi("\x1b[31merror\x1b[0m here");
        assert_eq!(stripped, "error here");
    }

    #[test]
    fn parses_diagnostic_inside_colored_output() {
        let stdout = "\x1b[31msrc/x.ts\x1b[0m:1:1 - error TS1: bad";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].file, PathBuf::from("src/x.ts"));
    }

    #[test]
    fn strip_ansi_preserves_multibyte_chars() {
        // Unicode in both the ANSI-wrapped and plain regions.
        let stripped = strip_ansi("\x1b[31mτ\x1b[0m — naïve résumé 日本語");
        assert_eq!(stripped, "τ — naïve résumé 日本語");
    }

    #[test]
    fn parses_diagnostic_with_unicode_path_and_message() {
        let stdout = "src/日本語/Café.ts:1:1 - error TS1: naïve résumé τ";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].file, PathBuf::from("src/日本語/Café.ts"));
        assert_eq!(diags[0].message, "naïve résumé τ");
    }

    #[test]
    fn parses_bare_form_global_error() {
        // tsgo prints config-level errors without a `<file>:<line>:<col> - `
        // prefix. Verified against `tsgo --project <bad-config>`:
        //   error TS18003: No inputs were found in config file '...'.
        let stdout = "\
error TS18003: No inputs were found in config file '/x/tsconfig.json'. Specified 'include' paths were '[\"./does-not-exist.ts\"]' and 'exclude' paths were '[]'.
";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        let d = &diags[0];
        assert_eq!(d.file, PathBuf::new(), "bare-form file is empty sentinel");
        assert_eq!(d.line, 0);
        assert_eq!(d.column, 0);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(d.code, 18003);
        assert!(d.message.contains("No inputs were found"));
    }

    #[test]
    fn parses_bare_form_global_warning() {
        let stdout = "warning TS9999: hypothetical bare warning";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Warning);
        assert_eq!(diags[0].code, 9999);
        assert_eq!(diags[0].file, PathBuf::new());
    }

    #[test]
    fn bare_form_does_not_latch_onto_following_underline() {
        // A bare diagnostic immediately followed by a file-anchored one
        // whose frame carries an underline must not borrow that span: a
        // bare diagnostic has no source context line of its own.
        let stdout = "\
error TS18003: No inputs were found.
src/foo.ts:1:5 - error TS2322: bad
\x20\x201 const xy = 1;
\x20\x20  ~~~~~~
";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].code, 18003);
        assert_eq!(diags[0].span_length, None);
        assert_eq!(diags[1].code, 2322);
        assert_eq!(diags[1].span_length, Some(6));
    }

    #[test]
    fn bare_form_does_not_match_diagnostic_message_bodies() {
        // The substring `error TS` can appear inside diagnostic *messages*
        // (e.g. a TS6082 banner). The bare parser must require the line
        // to START with the prefix so we don't double-count message body
        // text as new diagnostics.
        let stdout = "\
src/foo.ts:1:1 - error TS6082: error TS2322 mentioned in this message body
";
        let diags = parse(stdout);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, 6082);
        assert_eq!(diags[0].file, PathBuf::from("src/foo.ts"));
    }
}
