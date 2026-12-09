//! JavaScript string lengths count UTF-16 units. Limits shared with the
//! desktop (post size, field lengths) are measured the same way here.

pub fn len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Byte offset after the first `units` UTF-16 units, never inside a character.
fn offset(text: &str, units: usize) -> usize {
    let mut count = 0;
    for (index, ch) in text.char_indices() {
        if count + ch.len_utf16() > units {
            return index;
        }
        count += ch.len_utf16();
    }
    text.len()
}

/// The first `units` UTF-16 units (`text.slice(0, units)`).
pub fn prefix(text: &str, units: usize) -> &str {
    &text[..offset(text, units)]
}

/// The last `units` UTF-16 units (`text.slice(-units)`).
pub fn suffix(text: &str, units: usize) -> &str {
    let total = len(text);
    if units >= total {
        return text;
    }
    let skip = total - units;
    let start = offset(text, skip);
    // A character straddling the cut is dropped, as a lone surrogate would be.
    let start = if len(&text[..start]) < skip {
        text[start..]
            .chars()
            .next()
            .map_or(start, |ch| start + ch.len_utf8())
    } else {
        start
    };
    &text[start..]
}

#[cfg(test)]
mod tests {
    #[test]
    fn slices_by_utf16_units_on_character_boundaries() {
        assert_eq!(super::len("a😀"), 3);
        assert_eq!(super::prefix("a😀b", 2), "a");
        assert_eq!(super::prefix("a😀b", 3), "a😀");
        assert_eq!(super::suffix("a😀b", 1), "b");
        assert_eq!(super::suffix("a😀b", 2), "b");
        assert_eq!(super::suffix("a😀b", 3), "😀b");
        assert_eq!(super::suffix("ab", 9), "ab");
    }
}
