//! Port of the compiler's stylesheet reader
//! (`phases/1-parse/read/style.js`).
//!
//! It reads the component text from the `<style>` content on, as the
//! compiler does: the text it reads is the whole component with its
//! trailing whitespace trimmed, and a rule may run past the first
//! `</style`. Only the first error is reported, as the compiler throws
//! it.

use std::cell::Cell;

use svn_core::Range;
use svn_parser::is_svelte_whitespace;

use super::ast::*;
use crate::codes::Code;
use crate::messages;

/// What the reader throws.
#[derive(Debug, Clone)]
pub(crate) enum ParseError {
    /// A compile error.
    Error {
        code: Code,
        message: String,
        range: Range,
    },
    /// A JavaScript exception, with its message.
    Exception(String),
}

type Result<T> = std::result::Result<T, ParseError>;

fn error(code: Code, message: String, start: u32, end: u32) -> ParseError {
    ParseError::Error {
        code,
        message,
        range: Range::new(start, end),
    }
}

/// Read the stylesheet whose content starts at `content_start`.
pub(crate) fn read_style(source: &str, content_start: u32) -> Result<StyleSheet> {
    let template = source.trim_end_matches(is_svelte_whitespace);
    let mut p = Parser {
        src: template,
        index: content_start as usize,
        rule_count: 0,
    };
    let children = p.read_body()?;
    p.eat_required("</style")?;
    Ok(StyleSheet {
        content_start,
        children,
    })
}

struct Parser<'s> {
    src: &'s str,
    index: usize,
    rule_count: usize,
}

impl Parser<'_> {
    fn len(&self) -> usize {
        self.src.len()
    }

    fn at_end(&self) -> bool {
        self.index >= self.len()
    }

    fn rest(&self) -> &str {
        self.src.get(self.index..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn pos(&self) -> u32 {
        self.index as u32
    }

    fn matches(&self, s: &str) -> bool {
        self.rest().starts_with(s)
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.matches(s) {
            self.index += s.len();
            true
        } else {
            false
        }
    }

    fn eat_required(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            let at = self.pos();
            Err(error(
                Code::expected_token,
                messages::expected_token(s),
                at,
                at,
            ))
        }
    }

    fn unexpected_eof(&self) -> ParseError {
        let at = self.len() as u32;
        error(Code::unexpected_eof, messages::unexpected_eof(), at, at)
    }

    fn allow_whitespace(&mut self) {
        let rest = self.rest();
        let trimmed = rest.trim_start_matches(is_svelte_whitespace);
        self.index += rest.len() - trimmed.len();
    }

    /// The compiler's `allow_comment_or_whitespace`. Comments are not
    /// kept: nothing reported depends on them.
    fn allow_comment_or_whitespace(&mut self, top_level: bool) -> Result<()> {
        self.allow_whitespace();
        loop {
            if self.matches("/*") {
                self.read_comment()?;
            } else if top_level && (self.eat("<!--") || self.eat("-->")) {
                // Single tokens CSS ignores at the top level of a sheet.
            } else {
                break;
            }
            self.allow_whitespace();
        }
        Ok(())
    }

    fn read_comment(&mut self) -> Result<()> {
        self.eat_required("/*")?;
        if self.at_end() {
            return Err(self.unexpected_eof());
        }
        match self.rest().find("*/") {
            Some(i) => self.index += i,
            None => self.index = self.len(),
        }
        self.eat_required("*/")
    }

    fn read_body(&mut self) -> Result<Vec<Node>> {
        let mut children = Vec::new();
        loop {
            self.allow_comment_or_whitespace(true)?;
            if self.matches("</style") || self.at_end() {
                break;
            }
            if self.matches("@") {
                children.push(Node::Atrule(Box::new(self.read_at_rule()?)));
            } else {
                children.push(Node::Rule(Box::new(self.read_rule()?)));
            }
        }
        Ok(children)
    }

    fn read_at_rule(&mut self) -> Result<Atrule> {
        self.eat_required("@")?;
        let name = self.read_identifier()?;
        let prelude = self.read_value()?;
        let block = if self.matches("{") {
            Some(self.read_block()?)
        } else {
            self.eat_required(";")?;
            None
        };
        Ok(Atrule {
            name,
            prelude,
            block,
        })
    }

    fn read_rule(&mut self) -> Result<Rule> {
        let id = self.rule_count;
        self.rule_count += 1;
        let prelude = self.read_selector_list(false)?;
        let block = self.read_block()?;
        Ok(Rule {
            id,
            prelude,
            block,
            parent_rule: Cell::new(None),
            has_local_selectors: Cell::new(false),
            has_global_selectors: Cell::new(false),
            is_global_block: Cell::new(false),
        })
    }

    fn list_ends(&self, inside_pseudo_class: bool) -> bool {
        if inside_pseudo_class {
            self.matches(")")
        } else {
            self.matches("{")
        }
    }

    fn read_selector_list(&mut self, inside_pseudo_class: bool) -> Result<SelectorList> {
        let mut children = Vec::new();
        self.allow_comment_or_whitespace(false)?;
        let start = self.pos();
        while !self.at_end() {
            children.push(self.read_selector(inside_pseudo_class)?);
            let end = self.pos();
            self.allow_comment_or_whitespace(false)?;
            if self.list_ends(inside_pseudo_class) {
                return Ok(SelectorList {
                    start,
                    end,
                    children,
                });
            }
            self.eat_required(",")?;
            self.allow_comment_or_whitespace(false)?;
        }
        Err(self.unexpected_eof())
    }

    fn read_selector(&mut self, inside_pseudo_class: bool) -> Result<ComplexSelector> {
        let list_start = self.pos();
        let mut children = Vec::new();
        let new_relative = |combinator: Option<Combinator>, start: u32| RelativeSelector {
            start,
            end: 0,
            combinator,
            selectors: Vec::new(),
            is_global: Cell::new(false),
            is_global_like: Cell::new(false),
        };
        let mut relative = new_relative(None, self.pos());

        while !self.at_end() {
            let start = self.pos();
            let kind = if self.eat("&") {
                Some(SimpleKind::Nesting)
            } else if self.eat("*") {
                if self.eat("|") {
                    self.read_namespaced_name()?;
                }
                Some(SimpleKind::Type {
                    name: "*".to_string(),
                })
            } else if self.eat("#") {
                Some(SimpleKind::Id {
                    name: self.read_identifier()?,
                })
            } else if self.eat(".") {
                Some(SimpleKind::Class {
                    name: self.read_identifier()?,
                })
            } else if self.eat("::") {
                let name = self.read_identifier()?;
                let args = self.read_pseudo_args()?;
                Some(SimpleKind::PseudoElement { name, args })
            } else if self.eat(":") {
                let name = self.read_identifier()?;
                let args = self.read_pseudo_args()?;
                Some(SimpleKind::PseudoClass { name, args })
            } else if self.eat("[") {
                Some(self.read_attribute_selector()?)
            } else if inside_pseudo_class && let Some(len) = match_nth_of(self.rest()) {
                // Before the combinator check, so the `+` of `+2n-1`
                // is not read as a combinator.
                self.index += len;
                Some(SimpleKind::Nth)
            } else if let Some(len) = match_percentage(self.rest()) {
                self.index += len;
                Some(SimpleKind::Percentage)
            } else if match_combinator(self.rest()).is_none() {
                let name = self.read_identifier()?;
                let name = if self.eat("|") {
                    self.read_namespaced_name()?
                } else {
                    name
                };
                Some(SimpleKind::Type { name })
            } else {
                None
            };
            if let Some(kind) = kind {
                relative.selectors.push(SimpleSelector {
                    start,
                    end: self.pos(),
                    kind,
                });
            }

            let index = self.index;
            self.allow_comment_or_whitespace(false)?;
            if self.matches(",") || self.list_ends(inside_pseudo_class) {
                // Rewind, so the list knows whether it goes on.
                self.index = index;
                relative.end = index as u32;
                children.push(relative);
                return Ok(ComplexSelector {
                    start: list_start,
                    end: index as u32,
                    children,
                    rule: Cell::new(None),
                    is_global: Cell::new(false),
                    used: Cell::new(false),
                });
            }

            self.index = index;
            if let Some(combinator) = self.read_combinator() {
                let combinator_start = combinator.start;
                let next = new_relative(Some(combinator), combinator_start);
                let previous = std::mem::replace(&mut relative, next);
                if !previous.selectors.is_empty() {
                    let mut previous = previous;
                    previous.end = index as u32;
                    children.push(previous);
                }
                self.allow_whitespace();
                if self.matches(",") || self.list_ends(inside_pseudo_class) {
                    let at = self.pos();
                    return Err(error(
                        Code::css_selector_invalid,
                        messages::css_selector_invalid(),
                        at,
                        at,
                    ));
                }
            }
        }
        Err(self.unexpected_eof())
    }

    /// The name after `ns|`: `*` or an identifier.
    fn read_namespaced_name(&mut self) -> Result<String> {
        if self.eat("*") {
            Ok("*".to_string())
        } else {
            self.read_identifier()
        }
    }

    fn read_pseudo_args(&mut self) -> Result<Option<SelectorList>> {
        if !self.eat("(") {
            return Ok(None);
        }
        let args = self.read_selector_list(true)?;
        self.eat_required(")")?;
        Ok(Some(args))
    }

    fn read_attribute_selector(&mut self) -> Result<SimpleKind> {
        self.allow_whitespace();
        let name = self.read_identifier()?;
        self.allow_whitespace();
        let mut value = None;
        let matcher = match_matcher(self.rest()).map(|len| {
            let m = self.rest()[..len].to_string();
            self.index += len;
            m
        });
        if matcher.is_some() {
            self.allow_whitespace();
            value = Some(self.read_attribute_value()?);
        }
        self.allow_whitespace();
        let flags_len = self
            .rest()
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        let flags = (flags_len > 0).then(|| {
            let f = self.rest()[..flags_len].to_string();
            self.index += flags_len;
            f
        });
        self.allow_whitespace();
        self.eat_required("]")?;
        Ok(SimpleKind::Attribute {
            name,
            matcher,
            value,
            flags,
        })
    }

    fn read_combinator(&mut self) -> Option<Combinator> {
        let start = self.index;
        self.allow_whitespace();
        let index = self.index;
        if let Some(len) = match_combinator(self.rest()) {
            let name = self.rest()[..len].to_string();
            self.index += len;
            let end = self.pos();
            self.allow_whitespace();
            return Some(Combinator {
                start: index as u32,
                end,
                name,
            });
        }
        if self.index != start {
            return Some(Combinator {
                start: start as u32,
                end: self.pos(),
                name: " ".to_string(),
            });
        }
        None
    }

    fn read_block(&mut self) -> Result<Block> {
        self.eat_required("{")?;
        let mut children = Vec::new();
        while !self.at_end() {
            self.allow_comment_or_whitespace(false)?;
            if self.matches("}") {
                break;
            }
            children.push(self.read_block_item()?);
        }
        self.eat_required("}")?;
        Ok(Block { children })
    }

    /// A declaration, rule or at-rule.
    fn read_block_item(&mut self) -> Result<Node> {
        if self.matches("@") {
            return Ok(Node::Atrule(Box::new(self.read_at_rule()?)));
        }
        // Read ahead to tell a declaration from a nested rule.
        let start = self.index;
        self.read_value()?;
        let is_rule = self.matches("{");
        self.index = start;
        if is_rule {
            Ok(Node::Rule(Box::new(self.read_rule()?)))
        } else {
            Ok(Node::Declaration(self.read_declaration()?))
        }
    }

    fn read_declaration(&mut self) -> Result<Declaration> {
        let start = self.pos();
        if self.at_end() {
            return Err(self.unexpected_eof());
        }
        let property_len = self
            .rest()
            .find(|c: char| is_svelte_whitespace(c) || c == ':')
            .unwrap_or(self.rest().len());
        let custom_property = self.rest()[..property_len].starts_with("--");
        self.index += property_len;
        self.allow_whitespace();
        self.eat(":");
        let index = self.pos();
        self.allow_whitespace();
        let value = self.read_value()?;
        if value.is_empty() && !custom_property {
            return Err(error(
                Code::css_empty_declaration,
                messages::css_empty_declaration(),
                start,
                index,
            ));
        }
        let end = self.pos();
        if !self.matches("}") {
            self.eat_required(";")?;
        }
        Ok(Declaration { start, end })
    }

    /// The text up to the next `;`, `{` or `}` outside quotes and
    /// `url(...)`, trimmed, without its comments.
    fn read_value(&mut self) -> Result<String> {
        let mut value = String::new();
        let mut escaped = false;
        let mut in_url = false;
        let mut quote_mark: Option<char> = None;
        while let Some(c) = self.peek() {
            if escaped {
                value.push('\\');
                value.push(c);
                escaped = false;
                self.index += c.len_utf8();
                continue;
            } else if c == '\\' {
                escaped = true;
                self.index += 1;
                continue;
            } else if Some(c) == quote_mark {
                quote_mark = None;
            } else if c == ')' {
                in_url = false;
            } else if quote_mark.is_none() && (c == '"' || c == '\'') {
                quote_mark = Some(c);
            } else if c == '(' && ends_with_url(&value) {
                in_url = true;
            } else if matches!(c, ';' | '{' | '}') && !in_url && quote_mark.is_none() {
                return Ok(value.trim_matches(is_svelte_whitespace).to_string());
            } else if c == '/'
                && !in_url
                && quote_mark.is_none()
                && self.rest()[1..].starts_with('*')
            {
                self.read_comment()?;
                continue;
            }
            value.push(c);
            self.index += c.len_utf8();
        }
        Err(self.unexpected_eof())
    }

    /// An attribute selector's value, quoted or not.
    fn read_attribute_value(&mut self) -> Result<String> {
        let mut value = String::new();
        let mut escaped = false;
        let quote_mark = if self.eat("\"") {
            Some('"')
        } else if self.eat("'") {
            Some('\'')
        } else {
            None
        };
        while let Some(c) = self.peek() {
            if escaped {
                value.push('\\');
                value.push(c);
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if match quote_mark {
                Some(q) => c == q,
                None => is_svelte_whitespace(c) || c == ']',
            } {
                if let Some(q) = quote_mark {
                    let mut buf = [0u8; 4];
                    self.eat_required(q.encode_utf8(&mut buf))?;
                }
                return Ok(value.trim_matches(is_svelte_whitespace).to_string());
            } else {
                value.push(c);
            }
            self.index += c.len_utf8();
        }
        Err(self.unexpected_eof())
    }

    /// A CSS identifier (`ident-token`), with escapes resolved.
    fn read_identifier(&mut self) -> Result<String> {
        let start = self.pos();
        let expected_identifier = || {
            error(
                Code::css_expected_identifier,
                messages::css_expected_identifier(),
                start,
                start,
            )
        };
        let rest = self.rest();
        let digit_after = |s: &str| s.as_bytes().first().is_some_and(u8::is_ascii_digit);
        if digit_after(rest) || (rest.starts_with('-') && digit_after(&rest[1..])) {
            return Err(expected_identifier());
        }
        let mut identifier = String::new();
        while let Some(c) = self.peek() {
            if c == '\\' {
                if let Some((code_point, len)) = unicode_sequence(self.rest()) {
                    let Some(character) = char::from_u32(code_point)
                        .or_else(|| (code_point <= 0x10ffff).then_some('\u{fffd}'))
                    else {
                        return Err(ParseError::Exception(format!(
                            "Invalid code point {code_point}"
                        )));
                    };
                    if character == '\\' {
                        identifier.push_str("\\\\");
                    } else {
                        identifier.push(character);
                    }
                    self.index += len;
                } else {
                    identifier.push('\\');
                    match self.rest()[1..].chars().next() {
                        Some(next) => {
                            identifier.push(next);
                            self.index += 1 + next.len_utf8();
                        }
                        None => {
                            // `undefined` in the compiler's string.
                            identifier.push_str("undefined");
                            self.index += 2;
                        }
                    }
                }
            } else if c as u32 >= 160 || c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                identifier.push(c);
                self.index += c.len_utf8();
            } else {
                break;
            }
        }
        if identifier.is_empty() {
            return Err(expected_identifier());
        }
        Ok(identifier)
    }
}

fn ends_with_url(value: &str) -> bool {
    let mut tail = value.chars().rev().take(3).collect::<Vec<_>>();
    tail.reverse();
    tail.len() == 3
        && tail
            .iter()
            .zip("url".chars())
            .all(|(a, b)| a.to_lowercase().eq(std::iter::once(b)))
}

/// `\\[0-9a-fA-F]{1,6}(\r\n|\s)?`: the code point and the length read.
fn unicode_sequence(s: &str) -> Option<(u32, usize)> {
    let hex = s
        .as_bytes()
        .get(1..)?
        .iter()
        .take(6)
        .take_while(|b| b.is_ascii_hexdigit())
        .count();
    if hex == 0 {
        return None;
    }
    let code_point = u32::from_str_radix(&s[1..1 + hex], 16).ok()?;
    let mut len = 1 + hex;
    let after = &s[len..];
    if after.starts_with("\r\n") {
        len += 2;
    } else if let Some(c) = after.chars().next()
        && is_svelte_whitespace(c)
    {
        len += c.len_utf8();
    }
    Some((code_point, len))
}

/// `(\+|~|>|\|\|)` at the start of `s`.
fn match_combinator(s: &str) -> Option<usize> {
    if s.starts_with("||") {
        Some(2)
    } else if s.starts_with(['+', '~', '>']) {
        Some(1)
    } else {
        None
    }
}

/// `[~^$*|]?=` at the start of `s`.
fn match_matcher(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    match b.first()? {
        b'=' => Some(1),
        b'~' | b'^' | b'$' | b'*' | b'|' if b.get(1) == Some(&b'=') => Some(2),
        _ => None,
    }
}

/// `\d+(\.\d+)?%` at the start of `s`.
fn match_percentage(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = digits(0);
    if i == 0 {
        return None;
    }
    if b.get(i) == Some(&b'.') {
        let frac = digits(i + 1);
        if frac > 0 {
            i += 1 + frac;
        }
    }
    (b.get(i) == Some(&b'%')).then_some(i + 1)
}

fn whitespace_len(s: &str) -> usize {
    s.len() - s.trim_start_matches(is_svelte_whitespace).len()
}

/// The `<an+b>` of `:nth-*()`, with its `of` (`REGEX_NTH_OF`), at the
/// start of `s`:
///
/// `(even|odd|[+-]?(\d+|\d*[nN](\s*[+-]\s*\d+)?))((?=\s*[,)])|\s+of(\s+|(?=[.#[*:&])))`
fn match_nth_of(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digits = |from: usize| {
        b.get(from..)
            .map_or(0, |r| r.iter().take_while(|c| c.is_ascii_digit()).count())
    };
    // The alternatives of the first group, longest first where the
    // regex would backtrack into a shorter one.
    let mut heads: Vec<usize> = Vec::new();
    for word in ["even", "odd"] {
        if s.starts_with(word) {
            heads.push(word.len());
        }
    }
    let sign = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    // `\d+`
    let d = digits(sign);
    // `\d*[nN](\s*[+-]\s*\d+)?`
    if matches!(b.get(sign + d), Some(b'n' | b'N')) {
        let after_n = sign + d + 1;
        let ws1 = whitespace_len(&s[after_n..]);
        if matches!(b.get(after_n + ws1), Some(b'+' | b'-')) {
            let at = after_n + ws1 + 1;
            let ws2 = whitespace_len(&s[at..]);
            let tail = digits(at + ws2);
            if tail > 0 {
                heads.push(at + ws2 + tail);
            }
        }
        heads.push(after_n);
    }
    if d > 0 {
        heads.push(sign + d);
    }
    heads.into_iter().find_map(|head| {
        let rest = &s[head..];
        // `(?=\s*[,)])`
        let ws = whitespace_len(rest);
        if rest[ws..].starts_with([',', ')']) {
            return Some(head);
        }
        // `\s+of(\s+|(?=[.#[*:&]))`
        if ws == 0 || !rest[ws..].starts_with("of") {
            return None;
        }
        let after_of = &rest[ws + 2..];
        let ws_after = whitespace_len(after_of);
        if ws_after > 0 {
            return Some(head + ws + 2 + ws_after);
        }
        after_of
            .starts_with(['.', '#', '[', '*', ':', '&'])
            .then_some(head + ws + 2)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nth_of() {
        assert_eq!(match_nth_of("2n+1)"), Some(4));
        assert_eq!(match_nth_of("2n + 1 of .x)"), Some(10));
        assert_eq!(match_nth_of("odd)"), Some(3));
        assert_eq!(match_nth_of("-n+3 of.a)"), Some(7));
        assert_eq!(match_nth_of("2nof .a)"), None);
        assert_eq!(match_nth_of("3)"), Some(1));
        assert_eq!(match_nth_of(".a)"), None);
    }

    #[test]
    fn percentage() {
        assert_eq!(match_percentage("50%{"), Some(3));
        assert_eq!(match_percentage("12.5% "), Some(5));
        assert_eq!(match_percentage("12.%"), None);
        assert_eq!(match_percentage("a%"), None);
    }

    fn parse(css: &str) -> Result<StyleSheet> {
        let src = format!("<style>{css}</style>");
        read_style(&src, 7)
    }

    #[test]
    fn reads_rules_and_nesting() {
        let sheet = parse("a > .b:not(.c), d { color: red; &:hover { x: y } }").unwrap();
        let Node::Rule(rule) = &sheet.children[0] else {
            panic!()
        };
        assert_eq!(rule.prelude.children.len(), 2);
        assert_eq!(rule.prelude.children[0].children.len(), 2);
        assert_eq!(rule.block.children.len(), 2);
    }

    #[test]
    fn errors() {
        let code = |r: Result<StyleSheet>| match r {
            Err(ParseError::Error { code, .. }) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(parse("a { color: }")), Code::css_empty_declaration);
        assert_eq!(code(parse("a > { }")), Code::css_selector_invalid);
        assert_eq!(code(parse(".1a { }")), Code::css_expected_identifier);
        assert_eq!(code(parse("a { b: c")), Code::unexpected_eof);
    }
}
