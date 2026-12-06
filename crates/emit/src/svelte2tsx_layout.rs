//! svelte2tsx's layout around the render function, for the content
//! mapper.
//!
//! svelte2tsx closes the render function on the line of its `return`
//! (`events: {} }}`) and writes the default export right after it.
//! Our emit declares the component's type (`$$IsomorphicComponent` and
//! friends) between the two. That only matters for a component whose
//! virtual code doesn't parse, where svelte2tsx copies text that breaks
//! a string: TypeScript then reads everything after the break as the
//! rest of an object literal, and which syntax errors it reports, and
//! where, depends on the text that follows. So in mapper mode those
//! declarations move above the render function (types and function
//! declarations are hoisted, so nothing else changes) and the closing
//! `}` joins the `return` line.

use crate::{LineMapEntry, TokenMapEntry};

/// Where the default export starts, at the start of a line.
const DEFAULT_EXPORT: &str = "\nconst __svn_component_default";

/// Rearrange `text` as described above, given the byte offset where the
/// render function's line starts and where its closing `}\n` starts,
/// keeping both maps pointing at the same text. Leaves everything as
/// it is when the text doesn't have that shape.
pub(crate) fn render_function_last(
    text: &mut String,
    line_map: &mut [LineMapEntry],
    token_map: &mut [TokenMapEntry],
    function_start: usize,
    close: usize,
) {
    let Some(export) = text
        .get(close..)
        .and_then(|rest| rest.find(DEFAULT_EXPORT))
        .map(|at| close + at + 1)
    else {
        return;
    };
    let starts_function = text
        .get(function_start..)
        .is_some_and(|rest| rest.starts_with("function ") || rest.starts_with("async function "));
    if !starts_function
        || !text[close..].starts_with("}\n")
        || close == 0
        || text.as_bytes()[close - 1] != b'\n'
    {
        return;
    }
    // A: [0, function_start)  B: [function_start, close)  `}\n`
    // C: [close + 2, export)  D: [export, len)
    // becomes A C B-without-its-last-newline `}\n` D.
    let moved = close + 2..export;
    let moved_len = moved.len();
    let new_text = format!(
        "{}{}{}}}\n{}",
        &text[..function_start],
        &text[moved.clone()],
        &text[function_start..close - 1],
        &text[export..]
    );
    let byte = |at: usize| -> usize {
        if at < function_start {
            at
        } else if at < close {
            at + moved_len
        } else if at < close + 2 {
            // The `}` and its newline.
            at + moved_len - 1
        } else if at < export {
            at - (close + 2) + function_start
        } else {
            at - 1
        }
    };
    for entry in token_map.iter_mut() {
        let start = entry.overlay_byte_start as usize;
        let end = entry.overlay_byte_end as usize;
        entry.overlay_byte_start = byte(start) as u32;
        entry.overlay_byte_end = if end > start {
            (byte(end - 1) + 1) as u32
        } else {
            byte(start) as u32
        };
    }
    let lines_before = |at: usize| text[..at].matches('\n').count() as u32;
    let (a, b, c) = (
        lines_before(function_start),
        lines_before(close),
        lines_before(export),
    );
    let moved_lines = c - (b + 1);
    // 1-based lines: A is 1..=a, B is a+1..=b, `}` is b+1, C is
    // b+2..=c, D from c+1.
    let line = |n: u32| -> u32 {
        if n <= a {
            n
        } else if n <= b {
            n + moved_lines
        } else if n == b + 1 {
            b + moved_lines
        } else if n <= c {
            n - (b + 1) + a
        } else {
            n - 1
        }
    };
    for entry in line_map.iter_mut() {
        let length = entry.overlay_end_line - entry.overlay_start_line;
        entry.overlay_start_line = line(entry.overlay_start_line);
        entry.overlay_end_line = entry.overlay_start_line + length;
    }
    *text = new_text;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_the_declarations_above_and_closes_on_the_return_line() {
        let mut text = String::from(
            "// header\nfunction r() {\n    x;\n    return { a: 1 };\n}\nr;\ninterface I {}\nconst __svn_component_default: I = null as any;\nexport default __svn_component_default;\n",
        );
        let function_start = text.find("function").unwrap();
        let close = text.find("}\nr;").unwrap();
        let x = text.find("x;").unwrap() as u32;
        let i = text.find("interface").unwrap() as u32;
        let mut token_map = vec![
            TokenMapEntry {
                overlay_byte_start: x,
                overlay_byte_end: x + 1,
                source_byte_start: 10,
                source_byte_end: 11,
                sourcemap_only: false,
            },
            TokenMapEntry {
                overlay_byte_start: i,
                overlay_byte_end: i + 9,
                source_byte_start: 0,
                source_byte_end: 0,
                sourcemap_only: false,
            },
        ];
        let mut line_map = vec![LineMapEntry {
            overlay_start_line: 3,
            overlay_end_line: 4,
            source_start_line: 7,
        }];
        render_function_last(
            &mut text,
            &mut line_map,
            &mut token_map,
            function_start,
            close,
        );
        assert_eq!(
            text,
            "// header\nr;\ninterface I {}\nfunction r() {\n    x;\n    return { a: 1 };}\nconst __svn_component_default: I = null as any;\nexport default __svn_component_default;\n"
        );
        let at = |entry: &TokenMapEntry| {
            &text[entry.overlay_byte_start as usize..entry.overlay_byte_end as usize]
        };
        assert_eq!(at(&token_map[0]), "x");
        assert_eq!(at(&token_map[1]), "interface");
        assert_eq!(line_map[0].overlay_start_line, 5);
        assert_eq!(text.lines().nth(4), Some("    x;"));
    }
}
