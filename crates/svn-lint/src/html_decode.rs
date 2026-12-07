//! The compiler's `decode_character_references`
//! (`phases/1-parse/utils/html.js`).
//!
//! The compiler decodes HTML character references in template text and
//! in static attribute values as it parses, so everything it checks
//! afterwards (a `role`, an `aria-*` value) sees `&#9;` as a tab and
//! `&nbsp;` as a no-break space.

use std::borrow::Cow;

use crate::html_entities::ENTITIES;

/// What code points 128–159 stand for: browsers read them as
/// Windows-1252.
const WINDOWS_1252: [u32; 32] = [
    8364, 129, 8218, 402, 8222, 8230, 8224, 8225, 710, 8240, 352, 8249, 338, 141, 381, 143, 144,
    8216, 8217, 8220, 8221, 8226, 8211, 8212, 732, 8482, 353, 8250, 339, 157, 382, 376,
];

/// `text` with its character references decoded. In an attribute value
/// a named reference without its `;` is left alone when a letter, a
/// digit, `_` or `=` follows it, and a line feed stays a line feed.
pub(crate) fn decode_character_references(text: &str, is_attribute_value: bool) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        match reference(after, is_attribute_value) {
            Some((len, Decoded::Code(code))) => {
                let code = validate_code(code, is_attribute_value);
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                rest = &after[len..];
            }
            // A name that stands for several code points is written as
            // they are.
            Some((len, Decoded::Sequence(points))) => {
                out.extend(points.iter().filter_map(|&point| char::from_u32(point)));
                rest = &after[len..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// What a reference stands for.
enum Decoded {
    /// One code point, which the compiler validates.
    Code(u32),
    /// Several, written as they are.
    Sequence(&'static [u32]),
}

/// The reference at the start of `text` (what follows an `&`): its
/// length and what it stands for. `None` when there is none.
fn reference(text: &str, is_attribute_value: bool) -> Option<(usize, Decoded)> {
    if let Some(number) = text.strip_prefix('#') {
        let (digits, radix) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (number, 10),
        };
        let count = digits
            .bytes()
            .take_while(|b| char::from(*b).is_digit(radix))
            .count();
        if count == 0 {
            return None;
        }
        let mut len = 1 + usize::from(radix == 16) + count;
        if text[len..].starts_with(';') {
            len += 1;
        }
        // A number too large to hold is no valid code point either way.
        let code = u32::from_str_radix(&digits[..count], radix).unwrap_or(u32::MAX);
        return Some((len, Decoded::Code(code)));
    }
    let first = usize::from(*text.as_bytes().first()?);
    ENTITIES_BY_FIRST_BYTE
        .get(first)?
        .iter()
        .find_map(|&index| {
            let (name, points) = ENTITIES[usize::from(index)];
            let after = text.strip_prefix(name)?;
            if is_attribute_value && !name.ends_with(';') {
                let next = after.chars().next();
                if next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '=') {
                    return None;
                }
            }
            Some((
                name.len(),
                match points {
                    [code] => Decoded::Code(*code),
                    _ => Decoded::Sequence(points),
                },
            ))
        })
}

/// The indices of [`ENTITIES`] by the first byte of the name (every
/// name is ASCII), each list in the table's order: the compiler takes
/// the first name in that order that matches, so the longest wins.
static ENTITIES_BY_FIRST_BYTE: std::sync::LazyLock<Vec<Vec<u16>>> =
    std::sync::LazyLock::new(|| {
        let mut by_first = vec![Vec::new(); 128];
        for (index, (name, _)) in ENTITIES.iter().enumerate() {
            if let (Some(&first), Ok(index)) = (name.as_bytes().first(), u16::try_from(index)) {
                if let Some(list) = by_first.get_mut(usize::from(first)) {
                    list.push(index);
                }
            }
        }
        by_first
    });

/// The code point the compiler writes for `code`: U+FFFD for one the
/// numeric character reference rules replace.
fn validate_code(code: u32, is_attribute_value: bool) -> u32 {
    // Outside an attribute value a line feed collapses with the
    // whitespace around it anyway.
    if code == 10 && !is_attribute_value {
        return 32;
    }
    match code {
        // NUL, UTF-16 surrogate halves and anything past U+10FFFF.
        0 | 55296..=57343 | 0x11_0000.. => 0xfffd,
        1..=127 | 160..=55295 | 57344..=0x10_ffff => code,
        128..=159 => WINDOWS_1252[(code - 128) as usize],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_what_the_compiler_decodes() {
        let attr = |s| decode_character_references(s, true).into_owned();
        assert_eq!(
            attr("&#9;button&#10;&#13;&#12;link&#9;"),
            "\tbutton\n\r\x0Clink\t"
        );
        assert_eq!(attr("button&nbsp;link"), "button\u{a0}link");
        assert_eq!(attr("lin&#x212A;"), "lin\u{212a}");
        assert_eq!(attr("a&amp;b"), "a&b");
        // Without its `;`, a named reference is kept before a word
        // character or `=`.
        assert_eq!(attr("?a=1&ampb=2"), "?a=1&ampb=2");
        assert_eq!(attr("?a=1&amp=2"), "?a=1&amp=2");
        assert_eq!(attr("a&amp b"), "a& b");
        assert_eq!(attr("&#128;"), "\u{20ac}");
        assert_eq!(attr("&#0;"), "\u{fffd}");
        assert_eq!(attr("&#xD800;&#x110000;"), "\u{fffd}\u{fffd}");
        assert_eq!(attr("&#x30000;&#xF0000;"), "\u{30000}\u{f0000}");
        assert_eq!(attr("&NotEqualTilde;"), "\u{2242}\u{338}");
        assert_eq!(attr("&bogus;"), "&bogus;");
        assert_eq!(
            decode_character_references("a&#10;b", false).into_owned(),
            "a b"
        );
    }
}
