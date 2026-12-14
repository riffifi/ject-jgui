use ::brockmann::widget::{SourceColor, SourceSpan};
use serde_json::Value;

pub(crate) const MAX_SPANS: usize = 4096;
const MAX_TEXT: usize = 128 * 1024;

/// Styling belongs to an exact text snapshot. Invalid or obsolete ranges do
/// not affect input handling and never replace the actual editor contents.
pub(crate) fn for_text(spec: &Value, value: &str) -> Option<Vec<SourceSpan>> {
    if value.len() > MAX_TEXT || value.contains('\r') || spec.get("text")?.as_str()? != value {
        return None;
    }
    let spans = spec.get("spans")?.as_array()?;
    if spans.len() > MAX_SPANS { return None; }
    let lines: Vec<_> = value.split('\n').collect();
    let mut result = Vec::with_capacity(spans.len());
    for span in spans {
        fn index(v: &Value, name: &str) -> Option<usize> {
            let n = v.get(name)?.as_f64()?;
            if n.fract() != 0. || !(0. ..=MAX_TEXT as f64).contains(&n) { return None; }
            Some(n as usize)
        }
        let line = index(span, "line")?.checked_sub(1)?;
        let start = index(span, "start_byte")?;
        let end = index(span, "end_byte")?;
        let text = *lines.get(line)?;
        if end <= start || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            return None;
        }
        let color = match span.get("kind")?.as_str()? {
            "keyword" => SourceColor::Keyword,
            "string" => SourceColor::String,
            "number" => SourceColor::Number,
            "comment" => SourceColor::Comment,
            _ => return None,
        };
        result.push(SourceSpan { line, start, end, color });
    }
    result.sort_unstable_by_key(|s| (s.line, s.start, s.end));
    if result.windows(2).any(|s| s[0].line == s[1].line && s[0].end > s[1].start) {
        return None;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_snapshot_and_utf8_bounds_keep_stale_annotations_out() {
        let span = |line, start, end| json!({"line":line, "start_byte":start, "end_byte":end, "kind":"keyword"});
        let make = |spans| json!({"text":"λ = 42\nend", "spans":spans});
        let text = "λ = 42\nend";
        let spans = for_text(&make(vec![span(2, 0, 3), span(1, 0, 2)]), text).unwrap();
        assert_eq!(spans[0], SourceSpan { line:0, start:0, end:2, color:SourceColor::Keyword });
        assert!(for_text(&make(vec![span(1, 0, 1)]), text).is_none());
        assert!(for_text(&make(vec![span(1, 0, 2), span(1, 0, 3)]), text).is_none());
        assert!(for_text(&make(vec![span(3, 0, 3)]), text).is_none());
        assert!(for_text(&make(vec![span(1, 0, 2)]), "µ = 42\nend").is_none());
        assert!(for_text(&make(vec![span(1, 0, 2); MAX_SPANS + 1]), text).is_none());
    }
}


/// A tolerant lexical highlighter for the Ject 1.0 editor. Interpolation is
/// colored as part of the enclosing string; this does not lint or run code.
pub(crate) fn for_ject(text: &str) -> Option<Vec<SourceSpan>> {
    if text.len() > MAX_TEXT || text.contains('\r') {
        return None;
    }
    let mut result = Vec::new();
    let mut pos = 0;
    let (mut line, mut line_start) = (0, 0);
    while pos < text.len() {
        let tail = &text[pos..];
        let first = tail.chars().next()?;
        let (width, color) = if let Some(comment) = tail.strip_prefix("#*") {
            (comment.find("*#").map_or(tail.len(), |i| i + 4), Some(SourceColor::Comment))
        } else if first == '#' {
            (tail.find('\n').unwrap_or(tail.len()), Some(SourceColor::Comment))
        } else if first == '"' {
            (string_end(tail), Some(SourceColor::String))
        } else if first.is_ascii_digit() {
            (number_end(tail), Some(SourceColor::Number))
        } else if first.is_alphabetic() || first == '_' {
            let width = tail.char_indices().find(|(_, ch)| !ch.is_alphanumeric() && *ch != '_')
                .map_or(tail.len(), |(i, _)| i);
            let color = match &tail[..width] {
                "let" | "const" | "fn" | "lambda" | "if" | "else" | "elseif" |
                "while" | "for" | "in" | "return" | "true" | "false" | "nil" |
                "end" | "do" | "then" | "import" | "export" | "from" | "as" |
                "and" | "or" | "not" | "match" | "when" | "struct" | "new" |
                "try" | "catch" | "throw" | "break" | "continue" | "to" =>
                    Some(SourceColor::Keyword),
                _ => None,
            };
            (width, color)
        } else {
            (first.len_utf8(), None)
        };
        let mut start = pos;
        for piece in text[pos..pos + width].split_inclusive('\n') {
            let newline = piece.ends_with('\n');
            let end = start + piece.len() - usize::from(newline);
            if let Some(color) = color.filter(|_| end > start) {
                if result.len() >= MAX_SPANS { return None; }
                result.push(SourceSpan { line, start: start - line_start, end: end - line_start, color });
            }
            start += piece.len();
            if newline {
                line += 1;
                line_start = start;
            }
        }
        pos += width;
    }
    Some(result)
}

fn string_end(tail: &str) -> usize {
    let mut chars = tail.char_indices().skip(1).peekable();
    let mut interpolation = 0usize;
    while let Some((i, ch)) = chars.next() {
        if interpolation != 0 {
            match ch {
                '{' => interpolation += 1,
                '}' => interpolation -= 1,
                _ => (),
            }
        } else if ch == '\\' {
            chars.next();
        } else if ch == '$' && chars.peek().is_some_and(|(_, next)| *next == '{') {
            chars.next();
            interpolation = 1;
        } else if ch == '"' {
            return i + 1;
        }
    }
    tail.len()
}

fn number_end(tail: &str) -> usize {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1) != Some(&b'.') {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) { i += 1; }
        while bytes.get(i).is_some_and(u8::is_ascii_digit) { i += 1; }
    }
    i
}

#[cfg(test)]
mod ject_tests {
    use super::*;

    #[test]
    fn ject_tokens_cover_unicode_comments_strings_and_numbers() {
        let text = concat!(
            "const λet = 1.5e-2 # rest\n",
            "#* first\nreturn 42 *# let λ = 1..3\n",
            "print \"a ${ {x: \"let\"} } b\"\n",
            "fn unfinished()\n    \"line one\nline two",
        );
        let lines: Vec<_> = text.lines().collect();
        let painted: Vec<_> = for_ject(text).unwrap().iter()
            .map(|s| (&lines[s.line][s.start..s.end], s.color)).collect();
        use SourceColor::*;
        assert_eq!(painted, [
            ("const", Keyword), ("1.5e-2", Number), ("# rest", Comment),
            ("#* first", Comment), ("return 42 *#", Comment), ("let", Keyword),
            ("1", Number), ("3", Number), ("\"a ${ {x: \"let\"} } b\"", String),
            ("fn", Keyword), ("\"line one", String), ("line two", String),
        ]);
        assert!(for_ject(&"let ".repeat(MAX_SPANS + 1)).is_none());
        assert!(for_ject(&" ".repeat(MAX_TEXT + 1)).is_none());
    }
}
