//! Where the `user:password` of the addresses (`scheme://user:password@host`) of a text is, for
//! those that hide it: the audit and all that is masked as it is (`audit.rs`), and the connection
//! test (`conn_test.rs`).

use std::ops::Range;

/// Where the first `://` of `text` is. JSON may write each `/` as `\/`, and as `\\/` inside another
/// JSON (SDB-826).
pub(crate) fn scheme_mark(text: &str) -> Option<Range<usize>> {
    text.match_indices(':').find_map(|(at, colon)| {
        let mut rest = &text[at + colon.len()..];
        for _ in 0..2 {
            rest = rest.trim_start_matches('\\').strip_prefix('/')?;
        }
        Some(at..text.len() - rest.len())
    })
}

/// The part before the `@` of each address of `text` that has one, in order and none inside
/// another. An address ends at a space, at one of `ends` or where the next one starts.
pub(crate) fn credentials(text: &str, ends: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(mark) = scheme_mark(&text[from..]) {
        let start = from + mark.end;
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || ends.contains(c))
            .unwrap_or(tail.len());
        // That `/` may be the next address's, with only a comma between the two (SDB-826).
        let end = scheme_mark(tail).map_or(end, |next| end.min(next.start));
        from = start + end;
        if let Some(length) = tail[..end].rfind('@').filter(|length| *length > 0) {
            found.push(start..start + length);
        }
    }
    found
}
