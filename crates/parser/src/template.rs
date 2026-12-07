//! Template-level parser.
//!
//! Parses the template fragments recovered by the structural section parser
//! into a proper [`Fragment`] AST. Scope:
//!
//! - Text and `{expression}` mustache interpolations
//! - `<!-- comments -->`
//! - Elements / components / `<svelte:*>` with attributes and directives
//! - Void + self-closing elements
//! - Control-flow blocks (`{#if}`/`{#each}`/`{#await}`/`{#key}`/`{#snippet}`)
//!   and their branches
//! - Tags (`{@html}`/`{@const}`/`{@render}`/`{@debug}`/`{@attach}`)
//!
//! All scans are bounded to the current fragment (`fragment_end`) so a
//! malformed/unterminated construct can't consume into a following
//! template run or script/style section.

use smol_str::SmolStr;
use svn_core::Range;

use crate::ast::{
    AwaitBlock, CatchBranch, Comment, Component, EachAsClause, EachBlock, Element, ElseIfArm,
    Fragment, IfBlock, ImplicitClose, Interpolation, InterpolationKind, KeyBlock, Node,
    SnippetBlock, SvelteElement, SvelteElementKind, Text, ThenBranch, is_component_tag,
    is_void_element,
};
use crate::attributes::{end_expressions_as_acorn, parse_attributes};
use crate::blocks::{
    BlockTerminator, peek_and_consume_terminator, read_expression_header, trimmed_range,
};
use crate::error::ParseError;
use crate::html5::closing_tag_omitted;
use crate::mustache::{MustacheSigil, classify_mustache_sigil, find_mustache_end};
use crate::scanner::{Scanner, is_svelte_whitespace, is_svelte_whitespace_at};
use crate::sections::{SectionCollector, section_tag_at};
use crate::tag_read::{
    AwaitBranch, ExpressionRead, TagReadError, TagReadErrorKind, TagReader,
    compiler_reads_typescript,
};

/// Parse one template fragment out of the source string.
///
/// `range` is the byte range within `source` that contains template text.
/// The returned [`Fragment`] has `range == range`.
pub fn parse_template(source: &str, range: Range) -> (Fragment, Vec<ParseError>) {
    parse_template_reading(source, range, compiler_reads_typescript(source))
}

/// [`parse_template`] with acorn reading every expression as TypeScript
/// (`ts`) or JavaScript, whatever the component's `<script lang>`.
fn parse_template_reading(source: &str, range: Range, ts: bool) -> (Fragment, Vec<ParseError>) {
    let mut parser = TemplateParser::new(source, range, ts);
    let mut nodes = Vec::new();
    // A terminator surfacing at top level is a stray `{/...}` / `{:...}`
    // with no open block — upstream fires block_unexpected_close /
    // block_invalid_continuation_placement. Record the error and resume
    // so the rest of the template isn't silently dropped.
    loop {
        let (mut more, stop) = parser.parse_fragment_until(None);
        nodes.append(&mut more);
        match stop {
            None => break,
            Some(term) => parser.push_stray_terminator_error(&term),
        }
    }
    (
        Fragment {
            comments: parser.reader.take_comments(),
            nodes,
            range: parser.fragment_range,
        },
        parser.errors,
    )
}

/// Parse every template run in a source file and merge them into one
/// fragment whose `range` spans the first-start to last-end. Gaps (where
/// `<script>`/`<style>` blocks sit) are NOT represented in the fragment;
/// the emitter re-inserts script/style at their original locations.
pub fn parse_all_template_runs(source: &str, runs: &[Range]) -> (Fragment, Vec<ParseError>) {
    parse_all_template_runs_reading(source, runs, compiler_reads_typescript(source))
}

/// [`parse_all_template_runs`] reading every expression as TypeScript,
/// as the compiler's retry does when a component without `lang="ts"`
/// fails to parse.
pub fn parse_all_template_runs_as_typescript(
    source: &str,
    runs: &[Range],
) -> (Fragment, Vec<ParseError>) {
    crate::acorn::with_flow_casts_failing(|| parse_all_template_runs_reading(source, runs, true))
}

fn parse_all_template_runs_reading(
    source: &str,
    runs: &[Range],
    ts: bool,
) -> (Fragment, Vec<ParseError>) {
    let mut all_nodes = Vec::new();
    let mut all_errors = Vec::new();
    let mut all_comments = Vec::new();
    let mut combined_start = u32::MAX;
    let mut combined_end = 0;
    for run in runs {
        let (frag, errs) = parse_template_reading(source, *run, ts);
        if !run.is_empty() {
            combined_start = combined_start.min(run.start);
            combined_end = combined_end.max(run.end);
        }
        all_nodes.extend(frag.nodes);
        all_comments.extend(frag.comments);
        all_errors.extend(errs);
    }
    let range = if combined_start <= combined_end && combined_start != u32::MAX {
        Range::new(combined_start, combined_end)
    } else {
        Range::new(0, 0)
    };
    (
        Fragment {
            comments: all_comments,
            nodes: all_nodes,
            range,
        },
        all_errors,
    )
}

/// Walk the whole source as one fragment in document mode, letting
/// `collector` claim top-level `<script>`/`<style>` sections as they are
/// encountered. Returns the collector holding the section layout and the
/// text runs (everything not claimed).
///
/// The AST nodes and template-structure errors produced by this
/// discovery walk are discarded: `parse_all_template_runs` re-parses the
/// collector's text runs into the real fragment and re-derives the same
/// errors with run-clamped recovery, so reporting them here would
/// double them up. Only the collector's section layout and its
/// section-level errors survive this pass.
pub(crate) fn scan_document_sections<'src>(
    source: &'src str,
    collector: &mut SectionCollector<'src>,
) {
    let mut parser = TemplateParser::new(
        source,
        Range::new(0, source.len() as u32),
        compiler_reads_typescript(source),
    );
    parser.sections = Some(&mut *collector);
    loop {
        // A stray `{:...}` / `{/...}` at document level is consumed and
        // skipped; the run re-parse reports it.
        let (_nodes, stop) = parser.parse_fragment_until(None);
        if stop.is_none() {
            break;
        }
    }
    let end = parser.scanner.pos();
    collector.finish(end);
}

/// Frame in the open-element stack, mirroring the roles upstream's
/// parser stack plays in the implicit-close walks
/// (`1-parse/state/element.js`).
enum OpenFrame {
    /// Plain HTML element — may be implicitly closed (upstream pops it
    /// with only the `element_implicitly_closed` warning).
    Element(SmolStr),
    /// Component or `svelte:*` element — a valid target for an ancestor
    /// closing tag, but never implicitly closable itself (upstream errors
    /// `element_invalid_closing_tag` instead of popping).
    Component(SmolStr),
    /// `{#...}` block boundary — the ancestor walk never crosses it
    /// (upstream errors `block_unexpected_close` /
    /// `element_invalid_closing_tag`).
    Block,
}

struct TemplateParser<'src, 'col> {
    scanner: Scanner<'src>,
    fragment_range: Range,
    fragment_end: u32,
    errors: Vec<ParseError>,
    /// Source span of the most recently consumed block terminator
    /// (`{:...}` / `{/...}`). [`Self::parse_fragment_until`] records it as
    /// it consumes the terminator so callers that receive one where none
    /// is expected can report an accurately-positioned error.
    last_terminator_range: Range,
    /// Open elements/blocks enclosing the current parse position, mirroring
    /// the recursion. Consulted by the HTML implicit-close checks.
    open_elements: Vec<OpenFrame>,
    /// Set when [`Self::parse_fragment_until`] stops because the current
    /// element was implicitly closed (HTML `closing_tag_omitted` rules or
    /// an ancestor's closing tag). Only ever set while a `stop_element` is
    /// active, so only [`Self::parse_children_until`] consumes it: no
    /// closing tag is expected and no error is recorded — upstream emits
    /// just the `element_implicitly_closed` warning, which the element
    /// carries for svn-lint to report.
    pending_auto_close: Option<ImplicitClose>,
    /// Upstream's `parser.last_auto_closed_tag`: the element most recently
    /// closed by a following open tag, with the open-frame depth left
    /// after it was popped. An ancestor's closing tag with that same name
    /// pops further elements without warning. Cleared once a closing tag
    /// pops the stack below that depth.
    last_auto_closed: Option<(SmolStr, usize)>,
    /// The name of the open tag that closed [`Self::last_auto_closed`]:
    /// the reason the compiler gives when a closing tag for that element
    /// turns up later.
    last_auto_closed_by: SmolStr,
    /// Source offset of an open tag that has just closed the element it
    /// appeared in. The compiler tests only the innermost open element
    /// against a new tag, so once that element is closed the tag opens
    /// inside the next frame without being tested again.
    auto_close_trigger: Option<u32>,
    /// Document-mode section collector. `Some` only for the whole-source
    /// walk driven by [`scan_document_sections`]: a `<script>`/`<style>`
    /// open tag met while `open_elements` is empty is handed to the
    /// collector as a top-level section instead of being parsed as a
    /// template element. `None` for the per-run template parses, whose
    /// runs already exclude the sections.
    sections: Option<&'col mut SectionCollector<'src>>,
    /// The compiler reads the component's JavaScript as TypeScript
    /// ([`compiler_reads_typescript`]), which decides where it ends an
    /// `{#each}` tag.
    ts: bool,
    /// Replays the compiler's reads of the tags, and records the
    /// JavaScript comments they lex.
    reader: TagReader<'src>,
}

impl<'src, 'col> TemplateParser<'src, 'col> {
    fn new(source: &'src str, range: Range, ts: bool) -> Self {
        let mut scanner = Scanner::new(source);
        scanner.set_pos(range.start);
        Self {
            scanner,
            fragment_range: range,
            fragment_end: range.end,
            errors: Vec::new(),
            last_terminator_range: Range::new(range.start, range.start),
            open_elements: Vec::new(),
            pending_auto_close: None,
            last_auto_closed: None,
            last_auto_closed_by: SmolStr::default(),
            auto_close_trigger: None,
            sections: None,
            ts,
            reader: TagReader::new(source, ts),
        }
    }

    /// Report a block terminator that surfaced where no block is open —
    /// at template top level or inside an element's children. Mirrors
    /// upstream: a stray `{/...}` fires `block_unexpected_close`; a stray
    /// `{:...}` fires `block_invalid_continuation_placement`.
    fn push_stray_terminator_error(&mut self, term: &BlockTerminator) {
        let range = self.last_terminator_range;
        self.errors.push(match term {
            BlockTerminator::Close { .. } => ParseError::UnexpectedBlockClose { range },
            _ => ParseError::InvalidBlockContinuation { range },
        });
    }

    fn at_fragment_end(&self) -> bool {
        self.scanner.pos() >= self.fragment_end || self.scanner.eof()
    }

    /// [`find_mustache_end`] clamped to this fragment. The scanner spans
    /// the whole source, so an unterminated mustache would otherwise
    /// find a `}` belonging to a following template run or script/style
    /// section, producing a node whose range bleeds past `fragment_end`.
    /// A match at/after `fragment_end` means the mustache is unterminated
    /// *within this fragment* — report `None` so the caller's recovery
    /// path (which clamps to `fragment_end`) runs instead.
    fn find_mustache_end_in_fragment(&self, expr_start: u32) -> Option<u32> {
        find_mustache_end(self.scanner.source(), expr_start).filter(|&end| end < self.fragment_end)
    }

    /// Peek for a Svelte 5 declaration-tag keyword at `content_start`
    /// (the first non-whitespace byte after the `{`): `const`/`let`
    /// followed by a word boundary. Returns the kind and the absolute
    /// byte offset just past the keyword on a match, else `None` (in
    /// which case the `{…}` is a plain expression — `{constant}`,
    /// `{letter}`, etc.). Mirrors the Svelte compiler's
    /// `regex_supported_declaration` (`/(?:let|const)\b/y`,
    /// `phases/1-parse/state/tag.js` in compilers that ship declaration
    /// tags — older checkouts predate the constant): the keyword must
    /// not run into a longer identifier.
    fn peek_declaration_tag(&self, content_start: u32) -> Option<(InterpolationKind, u32)> {
        let src = self.scanner.source();
        let rest = src.get(content_start as usize..)?;
        let (kind, kw_len) = if rest.starts_with("const") {
            (InterpolationKind::DeclConst, 5usize)
        } else if rest.starts_with("let") {
            (InterpolationKind::DeclLet, 3usize)
        } else {
            return None;
        };
        // Word boundary: the byte after the keyword must not continue an
        // identifier (so `{constant}` / `{letter}` stay plain expressions).
        match rest.as_bytes().get(kw_len).copied() {
            Some(b) if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' => None,
            _ => Some((kind, content_start + kw_len as u32)),
        }
    }

    /// Parse a sequence of nodes until a stop condition is hit. Returns the
    /// parsed nodes and *why* parsing stopped.
    ///
    /// Stop conditions:
    /// - End of fragment / EOF — returns `None`.
    /// - `</stop_element>` if `stop_element` is `Some(tag)` — the caller
    ///   consumes it.
    /// - A block-level terminator `{:...}` or `{/...}` — the caller
    ///   dispatches on it (e.g. the `{#if}` handler uses `{:else}` to start
    ///   the alternate branch).
    fn parse_fragment_until(
        &mut self,
        stop_element: Option<&str>,
    ) -> (Vec<Node>, Option<BlockTerminator>) {
        let mut nodes = Vec::new();
        while !self.at_fragment_end() {
            // Mustache dispatch. Upstream's tag lexer skips whitespace
            // after `{` BEFORE classifying the sigil, so `{ #if}`,
            // `{ :else}`, `{ /if}` and `{ @html}` are all valid. The
            // shared classifier is the same one the section pre-pass
            // uses, so the two layers agree on what the bytes mean.
            let sigil = if self.scanner.peek_byte() == Some(b'{') {
                let (sigil, sigil_idx) = classify_mustache_sigil(
                    self.scanner.source().as_bytes(),
                    self.scanner.pos() as usize,
                );
                // A sigil at/past the fragment boundary belongs to a
                // following run — treat the `{` as a (necessarily
                // unterminated) expression instead.
                if (sigil_idx as u32) < self.fragment_end {
                    Some((sigil, sigil_idx as u32))
                } else {
                    Some((MustacheSigil::Other, self.fragment_end))
                }
            } else {
                None
            };

            // Block-level terminator: `{:...}` or `{/...}`.
            if matches!(
                sigil,
                Some((MustacheSigil::Continuation | MustacheSigil::BlockClose, _))
            ) {
                let term_start = self.scanner.pos();
                if let Some(term) =
                    peek_and_consume_terminator(&mut self.scanner, &mut self.errors, &self.reader)
                {
                    self.last_terminator_range = Range::new(term_start, self.scanner.pos());
                    return (nodes, Some(term));
                }
                // Malformed terminator — error was recorded; advance to
                // avoid infinite loop.
                self.scanner.advance_byte();
                continue;
            }

            // Block header: `{#if}`, `{#each}`, `{#await}`, `{#key}`, `{#snippet}`.
            if let Some((MustacheSigil::BlockOpen, sigil_idx)) = sigil {
                if let Some(node) = self.parse_block(sigil_idx) {
                    nodes.push(node);
                }
                continue;
            }

            // Tag (`{@html}` / `{@const}` / `{@render}` / `{@debug}` / `{@attach}`).
            //
            // Real Svelte semantics differ per tag (`@html` injects raw HTML,
            // `@render` invokes a snippet, `@const` declares a local in
            // template scope, `@debug` stops in the debugger, `@attach`
            // attaches behavior). For type-checking purposes the only thing
            // that matters here is what *identifiers* the tag's body
            // references — those are real value reads from the script's
            // scope and need to flow into our void-ref pass.
            //
            // We model each tag as an `Interpolation` whose expression range
            // covers the body after the tag keyword. This is a deliberate
            // semantic shortcut: it isn't quite right for `@const name = expr`
            // (where `name` is a new binding, not a reference), but the
            // template-ref pass intersects with script bindings, so a `@const`
            // local that doesn't shadow a script local just gets dropped.
            if let Some((MustacheSigil::AtTag, sigil_idx)) = sigil {
                nodes.push(self.parse_at_tag(sigil_idx));
                continue;
            }

            // Svelte 5 declaration tag: `{const …}` / `{let …}` (bare,
            // no `@`). Distinguished from a plain `{constant}` /
            // `{letter}` expression by requiring a word boundary after
            // the keyword. Mirrors the Svelte compiler's
            // `regex_supported_declaration` (`/(?:let|const)\b/y`,
            // phases/1-parse/state/tag.js). Unlike
            // `{@const}`, a declaration tag is freely placeable, so it
            // carries no parent-placement restriction.
            //
            // Modelled as an `Interpolation` whose `expression_range`
            // covers the declaration body after the keyword + whitespace
            // (e.g. `foo: number = 1` for `{let foo: number = 1}`), the
            // same convention `{@const}` uses — emit prepends the right
            // keyword and the analyze pass reuses `extract_at_const_bindings`.
            if let Some((kind, kw_end)) = sigil
                .filter(|(kind, _)| *kind == MustacheSigil::Other)
                .and_then(|(_, sigil_idx)| self.peek_declaration_tag(sigil_idx))
            {
                // The compiler has acorn read a statement from the
                // keyword. A declaration is the tag; anything else
                // (`{let}` reads as the expression `let`) is an
                // expression tag.
                let start = self.scanner.pos();
                let counted_close = self.find_mustache_end_in_fragment(start + 1);
                let limit = counted_close.unwrap_or(self.fragment_end);
                let reader = &self.reader;
                let keyword_start = kw_end
                    - if kind == InterpolationKind::DeclConst {
                        5
                    } else {
                        3
                    };
                let read = match reader.read_declaration_tag(keyword_start, limit) {
                    Ok(Some(read)) => Ok(read),
                    Ok(None) => {
                        nodes.push(self.parse_interpolation());
                        continue;
                    }
                    Err(error) => Err(error),
                };
                let body_start = reader.skip_whitespace(kw_end).min(limit);
                nodes.push(self.finish_tag(kind, start, body_start, counted_close, read));
                continue;
            }

            // `</TAG>` closing tag.
            if self.scanner.starts_with("</") {
                if let Some(tag) = stop_element {
                    if self.peek_closing_tag_matches(tag) {
                        return (nodes, None);
                    }
                    // A closing tag for an open ancestor implicitly closes
                    // this element: upstream pops plain-element parents
                    // with only the element_implicitly_closed warning
                    // until the names match (`<div><p>text</div>`). Left
                    // unconsumed — the matching ancestor's own frame
                    // consumes it.
                    if self.closing_tag_matches_open_ancestor() {
                        let name = self.peek_closing_tag_name().unwrap_or_default();
                        let warns = self
                            .last_auto_closed
                            .as_ref()
                            .is_none_or(|(tag, _)| tag.as_str() != name);
                        self.pending_auto_close = Some(ImplicitClose {
                            trigger: SmolStr::from(format!("</{name}>")),
                            trigger_start: self.scanner.pos(),
                            warns,
                        });
                        return (nodes, None);
                    }
                }
                // No open element takes this closing tag. The compiler
                // throws: at an element a later open tag had already
                // closed, it says so.
                let at = self.scanner.pos();
                let name = self.peek_closing_tag_name().unwrap_or_default();
                let autoclosed_by = self
                    .last_auto_closed
                    .as_ref()
                    .is_some_and(|(tag, _)| tag.as_str() == name)
                    .then(|| self.last_auto_closed_by.to_string());
                self.errors.push(ParseError::InvalidClosingTag {
                    name: name.to_string(),
                    autoclosed_by,
                    range: Range::new(at, at),
                });
                self.scanner.advance(2);
                continue;
            }

            if self.scanner.starts_with("<!--") {
                nodes.push(self.parse_comment());
                continue;
            }

            if self.scanner.peek_byte() == Some(b'<') {
                // Document mode: a `<script>`/`<style>` open tag met while
                // the open-frame stack is empty — no element open, no
                // block open — is a top-level section. This is the Svelte
                // compiler's own rule (`element.js`: sections iff
                // `current.type === 'Root'`; elements and blocks both
                // push a stack frame there, mirrored by `open_elements`
                // here). Nested occurrences fall through to the element
                // path below and stay raw-text template elements.
                if self.open_elements.is_empty()
                    && self.sections.is_some()
                    && let Some(tag) = section_tag_at(&self.scanner)
                {
                    if let Some(collector) = self.sections.as_deref_mut() {
                        collector.claim(&mut self.scanner, tag);
                    }
                    continue;
                }
                // A new opening tag implicitly closes the current element
                // when HTML omits its closing tag (`<li>a<li>` — upstream
                // checks closing_tag_omitted(parent, tag) before pushing
                // the new element). Left unconsumed — it parses as the
                // parent's next child.
                if let Some(stop) = stop_element
                    && self.auto_close_trigger != Some(self.scanner.pos())
                    && self.open_tag_implicitly_closes(stop)
                {
                    let next = self.peek_open_tag_name().unwrap_or_default();
                    self.pending_auto_close = Some(ImplicitClose {
                        trigger: SmolStr::from(format!("<{next}>")),
                        trigger_start: self.scanner.pos(),
                        warns: true,
                    });
                    // The current element's frame is still on the stack;
                    // upstream records the depth after popping it.
                    self.last_auto_closed = Some((
                        SmolStr::from(stop),
                        self.open_elements.len().saturating_sub(1),
                    ));
                    self.last_auto_closed_by = SmolStr::from(next);
                    self.auto_close_trigger = Some(self.scanner.pos());
                    return (nodes, None);
                }
                self.auto_close_trigger = None;
                if let Some(node) = self.parse_element_or_component() {
                    nodes.push(node);
                }
                continue;
            }

            if self.scanner.peek_byte() == Some(b'{') {
                nodes.push(self.parse_interpolation());
                continue;
            }

            nodes.push(self.parse_text());
        }
        (nodes, None)
    }

    /// Dispatch on the block name after `{#` and build the correct block
    /// node. `sigil_idx` is the byte offset of the `#` (whitespace may
    /// separate it from the `{` the scanner sits on).
    fn parse_block(&mut self, sigil_idx: u32) -> Option<Node> {
        let block_start = self.scanner.pos();
        debug_assert_eq!(self.scanner.peek_byte(), Some(b'{'));
        debug_assert_eq!(
            self.scanner.source().as_bytes().get(sigil_idx as usize),
            Some(&b'#')
        );
        self.scanner.set_pos(sigil_idx + 1);

        // The compiler's `open()` tries each keyword in this order and
        // takes the first one the text starts with, then reads the tag's
        // own syntax right after it: `{#ifx}` is an `{#if}` missing its
        // whitespace. Text matching no keyword is an unknown block; its
        // word is skipped.
        let name_start = self.scanner.pos();
        let rest = &self.scanner.source()[name_start as usize..self.fragment_end as usize];
        let name = ["if", "each", "await", "key", "snippet"]
            .into_iter()
            .find(|keyword| rest.starts_with(keyword))
            .unwrap_or_else(|| {
                let word_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
                &rest[..word_len]
            });
        self.scanner.set_pos(name_start + name.len() as u32);

        // Known blocks bracket their bodies with a Block frame: the
        // implicit-close ancestor walk must not cross a block boundary
        // (upstream: block nodes aren't RegularElements, so the close
        // walk errors instead of popping through them).
        let parse_known = |p: &mut Self, kind: fn(&mut Self, u32) -> Option<Node>| {
            p.open_elements.push(OpenFrame::Block);
            let node = kind(p, block_start);
            p.open_elements.pop();
            node
        };
        match name {
            "if" => parse_known(self, Self::parse_if_block),
            "each" => parse_known(self, Self::parse_each_block),
            "await" => parse_known(self, Self::parse_await_block),
            "key" => parse_known(self, Self::parse_key_block),
            "snippet" => parse_known(self, Self::parse_snippet_block),
            other => {
                self.errors.push(ParseError::UnsupportedBlock {
                    range: Range::new(block_start, self.scanner.pos()),
                });
                // Skip to the end of this opening mustache and beyond to the
                // matching `{/other}` if we can find one — else bail.
                if let Some(end) = self.find_mustache_end_in_fragment(self.scanner.pos()) {
                    self.scanner.set_pos(end + 1);
                }
                let needle = format!("{{/{other}}}");
                // Only jump to a matching close that lies within this
                // fragment — a `{/other}` in a later run isn't ours.
                if let Some(pos) = self
                    .scanner
                    .find(needle.as_bytes())
                    .filter(|&pos| pos < self.fragment_end)
                {
                    self.scanner.set_pos(pos + needle.len() as u32);
                }
                None
            }
        }
    }

    fn parse_if_block(&mut self, block_start: u32) -> Option<Node> {
        let header = read_expression_header(&mut self.scanner, &self.reader, self.fragment_end);
        let condition_range = header.range;
        let body_start = self.scanner.pos();
        let (consequent_nodes, term) = self.parse_fragment_until(None);
        let consequent = Fragment {
            comments: Vec::new(),
            nodes: consequent_nodes,
            range: Range::new(body_start, self.scanner.pos()),
        };

        let mut elseif_arms: Vec<ElseIfArm> = Vec::new();
        let mut alternate: Option<Fragment> = None;
        let mut next = term;

        loop {
            match next {
                Some(BlockTerminator::Close { tag }) if tag == "if" => break,
                Some(BlockTerminator::ElseIf {
                    condition_range,
                    error,
                }) => {
                    self.duplicate_else(alternate.is_some());
                    let body_start = self.scanner.pos();
                    let (body_nodes, t) = self.parse_fragment_until(None);
                    elseif_arms.push(ElseIfArm {
                        condition_range,
                        body: Fragment {
                            comments: Vec::new(),
                            nodes: body_nodes,
                            range: Range::new(body_start, self.scanner.pos()),
                        },
                        open_error: error,
                    });
                    next = t;
                }
                Some(BlockTerminator::Else) => {
                    self.duplicate_else(alternate.is_some());
                    let body_start = self.scanner.pos();
                    let (body_nodes, t) = self.parse_fragment_until(None);
                    alternate = Some(Fragment {
                        comments: Vec::new(),
                        nodes: body_nodes,
                        range: Range::new(body_start, self.scanner.pos()),
                    });
                    next = t;
                }
                _ => {
                    self.errors.push(ParseError::UnterminatedElement {
                        name: "if".to_string(),
                        range: Range::new(block_start, self.scanner.pos()),
                    });
                    break;
                }
            }
        }

        Some(Node::IfBlock(Box::new(IfBlock {
            condition_range,
            consequent,
            elseif_arms,
            alternate,
            open_error: header.error,
            range: Range::new(block_start, self.scanner.pos()),
        })))
    }

    /// The compiler's `block_duplicate_clause` for an `{:else}` or
    /// `{:else if}` that follows the block's `{:else}`, at the `:` of the
    /// tag just read.
    fn duplicate_else(&mut self, has_else: bool) {
        if !has_else {
            return;
        }
        let tag = self.last_terminator_range;
        let colon = tag
            .slice(self.scanner.source())
            .find(':')
            .map_or(tag.start, |i| tag.start + i as u32);
        self.errors.push(ParseError::Compiler {
            code: "block_duplicate_clause",
            message: "{:else} cannot appear more than once within a block\nhttps://svelte.dev/e/block_duplicate_clause".to_string(),
            range: Range::new(colon, colon),
        });
    }

    fn parse_each_block(&mut self, block_start: u32) -> Option<Node> {
        // The tag ends where the compiler's reading of it ends. acorn
        // stops at an unpaired `}`, so no read goes past the one a brace
        // count finds.
        let keyword_end = self.scanner.pos();
        let source = self.scanner.source();
        let counted_close = find_mustache_end(source, keyword_end);
        let limit = counted_close.unwrap_or(self.fragment_end);
        let reader = &self.reader;
        let (expr_range, as_clause, dropped_nodes, failed_read_comments, open_error) =
            match reader.read_each_open(keyword_end, limit) {
                Ok(open) => {
                    self.scanner.set_pos(open.end);
                    let as_clause =
                        (open.context.is_some() || open.index.is_some() || open.key.is_some())
                            .then_some(EachAsClause {
                                context_range: open.context,
                                index_range: open.index,
                                key_range: open.key,
                            });
                    (
                        open.expression,
                        as_clause,
                        open.dropped_nodes,
                        open.failed_read_comments,
                        None,
                    )
                }
                Err(error) => {
                    // The compiler throws, and the component is rejected. The
                    // block stays, carrying the error: its tag ends at the
                    // counted `}`, or where the error is.
                    let end = counted_close.unwrap_or(error.at.max(keyword_end));
                    let header = trimmed_range(source, keyword_end, end)
                        .unwrap_or(Range::new(keyword_end, keyword_end));
                    self.scanner.set_pos(if counted_close.is_some() {
                        end + 1
                    } else {
                        end
                    });
                    (header, None, Vec::new(), Vec::new(), Some(error))
                }
            };
        let opening_tag_end = self.scanner.pos();
        let (body_nodes, term) = self.parse_fragment_until(None);
        let body = Fragment {
            comments: Vec::new(),
            nodes: body_nodes,
            // A tag the file ends in has no body: the range is empty,
            // never inverted.
            range: Range::new(
                (expr_range.end + 1).min(self.scanner.pos()),
                self.scanner.pos(),
            ),
        };

        let mut alternate: Option<Fragment> = None;
        match term {
            Some(BlockTerminator::Close { tag }) if tag == "each" => {}
            Some(BlockTerminator::Else) => {
                let alt_start = self.scanner.pos();
                let (alt_nodes, t2) = self.parse_fragment_until(None);
                alternate = Some(Fragment {
                    comments: Vec::new(),
                    nodes: alt_nodes,
                    range: Range::new(alt_start, self.scanner.pos()),
                });
                match t2 {
                    Some(BlockTerminator::Close { tag }) if tag == "each" => {}
                    _ => {
                        self.errors.push(ParseError::UnterminatedElement {
                            name: "each".to_string(),
                            range: Range::new(block_start, self.scanner.pos()),
                        });
                    }
                }
            }
            _ => {
                self.errors.push(ParseError::UnterminatedElement {
                    name: "each".to_string(),
                    range: Range::new(block_start, self.scanner.pos()),
                });
            }
        }

        Some(Node::EachBlock(Box::new(EachBlock {
            expression_range: expr_range,
            as_clause,
            body,
            alternate,
            opening_tag_end,
            open_error,
            dropped_nodes,
            failed_read_comments,
            range: Range::new(block_start, self.scanner.pos()),
        })))
    }

    fn parse_await_block(&mut self, block_start: u32) -> Option<Node> {
        // The tag ends where the compiler's reading of it ends; no read
        // goes past the `}` a brace count finds.
        let keyword_end = self.scanner.pos();
        let source = self.scanner.source();
        let counted_close = find_mustache_end(source, keyword_end);
        let reader = &self.reader;
        let read = reader.read_await_open(keyword_end, counted_close.unwrap_or(self.fragment_end));
        let (expr_range, branch, open_error) = match read {
            Ok(open) => {
                self.scanner.set_pos(open.end);
                (open.expression, open.branch, None)
            }
            Err(error) => {
                // The compiler throws, and the component is rejected. The
                // block stays, carrying the error: its tag ends at the
                // counted `}`, or where the error is.
                let end = counted_close.unwrap_or(error.at.max(keyword_end));
                let header = trimmed_range(source, keyword_end, end)
                    .unwrap_or(Range::new(keyword_end, keyword_end));
                self.scanner.set_pos(if counted_close.is_some() {
                    end + 1
                } else {
                    end
                });
                (header, AwaitBranch::Pending, Some(error))
            }
        };

        let (mut pending, mut then_branch, mut catch_branch) = (None, None, None);
        let start = self.scanner.pos();
        let (nodes, mut term) = self.parse_fragment_until(None);
        let body = Fragment {
            comments: Vec::new(),
            nodes,
            range: Range::new(start, self.scanner.pos()),
        };
        match branch {
            AwaitBranch::Pending => pending = Some(body),
            AwaitBranch::Then(context_range) => {
                then_branch = Some(ThenBranch {
                    context_range,
                    body,
                    open_error: None,
                });
            }
            AwaitBranch::Catch(context_range) => {
                catch_branch = Some(CatchBranch {
                    context_range,
                    body,
                    open_error: None,
                });
            }
        }
        // A `{:then}` and a `{:catch}`, each once, in either order: the
        // compiler only refuses a clause the block already has.
        loop {
            match &term {
                Some(BlockTerminator::Then {
                    context_range,
                    error,
                }) if then_branch.is_none() => {
                    let (context_range, open_error) = (*context_range, error.clone());
                    let start = self.scanner.pos();
                    let (nodes, next) = self.parse_fragment_until(None);
                    then_branch = Some(ThenBranch {
                        context_range,
                        body: Fragment {
                            comments: Vec::new(),
                            nodes,
                            range: Range::new(start, self.scanner.pos()),
                        },
                        open_error,
                    });
                    term = next;
                }
                Some(BlockTerminator::Catch {
                    context_range,
                    error,
                }) if catch_branch.is_none() => {
                    let (context_range, open_error) = (*context_range, error.clone());
                    let start = self.scanner.pos();
                    let (nodes, next) = self.parse_fragment_until(None);
                    catch_branch = Some(CatchBranch {
                        context_range,
                        body: Fragment {
                            comments: Vec::new(),
                            nodes,
                            range: Range::new(start, self.scanner.pos()),
                        },
                        open_error,
                    });
                    term = next;
                }
                _ => break,
            }
        }
        self.finish_await_block(term, block_start);

        Some(Node::AwaitBlock(Box::new(AwaitBlock {
            expression_range: expr_range,
            pending,
            then_branch,
            catch_branch,
            open_error,
            range: Range::new(block_start, self.scanner.pos()),
        })))
    }

    fn finish_await_block(&mut self, term: Option<BlockTerminator>, block_start: u32) {
        match term {
            Some(BlockTerminator::Close { tag }) if tag == "await" => {}
            _ => {
                self.errors.push(ParseError::UnterminatedElement {
                    name: "await".to_string(),
                    range: Range::new(block_start, self.scanner.pos()),
                });
            }
        }
    }

    fn parse_key_block(&mut self, block_start: u32) -> Option<Node> {
        let header = read_expression_header(&mut self.scanner, &self.reader, self.fragment_end);
        let body_start = self.scanner.pos();
        let (body_nodes, term) = self.parse_fragment_until(None);
        let body = Fragment {
            comments: Vec::new(),
            nodes: body_nodes,
            range: Range::new(body_start, self.scanner.pos()),
        };
        match term {
            Some(BlockTerminator::Close { tag }) if tag == "key" => {}
            _ => {
                self.errors.push(ParseError::UnterminatedElement {
                    name: "key".to_string(),
                    range: Range::new(block_start, self.scanner.pos()),
                });
            }
        }
        Some(Node::KeyBlock(Box::new(KeyBlock {
            expression_range: header.range,
            body,
            open_error: header.error,
            range: Range::new(block_start, self.scanner.pos()),
        })))
    }

    fn parse_snippet_block(&mut self, block_start: u32) -> Option<Node> {
        let keyword_end = self.scanner.pos();
        let source = self.scanner.source();
        let reader = &self.reader;
        let (name, params_range, generics_range, open_error) =
            match reader.read_snippet_open(keyword_end) {
                Ok(open) => {
                    self.scanner.set_pos(open.end);
                    let name: SmolStr = open.name.slice(source).into();
                    (name, open.parameters, open.generics, None)
                }
                Err(error) => {
                    // The compiler throws, and the component is rejected.
                    // The block stays, carrying the error: its tag ends at
                    // the counted `}`, or where the error is.
                    let counted_close = find_mustache_end(source, keyword_end);
                    let end = counted_close.unwrap_or(error.at.max(keyword_end));
                    self.scanner.set_pos(if counted_close.is_some() {
                        end + 1
                    } else {
                        end
                    });
                    // The name, when one was read before the error.
                    let name_start = reader.skip_whitespace(keyword_end);
                    let name_end = reader.read_identifier(name_start).unwrap_or(name_start);
                    let name: SmolStr = source[name_start as usize..name_end as usize].into();
                    let at = Range::new(error.at, error.at);
                    (name, at, None, Some(error))
                }
            };
        let body_start = self.scanner.pos();
        let (body_nodes, term) = self.parse_fragment_until(None);
        let body = Fragment {
            comments: Vec::new(),
            nodes: body_nodes,
            range: Range::new(body_start, self.scanner.pos()),
        };
        match term {
            Some(BlockTerminator::Close { tag }) if tag == "snippet" => {}
            _ => {
                self.errors.push(ParseError::UnterminatedElement {
                    name: "snippet".to_string(),
                    range: Range::new(block_start, self.scanner.pos()),
                });
            }
        }
        Some(Node::SnippetBlock(Box::new(SnippetBlock {
            name,
            parameters_range: params_range,
            generics_range,
            body,
            open_error,
            range: Range::new(block_start, self.scanner.pos()),
        })))
    }

    fn parse_text(&mut self) -> Node {
        let start = self.scanner.pos();
        // Text runs to the next `<` or `{` (the only dispatch bytes in
        // fragment context) or the fragment end — one memchr2 sweep
        // instead of a per-char walk. Clamp: the skip searches the
        // whole source, but this node must not bleed past the current
        // fragment.
        self.scanner.skip_until2(b'<', b'{');
        if self.scanner.pos() > self.fragment_end {
            self.scanner.set_pos(self.fragment_end);
        }
        let end = self.scanner.pos();
        Node::Text(Text {
            range: Range::new(start, end),
        })
    }

    fn parse_comment(&mut self) -> Node {
        let start = self.scanner.pos();
        debug_assert!(self.scanner.starts_with("<!--"));
        self.scanner.advance(4);
        let body_start = self.scanner.pos();

        // Clamp to the fragment: a `-->` belonging to a later run /
        // section must not be treated as this comment's terminator
        // (it would over-consume into following content).
        let body_end = match self
            .scanner
            .find(b"-->")
            .filter(|&pos| pos < self.fragment_end)
        {
            Some(pos) => pos,
            None => {
                // Unterminated — treat everything to fragment end as the body.
                let end = self.fragment_end;
                self.errors.push(ParseError::UnterminatedComment {
                    range: Range::new(start, end),
                });
                self.scanner.set_pos(end);
                return Node::Comment(Comment {
                    data_range: Range::new(body_start, end),
                    range: Range::new(start, end),
                });
            }
        };

        self.scanner.set_pos(body_end);
        self.scanner.advance(3); // past "-->"
        Node::Comment(Comment {
            data_range: Range::new(body_start, body_end),
            range: Range::new(start, self.scanner.pos()),
        })
    }

    /// A `{@html}` / `{@debug}` / `{@const}` / `{@render}` tag; `sigil_idx`
    /// is the offset of its `@`. The scanner sits on the tag's `{`.
    fn parse_at_tag(&mut self, sigil_idx: u32) -> Node {
        let start = self.scanner.pos();
        let source = self.scanner.source();
        // The compiler's `special()` tries each keyword in this order and
        // takes the first one the text starts with, then reads the tag's
        // own syntax right after it: `{@debugx}` debugs `x`, and
        // `{@constx a}` is a `{@const}` missing its whitespace. Text
        // matching no keyword is an unknown tag; its word is skipped.
        let keyword_start = sigil_idx + 1;
        let rest = source
            .get(keyword_start as usize..self.fragment_end as usize)
            .unwrap_or("");
        let word_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (kind, keyword_len) = [
            ("html", InterpolationKind::AtHtml),
            ("debug", InterpolationKind::AtDebug),
            ("const", InterpolationKind::AtConst),
            ("render", InterpolationKind::AtRender),
        ]
        .into_iter()
        .find(|(keyword, _)| rest.starts_with(keyword))
        .map_or((InterpolationKind::AtTag, word_len), |(keyword, kind)| {
            (kind, keyword.len())
        });
        // The tag's content starts after the keyword: a `/` right there
        // starts a regular expression, where after a name it divides.
        let counted_close = self.find_mustache_end_in_fragment(keyword_start + keyword_len as u32);
        let limit = counted_close.unwrap_or(self.fragment_end);
        let keyword_end = keyword_start + keyword_len as u32;
        let reader = &self.reader;
        let read = match kind {
            InterpolationKind::AtHtml | InterpolationKind::AtRender => {
                reader.read_keyword_expression(keyword_end, limit)
            }
            InterpolationKind::AtDebug => reader.read_debug_tag(keyword_end, limit),
            InterpolationKind::AtConst => reader.read_const_tag(keyword_end, limit),
            // The compiler rejects an unknown tag at its name; the tag
            // ends at the counted `}`.
            _ => match counted_close {
                Some(close) => Ok(ExpressionRead {
                    expression_end: close,
                    end: close + 1,
                }),
                None => reader.read_expression_tag(keyword_end, limit),
            },
        };
        let body_start = reader.skip_whitespace(keyword_end).min(limit);
        self.finish_tag(kind, start, body_start, counted_close, read)
    }

    /// The node of a `{…}` tag starting at `start`, whose expression
    /// starts at `body_start`, after the compiler's reading of it
    /// (`read`). The expression ends where acorn's does; when the
    /// reading failed, at the `}` that closes the tag.
    fn finish_tag(
        &mut self,
        kind: InterpolationKind,
        start: u32,
        body_start: u32,
        counted_close: Option<u32>,
        read: Result<ExpressionRead, TagReadError>,
    ) -> Node {
        let (close, end, open_error) = match (read, counted_close) {
            (Ok(read), _) => (read.expression_end, read.end, None),
            // The compiler throws, and the component is rejected. The
            // tag stays, carrying the error, and ends at the counted `}`.
            (Err(error), Some(close)) => (close, close + 1, Some(error)),
            // No `}` closes it: the rest of the fragment is the tag.
            (Err(error), None) => {
                self.errors.push(ParseError::UnterminatedMustache {
                    range: Range::new(start, self.fragment_end),
                });
                (self.fragment_end, self.fragment_end, Some(error))
            }
        };
        self.scanner.set_pos(end);
        Node::Interpolation(Interpolation {
            kind,
            expression_range: Range::new(body_start.min(close), close),
            range: Range::new(start, end),
            open_error,
        })
    }

    /// An `{expression}` tag. The scanner sits on its `{`.
    fn parse_interpolation(&mut self) -> Node {
        let start = self.scanner.pos();
        debug_assert_eq!(self.scanner.peek_byte(), Some(b'{'));
        let expr_start = start + 1;
        // acorn stops at an unpaired `}`, so no read goes past the one a
        // brace count finds.
        let counted_close = self.find_mustache_end_in_fragment(expr_start);
        let limit = counted_close.unwrap_or(self.fragment_end);
        let read = self.reader.read_expression_tag(expr_start, limit);
        self.finish_tag(
            InterpolationKind::Expression,
            start,
            expr_start,
            counted_close,
            read,
        )
    }

    fn parse_element_or_component(&mut self) -> Option<Node> {
        let tag_start = self.scanner.pos();
        debug_assert_eq!(self.scanner.peek_byte(), Some(b'<'));
        self.scanner.advance_byte();

        let name_start = self.scanner.pos();
        // `<!NAME` is a doctype-shaped tag (upstream `is_valid_element_name`
        // admits `/^![a-zA-Z]+$/`, so `<!DOCTYPE html>` parses as a void
        // element named `!DOCTYPE`). Consume the `!` and let the regular
        // name scan read the letters. `<!--` comments were dispatched
        // before this point.
        let doctype_shaped = self.scanner.peek_byte() == Some(b'!')
            && self
                .scanner
                .peek_byte_at(1)
                .is_some_and(|b| b.is_ascii_alphabetic());
        if doctype_shaped {
            self.scanner.advance_byte();
        } else if !self
            .scanner
            .peek_byte()
            .map(|b| b.is_ascii_alphabetic() || b >= 0x80)
            .unwrap_or(false)
        {
            // Not a valid element start — record error, skip `<`.
            self.errors.push(ParseError::MalformedOpenTag {
                range: Range::new(tag_start, self.scanner.pos()),
            });
            return None;
        }

        let name_end = tag_name_end(self.scanner.source(), name_start, self.fragment_end);
        self.scanner.set_pos(name_end);
        let name: SmolStr = self.scanner.source()[name_start as usize..name_end as usize].into();

        // Parse attributes into real AST nodes.
        // The compiler's own reading of the attributes, for the error it
        // throws.
        let open_error = if doctype_shaped {
            None
        } else {
            self.reader.read_open_tag(name_end).err()
        };
        let mut attributes =
            parse_attributes(&mut self.scanner, self.fragment_end, &mut self.errors);
        end_expressions_as_acorn(&mut attributes, self.scanner.source(), self.ts);

        // Consume `>` or `/>`.
        let Some((self_closing, open_tag_end)) = self.finish_opening_tag() else {
            // The tag cannot be read to its end. Where an attribute
            // value is why (a block or `@` tag in it, an expression
            // acorn cannot read), the compiler names that: keep the
            // tag so the error is not lost with it.
            return open_error
                .filter(|error| {
                    matches!(
                        error.kind,
                        TagReadErrorKind::BlockInvalidPlacement { .. }
                            | TagReadErrorKind::TagInvalidPlacement { .. }
                            | TagReadErrorKind::JsParse(_)
                    )
                })
                .map(|error| {
                    Node::Element(Box::new(Element {
                        name,
                        attributes,
                        children: Fragment::default(),
                        self_closing: false,
                        implicit_close: None,
                        open_error: Some(error),
                        range: Range::new(tag_start, self.scanner.pos()),
                    }))
                });
        };

        // Distinguish element kinds.
        if let Some(suffix) = name.strip_prefix("svelte:") {
            let Some(kind) = SvelteElementKind::parse(suffix) else {
                self.errors.push(ParseError::UnknownSvelteElement {
                    name: name.to_string(),
                    range: Range::new(tag_start, open_tag_end),
                });
                return None;
            };
            let children = if self_closing {
                Fragment::default()
            } else {
                self.parse_children_until(&name, tag_start, open_tag_end)?.0
            };
            return Some(Node::SvelteElement(Box::new(SvelteElement {
                kind,
                attributes,
                children,
                self_closing,
                open_error,
                range: Range::new(tag_start, self.scanner.pos()),
            })));
        }

        if is_component_tag(&name) {
            let children = if self_closing {
                Fragment::default()
            } else {
                self.parse_children_until(&name, tag_start, open_tag_end)?.0
            };
            return Some(Node::Component(Box::new(Component {
                name,
                attributes,
                children,
                self_closing,
                open_error,
                range: Range::new(tag_start, self.scanner.pos()),
            })));
        }

        // Normal HTML element.
        let is_void = is_void_element(&name);
        let mut implicit_close = None;
        let children = if self_closing || is_void {
            Fragment::default()
        } else if name == "textarea" {
            // Textarea content is a text/mustache sequence up to the
            // closing tag (upstream element.js `read_sequence`):
            // embedded tags are TEXT, only `{...}` interpolates, and the
            // closing tag may carry attributes
            // (`/<\/textarea(\s[^>]*)?>/iy`).
            self.parse_textarea_children(tag_start, open_tag_end)?
        } else if name == "style" || name == "script" {
            // Raw-text both `style` AND nested `script` (e.g. a JSON-LD
            // `<script type="application/ld+json">` in `<svelte:head>`).
            // Svelte's parser blanks `<script>` bodies verbatim
            // (svelte2tsx htmlxparser `blankVerbatimContent`); without
            // this, `{...}` in a JSON-LD block parses as a mustache
            // interpolation and fires phantom diagnostics. `title` is
            // NOT raw-text — Svelte interpolates mustaches inside it.
            self.parse_raw_text_children_until(&name)?
        } else {
            let (children, closed) = self.parse_children_until(&name, tag_start, open_tag_end)?;
            implicit_close = closed;
            children
        };

        Some(Node::Element(Box::new(Element {
            name,
            attributes,
            children,
            self_closing: self_closing || is_void,
            implicit_close,
            open_error,
            range: Range::new(tag_start, self.scanner.pos()),
        })))
    }

    /// After [`parse_attributes`] returns, the scanner points at `>` or `/`.
    /// Consume the closing delimiter and return `(self_closing, end_pos)`.
    fn finish_opening_tag(&mut self) -> Option<(bool, u32)> {
        self.scanner.skip_svelte_whitespace();
        let Some(byte) = self.scanner.peek_byte() else {
            // Source truncated inside the opening tag (`<div class="x"` at
            // EOF). Upstream fires `unexpected_eof` here. Its loose reading
            // (svelte2tsx's) keeps the element with the attributes read so
            // far and no children, so what they reference stays used.
            self.errors.push(ParseError::UnexpectedEof {
                range: Range::new(self.scanner.pos(), self.scanner.pos()),
            });
            return Some((true, self.scanner.pos()));
        };
        match byte {
            b'>' => {
                self.scanner.advance_byte();
                Some((false, self.scanner.pos()))
            }
            b'/' => {
                self.scanner.advance_byte();
                self.scanner.skip_ascii_whitespace();
                if self.scanner.peek_byte() == Some(b'>') {
                    self.scanner.advance_byte();
                    Some((true, self.scanner.pos()))
                } else {
                    self.errors.push(ParseError::MalformedOpenTag {
                        range: Range::new(self.scanner.pos(), self.scanner.pos()),
                    });
                    None
                }
            }
            _ => {
                self.errors.push(ParseError::MalformedOpenTag {
                    range: Range::new(self.scanner.pos(), self.scanner.pos()),
                });
                None
            }
        }
    }

    /// Parse an element's children up to its closing tag. The second
    /// value is set when HTML closed the element early instead (only a
    /// plain element can be; see [`OpenFrame`]).
    fn parse_children_until(
        &mut self,
        tag: &str,
        open_start: u32,
        open_end: u32,
    ) -> Option<(Fragment, Option<ImplicitClose>)> {
        let frame = if is_component_tag(tag) || tag.starts_with("svelte:") {
            OpenFrame::Component(SmolStr::from(tag))
        } else {
            OpenFrame::Element(SmolStr::from(tag))
        };
        self.open_elements.push(frame);
        let result = self.parse_children_until_inner(tag, open_start, open_end);
        self.open_elements.pop();
        // Upstream drops `last_auto_closed_tag` after a closing tag pops
        // the stack below the depth it was recorded at.
        if let Some((_, None)) = &result
            && self
                .last_auto_closed
                .as_ref()
                .is_some_and(|(_, depth)| self.open_elements.len() < *depth)
        {
            self.last_auto_closed = None;
        }
        result
    }

    fn parse_children_until_inner(
        &mut self,
        tag: &str,
        open_start: u32,
        open_end: u32,
    ) -> Option<(Fragment, Option<ImplicitClose>)> {
        let children_start = self.scanner.pos();
        // A terminator surfacing here is a stray `{/...}` / `{:...}` inside
        // an element with no open block (e.g. `<div>{:else}</div>`) —
        // upstream errors. Report and resume so the element's remaining
        // children and closing tag still parse.
        let mut children = Vec::new();
        loop {
            let (mut more, stop) = self.parse_fragment_until(Some(tag));
            children.append(&mut more);
            match stop {
                None => break,
                Some(term) => self.push_stray_terminator_error(&term),
            }
        }
        let children_end = self.scanner.pos();

        // Implicitly closed by a sibling opening tag or an ancestor's
        // closing tag (HTML closing_tag_omitted rules). There is no
        // closing tag of our own to consume and nothing to report — the
        // element ends at the unconsumed trigger, exactly where upstream
        // sets `parent.end = start`.
        if let Some(closed) = self.pending_auto_close.take() {
            return Some((
                Fragment {
                    comments: Vec::new(),
                    nodes: children,
                    range: Range::new(children_start, children_end),
                },
                Some(closed),
            ));
        }

        // Consume the closing tag if present.
        if self.scanner.starts_with("</") {
            let close_start = self.scanner.pos();
            self.scanner.advance(2);
            // Consume tag name (match exactly against `tag`).
            for exp in tag.bytes() {
                match self.scanner.peek_byte() {
                    Some(b) if b == exp => self.scanner.advance_byte(),
                    _ => {
                        self.errors.push(ParseError::MismatchedClosingTag {
                            expected: tag.to_string(),
                            range: Range::new(close_start, self.scanner.pos()),
                        });
                        return None;
                    }
                }
            }
            self.scanner.skip_svelte_whitespace();
            if self.scanner.peek_byte() == Some(b'>') {
                self.scanner.advance_byte();
            } else {
                // The compiler takes nothing but whitespace between a
                // closing tag's name and its `>`.
                let at = self.scanner.pos();
                self.errors.push(ParseError::Compiler {
                    code: "expected_token",
                    message: "Expected token >\nhttps://svelte.dev/e/expected_token".to_string(),
                    range: Range::new(at, at),
                });
            }
        } else {
            // Missing closing tag.
            self.errors.push(ParseError::UnterminatedElement {
                name: tag.to_string(),
                range: Range::new(open_start, open_end),
            });
        }

        Some((
            Fragment {
                comments: Vec::new(),
                nodes: children,
                range: Range::new(children_start, children_end),
            },
            None,
        ))
    }

    /// Textarea children: a sequence of text runs and `{...}`
    /// interpolations up to the closing tag (upstream element.js
    /// `read_sequence`). Embedded tags are TEXT — `<br>` inside a
    /// textarea does not open an element — and the closing tag may
    /// carry attributes (`/<\/textarea(\s[^>]*)?>/iy`). Block/`@` tags
    /// are invalid here (upstream `block_invalid_placement` /
    /// `tag_invalid_placement`); we record the error and skip the
    /// balanced mustache.
    fn parse_textarea_children(&mut self, open_start: u32, open_end: u32) -> Option<Fragment> {
        let children_start = self.scanner.pos();
        let mut nodes: Vec<Node> = Vec::new();
        let mut text_start = children_start;

        let flush_text = |nodes: &mut Vec<Node>, from: u32, to: u32| {
            if from < to {
                nodes.push(Node::Text(Text {
                    range: Range::new(from, to),
                }));
            }
        };

        loop {
            if self.at_fragment_end() {
                // Unterminated textarea — everything to the fragment end
                // is its text (upstream errors unexpected_eof).
                flush_text(&mut nodes, text_start, self.fragment_end);
                self.errors.push(ParseError::UnterminatedElement {
                    name: "textarea".to_string(),
                    range: Range::new(open_start, open_end),
                });
                self.scanner.set_pos(self.fragment_end);
                return Some(Fragment {
                    comments: Vec::new(),
                    nodes,
                    range: Range::new(children_start, self.fragment_end),
                });
            }
            let pos = self.scanner.pos();
            match self.scanner.peek_byte() {
                Some(b'<') => {
                    if let Some(after) = self.match_textarea_close_tag(pos) {
                        flush_text(&mut nodes, text_start, pos);
                        self.scanner.set_pos(after);
                        return Some(Fragment {
                            comments: Vec::new(),
                            nodes,
                            range: Range::new(children_start, pos),
                        });
                    }
                    // Any other `<` is literal text inside a textarea.
                    self.scanner.advance_byte();
                }
                Some(b'{') => {
                    flush_text(&mut nodes, text_start, pos);
                    let (sigil, _) =
                        classify_mustache_sigil(self.scanner.source().as_bytes(), pos as usize);
                    // The compiler reads whatever follows a `{` here as
                    // an expression, `{:else}` and `{/if}` included; only
                    // `{#` and `{@` are named and refused first.
                    let names_a_tag = matches!(
                        self.scanner.source().as_bytes().get(pos as usize + 1),
                        Some(b'#' | b'@')
                    );
                    if matches!(sigil, MustacheSigil::Other) || !names_a_tag {
                        nodes.push(self.parse_interpolation());
                    } else {
                        // `{#...}` / `{@...}` are invalid inside a
                        // textarea — record and skip the balanced
                        // mustache.
                        self.errors.push(ParseError::MalformedOpenTag {
                            range: Range::new(pos, pos + 1),
                        });
                        let end = match self.find_mustache_end_in_fragment(pos + 1) {
                            Some(end) => end + 1,
                            None => self.fragment_end,
                        };
                        self.scanner.set_pos(end);
                        // The compiler names a block or an `@` tag here
                        // (`read_sequence`); keep that error on a node.
                        let source = self.scanner.source();
                        let sigil = source.as_bytes().get(pos as usize + 1).copied();
                        if matches!(sigil, Some(b'#' | b'@')) {
                            let name: String = source[pos as usize + 2..]
                                .chars()
                                .take_while(char::is_ascii_lowercase)
                                .collect();
                            let location = "inside <textarea>";
                            let kind = if sigil == Some(b'#') {
                                TagReadErrorKind::BlockInvalidPlacement { name, location }
                            } else {
                                TagReadErrorKind::TagInvalidPlacement { name, location }
                            };
                            nodes.push(Node::Interpolation(Interpolation {
                                kind: InterpolationKind::Expression,
                                expression_range: Range::new(pos + 1, pos + 1),
                                range: Range::new(pos, end),
                                open_error: Some(TagReadError::new(pos, kind)),
                            }));
                        }
                    }
                    text_start = self.scanner.pos();
                }
                _ => {
                    // Hop to the next possible dispatch byte in one sweep.
                    self.scanner.advance_byte();
                    self.scanner.skip_until2(b'<', b'{');
                }
            }
        }
    }

    /// Match the textarea closing tag at `pos`, mirroring upstream's
    /// `/<\/textarea(\s[^>]*)?>/iy`: case-insensitive, and attributes are
    /// allowed after whitespace. Returns the offset just past the `>`.
    fn match_textarea_close_tag(&self, pos: u32) -> Option<u32> {
        const LIT: &[u8] = b"</textarea";
        let bytes = self.scanner.source().as_bytes();
        let end = self.fragment_end as usize;
        let pos = pos as usize;
        if pos + LIT.len() > end || !bytes[pos..pos + LIT.len()].eq_ignore_ascii_case(LIT) {
            return None;
        }
        let mut i = pos + LIT.len();
        match bytes.get(i) {
            Some(b'>') => Some((i + 1) as u32),
            // `\s` is JavaScript's: ASCII white space and the Unicode
            // spaces. `[^>]*` takes the rest of a wide one.
            Some(_) if is_svelte_whitespace_at(bytes, i) => {
                i += 1;
                while i < end && bytes[i] != b'>' {
                    i += 1;
                }
                if i < end { Some((i + 1) as u32) } else { None }
            }
            _ => None,
        }
    }

    /// The body of a `<style>` or `<script>` element in the template, as
    /// the compiler reads it: text up to the first literal `</style>` /
    /// `</script>` (`indexOf`, so `</STYLE>` and `</style >` close
    /// nothing), then that close tag, which is `expected_token` when the
    /// template holds none. The body is never read for tags or
    /// mustaches: a single Text child spans it, present even when it is
    /// empty, as in the compiler's tree.
    fn parse_raw_text_children_until(&mut self, tag: &str) -> Option<Fragment> {
        let children_start = self.scanner.pos();
        let close = format!("</{tag}>");
        let source = self.scanner.source();
        let found = source
            .get(children_start as usize..self.fragment_end as usize)
            .and_then(|body| body.find(&close))
            .map(|at| children_start + at as u32);
        let Some(close_start) = found else {
            // The compiler reads the text to the end of the template,
            // which it trims, and fails to find the close tag there.
            let at = source.trim_end_matches(is_svelte_whitespace).len() as u32;
            self.errors.push(ParseError::Compiler {
                code: "expected_token",
                message: format!("Expected token {close}\nhttps://svelte.dev/e/expected_token"),
                range: Range::new(at, at),
            });
            self.scanner.set_pos(self.fragment_end);
            return Some(Fragment {
                comments: Vec::new(),
                nodes: vec![Node::Text(Text {
                    range: Range::new(children_start, self.fragment_end),
                })],
                range: Range::new(children_start, self.fragment_end),
            });
        };
        self.scanner.set_pos(close_start + close.len() as u32);
        Some(Fragment {
            comments: Vec::new(),
            nodes: vec![Node::Text(Text {
                range: Range::new(children_start, close_start),
            })],
            range: Range::new(children_start, close_start),
        })
    }

    /// The tag name at the current `<`, if it plausibly starts an opening
    /// tag. Used only for the implicit-close lookahead; full validation
    /// happens in [`Self::parse_element_or_component`].
    fn peek_open_tag_name(&self) -> Option<&'src str> {
        self.peek_tag_name_at(self.scanner.pos() + 1)
    }

    /// The tag name after the current `</`.
    fn peek_closing_tag_name(&self) -> Option<&'src str> {
        self.peek_tag_name_at(self.scanner.pos() + 2)
    }

    fn peek_tag_name_at(&self, start: u32) -> Option<&'src str> {
        let src = self.scanner.source();
        let bytes = src.as_bytes();
        let first = *bytes.get(start as usize)?;
        if !(first.is_ascii_alphabetic() || first >= 0x80) {
            return None;
        }
        src.get(start as usize..tag_name_end(src, start, self.fragment_end) as usize)
    }

    /// Whether the opening tag at the scanner implicitly closes the
    /// element currently being parsed, per the HTML5 closing_tag_omitted
    /// table (`<li>` while inside `<li>`, `<div>` while inside `<p>`, …).
    /// The table only contains plain HTML names, so component/`svelte:*`
    /// parents never match — mirroring upstream's
    /// `parent.type === 'RegularElement'` gate.
    fn open_tag_implicitly_closes(&self, stop_element: &str) -> bool {
        self.peek_open_tag_name()
            .is_some_and(|next| closing_tag_omitted(stop_element, Some(next)))
    }

    /// Whether the closing tag at the scanner (`</name>`, already known
    /// not to match the current element) closes an open ancestor such
    /// that every intervening frame — including the element currently
    /// being parsed (the top frame) — is a plain HTML element. Mirrors
    /// upstream's close-tag walk: plain-element parents pop with only the
    /// element_implicitly_closed warning; reaching a component or block
    /// boundary first is the error path instead.
    fn closing_tag_matches_open_ancestor(&self) -> bool {
        let Some(name) = self.peek_closing_tag_name() else {
            return false;
        };
        let mut frames = self.open_elements.iter().rev();
        // Top frame is the element whose children we're parsing; only a
        // plain element can be implicitly closed.
        if !matches!(frames.next(), Some(OpenFrame::Element(_))) {
            return false;
        }
        for frame in frames {
            match frame {
                // A non-matching plain element would pop too (with its
                // own warning) — keep walking.
                OpenFrame::Element(n) => {
                    if n.as_str() == name {
                        return true;
                    }
                }
                OpenFrame::Component(n) => return n.as_str() == name,
                OpenFrame::Block => return false,
            }
        }
        false
    }

    /// Whether the closing tag at the scanner (`</…`) names `tag`.
    fn peek_closing_tag_matches(&self, tag: &str) -> bool {
        let after_slash = self.scanner.pos() + 2;
        let src = self.scanner.source();
        src.get(after_slash as usize..tag_name_end(src, after_slash, self.fragment_end) as usize)
            == Some(tag)
    }
}

/// Where the tag name starting at byte `start` ends. The Svelte parser
/// (`read_tag_name`) reads a name up to the next whitespace, `/` or `>`
/// — any other character, `$` and `{` included, is part of it, and an
/// invalid name is reported afterwards rather than cut short. Opening
/// and closing tags read their names the same way. Never reads past
/// `limit`.
fn tag_name_end(src: &str, start: u32, limit: u32) -> u32 {
    let bytes = src.as_bytes();
    let limit = (limit as usize).min(bytes.len());
    let mut i = start as usize;
    while i < limit {
        if matches!(bytes[i], b'/' | b'>') || is_svelte_whitespace_at(bytes, i) {
            break;
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    i.min(limit) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> Fragment {
        let range = Range::new(0, src.len() as u32);
        let (frag, errors) = parse_template(src, range);
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        frag
    }

    #[test]
    fn empty_fragment() {
        let frag = parse_ok("");
        assert!(frag.nodes.is_empty());
    }

    #[test]
    fn plain_text() {
        let src = "hello world";
        let frag = parse_ok(src);
        assert_eq!(frag.nodes.len(), 1);
        assert!(matches!(frag.nodes[0], Node::Text(_)));
        if let Node::Text(t) = &frag.nodes[0] {
            assert_eq!(t.range.slice(src), "hello world");
        }
    }

    #[test]
    fn mustache_interpolation() {
        let frag = parse_ok("{value}");
        assert_eq!(frag.nodes.len(), 1);
        let Node::Interpolation(i) = &frag.nodes[0] else {
            panic!("expected Interpolation, got {:?}", frag.nodes[0]);
        };
        // expression_range should cover just "value" (no braces).
        assert_eq!(i.expression_range.slice("{value}"), "value");
        assert_eq!(i.range.slice("{value}"), "{value}");
    }

    #[test]
    fn text_then_interpolation_then_text() {
        let frag = parse_ok("before {value} after");
        assert_eq!(frag.nodes.len(), 3);
        assert!(matches!(frag.nodes[0], Node::Text(_)));
        assert!(matches!(frag.nodes[1], Node::Interpolation(_)));
        assert!(matches!(frag.nodes[2], Node::Text(_)));
    }

    #[test]
    fn html_comment() {
        let src = "<!-- hi -->";
        let frag = parse_ok(src);
        assert_eq!(frag.nodes.len(), 1);
        let Node::Comment(c) = &frag.nodes[0] else {
            panic!("expected Comment");
        };
        assert_eq!(c.data_range.slice(src), " hi ");
    }

    #[test]
    fn nested_style_body_is_opaque() {
        let src = r#"<svelte:head>
  <style>
    @keyframes fadeIn {
      from {
        opacity: 0;
      }
      to {
        opacity: 1;
      }
    }
  </style>
</svelte:head>"#;
        let frag = parse_ok(src);
        let [Node::SvelteElement(head)] = frag.nodes.as_slice() else {
            panic!("expected one svelte:head node, got {:?}", frag.nodes);
        };
        let style = head
            .children
            .nodes
            .iter()
            .find_map(|node| match node {
                Node::Element(element) if element.name.as_str() == "style" => Some(element),
                _ => None,
            })
            .expect("expected style child");

        assert_eq!(style.name.as_str(), "style");
        // The body is a single opaque Text node (mirroring the Svelte
        // parser's raw-text elements) — the `{`/`}` in the CSS must NOT
        // parse as mustache interpolations.
        let [Node::Text(body)] = style.children.nodes.as_slice() else {
            panic!(
                "expected one raw Text child, got {:?}",
                style.children.nodes
            );
        };
        assert!(body.range.slice(src).contains("@keyframes"));
    }

    #[test]
    fn comment_with_dashes_inside() {
        let frag = parse_ok("<!-- a-b -->");
        assert_eq!(frag.nodes.len(), 1);
    }

    #[test]
    fn simple_element() {
        let frag = parse_ok("<div></div>");
        assert_eq!(frag.nodes.len(), 1);
        let Node::Element(e) = &frag.nodes[0] else {
            panic!("expected Element");
        };
        assert_eq!(e.name, "div");
        assert!(e.children.nodes.is_empty());
        assert!(!e.self_closing);
    }

    #[test]
    fn element_with_text_child() {
        let frag = parse_ok("<p>hello</p>");
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.children.nodes.len(), 1);
        assert!(matches!(e.children.nodes[0], Node::Text(_)));
    }

    #[test]
    fn element_with_mixed_children() {
        let frag = parse_ok("<p>hello {name}!</p>");
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.children.nodes.len(), 3);
    }

    #[test]
    fn nested_elements() {
        let frag = parse_ok("<div><span>inner</span></div>");
        let Node::Element(outer) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(outer.name, "div");
        assert_eq!(outer.children.nodes.len(), 1);
        let Node::Element(inner) = &outer.children.nodes[0] else {
            unreachable!()
        };
        assert_eq!(inner.name, "span");
    }

    #[test]
    fn self_closing_element() {
        let frag = parse_ok("<br />");
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.name, "br");
        assert!(e.self_closing);
    }

    // ===== HTML implicit-close (upstream element.js closing_tag_omitted) =====

    #[test]
    fn li_implicitly_closed_by_sibling_li() {
        // `<ul><li>a<li>b</ul>` is valid Svelte: upstream closes the first
        // `<li>` at the second `<li>` per closing_tag_omitted and emits
        // only the element_implicitly_closed WARNING.
        let src = "<ul><li>a<li>b</ul>";
        let frag = parse_ok(src);
        let [Node::Element(ul)] = frag.nodes.as_slice() else {
            panic!("expected one ul, got {:?}", frag.nodes);
        };
        assert_eq!(ul.name, "ul");
        assert_eq!(ul.range.slice(src), src);
        let lis: Vec<&Element> = ul
            .children
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) if e.name == "li" => Some(e.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(lis.len(), 2, "two li siblings, got {:?}", ul.children.nodes);
        // The auto-closed element ends where the closing trigger starts
        // (upstream sets parent.end = start of the new tag / close tag).
        assert_eq!(lis[0].range.slice(src), "<li>a");
        assert_eq!(lis[1].range.slice(src), "<li>b");
    }

    #[test]
    fn p_implicitly_closed_by_ancestor_close_tag() {
        // `<div><p>text</div>` — the `</div>` implicitly closes the open
        // `<p>` (upstream pops RegularElement parents with a warning).
        let src = "<div><p>text</div>";
        let frag = parse_ok(src);
        let [Node::Element(div)] = frag.nodes.as_slice() else {
            panic!("expected one div, got {:?}", frag.nodes);
        };
        assert_eq!(div.range.slice(src), src);
        let [Node::Element(p)] = div.children.nodes.as_slice() else {
            panic!("expected one p child, got {:?}", div.children.nodes);
        };
        assert_eq!(p.name, "p");
        assert_eq!(p.range.slice(src), "<p>text");
    }

    #[test]
    fn ancestor_close_pops_multiple_open_elements() {
        // `<ul><li><b>x</ul>` — upstream pops BOTH `<b>` and `<li>` with
        // warnings when `</ul>` arrives (any RegularElement pops, not just
        // table entries).
        let src = "<ul><li><b>x</ul>";
        let frag = parse_ok(src);
        let [Node::Element(ul)] = frag.nodes.as_slice() else {
            panic!("expected one ul, got {:?}", frag.nodes);
        };
        let [Node::Element(li)] = ul.children.nodes.as_slice() else {
            panic!("expected one li child, got {:?}", ul.children.nodes);
        };
        let [Node::Element(b)] = li.children.nodes.as_slice() else {
            panic!("expected one b child, got {:?}", li.children.nodes);
        };
        assert_eq!(b.range.slice(src), "<b>x");
    }

    #[test]
    fn li_implicitly_closed_by_component_close_tag() {
        // `<Comp><li>x</Comp>` parses clean upstream: the `</Comp>` pops
        // the open `<li>` with a warning and then closes the component.
        let src = "<Comp><li>x</Comp>";
        let frag = parse_ok(src);
        let [Node::Component(c)] = frag.nodes.as_slice() else {
            panic!("expected one component, got {:?}", frag.nodes);
        };
        assert_eq!(c.range.slice(src), src);
        let [Node::Element(li)] = c.children.nodes.as_slice() else {
            panic!("expected one li child, got {:?}", c.children.nodes);
        };
        assert_eq!(li.range.slice(src), "<li>x");
    }

    #[test]
    fn component_is_never_implicitly_closed() {
        // `<div><Comp></div>` errors upstream
        // (element_invalid_closing_tag: Comp isn't a RegularElement).
        let src = "<div><Comp></div>";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(!errors.is_empty(), "expected errors for {src:?}");
    }

    #[test]
    fn implicit_close_does_not_cross_block_boundary() {
        // `<div>{#if c}<li></div>{/if}` errors upstream — the ancestor
        // walk stops at the IfBlock (not a RegularElement).
        let src = "<div>{#if c}<li></div>{/if}";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(!errors.is_empty(), "expected errors for {src:?}");
    }

    #[test]
    fn open_tag_auto_close_table_variants() {
        // A sampling of closing_tag_omitted rows beyond li: options,
        // table cells/rows, dt/dd, and p closed by a block-level element.
        for (src, outer, inner, count) in [
            ("<select><option>a<option>b</select>", "select", "option", 2),
            ("<tr><td>a<td>b<td>c</tr>", "tr", "td", 3),
            ("<dl><dt>t<dd>d</dl>", "dl", "dt", 1),
        ] {
            let frag = parse_ok(src);
            let [Node::Element(o)] = frag.nodes.as_slice() else {
                panic!("expected one {outer}, got {:?}", frag.nodes);
            };
            assert_eq!(o.name, outer);
            let inners = o
                .children
                .nodes
                .iter()
                .filter(|n| matches!(n, Node::Element(e) if e.name == inner))
                .count();
            assert_eq!(
                inners, count,
                "{count} {inner} in {src:?}: {:?}",
                o.children.nodes
            );
        }
        // `<p>` is implicitly closed by a following block-level element.
        let src = "<p>a<div>b</div>";
        let frag = parse_ok(src);
        assert_eq!(frag.nodes.len(), 2, "p and div siblings: {:?}", frag.nodes);
        let Node::Element(p) = &frag.nodes[0] else {
            panic!("expected p first");
        };
        assert_eq!(p.range.slice(src), "<p>a");
    }

    #[test]
    fn open_tag_closes_at_most_one_element() {
        // The compiler checks only the innermost open element against the
        // new tag: `<td>` closes, then the new `<tr>` nests inside the old
        // `<tr>` (an invalid placement the compiler then reports).
        let src = "<table><tr><td>a<tr><td>b</table>";
        let (frag, _) = parse_template(src, Range::new(0, src.len() as u32));
        let [Node::Element(table)] = frag.nodes.as_slice() else {
            panic!("expected one table, got {:?}", frag.nodes);
        };
        let [Node::Element(tr)] = table.children.nodes.as_slice() else {
            panic!("expected one tr in table, got {:?}", table.children.nodes);
        };
        let nested: Vec<&str> = tr
            .children
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) => Some(e.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(nested, ["td", "tr"], "{:?}", tr.children.nodes);
        let Node::Element(td) = &tr.children.nodes[0] else {
            panic!("expected td first");
        };
        let close = td.implicit_close.as_ref().expect("td closed by <tr>");
        assert_eq!(close.trigger, "<tr>");
        assert!(close.warns);
    }

    #[test]
    fn doctype_parses_as_void_element() {
        // `<!DOCTYPE html>` is a valid Svelte template node — upstream's
        // is_valid_element_name admits /^![a-zA-Z]+$/ and is_void treats
        // `!doctype` (any case) as void, so no closing tag is expected
        // and the rest of the file parses normally.
        for (src, name) in [
            ("<!DOCTYPE html><div>x</div>", "!DOCTYPE"),
            ("<!doctype html><div>x</div>", "!doctype"),
        ] {
            let (frag, errors) = parse_template(src, Range::new(0, src.len() as u32));
            assert!(
                errors.is_empty(),
                "expected no errors for {src:?}: {errors:?}"
            );
            assert_eq!(frag.nodes.len(), 2, "two nodes for {src:?}");
            let Node::Element(doctype) = &frag.nodes[0] else {
                panic!(
                    "expected doctype element for {src:?}, got {:?}",
                    frag.nodes[0]
                );
            };
            assert_eq!(doctype.name, name);
            assert!(doctype.self_closing, "doctype is void");
            assert!(doctype.children.nodes.is_empty());
            let Node::Element(div) = &frag.nodes[1] else {
                panic!("expected div for {src:?}, got {:?}", frag.nodes[1]);
            };
            assert_eq!(div.name, "div");
        }
    }

    #[test]
    fn non_doctype_bang_tag_still_requires_close() {
        // `<!foo>` is a valid element NAME upstream but not void — only
        // `!doctype` is. Left unclosed it errors, same as upstream's
        // element_unclosed.
        let src = "<!foo>x";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::UnterminatedElement { .. })),
            "expected UnterminatedElement, got {errors:?}"
        );
    }

    #[test]
    fn bang_without_letter_is_still_malformed() {
        let src = "<![CDATA[x]]>";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::MalformedOpenTag { .. })),
            "expected MalformedOpenTag, got {errors:?}"
        );
    }

    #[test]
    fn void_element_without_closing() {
        // <br> (no `/`) is a void element; should parse as self-closing
        // without requiring </br>.
        let frag = parse_ok("<br>after");
        assert_eq!(frag.nodes.len(), 2);
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.name, "br");
        assert!(e.self_closing);
    }

    #[test]
    fn component_by_uppercase_first_letter() {
        let frag = parse_ok("<Button>click</Button>");
        assert_eq!(frag.nodes.len(), 1);
        let Node::Component(c) = &frag.nodes[0] else {
            panic!("expected Component, got {:?}", frag.nodes[0]);
        };
        assert_eq!(c.name, "Button");
    }

    #[test]
    fn component_with_dotted_name() {
        let frag = parse_ok("<ui.Button></ui.Button>");
        let Node::Component(c) = &frag.nodes[0] else {
            panic!("expected Component");
        };
        assert_eq!(c.name, "ui.Button");
    }

    #[test]
    fn custom_element_is_not_component() {
        // my-widget has a hyphen; lowercased first → treat as HTML element.
        let frag = parse_ok("<my-widget></my-widget>");
        assert!(matches!(frag.nodes[0], Node::Element(_)));
    }

    #[test]
    fn svelte_special_element() {
        let frag = parse_ok("<svelte:self />");
        let Node::SvelteElement(s) = &frag.nodes[0] else {
            panic!("expected SvelteElement");
        };
        assert_eq!(s.kind, SvelteElementKind::SelfRef);
        assert!(s.self_closing);
    }

    #[test]
    fn svelte_window() {
        let frag = parse_ok("<svelte:window />");
        let Node::SvelteElement(s) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(s.kind, SvelteElementKind::Window);
    }

    #[test]
    fn unknown_svelte_colon_errors() {
        let src = "<svelte:notAThing />";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::UnknownSvelteElement { .. }))
        );
    }

    #[test]
    fn interpolation_with_object_literal() {
        let frag = parse_ok("<p>{{ key: 'value' }}</p>");
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.children.nodes.len(), 1);
        assert!(matches!(e.children.nodes[0], Node::Interpolation(_)));
    }

    #[test]
    fn interpolation_with_template_literal() {
        let frag = parse_ok("<p>{`hello ${name}!`}</p>");
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        let Node::Interpolation(i) = &e.children.nodes[0] else {
            panic!("expected interpolation");
        };
        assert!(
            i.expression_range
                .slice("<p>{`hello ${name}!`}</p>")
                .contains("`hello ${name}!`")
        );
    }

    #[test]
    fn stray_top_level_block_close_errors_and_parsing_resumes() {
        // Upstream fires block_unexpected_close for `{/if}` with no open
        // block. Previously the terminator was silently consumed and
        // parsing STOPPED — everything after it was dropped with zero
        // errors.
        let src = "{/if}<div>{undeclared}</div>";
        let (frag, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::UnexpectedBlockClose { .. })),
            "expected UnexpectedBlockClose, got {errors:?}"
        );
        let err = errors
            .iter()
            .find(|e| matches!(e, ParseError::UnexpectedBlockClose { .. }))
            .unwrap();
        assert_eq!(err.range().slice(src), "{/if}");
        // The rest of the template must still be parsed.
        let Some(Node::Element(e)) = frag.nodes.first() else {
            panic!("expected the div to survive, got {:?}", frag.nodes);
        };
        assert_eq!(e.name, "div");
        assert!(matches!(e.children.nodes[0], Node::Interpolation(_)));
    }

    #[test]
    fn stray_top_level_continuation_errors_and_parsing_resumes() {
        // Upstream fires block_invalid_continuation_placement for a
        // `{:...}` tag with no open block.
        let src = "{:else}<p>after</p>";
        let (frag, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::InvalidBlockContinuation { .. })),
            "expected InvalidBlockContinuation, got {errors:?}"
        );
        assert!(
            frag.nodes
                .iter()
                .any(|n| matches!(n, Node::Element(e) if e.name == "p")),
            "expected the p to survive, got {:?}",
            frag.nodes
        );
    }

    #[test]
    fn stray_continuation_inside_element_errors() {
        // `<div>{:else}</div>` — upstream errors
        // block_invalid_continuation_placement. Previously the `{:else}`
        // was swallowed with zero errors.
        let src = "<div>{:else}</div>";
        let (frag, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::InvalidBlockContinuation { .. })),
            "expected InvalidBlockContinuation, got {errors:?}"
        );
        // The element itself still parses and consumes its closing tag.
        let Some(Node::Element(e)) = frag.nodes.first() else {
            panic!("expected the div node, got {:?}", frag.nodes);
        };
        assert_eq!(e.name, "div");
        assert_eq!(e.range.slice(src), src);
    }

    #[test]
    fn stray_block_close_inside_element_errors() {
        let src = "<div>{/if}</div>";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::UnexpectedBlockClose { .. })),
            "expected UnexpectedBlockClose, got {errors:?}"
        );
    }

    #[test]
    fn eof_inside_opening_tag_errors() {
        // A file truncated inside an opening tag must report an error —
        // upstream fires `unexpected_eof`. Previously the element (and
        // everything it referenced) vanished with zero errors and the
        // file "checked clean".
        for src in ["<div class=\"x\"", "<div", "<div class=\"x\" id=\"y\""] {
            let (frag, errors) = parse_template(src, Range::new(0, src.len() as u32));
            assert!(
                errors
                    .iter()
                    .any(|e| matches!(e, ParseError::UnexpectedEof { .. })),
                "expected UnexpectedEof for {src:?}, got {errors:?} (nodes: {:?})",
                frag.nodes
            );
        }
    }

    #[test]
    fn mismatched_closing_tag_errors() {
        let src = "<div><span></div></span>";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(!errors.is_empty());
    }

    #[test]
    fn if_block_parses() {
        let frag = parse_ok("{#if cond}<p>yes</p>{/if}");
        assert_eq!(frag.nodes.len(), 1);
        let Node::IfBlock(b) = &frag.nodes[0] else {
            panic!("expected IfBlock, got {:?}", frag.nodes[0]);
        };
        assert_eq!(
            b.condition_range.slice("{#if cond}<p>yes</p>{/if}").trim(),
            "cond"
        );
        assert_eq!(b.consequent.nodes.len(), 1); // <p>
    }

    #[test]
    fn if_else_block_parses() {
        let frag = parse_ok("{#if cond}A{:else}B{/if}");
        let Node::IfBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.alternate.is_some());
        assert_eq!(b.elseif_arms.len(), 0);
    }

    #[test]
    fn if_elseif_else_block_parses() {
        let frag = parse_ok("{#if a}A{:else if b}B{:else if c}C{:else}D{/if}");
        let Node::IfBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(b.elseif_arms.len(), 2);
        assert!(b.alternate.is_some());
    }

    #[test]
    fn each_block_parses() {
        let frag = parse_ok("{#each items as item}<li>{item}</li>{/each}");
        let Node::EachBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        let src = "{#each items as item}<li>{item}</li>{/each}";
        assert_eq!(b.expression_range.slice(src).trim(), "items");
        let clause = b.as_clause.as_ref().unwrap();
        assert_eq!(clause.context_range.unwrap().slice(src), "item");
    }

    #[test]
    fn each_block_with_index_and_key() {
        let src = "{#each items as item, i (item.id)}<li>{item}</li>{/each}";
        let frag = parse_ok(src);
        let Node::EachBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        let clause = b.as_clause.as_ref().unwrap();
        assert_eq!(clause.context_range.unwrap().slice(src), "item");
        assert_eq!(clause.index_range.map(|r| r.slice(src)), Some("i"));
        assert_eq!(clause.key_range.map(|r| r.slice(src)), Some("item.id"));
    }

    #[test]
    fn each_block_with_newline_before_as() {
        let src = "{#each items\nas item}<b>{item}</b>{/each}";
        let frag = parse_ok(src);
        let Node::EachBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(b.expression_range.slice(src), "items");
        let clause = b.as_clause.as_ref().expect("as-clause parsed");
        assert_eq!(clause.context_range.unwrap().slice(src), "item");
    }

    #[test]
    fn each_block_without_as_clause() {
        // Svelte allows `{#each items}` with no binding (iterate N times,
        // discard the item). Parser must distinguish this from the more
        // common `{#each items as item}` form.
        let frag = parse_ok("{#each items}<span>x</span>{/each}");
        let Node::EachBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.as_clause.is_none());
    }

    #[test]
    fn each_with_else() {
        let frag = parse_ok("{#each items as item}A{:else}empty{/each}");
        let Node::EachBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.alternate.is_some());
    }

    #[test]
    fn await_block_full_form() {
        let frag = parse_ok("{#await p}loading{:then v}{v}{:catch e}err{/await}");
        let Node::AwaitBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.pending.is_some());
        assert!(b.then_branch.is_some());
        assert!(b.catch_branch.is_some());
    }

    #[test]
    fn await_block_short_then_form() {
        let frag = parse_ok("{#await p then v}{v}{/await}");
        let Node::AwaitBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.pending.is_none());
        assert!(b.then_branch.is_some());
    }

    #[test]
    fn await_block_newline_before_then() {
        let src = "{#await p\nthen v}{v}{/await}";
        let frag = parse_ok(src);
        let Node::AwaitBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.pending.is_none());
        assert_eq!(b.expression_range.slice(src), "p");
        let then = b.then_branch.as_ref().expect("then branch parsed");
        assert_eq!(then.context_range.map(|r| r.slice(src)), Some("v"));
    }

    #[test]
    fn await_block_tab_before_catch() {
        let src = "{#await p\tcatch e}{e}{/await}";
        let frag = parse_ok(src);
        let Node::AwaitBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        let catch = b.catch_branch.as_ref().expect("catch branch parsed");
        assert_eq!(catch.context_range.map(|r| r.slice(src)), Some("e"));
    }

    #[test]
    fn await_short_then_with_trailing_catch() {
        // `{#await p then v} body {:catch} fallback {/await}` — Svelte
        // grammar allows `:catch` after a then-short-form. Pre-fix this
        // tripped UnterminatedElement{await} because the parser bailed
        // at `{:catch}` expecting `{/await}`.
        let frag = parse_ok("{#await p then v}<b/>{:catch}<c/>{/await}");
        let Node::AwaitBlock(b) = &frag.nodes[0] else {
            unreachable!()
        };
        assert!(b.then_branch.is_some());
        assert!(b.catch_branch.is_some());
    }

    #[test]
    fn key_block_parses() {
        let frag = parse_ok("{#key trigger}<x />{/key}");
        let Node::KeyBlock(b) = &frag.nodes[0] else {
            panic!("expected KeyBlock");
        };
        assert_eq!(
            b.expression_range.slice("{#key trigger}<x />{/key}").trim(),
            "trigger"
        );
    }

    #[test]
    fn snippet_block_parses() {
        let src = "{#snippet row(item, i)}<tr>{i}: {item.name}</tr>{/snippet}";
        let frag = parse_ok(src);
        let Node::SnippetBlock(b) = &frag.nodes[0] else {
            panic!("expected SnippetBlock");
        };
        assert_eq!(b.name, "row");
        assert_eq!(b.parameters_range.slice(src), "item, i");
    }

    #[test]
    fn unknown_block_tag_records_error_and_skips() {
        let src = "{#deferred x}body{/deferred}";
        let (_, errors) = parse_template(src, Range::new(0, src.len() as u32));
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ParseError::UnsupportedBlock { .. }))
        );
    }

    #[test]
    fn at_tags_modeled_as_interpolations() {
        // `{@html}`, `{@render}`, `{@const}`, `{@debug}`, `{@attach}` —
        // each is parsed as an Interpolation whose expression range
        // covers the body after the tag keyword. This is enough for the
        // template-ref pass to extract identifier references, which is
        // all type-checking needs at this level. Real per-tag semantics
        // (e.g. `@const` introduces a binding) aren't modeled.
        for src in ["{@html foo}", "{@render fn(arg)}", "{@debug x, y}"] {
            let (frag, errors) = parse_template(src, Range::new(0, src.len() as u32));
            assert!(errors.is_empty(), "no errors for {src}: {errors:?}");
            assert_eq!(frag.nodes.len(), 1, "single node for {src}");
            assert!(
                matches!(frag.nodes[0], Node::Interpolation(_)),
                "interpolation for {src}, got {:?}",
                frag.nodes[0]
            );
        }
    }

    #[test]
    fn element_with_simple_attrs_parsed() {
        let frag = parse_ok(r#"<div class="foo" id="bar">body</div>"#);
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.name, "div");
        assert_eq!(e.attributes.len(), 2);
        assert_eq!(e.children.nodes.len(), 1);
    }

    #[test]
    fn element_with_expression_attr_skipped_cleanly() {
        let frag = parse_ok(r#"<button onclick={handler}>click</button>"#);
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.name, "button");
    }

    #[test]
    fn parse_all_template_runs_merges_runs() {
        let src = "before<script>x</script>middle<style>y</style>after";
        // Simulate the runs that sections parser would emit.
        let runs = &[Range::new(0, 6), Range::new(24, 30), Range::new(45, 50)];
        let (frag, errors) = parse_all_template_runs(src, runs);
        assert!(errors.is_empty(), "{errors:?}");
        // 3 text nodes.
        assert_eq!(frag.nodes.len(), 3);
    }

    #[test]
    fn ranges_are_absolute_offsets_into_original_source() {
        // A fragment in the middle of a source file should produce ranges
        // that point at the original offsets, not re-based to 0.
        let src = "<script>x</script><p>hi</p>";
        let run_range = Range::new(18, src.len() as u32);
        let (frag, errors) = parse_template(src, run_range);
        assert!(errors.is_empty(), "{errors:?}");
        let Node::Element(e) = &frag.nodes[0] else {
            unreachable!()
        };
        assert_eq!(e.range.start, 18);
        assert_eq!(e.range.slice(src), "<p>hi</p>");
    }

    #[test]
    fn nbsp_between_attributes_separates_them() {
        // Upstream is_whitespace accepts NBSP (and U+2000-200A, U+2028/9,
        // U+3000, U+FEFF) anywhere whitespace separates tokens; NBSP
        // between attributes is easy to type accidentally (Alt+Space).
        let src = "<div\u{a0}a=\"1\"\u{a0}b=\"2\"\u{a0}>hi</div>";
        let frag = parse_ok(src);
        let [Node::Element(e)] = frag.nodes.as_slice() else {
            panic!("expected one element, got {:?}", frag.nodes);
        };
        let names: Vec<_> = e
            .attributes
            .iter()
            .filter_map(|a| match a {
                crate::ast::Attribute::Plain(p) => Some(p.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["a", "b"], "attrs: {:?}", e.attributes);
    }

    #[test]
    fn unicode_whitespace_after_open_brace() {
        let src = "{\u{a0}#if x}a{\u{3000}/if}";
        let frag = parse_ok(src);
        assert!(
            matches!(frag.nodes.as_slice(), [Node::IfBlock(_)]),
            "got {:?}",
            frag.nodes
        );
    }

    #[test]
    fn unicode_snippet_name() {
        let src = "{#snippet ヘッダ()}hi{/snippet}";
        let frag = parse_ok(src);
        let [Node::SnippetBlock(s)] = frag.nodes.as_slice() else {
            panic!("expected one snippet, got {:?}", frag.nodes);
        };
        assert_eq!(s.name, "ヘッダ");
    }

    #[test]
    fn unicode_shorthand_attribute() {
        // `{変数}` shorthand — identifiers are full-Unicode upstream
        // (read_identifier uses acorn's isIdentifierStart/Char).
        let src = "<div {変数}>x</div>";
        let frag = parse_ok(src);
        let [Node::Element(e)] = frag.nodes.as_slice() else {
            panic!("expected one element, got {:?}", frag.nodes);
        };
        let [crate::ast::Attribute::Shorthand(s)] = e.attributes.as_slice() else {
            panic!("expected one shorthand attr, got {:?}", e.attributes);
        };
        assert_eq!(s.name, "変数");
    }

    #[test]
    fn textarea_children_are_text_not_markup() {
        // Upstream reads textarea content as a text/mustache sequence up
        // to the closing tag — embedded tags are TEXT, not elements.
        let src = "<textarea><br>hi</textarea>";
        let frag = parse_ok(src);
        let [Node::Element(e)] = frag.nodes.as_slice() else {
            panic!("expected one element, got {:?}", frag.nodes);
        };
        assert_eq!(e.name, "textarea");
        let [Node::Text(t)] = e.children.nodes.as_slice() else {
            panic!("expected one text child, got {:?}", e.children.nodes);
        };
        assert_eq!(t.range.slice(src), "<br>hi");
    }

    #[test]
    fn textarea_interpolations_still_parse() {
        let src = "<textarea>a{value}b</textarea>";
        let frag = parse_ok(src);
        let [Node::Element(e)] = frag.nodes.as_slice() else {
            panic!("expected one element, got {:?}", frag.nodes);
        };
        let [Node::Text(_), Node::Interpolation(i), Node::Text(_)] = e.children.nodes.as_slice()
        else {
            panic!(
                "expected text/interpolation/text, got {:?}",
                e.children.nodes
            );
        };
        assert_eq!(i.expression_range.slice(src), "value");
    }

    #[test]
    fn textarea_close_tag_may_carry_attributes() {
        // Upstream's closing regex is /<\/textarea(\s[^>]*)?>/iy.
        let src = "<textarea>x</textarea foo=\"bar\">rest";
        let frag = parse_ok(src);
        let [Node::Element(e), Node::Text(t)] = frag.nodes.as_slice() else {
            panic!("expected element + trailing text, got {:?}", frag.nodes);
        };
        assert_eq!(e.name, "textarea");
        assert_eq!(t.range.slice(src), "rest");
    }

    #[test]
    fn textarea_close_like_text_stays_text() {
        // `</textareas>` does not match the closing regex — it is text.
        let src = "<textarea></textareas></textarea>";
        let frag = parse_ok(src);
        let [Node::Element(e)] = frag.nodes.as_slice() else {
            panic!("expected one element, got {:?}", frag.nodes);
        };
        let [Node::Text(t)] = e.children.nodes.as_slice() else {
            panic!("expected one text child, got {:?}", e.children.nodes);
        };
        assert_eq!(t.range.slice(src), "</textareas>");
    }

    #[test]
    fn whitespace_after_open_brace_in_block_tags() {
        // Upstream's tag lexer advances past `{` and allows whitespace
        // BEFORE classifying the sigil, so `{ #if}`, `{ :else}` and
        // `{ /if}` are all valid.
        let src = "{ #if x}a{ :else}b{ /if}";
        let frag = parse_ok(src);
        let [Node::IfBlock(b)] = frag.nodes.as_slice() else {
            panic!("expected one IfBlock, got {:?}", frag.nodes);
        };
        assert_eq!(b.condition_range.slice(src), "x");
        assert!(b.alternate.is_some(), "alternate branch dropped");
    }

    #[test]
    fn whitespace_after_open_brace_close_tag_variants() {
        for src in ["{#if x}a{\t/if}", "{#if x}a{\n  /if}", "{#if x}a{ /if }"] {
            let frag = parse_ok(src);
            assert!(
                matches!(frag.nodes.as_slice(), [Node::IfBlock(_)]),
                "expected one IfBlock for {src:?}, got {:?}",
                frag.nodes
            );
        }
    }

    #[test]
    fn whitespace_after_open_brace_in_each_and_at_tags() {
        let src = "{ #each xs as x}{ @html x}{ /each}";
        let frag = parse_ok(src);
        let [Node::EachBlock(b)] = frag.nodes.as_slice() else {
            panic!("expected one EachBlock, got {:?}", frag.nodes);
        };
        let [Node::Interpolation(i)] = b.body.nodes.as_slice() else {
            panic!("expected one Interpolation, got {:?}", b.body.nodes);
        };
        assert_eq!(i.kind, InterpolationKind::AtHtml);
        assert_eq!(i.expression_range.slice(src), "x");
    }

    /// The `{#each …}` of a component's template, parsed after `script`.
    fn each_block_after(
        script: &str,
        template: &str,
    ) -> (crate::ast::EachBlock, String, Vec<ParseError>) {
        let src = format!("{script}{template}");
        let range = Range::new(script.len() as u32, src.len() as u32);
        let (frag, errors) = parse_template(&src, range);
        let Some(Node::EachBlock(b)) = frag.nodes.into_iter().next() else {
            panic!("expected an EachBlock for {template:?}");
        };
        (*b, src, errors)
    }

    #[test]
    fn each_tag_ends_where_the_compilers_read_ends() {
        // The compiler blanks `?` in `?:` to a space before reading the
        // annotation, so positions hold and the read ends after the
        // type: `, i` is the index.
        let (b, src, errors) = each_block_after(
            "<script lang=\"ts\"></script>",
            "{#each rows as row: { b?: number }, i}x{/each}",
        );
        assert!(errors.is_empty(), "{errors:?}");
        let clause = b.as_clause.expect("as-clause");
        assert_eq!(clause.context_range.map(|r| r.slice(&src)), Some("row"));
        assert_eq!(clause.index_range.map(|r| r.slice(&src)), Some("i"));
        let [Node::Text(text)] = b.body.nodes.as_slice() else {
            panic!("expected one text node, got {:?}", b.body.nodes);
        };
        assert_eq!(text.range.slice(&src), "x");
    }

    #[test]
    fn await_value_tag_ends_where_the_compilers_read_ends() {
        // The same `?:` blanking as an `{#each}` context: the value's
        // reading ends after the type.
        for template in [
            "{#await p then v: { a?: number }}x{/await}",
            "{#await p}{:then v: { a?: number }}x{/await}",
        ] {
            let src = format!("<script lang=\"ts\"></script>{template}");
            let range = Range::new(27, src.len() as u32);
            let (frag, errors) = parse_template(&src, range);
            assert!(errors.is_empty(), "{template}: {errors:?}");
            let Some(Node::AwaitBlock(b)) = frag.nodes.first() else {
                panic!("expected an AwaitBlock for {template:?}");
            };
            let then = b.then_branch.as_ref().expect("then branch");
            assert_eq!(
                then.context_range.map(|r| r.slice(&src)),
                Some("v: { a?: number }"),
                "{template}"
            );
            let [Node::Text(text)] = then.body.nodes.as_slice() else {
                panic!("expected one text node, got {:?}", then.body.nodes);
            };
            assert_eq!(text.range.slice(&src), "x", "{template}");
        }
    }

    #[test]
    fn each_tag_with_unpaired_brackets_is_still_a_block() {
        // The compiler throws `expected_token` at the `]`; the block stays
        // so the error has a place.
        let (b, src, _) = each_block_after("<script></script>", "{#each [] as {a]}{/each}");
        let error = b.open_error.expect("the compiler's error");
        assert_eq!(error.at as usize, src.find("a]").unwrap() + 1);
        assert_eq!(
            error.kind,
            crate::tag_read::TagReadErrorKind::ExpectedToken("}")
        );
    }

    #[test]
    fn at_tag_keyword_is_read_by_prefix() {
        // The compiler takes the first of html / debug / const / render
        // that the text after `@` starts with: `{@debugx}` debugs `x`,
        // `{@constx a}` is a `{@const}` whose whitespace is missing.
        let cases = [
            ("{@debugx}", InterpolationKind::AtDebug, "x"),
            ("{@debugger}", InterpolationKind::AtDebug, "ger"),
            ("{@constx a = 1}", InterpolationKind::AtConst, "x a = 1"),
            ("{@htmlfoo bar}", InterpolationKind::AtHtml, "foo bar"),
            ("{@renderx()}", InterpolationKind::AtRender, "x()"),
            ("{@HTML x}", InterpolationKind::AtTag, "x"),
            ("{@attachx}", InterpolationKind::AtTag, ""),
        ];
        for (src, kind, expression) in cases {
            let frag = parse_ok(src);
            let [Node::Interpolation(i)] = frag.nodes.as_slice() else {
                panic!(
                    "expected one Interpolation for {src:?}, got {:?}",
                    frag.nodes
                );
            };
            assert_eq!(i.kind, kind, "{src:?}");
            assert_eq!(i.expression_range.slice(src), expression, "{src:?}");
        }
    }

    #[test]
    fn whitespace_after_open_brace_before_declaration_tag() {
        let src = "{ const y = 1}";
        let frag = parse_ok(src);
        let [Node::Interpolation(i)] = frag.nodes.as_slice() else {
            panic!("expected one Interpolation, got {:?}", frag.nodes);
        };
        assert_eq!(i.kind, InterpolationKind::DeclConst);
        assert_eq!(i.expression_range.slice(src), "y = 1");
    }

    #[test]
    fn brace_leading_comment_is_expression_not_block_close() {
        // `{/* note */ x}` starts with `/` but that `/` opens a comment,
        // not a `{/...}` close tag — upstream only treats `/` as a close
        // sigil when it isn't `//` or `/*`.
        for src in ["{/* note */ x}", "{ /* note */ x}"] {
            let range = Range::new(0, src.len() as u32);
            let (frag, errors) = parse_template(src, range);
            assert!(
                errors.is_empty(),
                "unexpected errors for {src:?}: {errors:?}"
            );
            let [Node::Interpolation(i)] = frag.nodes.as_slice() else {
                panic!(
                    "expected one Interpolation for {src:?}, got {:?}",
                    frag.nodes
                );
            };
            assert_eq!(i.kind, InterpolationKind::Expression);
        }
    }
}
