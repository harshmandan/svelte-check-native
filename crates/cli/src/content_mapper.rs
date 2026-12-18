//! Our emitter as a TypeScript 7.1 content mapper: the binary's hidden
//! `--content-mapper` mode, which the TypeScript 7 mode names in the
//! package it points the project's `contentMappers` at.
//!
//! TypeScript 7.1 runs a content mapper as a child process and asks it,
//! over JSON-RPC on stdio (LSP framing), to turn each `.svelte` file into
//! TypeScript plus span mappings back to the original text
//! (`initialize`, `openProject`, `transform`, `closeProject`). This
//! answers with our own parse → analyze → emit, the transforms running
//! concurrently on a thread pool.
//!
//! The virtual text starts with a `/// <reference path=…>` to each shim
//! the parent run lists in `SVN_MAPPER_SHIMS` (separated like `PATH`),
//! so the emitted helpers resolve without touching the project's
//! `files`, the way svelte2tsx references its own shims.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

/// The shim files every transform references, so the emitted helpers
/// (`__svn_*`) resolve without listing the shims in the tsconfig.
fn shim_references() -> String {
    let Some(list) = std::env::var_os(SHIMS_ENV) else {
        return String::new();
    };
    let paths: Vec<std::path::PathBuf> = std::env::split_paths(&list)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    shim_prefix(&paths)
}

/// The lines the virtual text starts with: svelte2tsx's
/// `///<reference types="svelte" />` (resolved from the component's own
/// location, which brings Svelte's types into the program), then a
/// `/// <reference path=…>` for each shim.
pub(crate) fn shim_prefix(paths: &[std::path::PathBuf]) -> String {
    let mut prefix = String::from("///<reference types=\"svelte\" />\n");
    for p in paths {
        let path = p.to_string_lossy().replace('\\', "/");
        prefix.push_str(&format!("/// <reference path={path:?} />\n"));
    }
    prefix
}

/// The environment variable the parent run lists the shim files in.
pub(crate) const SHIMS_ENV: &str = "SVN_MAPPER_SHIMS";

fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line
            .to_ascii_lowercase()
            .strip_prefix("content-length:")
            .map(|v| v.trim().to_string())
        {
            length = v.parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn write_message(out: &Mutex<std::io::Stdout>, value: &Value) {
    let body = value.to_string();
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = out.flush();
}

/// `[virtualStart, virtualLength, originalStart, originalLength, kind]`,
/// byte offsets (the mapper asks for utf-8 positions). Kind 0 is a
/// verbatim span, 1 an atom (lengths and text may differ).
fn mappings(source: &str, emitted: &svn_emit::EmitOutput) -> Vec<[u32; 5]> {
    let ts = emitted.typescript.as_str();
    let ov = &emitted.overlay_line_starts;
    let src = &emitted.source_line_starts;
    let line_text = |starts: &[u32], text: &str, line: u32| -> Option<(u32, u32)> {
        let i = line.checked_sub(1)? as usize;
        let start = *starts.get(i)?;
        let end = starts.get(i + 1).copied().unwrap_or(text.len() as u32);
        let mut end = end.min(text.len() as u32);
        while end > start && matches!(text.as_bytes()[end as usize - 1], b'\n' | b'\r') {
            end -= 1;
        }
        Some((start, end))
    };
    let mut out: Vec<[u32; 5]> = Vec::new();
    for e in &emitted.line_map {
        for n in e.overlay_start_line..e.overlay_end_line {
            let m = e.source_start_line + (n - e.overlay_start_line);
            let (Some((vs, ve)), Some((ss, se))) =
                (line_text(ov, ts, n), line_text(src, source, m))
            else {
                continue;
            };
            let (vt, st) = (
                &ts[vs as usize..ve as usize],
                &source[ss as usize..se as usize],
            );
            if vt == st {
                if ve > vs {
                    out.push([vs, ve - vs, ss, se - ss, 0]);
                }
            } else if let Some(off) = vt.find(st.trim_start()).filter(|_| !st.trim().is_empty()) {
                // Same code, different indentation.
                let lead = (st.len() - st.trim_start().len()) as u32;
                let len = st.trim_start().len() as u32;
                out.push([vs + off as u32, len, ss + lead, len, 0]);
            } else if let Some(off) = st.find(vt.trim()).filter(|_| !vt.trim().is_empty()) {
                // The emitted line is part of the source line (a trailing
                // comment or a sibling statement left behind).
                let lead = (vt.len() - vt.trim_start().len()) as u32;
                let len = vt.trim().len() as u32;
                out.push([vs + lead, len, ss + off as u32, len, 0]);
            } else if let Some(runs) =
                inserted_into(vt, st.trim()).filter(|_| !st.trim().is_empty())
            {
                // The source line with text inserted (the `$:` comma-list
                // rewrite): each source stretch keeps its own place.
                let lead = (st.len() - st.trim_start().len()) as u32;
                for (v, s, len) in runs {
                    out.push([vs + v, len, ss + lead + s, len, 0]);
                }
            } else if let Some(spans) = aligned_spans(vt, st) {
                // A rewritten line (`export let x;` with its kit type
                // inserted, say): the source text it keeps maps as it
                // stands, as svelte2tsx's chunks do, and text inserted
                // before an identifier is an atom of the empty range there.
                for [v, vl, s, sl, kind] in spans {
                    out.push([vs + v, vl, ss + s, sl, kind]);
                }
            } else if ve > vs && se > ss {
                out.push([vs, ve - vs, ss, se - ss, 1]);
            }
        }
    }
    for t in emitted.token_map.iter().filter(|t| !t.sourcemap_only) {
        let (vs, ve, ss, se) = (
            t.overlay_byte_start,
            t.overlay_byte_end,
            t.source_byte_start,
            t.source_byte_end,
        );
        if ve <= vs || se < ss || ve as usize > ts.len() || se as usize > source.len() {
            continue;
        }
        let same = ts.get(vs as usize..ve as usize) == source.get(ss as usize..se as usize);
        // Generated text anchored on the one source character next to
        // it imitates svelte2tsx's sourcemap, which ties inserted text to
        // its neighbour; its span map leaves inserted text unmapped. Text
        // anchored on an empty source range is an atom of svelte2tsx's
        // span map too, and stays.
        if !same && se - ss == 1 && ve - vs > 1 {
            continue;
        }
        out.push([vs, ve - vs, ss, se - ss, if same { 0 } else { 1 }]);
    }
    // TypeScript refuses a span that starts or ends inside a character
    // (a token mapped to the first byte of a no-break space), so each is
    // widened to whole characters on both sides.
    for m in &mut out {
        let (vs, ve) = char_bounds(ts, m[0], m[0] + m[1]);
        let (ss, se) = char_bounds(source, m[2], m[2] + m[3]);
        if (vs, ve, ss, se) != (m[0], m[0] + m[1], m[2], m[2] + m[3]) {
            let same = ve - vs == se - ss
                && ts.get(vs as usize..ve as usize) == source.get(ss as usize..se as usize);
            *m = [vs, ve - vs, ss, se - ss, if same { 0 } else { 1 }];
        }
    }
    // Code inside ignore markers stays unmapped, as svelte2tsx leaves
    // its own: TypeScript then marks a problem there as in virtual code,
    // and the check drops it. Spans are cut around the region.
    let ignored = ignore_regions(ts);
    if !ignored.is_empty() {
        out = out
            .into_iter()
            .flat_map(|m| clip_ignored(m, &ignored))
            .collect();
    }
    // svelte2tsx maps the default export's `const <name>` to the empty
    // start of the file (go to definition of a default import lands
    // there). Besides that, it is a span after the last template span,
    // and TypeScript reads a position just past the last span of a file
    // as part of it: without one after it, a problem right behind the
    // template's last span would map there instead of into virtual code.
    if let Some(at) = ts.find(DEFAULT_EXPORT_DECLARATION) {
        out.push([at as u32, DEFAULT_EXPORT_DECLARATION.len() as u32, 0, 0, 1]);
    }
    innermost_spans(out)
}

/// Whether svelte2tsx converts the component to TypeScript: a script
/// its tag pattern finds (an exact `</script>` closes it) that is one of
/// the component's top-level scripts has `lang="ts"` or
/// `lang="typescript"` (`getScriptExtension`, the attributes read by
/// `parseAttributes`).
fn scripts_are_typescript(
    doc: &svn_parser::Document<'_>,
    source: &str,
    isolated_declarations: bool,
) -> bool {
    let top_level: Vec<u32> = [doc.instance_script.as_ref(), doc.module_script.as_ref()]
        .into_iter()
        .flatten()
        .map(|script| script.open_tag_range.start)
        .collect();
    let tags: Vec<_> = crate::fallback_transpile::verbatim_script_tags(source)
        .into_iter()
        .filter(|(attrs, _)| top_level.contains(&((attrs.start - "<script".len()) as u32)))
        .collect();
    // A component without a script is TypeScript for a project with
    // `isolatedDeclarations`, where svelte2tsx annotates its export.
    if tags.is_empty() {
        return isolated_declarations;
    }
    tags.into_iter().any(|(attrs, _)| {
        svelte2tsx_attributes(&source[attrs])
            .iter()
            .rev()
            .find(|(name, _)| name == "lang")
            .is_some_and(|(_, value)| matches!(value.as_deref(), Some("ts" | "typescript")))
    })
}

/// The script the mapper's fallback hands TypeScript, and whether it is
/// TypeScript: svelte2tsx's `extractScriptTags` without a parse, which
/// finds the tags with its own pattern, reads their attributes with
/// `parseAttributes` and takes the instance script, else the module
/// script (`context="module"` or a `module` attribute).
fn fallback_script(source: &str) -> Option<(svn_core::Range, bool)> {
    let mut instance = None;
    let mut module = None;
    for (attrs, content) in crate::fallback_transpile::verbatim_script_tags(source) {
        let attrs = svelte2tsx_attributes(&source[attrs]);
        let value = |name: &str| {
            attrs
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_deref())
        };
        let is_module = value("context") == Some(Some("module")) || value("module") == Some(None);
        let ts = matches!(value("lang"), Some(Some("ts" | "typescript")));
        let found = (
            svn_core::Range::new(content.start as u32, content.end as u32),
            ts,
        );
        if module.is_none() && is_module {
            module = Some(found);
        } else if instance.is_none() {
            instance = Some(found);
        }
    }
    instance.or(module)
}

/// svelte2tsx's `parseAttributes`: every `[\w-$]+` run is a name, with
/// the value a directly following `="…"`, `='…'` or `=…` gives it.
fn svelte2tsx_attributes(text: &str) -> Vec<(String, Option<String>)> {
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '$');
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(is_name) {
        rest = &rest[start..];
        let end = rest.find(|c: char| !is_name(c)).unwrap_or(rest.len());
        let name = rest[..end].to_string();
        rest = &rest[end..];
        let mut value = None;
        if let Some(after) = rest.strip_prefix('=') {
            let quoted = after
                .chars()
                .next()
                .filter(|q| *q == '"' || *q == '\'')
                .and_then(|q| after[1..].find(q).map(|close| (q, close)));
            if let Some((_, close)) = quoted {
                value = Some(after[1..1 + close].to_string());
                rest = &after[close + 2..];
            } else {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                if end > 0 {
                    value = Some(after[..end].to_string());
                    rest = &after[end..];
                }
            }
        }
        // An empty value is no value (`match[2] || match[3] || match[4]`).
        out.push((name, value.filter(|v| !v.is_empty())));
    }
    out
}

/// The declaration of the component every emit exports as default.
const DEFAULT_EXPORT_DECLARATION: &str = "const __svn_component_default";

/// The name the emit gives the component it exports as default.
const EMITTED_COMPONENT_NAME: &str = "__svn_component_default";

/// Global types svelte2tsx's own export code names: a component called
/// like one keeps the suffix, so its `type <Name>` doesn't hide them.
const RESERVED_COMPONENT_NAMES: [&str; 10] = [
    "Record",
    "ReturnType",
    "InstanceType",
    "Awaited",
    "CustomEvent",
    "HTMLElementEventMap",
    "WindowEventMap",
    "HTMLBodyElementEventMap",
    "SvelteComponent",
    "SvelteComponentTyped",
];

/// Give the default export the name svelte2tsx's content mapper gives
/// it: the component's file name in Pascal case, with svelte2tsx's
/// suffix when that name is taken (`resolveComponentClassName`).
/// TypeScript words some errors by it: a named import the component
/// doesn't have is "Did you mean 'Button'?" when the names are close.
/// The spans after a renamed place move with it.
fn name_default_export(file: &Path, text: &mut String, mappings: &mut [[u32; 5]]) {
    let Some(base) = class_name_from_filename(file) else {
        return;
    };
    let Some(declared) = text.find(DEFAULT_EXPORT_DECLARATION) else {
        return;
    };
    let taken = RESERVED_COMPONENT_NAMES.contains(&base.as_str())
        || contains_identifier(&text[..declared], &base);
    let name = if taken {
        format!("{base}__SvelteComponent_")
    } else {
        base
    };
    let places: Vec<usize> = text
        .match_indices(EMITTED_COMPONENT_NAME)
        .map(|(at, _)| at)
        .collect();
    let (old, new) = (EMITTED_COMPONENT_NAME.len() as i64, name.len() as i64);
    for mapping in mappings.iter_mut() {
        let (start, end) = (mapping[0] as usize, (mapping[0] + mapping[1]) as usize);
        let before = places.iter().filter(|at| **at < start).count() as i64;
        let inside = places
            .iter()
            .filter(|at| start <= **at && **at < end)
            .count() as i64;
        mapping[0] = (i64::from(mapping[0]) + before * (new - old)) as u32;
        mapping[1] = (i64::from(mapping[1]) + inside * (new - old)) as u32;
    }
    *text = text.replace(EMITTED_COMPONENT_NAME, &name);
}

/// svelte2tsx's `classNameFromFilename`: the file name up to its first
/// dot, without the characters a tag name can't have, from its first
/// letter on, in Pascal case (each `-` or `_` separated part
/// capitalised). `None` for a name with nothing to go by.
fn class_name_from_filename(file: &Path) -> Option<String> {
    let name = file.file_name()?.to_str()?;
    let stem = name.split('.').next()?;
    let valid: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let first_letter = valid.find(|c: char| c.is_ascii_alphabetic());
    let rest = first_letter.map_or("", |at| &valid[at..]);
    let mut pascal = String::with_capacity(rest.len() + 1);
    if first_letter.is_none() {
        pascal.push('A');
    }
    for part in rest.split(['-', '_']).filter(|part| !part.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            pascal.push(first.to_ascii_uppercase());
            pascal.push_str(chars.as_str());
        }
    }
    Some(pascal)
}

/// svelte2tsx's `containsIdentifier`: whether `name` is an identifier
/// somewhere in `code`, or mentioned in a JSDoc comment. Strings,
/// regular expressions, other comments, a property access (`.Name`)
/// and the imported side of `import { Name as Alias }` don't count.
fn contains_identifier(code: &str, name: &str) -> bool {
    if !code.contains(name) {
        return false;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mentions = |text: &str| {
        text.match_indices(name).any(|(at, _)| {
            !text[..at].chars().next_back().is_some_and(is_word)
                && !text[at + name.len()..].chars().next().is_some_and(is_word)
        })
    };
    #[derive(Clone, Copy, PartialEq)]
    enum Prev {
        Other,
        Dot,
        As,
        /// What an expression can end with: a `/` after it divides.
        Value,
    }
    #[derive(PartialEq)]
    enum Import {
        None,
        Clause,
        Named,
    }
    let bytes = code.as_bytes();
    let mut i = 0;
    let mut prev = Prev::Other;
    let mut import = Import::None;
    // Brace depth inside each open template literal's `${ … }`.
    let mut templates: Vec<u32> = Vec::new();
    let mut pending_import_match = false;
    // Scan a template literal's text from `i` to its end or its next
    // `${`; `true` when it ended.
    let template_text = |i: &mut usize| loop {
        match bytes.get(*i) {
            None => return true,
            Some(b'\\') => *i += 2,
            Some(b'`') => {
                *i += 1;
                return true;
            }
            Some(b'$') if bytes.get(*i + 1) == Some(&b'{') => {
                *i += 2;
                return false;
            }
            Some(_) => *i += 1,
        }
    };
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i = code[i..].find('\n').map_or(bytes.len(), |n| i + n);
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = code[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |n| i + 2 + n + 2);
            let comment = &code[i..end];
            if comment.starts_with("/**") && mentions(comment) {
                return true;
            }
            i = end;
            continue;
        }
        // From here on the token is no trivia.
        let mut now = Prev::Other;
        let mut is_as = false;
        let mut matched = false;
        let token_start = i;
        if c == b'\'' || c == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != c && bytes[i] != b'\n' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(bytes.len());
            now = Prev::Value;
        } else if c == b'`' {
            i += 1;
            if template_text(&mut i) {
                now = Prev::Value;
            } else {
                templates.push(0);
            }
        } else if c == b'/' && prev != Prev::Value {
            // A regular expression: to its closing `/`, classes whole.
            i += 1;
            let mut in_class = false;
            while i < bytes.len() && bytes[i] != b'\n' {
                match bytes[i] {
                    b'\\' => i += 1,
                    b'[' => in_class = true,
                    b']' => in_class = false,
                    b'/' if !in_class => break,
                    _ => {}
                }
                i += 1;
            }
            i = (i + 1).min(bytes.len());
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            now = Prev::Value;
        } else if is_word(c as char) || c >= 0x80 {
            while i < bytes.len() && (is_word(bytes[i] as char) || bytes[i] >= 0x80) {
                i += 1;
            }
            let word = &code[token_start..i];
            now = Prev::Value;
            if word == "as" {
                is_as = true;
                now = Prev::As;
            } else if word == "import" && prev != Prev::Dot && templates.is_empty() {
                import = Import::Clause;
                now = Prev::Other;
            } else if word == name && prev != Prev::Dot && !c.is_ascii_digit() {
                matched = true;
            } else if matches!(word, "return" | "typeof" | "case" | "in" | "of" | "void") {
                now = Prev::Other;
            }
        } else {
            i += 1;
            match c {
                b'.' => now = Prev::Dot,
                b'?' if bytes.get(i) == Some(&b'.') => {
                    i += 1;
                    now = Prev::Dot;
                }
                b')' | b']' => now = Prev::Value,
                b'{' => {
                    if let Some(depth) = templates.last_mut() {
                        *depth += 1;
                    } else if import == Import::Clause {
                        import = Import::Named;
                    }
                }
                b'}' => match templates.last_mut() {
                    Some(0) => {
                        if template_text(&mut i) {
                            templates.pop();
                            now = Prev::Value;
                        }
                    }
                    Some(depth) => *depth -= 1,
                    None => {
                        if import == Import::Named {
                            import = Import::None;
                        }
                    }
                },
                _ => {}
            }
            if templates.is_empty() && import == Import::Clause && !matches!(c, b',' | b'{') {
                import = Import::None;
            }
        }
        // `import { Name as Alias }` names nothing called `Name` here:
        // the match waits for the token after it.
        if pending_import_match {
            if is_as {
                pending_import_match = false;
            } else {
                return true;
            }
        }
        if matched {
            if import == Import::Named && prev != Prev::As {
                pending_import_match = true;
            } else {
                return true;
            }
        }
        prev = now;
    }
    pending_import_match
}

/// `start..end` widened to the character boundaries around it in `text`.
fn char_bounds(text: &str, start: u32, end: u32) -> (u32, u32) {
    let mut start = (start as usize).min(text.len());
    let mut end = (end as usize).min(text.len()).max(start);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    while !text.is_char_boundary(end) {
        end += 1;
    }
    (start as u32, end as u32)
}

/// When `emitted` is `source` with only text inserted, the stretches of
/// `source` in it as `(emitted offset, source offset, length)`, matched
/// leftmost.
fn inserted_into(emitted: &str, source: &str) -> Option<Vec<(u32, u32, u32)>> {
    let (e, s) = (emitted.as_bytes(), source.as_bytes());
    let mut runs: Vec<(u32, u32, u32)> = Vec::new();
    let mut i = 0;
    for (j, &b) in s.iter().enumerate() {
        while i < e.len() && e[i] != b {
            i += 1;
        }
        if i == e.len() {
            return None;
        }
        match runs.last_mut() {
            Some((v, from, len)) if *v + *len == i as u32 && *from + *len == j as u32 => *len += 1,
            _ => runs.push((i as u32, j as u32, 1)),
        }
        i += 1;
    }
    Some(runs)
}

/// The spans of an emitted line `emitted` that rewrites the source line
/// `source`: each stretch of at least three characters the two share,
/// in order (a longest common subsequence), maps verbatim; text the
/// emitted line inserts right before such a stretch that starts an
/// identifier in the source is an atom of the empty range there (the
/// prepended-to-identifier rule of svelte2tsx's span map, whose script
/// identifiers are all source spans). `None` when they share no such
/// stretch, or the lines are too long to align.
fn aligned_spans(emitted: &str, source: &str) -> Option<Vec<[u32; 5]>> {
    const MIN_RUN: usize = 3;
    let (e, s) = (emitted.as_bytes(), source.as_bytes());
    if e.is_empty() || s.is_empty() || e.len().saturating_mul(s.len()) > 4_000_000 {
        return None;
    }
    // The longest common stretch first, then the same on each side of it
    // (the matching blocks of a sequence matcher).
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    let mut pending = vec![(0, e.len(), 0, s.len())];
    while let Some((e0, e1, s0, s1)) = pending.pop() {
        let (mut best_i, mut best_j, mut best_len) = (0, 0, 0);
        let mut prev = vec![0usize; s1 - s0 + 1];
        for (i, &byte) in e.iter().enumerate().take(e1).skip(e0) {
            let mut row = vec![0usize; s1 - s0 + 1];
            for j in s0..s1 {
                if byte == s[j] {
                    let len = prev[j - s0] + 1;
                    row[j - s0 + 1] = len;
                    if len > best_len {
                        (best_i, best_j, best_len) = (i + 1 - len, j + 1 - len, len);
                    }
                }
            }
            prev = row;
        }
        if best_len < MIN_RUN {
            continue;
        }
        runs.push((best_i, best_j, best_len));
        pending.push((e0, best_i, s0, best_j));
        pending.push((best_i + best_len, e1, best_j + best_len, s1));
    }
    runs.sort_unstable();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    let mut spans = Vec::new();
    let mut emitted_end = 0usize;
    for (mut i, mut j, mut len) in runs {
        // A stretch that opens with whitespace before an identifier,
        // right after inserted text: the whitespace goes with the
        // inserted text, so the identifier is what it is prepended to.
        let blank = s[j..j + len]
            .iter()
            .take_while(|c| c.is_ascii_whitespace())
            .count();
        if blank > 0 && blank < len && is_ident(s[j + blank]) && i > emitted_end {
            (i, j, len) = (i + blank, j + blank, len - blank);
        }
        if len < MIN_RUN
            || !emitted.is_char_boundary(i)
            || !emitted.is_char_boundary(i + len)
            || !source.is_char_boundary(j)
            || !source.is_char_boundary(j + len)
        {
            continue;
        }
        let starts_identifier = is_ident(s[j]) && (j == 0 || !is_ident(s[j - 1]));
        let inserted = &emitted[emitted_end..i];
        if starts_identifier && !inserted.trim().is_empty() {
            let start = emitted_end + (inserted.len() - inserted.trim_start().len());
            spans.push([start as u32, (i - start) as u32, j as u32, 0, 1]);
        }
        spans.push([i as u32, len as u32, j as u32, len as u32, 0]);
        emitted_end = i + len;
    }
    spans.iter().any(|m| m[4] == 0).then_some(spans)
}

/// Virtual spans must not overlap. The emitter's maps nest (a component
/// instantiation maps to its tag name, the props inside it to their
/// attributes), and the overlay check reads the innermost entry at a
/// position, so the innermost span wins everywhere: an outer span keeps
/// only the stretches no inner span covers. A verbatim piece keeps its
/// offset into the original; an atom piece maps to the atom's whole
/// original range. Among spans of one length, a verbatim one, then the
/// later one (token entries come after whole lines), wins.
fn innermost_spans(spans: Vec<[u32; 5]>) -> Vec<[u32; 5]> {
    use std::collections::BTreeSet;
    let mut bounds: Vec<u32> = spans.iter().flat_map(|m| [m[0], m[0] + m[1]]).collect();
    bounds.sort_unstable();
    bounds.dedup();
    let mut starts: Vec<usize> = (0..spans.len()).collect();
    starts.sort_by_key(|&i| spans[i][0]);
    let mut ends: Vec<usize> = (0..spans.len()).collect();
    ends.sort_by_key(|&i| spans[i][0] + spans[i][1]);
    let rank = |i: usize| (spans[i][1], spans[i][4], usize::MAX - i);
    let mut active: BTreeSet<((u32, u32, usize), usize)> = BTreeSet::new();
    let (mut next_start, mut next_end) = (0, 0);
    let mut out: Vec<[u32; 5]> = Vec::new();
    let mut owner_of_last: Option<usize> = None;
    for window in bounds.windows(2) {
        let (from, to) = (window[0], window[1]);
        while next_end < ends.len() && spans[ends[next_end]][0] + spans[ends[next_end]][1] <= from {
            let i = ends[next_end];
            active.remove(&(rank(i), i));
            next_end += 1;
        }
        while next_start < starts.len() && spans[starts[next_start]][0] <= from {
            let i = starts[next_start];
            if spans[i][0] + spans[i][1] > from {
                active.insert((rank(i), i));
            }
            next_start += 1;
        }
        let Some(&(_, i)) = active.iter().next() else {
            owner_of_last = None;
            continue;
        };
        let [v_start, _, o_start, o_len, kind] = spans[i];
        // A piece continuing the previous one of the same span extends it.
        if owner_of_last == Some(i)
            && let Some(last) = out.last_mut()
            && last[0] + last[1] == from
        {
            last[1] += to - from;
            if kind == 0 {
                last[3] += to - from;
            }
            continue;
        }
        owner_of_last = Some(i);
        if kind == 0 {
            let shift = from - v_start;
            out.push([from, to - from, o_start + shift, to - from, 0]);
        } else {
            out.push([from, to - from, o_start, o_len, kind]);
        }
    }
    out
}

/// The byte ranges of `/*svn:ignore_start*/ … /*svn:ignore_end*/`
/// regions in the virtual text, markers included.
fn ignore_regions(text: &str) -> Vec<(u32, u32)> {
    let (open, close) = (
        svn_typecheck::IGNORE_START_MARKER,
        svn_typecheck::IGNORE_END_MARKER,
    );
    let mut regions = Vec::new();
    let mut from = 0;
    while let Some(start) = text[from..].find(open).map(|i| i + from) {
        let end = text[start..]
            .find(close)
            .map_or(text.len(), |i| start + i + close.len());
        regions.push((start as u32, end as u32));
        from = end;
    }
    regions
}

/// `mapping` without the parts inside `ignored` (sorted, disjoint): a
/// verbatim span keeps its offsets, an atom's pieces each map to its
/// whole original range.
fn clip_ignored(mapping: [u32; 5], ignored: &[(u32, u32)]) -> Vec<[u32; 5]> {
    let [v_start, v_len, o_start, o_len, kind] = mapping;
    let v_end = v_start + v_len;
    let overlapping: Vec<&(u32, u32)> = ignored
        .iter()
        .filter(|(s, e)| *s < v_end && *e > v_start)
        .collect();
    if overlapping.is_empty() {
        return vec![mapping];
    }
    let mut pieces = Vec::new();
    let mut cursor = v_start;
    for (s, e) in overlapping
        .into_iter()
        .chain(std::iter::once(&(v_end, v_end)))
    {
        let piece_end = (*s).min(v_end);
        if piece_end > cursor {
            if kind == 0 {
                let shift = cursor - v_start;
                pieces.push([
                    cursor,
                    piece_end - cursor,
                    o_start + shift,
                    piece_end - cursor,
                    0,
                ]);
            } else {
                // An atom keeps mapping around the region, to its whole
                // original range.
                pieces.push([cursor, piece_end - cursor, o_start, o_len, kind]);
            }
        }
        cursor = cursor.max(*e);
    }
    pieces
}

/// A component's virtual text and its mappings: the shim references,
/// then the emitted TypeScript. `None` when svelte2tsx would refuse the
/// file. Also how the check finds what a diagnostic in unmapped code
/// points at.
/// A component's virtual text and its span mappings.
pub(crate) struct VirtualCode {
    pub text: String,
    pub mappings: Vec<[u32; 5]>,
    /// The ranges TypeScript is told to report nothing in:
    /// `[originalStart, originalLength, virtualStart, virtualEnd, Ignore]`.
    pub directives: Vec<[u32; 5]>,
    /// svelte2tsx failed: the text is the script alone, and TypeScript is
    /// told to ignore it — `(original start, length)`.
    pub ignored_script: Option<(u32, u32)>,
    /// svelte2tsx failed, and why: the mapper reports it as a diagnostic
    /// — `(original start, length, message)`.
    pub parse_failure: Option<(u32, u32, String)>,
    /// svelte2tsx breaks on the component with an error that names no
    /// place in it. svelte-check's mapper passes such an error on, and
    /// TypeScript reports that the mapper failed on the file.
    pub crashed: bool,
}

/// A component's virtual text: the shim references, then the emitted
/// TypeScript. Also how the check finds what a diagnostic in unmapped
/// code points at. Returns whether the component is TypeScript too.
///
/// Where the compiler's parser rejects the component (svelte-check has
/// the mapper parse strictly, without the recovery an editor gets), or
/// svelte2tsx itself fails on it, the mapper falls back to
/// the instance (else module) script alone, verbatim, under an ignore
/// directive: only the Svelte compiler's error is reported.
///
/// What a component's virtual code depends on besides its text: its
/// project's settings.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectSettings {
    /// What the project's Svelte config says of accessors.
    pub accessors: bool,
    /// The project's `isolatedDeclarations` compiler option.
    pub isolated_declarations: bool,
    /// The Svelte config's `namespace` is `foreign`: attribute names
    /// keep their case.
    pub preserve_attribute_case: bool,
    /// The tsconfig's `svelteOptions.namespace`: the namespace of the
    /// element typings, when it is not `svelteHTML`.
    pub typings_namespace: Option<Arc<str>>,
}

pub(crate) fn virtual_code(
    file: &Path,
    source: &str,
    shims: &str,
    project: ProjectSettings,
) -> (Option<VirtualCode>, bool) {
    let (doc, section_errors) = svn_parser::parse_sections(source);
    let (fragment, template_errors) =
        svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
    let is_ts = scripts_are_typescript(&doc, source, project.isolated_declarations);
    // svelte-check tells the mapper not to recover from a template the
    // compiler's parser rejects (`emitOnTemplateError` off): every such
    // error is the fallback's, where an editor would still get code.
    let loose_fatal = section_errors
        .iter()
        .chain(&template_errors)
        .any(svn_parser::ParseError::compiler_rejects);
    let loose_fatal = loose_fatal
        || svn_lint::script_tag_rejected(&doc)
        || svn_lint::template_parse_rejected(&fragment, source);
    let summary = svn_analyze::walk_template(&fragment, source);
    let mut emitted = svn_emit::with_config_accessors(project.accessors, || {
        svn_emit::with_isolated_declarations(project.isolated_declarations, || {
            svn_emit::with_element_typing(
                project.preserve_attribute_case,
                project.typings_namespace.as_deref(),
                || svn_emit::emit_document_with_lang(&doc, &fragment, &summary, file, is_ts),
            )
        })
    });
    if loose_fatal || emitted.rejected_by_svelte2tsx {
        // The parse error, where our parser has one (the check asks the
        // compiler itself for its place and wording); else the error
        // svelte2tsx raises with a range of its own. Without either,
        // svelte2tsx breaks on the component.
        let parse_error = section_errors
            .iter()
            .chain(&template_errors)
            .find(|e| e.compiler_rejects())
            .map(|e| {
                (
                    e.range().start,
                    e.range().end - e.range().start,
                    e.to_string(),
                )
            });
        let conversion_error = emitted
            .conversion_error
            .as_ref()
            .map(|e| (e.start, e.end.saturating_sub(e.start), e.message.clone()));
        let failure = match parse_error.or(conversion_error) {
            Some(failure) => failure,
            None if loose_fatal => (0, 0, "svelte2tsx could not read this component".to_string()),
            None => {
                return (
                    Some(VirtualCode {
                        text: String::new(),
                        mappings: Vec::new(),
                        directives: Vec::new(),
                        ignored_script: None,
                        parse_failure: None,
                        crashed: true,
                    }),
                    is_ts,
                );
            }
        };
        // A component the compiler's parser rejects is read the way the
        // mapper's fallback reads it, with svelte2tsx's tag pattern.
        let (script, is_ts) = if loose_fatal {
            match fallback_script(source) {
                Some((content, ts)) => (Some(content), ts),
                None => (None, false),
            }
        } else {
            let script = doc.instance_script.as_ref().or(doc.module_script.as_ref());
            (script.map(|s| s.content_range), is_ts)
        };
        let code = match script {
            None => VirtualCode {
                text: String::new(),
                mappings: Vec::new(),
                directives: Vec::new(),
                ignored_script: None,
                parse_failure: Some(failure),
                crashed: false,
            },
            Some(content) => {
                let start = content.start;
                let len = content.end - content.start;
                VirtualCode {
                    text: source[content.start as usize..content.end as usize].to_string(),
                    mappings: if len > 0 {
                        vec![[0, len, start, len, 0]]
                    } else {
                        Vec::new()
                    },
                    directives: Vec::new(),
                    ignored_script: (len > 0).then_some((start, len)),
                    parse_failure: Some(failure),
                    crashed: false,
                }
            }
        };
        return (Some(code), is_ts);
    }
    // The shim references go first; shift every virtual offset past them.
    let prefix = shims.len() as u32;
    let mut maps = mappings(source, &emitted);
    for m in &mut maps {
        m[0] += prefix;
    }
    let mut text = String::with_capacity(shims.len() + emitted.typescript.len());
    text.push_str(shims);
    text.push_str(&std::mem::take(&mut emitted.typescript));
    name_default_export(file, &mut text, &mut maps);
    let directives = ignore_directives(&text, &maps);
    (
        Some(VirtualCode {
            text,
            mappings: maps,
            directives,
            ignored_script: None,
            parse_failure: None,
            crashed: false,
        }),
        is_ts,
    )
}

fn transform(
    file: &Path,
    source: &str,
    shims: &str,
    project: ProjectSettings,
) -> Result<Value, String> {
    let (code, is_ts) = virtual_code(file, source, shims, project);
    let extension = if is_ts { ".ts" } else { ".js" };
    let Some(code) = code else {
        return Ok(
            json!({ "text": "", "extension": extension, "mappings": [], "diagnostics": [] }),
        );
    };
    if code.crashed {
        return Err("svelte2tsx cannot convert this component".to_string());
    }
    let mut result = json!({
        "text": code.text,
        "extension": extension,
        "mappings": code.mappings,
        "diagnostics": [],
    });
    // As svelte-check's mapper does: the failure is a diagnostic (one
    // TypeScript counts as syntactic, so it type checks no semantics in
    // the program), which svelte-check then drops for the Svelte
    // compiler's own report of it.
    if let Some((start, length, message)) = &code.parse_failure {
        result["diagnostics"] = json!([{
            "messageText": message,
            "start": start,
            "length": length,
            "code": -1,
        }]);
    }
    if !code.directives.is_empty() {
        result["diagnosticDirectives"] = json!({
            "unusedExpectDirectiveDiagnostics": [],
            "directives": code.directives,
        });
    }
    if let Some((start, len)) = code.ignored_script {
        // `[originalStart, originalLength, virtualStart, virtualEnd, Ignore]`
        result["diagnosticDirectives"] = json!({
            "unusedExpectDirectiveDiagnostics": [],
            "directives": [[start, len, 0, len, 0]],
        });
    }
    Ok(result)
}

/// The ranges of virtual code TypeScript reports no semantic problem
/// in, as svelte2tsx lists them for it (`createIgnoreDirectives`): every
/// ignore region, nested and touching ones merged, without the argument
/// of a hidden store read (a value that is no store is reported there),
/// and the `$` of each reactive statement's label (an unused label).
///
/// TypeScript has to drop these itself. A problem it still counts stops
/// it from writing declarations, and with them the declaration problems
/// svelte-check reports for a project that has `declaration` on.
fn ignore_directives(text: &str, mappings: &[[u32; 5]]) -> Vec<[u32; 5]> {
    // Our own markers, and the ones svelte2tsx writes around a
    // `$$ComponentProps` reference, which our emit writes the same way.
    const MARKERS: [(&str, &str); 2] = [
        (
            svn_typecheck::IGNORE_START_MARKER,
            svn_typecheck::IGNORE_END_MARKER,
        ),
        (
            "/*\u{3a9}ignore_start\u{3a9}*/",
            "/*\u{3a9}ignore_end\u{3a9}*/",
        ),
    ];
    // Opening and closing comments in order; a region without its end
    // is not ignored.
    let mut comments: Vec<(usize, bool, usize)> = Vec::new();
    for (open, close) in MARKERS {
        comments.extend(
            text.match_indices(open)
                .map(|(at, _)| (at, true, open.len())),
        );
        comments.extend(
            text.match_indices(close)
                .map(|(at, _)| (at, false, close.len())),
        );
    }
    comments.sort_unstable();
    let mut regions: Vec<(usize, usize)> = Vec::new();
    let (mut depth, mut region_start) = (0usize, 0usize);
    for (at, opens, len) in comments {
        if opens {
            if depth == 0 {
                region_start = at;
            }
            depth += 1;
        } else if depth > 0 {
            depth -= 1;
            if depth == 0 {
                regions.push((region_start, at + len));
            }
        }
    }
    // The arguments of hidden store reads stay checked.
    const STORE_READ: &str = "__svn_store_get(";
    let keep: Vec<(usize, usize)> = text
        .match_indices(STORE_READ)
        .filter_map(|(at, _)| {
            let start = at + STORE_READ.len();
            let len = text[start..].find(')')?;
            Some((start, start + len))
        })
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (start, end) in regions {
        let mut current = start;
        for &(hole_start, hole_end) in &keep {
            if hole_end <= current || hole_start >= end {
                continue;
            }
            if hole_start > current {
                ranges.push((current, hole_start));
            }
            current = current.max(hole_end);
        }
        if current < end {
            ranges.push((current, end));
        }
    }
    // `$:` at the start of a line, or of the function a reactive
    // expression statement is wrapped in.
    const WRAPPED: &str = ";() => {";
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let mut candidates = vec![line.len() - line.trim_start_matches([' ', '\t']).len()];
        candidates.extend(
            line.match_indices(WRAPPED)
                .map(|(at, _)| at + WRAPPED.len()),
        );
        for at in candidates {
            let rest = &line[at..];
            if rest.starts_with('$') && rest[1..].trim_start().starts_with(':') {
                ranges.push((line_start + at, line_start + at + 1));
            }
        }
        line_start += line.len();
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if last.1 >= start => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    // Where in the original each range's code is attached: the end of
    // the last span before it. Informational.
    let mut spans: Vec<&[u32; 5]> = mappings.iter().collect();
    spans.sort_unstable_by_key(|m| m[0]);
    let (mut next, mut anchor) = (0usize, 0u32);
    merged
        .into_iter()
        .map(|(start, end)| {
            while next < spans.len() && (spans[next][0] + spans[next][1]) as usize <= start {
                anchor = spans[next][2] + spans[next][3];
                next += 1;
            }
            [anchor, 0, start as u32, end as u32, 0]
        })
        .collect()
}

/// Whether byte `offset` of a component's virtual text lies inside an
/// ignore region. TypeScript drops what it finds there itself, as the
/// directives tell it to; the check drops what it still sees.
pub(crate) fn in_ignore_region(text: &str, offset: usize) -> bool {
    ignore_regions(text)
        .iter()
        .any(|(start, end)| (*start as usize) <= offset && offset < (*end as usize))
}

/// The environment variables the check passes for the emit settings
/// it uses itself, so the virtual text it rebuilds is byte for byte
/// the mapper's: the render-name root, and the Svelte major (empty when
/// there is no `svelte` install).
pub(crate) const ROOT_ENV: &str = "SVN_MAPPER_ROOT";
pub(crate) const SVELTE_MAJOR_ENV: &str = "SVN_MAPPER_SVELTE_MAJOR";
/// A private file shared with the parent, so the environment stays bounded
/// regardless of the number of projects or components.
pub(crate) const CONFIGS_ENV: &str = "SVN_MAPPER_CONFIG_FILE";

type ConfigOptions = crate::ts7_svelte_config::MapperOptions;

fn custom_element(endpoint: &str, file: &str) -> std::io::Result<bool> {
    use std::io::Read;
    #[cfg(unix)]
    let mut socket = {
        let stream = std::os::unix::net::UnixStream::connect(endpoint)?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
        stream
    };
    #[cfg(windows)]
    let mut socket = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(endpoint)?;
    socket.write_all(format!("{}\n", json!(file)).as_bytes())?;
    let mut result = [0];
    socket.read_exact(&mut result)?;
    Ok(result[0] == b'1')
}

/// The answer to a `transform` request. A panic becomes an error
/// response: TypeScript waits for an answer to every request and closes
/// the stream only after the last one, so a request left unanswered
/// would leave both processes waiting on each other forever.
fn transform_response(id: Value, transform: impl FnOnce() -> Result<Value, String>) -> Value {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(transform)) {
        Ok(Ok(result)) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        // A component svelte2tsx breaks on: the same answer its mapper
        // gives, which TypeScript reports as the mapper failing.
        Ok(Err(message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": INTERNAL_ERROR, "message": message },
        }),
        Err(panic) => {
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("unknown panic");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": INTERNAL_ERROR,
                    "message": format!("svelte-check-native panicked: {message}"),
                },
            })
        }
    }
}

/// JSON-RPC's code for a failure inside the server.
const INTERNAL_ERROR: i32 = -32603;

/// Serve TypeScript's requests on stdin until it closes the stream.
pub(crate) fn serve(pool: Option<rayon::ThreadPool>) {
    if let Some(root) = std::env::var_os(ROOT_ENV) {
        svn_emit::set_render_hash_root(Path::new(&root));
    }
    let major = std::env::var(SVELTE_MAJOR_ENV)
        .ok()
        .and_then(|v| v.parse().ok());
    svn_emit::set_svelte_major(major);
    svn_emit::set_content_mapper_mode(true);
    let shims: Arc<str> = shim_references().into();
    let configs: std::collections::HashMap<std::path::PathBuf, ConfigOptions> =
        match std::env::var_os(CONFIGS_ENV) {
            Some(path) => match std::fs::read(path)
                .and_then(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))
            {
                Ok(options) => options,
                Err(err) => {
                    eprintln!("Could not read mapper configurations: {err}");
                    return;
                }
            },
            None => Default::default(),
        };
    // Each project TypeScript opened, by its handle: whether its
    // tsconfig's directory has accessors on, and the compiler options
    // it passes on. A project's components are transformed for it
    // alone, so a file in two projects can differ.
    let mut projects: std::collections::HashMap<String, (ProjectSettings, Arc<ConfigOptions>)> =
        std::collections::HashMap::new();
    let handle_of = |params: &Value| params.get("projectHandle").map(Value::to_string);
    let out = Arc::new(Mutex::new(std::io::stdout()));
    // Transforms run on the pool while requests keep coming; the scope
    // waits for the last of them once TypeScript closes the stream.
    let mut read_requests = |spawn: &mut dyn FnMut(Box<dyn FnOnce() + Send>)| {
        let mut reader = BufReader::new(std::io::stdin().lock());
        while let Some(msg) = read_message(&mut reader) {
            let Some(id) = msg.get("id").cloned() else {
                continue;
            };
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            match method {
                "initialize" => write_message(
                    &out,
                    &json!({"jsonrpc":"2.0","id":id,"result":{"positionEncoding":"utf-8","diagnosticSource":"svelte"}}),
                ),
                "openProject" => {
                    let original = std::env::var_os("SVN_MAPPER_PROJECT");
                    let config_path = original.as_deref().map(Path::new).or_else(|| {
                        params
                            .get("configFileName")
                            .and_then(Value::as_str)
                            .map(Path::new)
                    });
                    let directory = config_path.and_then(Path::parent);
                    if let Some(handle) = handle_of(&params) {
                        let config = directory
                            .and_then(|dir| configs.get(dir).cloned().map(Arc::new))
                            .unwrap_or_default();
                        // The element typings' namespace is the
                        // tsconfig's own `svelteOptions.namespace`.
                        let typings_namespace = config_path
                            .and_then(|config| svn_core::tsconfig::parse_file(config).ok())
                            .and_then(|config| config.svelte_options_namespace)
                            .map(Arc::from);
                        projects.insert(
                            handle,
                            (
                                ProjectSettings {
                                    accessors: config.accessors,
                                    isolated_declarations: params
                                        .pointer("/compilerOptions/isolatedDeclarations")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false),
                                    preserve_attribute_case: config.foreign,
                                    typings_namespace,
                                },
                                config,
                            ),
                        );
                    }
                    write_message(&out, &json!({"jsonrpc":"2.0","id":id,"result":{}}));
                }
                "transform" => {
                    let out = Arc::clone(&out);
                    let shims = Arc::clone(&shims);
                    let (mut project, config) = handle_of(&params)
                        .and_then(|handle| projects.get(&handle).cloned())
                        .unwrap_or_default();
                    spawn(Box::new(move || {
                        let file = params.get("fileName").and_then(Value::as_str).unwrap_or("");
                        let content = params.get("content").and_then(Value::as_str).unwrap_or("");
                        let response = transform_response(id, || {
                            if let Some(endpoint) = &config.custom_element_socket {
                                project.accessors = custom_element(endpoint, file)
                                    .map_err(|err| format!("customElement for {file}: {err}"))?;
                            }
                            transform(Path::new(file), content, &shims, project)
                        });
                        write_message(&out, &response);
                    }));
                }
                _ => write_message(&out, &json!({"jsonrpc":"2.0","id":id,"result":{}})),
            }
        }
    };
    match &pool {
        Some(pool) => pool.in_place_scope(|scope| {
            read_requests(&mut |job| scope.spawn(move |_| job()));
        }),
        None => read_requests(&mut |job| job()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        aligned_spans, class_name_from_filename, contains_identifier, fallback_script,
        name_default_export, svelte2tsx_attributes, transform_response,
    };
    use std::path::Path;

    #[test]
    fn the_component_is_named_after_its_file() {
        let name = |file: &str| class_name_from_filename(Path::new(file)).unwrap();
        assert_eq!(name("/a/button.svelte"), "Button");
        assert_eq!(name("my-comp.svelte"), "MyComp");
        assert_eq!(name("my_comp.test.svelte"), "MyComp");
        assert_eq!(name("XMLHttp.svelte"), "XMLHttp");
        assert_eq!(name("+page.svelte"), "Page");
        assert_eq!(name("2foo.svelte"), "Foo");
        assert_eq!(name("foo-2.svelte"), "Foo2");
        assert_eq!(name("+.svelte"), "A");
    }

    #[test]
    fn a_name_counts_as_taken_only_where_it_is_an_identifier() {
        assert!(contains_identifier("const Button = 1;", "Button"));
        assert!(contains_identifier("/** uses Button */ x;", "Button"));
        assert!(contains_identifier(
            "import { Button } from './b';",
            "Button"
        ));
        assert!(contains_identifier(
            "import { X as Button } from './b';",
            "Button"
        ));
        assert!(contains_identifier("`${Button}`", "Button"));
        assert!(contains_identifier("a / Button / b", "Button"));
        assert!(!contains_identifier(
            "import { Button as B } from './b';",
            "Button"
        ));
        assert!(!contains_identifier("x.Button; y?.Button;", "Button"));
        assert!(!contains_identifier(
            "'Button'; \"Button\"; `Button`",
            "Button"
        ));
        assert!(!contains_identifier("// Button\n/* Button */ x;", "Button"));
        assert!(!contains_identifier("x = /Button/g;", "Button"));
        assert!(!contains_identifier(
            "const Buttons = 1; MyButton;",
            "Button"
        ));
    }

    #[test]
    fn renaming_the_export_moves_the_spans_after_it() {
        let mut text =
            "x;\nconst __svn_component_default = 1;\nexport default __svn_component_default;\n"
                .to_string();
        let at = text.find("const").unwrap() as u32;
        let mut maps = [[0, 1, 0, 1, 0], [at, 29, 0, 0, 1], [at + 60, 4, 9, 4, 0]];
        name_default_export(Path::new("my-comp.svelte"), &mut text, &mut maps);
        assert_eq!(text, "x;\nconst MyComp = 1;\nexport default MyComp;\n");
        // The anchor covers `const MyComp`; the span behind both names
        // moved by twice the difference.
        assert_eq!(maps[0], [0, 1, 0, 1, 0]);
        assert_eq!(maps[1], [at, 12, 0, 0, 1]);
        assert_eq!(maps[2], [at + 60 - 2 * 17, 4, 9, 4, 0]);
    }

    #[test]
    fn a_taken_name_keeps_the_suffix() {
        let mut text = "const Record = 0;\nconst __svn_component_default = 1;\n".to_string();
        name_default_export(Path::new("record.svelte"), &mut text, &mut []);
        assert!(
            text.ends_with("const Record__SvelteComponent_ = 1;\n"),
            "{text}"
        );
    }

    use serde_json::json;

    #[test]
    fn a_panicked_transform_is_answered_with_an_error() {
        let response = transform_response(json!(7), || panic!("boom {}", 1));
        assert_eq!(response["id"], 7);
        assert!(response.get("result").is_none());
        assert_eq!(response["error"]["code"], -32603);
        assert_eq!(
            response["error"]["message"],
            "svelte-check-native panicked: boom 1"
        );
    }

    #[test]
    fn rewritten_line_keeps_its_source_text() {
        let source = "  export let form;";
        let emitted = "let /** @type {T} */ form;";
        let spans = aligned_spans(emitted, source).unwrap();
        // `let ` and `form;` map where they stand; the JSDoc inserted
        // before `form` is an atom of the empty range at it.
        assert_eq!(
            spans,
            [[0, 3, 9, 3, 0], [4, 17, 13, 0, 1], [21, 5, 13, 5, 0]]
        );
    }

    #[test]
    fn attributes_read_like_svelte2tsx() {
        let attrs = svelte2tsx_attributes(r#" lang = "ts" context='module' x=1 empty="""#);
        let pairs: Vec<(&str, Option<&str>)> = attrs
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_deref()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("lang", None),
                ("ts", None),
                ("context", Some("module")),
                ("x", Some("1")),
                ("empty", None),
            ]
        );
    }

    #[test]
    fn fallback_finds_scripts_with_svelte2tsx_pattern() {
        // A spaced `=` or a self-closing tag is no script to the pattern.
        assert_eq!(
            fallback_script("<script lang = \"ts\">let a;</script>"),
            None
        );
        assert_eq!(fallback_script("<script lang=\"ts\" />"), None);
        let (range, ts) =
            fallback_script("<script context=\"module\">m</script><script lang=\"ts\">i</script>")
                .unwrap();
        assert!(ts);
        assert_eq!((range.start, range.end), (53, 54));
    }
}
