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
    std::env::split_paths(&list)
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| {
            let path = p.to_string_lossy().replace('\\', "/");
            format!("/// <reference path={path:?} />\n")
        })
        .collect()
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
            } else if ve > vs && se > ss {
                out.push([vs, ve - vs, ss, se - ss, 1]);
            }
        }
    }
    for t in &emitted.token_map {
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
        out.push([vs, ve - vs, ss, se - ss, if same { 0 } else { 1 }]);
    }
    // Virtual spans must not overlap: keep the earliest, then the tightest.
    out.sort_by_key(|m| (m[0], m[1]));
    let mut kept: Vec<[u32; 5]> = Vec::with_capacity(out.len());
    for m in out {
        if kept.last().is_none_or(|k| m[0] >= k[0] + k[1]) {
            kept.push(m);
        }
    }
    kept
}

fn transform(file: &Path, source: &str, shims: &str) -> Value {
    let (doc, _section_errors) = svn_parser::parse_sections(source);
    let (fragment, _template_errors) =
        svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
    let summary = svn_analyze::walk_template(&fragment, source);
    let is_ts = svn_parser::is_ts_svelte(source);
    let mut emitted = svn_emit::emit_document_with_lang(&doc, &fragment, &summary, file, is_ts);
    let extension = if is_ts { ".ts" } else { ".js" };
    if emitted.rejected_by_svelte2tsx {
        return json!({ "text": "", "extension": extension, "mappings": [], "diagnostics": [] });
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
    json!({ "text": text, "extension": extension, "mappings": maps, "diagnostics": [] })
}

/// Serve TypeScript's requests on stdin until it closes the stream.
pub(crate) fn serve(pool: Option<rayon::ThreadPool>) {
    // The TypeScript 7 mode checks Svelte 5 only.
    svn_emit::set_svelte_major(Some(5));
    let shims: Arc<str> = shim_references().into();
    let out = Arc::new(Mutex::new(std::io::stdout()));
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
            "transform" => {
                let out = Arc::clone(&out);
                let shims = Arc::clone(&shims);
                let job = move || {
                    let file = params.get("fileName").and_then(Value::as_str).unwrap_or("");
                    let content = params.get("content").and_then(Value::as_str).unwrap_or("");
                    let result = transform(Path::new(file), content, &shims);
                    write_message(&out, &json!({"jsonrpc":"2.0","id":id,"result":result}));
                };
                match &pool {
                    Some(p) => p.spawn(job),
                    None => job(),
                }
            }
            _ => write_message(&out, &json!({"jsonrpc":"2.0","id":id,"result":{}})),
        }
    }
}
