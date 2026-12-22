//! Full-text search of the Vault: the lines of a note that hold a piece of text, found
//! anew on every search. Nothing is indexed or kept between searches ("やらないこと").

use std::borrow::Cow;
use std::fs::File;
use std::io::Read;
use std::ops::Range;
use std::path::Path;

use crate::document::{self, LineEnding};

/// Files larger than this are not searched: a note is far smaller, and reading a video or
/// a disk image on every keystroke would stall the search. A tab's unsaved text is held to
/// it too.
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Only this much of a file is read before deciding whether it is text.
const SNIFF_BYTES: u64 = 8 * 1024;
/// A line shows at most this many characters before its first match, so the match stays in
/// view when the row cuts the line short.
const CONTEXT_CHARS: usize = 24;
/// What a row surely has room for in the search box at its full width, as [`half_widths`]
/// counts it.
const ROW_HALF_WIDTHS: usize = 80;
/// The most characters a row keeps of a line; the row cuts it shorter still. No more matches
/// than this fit in a row, so no more are kept for a line.
const SNIPPET_CHARS: usize = 240;

/// What is searched for, compared without regard to case.
#[derive(Clone, Debug)]
pub struct Query {
    needle: String,
    fold: Fold,
}

/// How much of the text must be lowered before comparing it with the query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fold {
    /// The query has no letters with case, such as Japanese, so the text is used as it is.
    None,
    /// ASCII lowering keeps every byte in place.
    Ascii,
    /// Full lowering, which can change the length of a character.
    Unicode,
}

impl Query {
    /// `None` when there is nothing to search for.
    pub fn new(text: &str) -> Option<Self> {
        if text.trim().is_empty() {
            return None;
        }
        let caseless = text.chars().all(|ch| {
            ch.to_lowercase().eq(std::iter::once(ch)) && ch.to_uppercase().eq(std::iter::once(ch))
        });
        let (needle, fold) = if caseless {
            (text.to_string(), Fold::None)
        } else if text.is_ascii() {
            (text.to_ascii_lowercase(), Fold::Ascii)
        } else {
            // Lowered a character at a time, exactly as the text is.
            (text.chars().flat_map(lower).collect(), Fold::Unicode)
        };
        Some(Self { needle, fold })
    }
}

/// A line that holds the query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMatch {
    /// Counted from 1.
    pub line: usize,
    /// The first match, as byte offsets within the line, where the editor selects it.
    pub columns: Range<usize>,
    /// The part of the line a result row shows, and the matches in it (byte ranges).
    pub snippet: String,
    pub marks: Vec<Range<usize>>,
}

/// The lines of `text` that hold `query`, in order, at most `limit` of them. `text` has LF
/// line breaks, as the editor holds it.
pub fn find_lines(text: &str, query: &Query, limit: usize) -> Vec<LineMatch> {
    let mut found = Vec::new();
    // The offsets of the lowered text are kept in `u32`; the search never reads that much.
    if limit == 0 || u32::try_from(text.len()).is_err() {
        return found;
    }
    let fold = match query.fold {
        // The only letters outside ASCII that lower into it, so that "k" finds the Kelvin
        // sign as "K" does.
        Fold::Ascii if text.contains(['\u{130}', '\u{212A}']) => Fold::Unicode,
        fold => fold,
    };
    let (haystack, origin) = match fold {
        Fold::None => (Cow::Borrowed(text), None),
        Fold::Ascii => (Cow::Owned(text.to_ascii_lowercase()), None),
        Fold::Unicode => {
            let (folded, origin) = lower_with_origin(text);
            (Cow::Owned(folded), origin)
        }
    };
    // A match maps back to the whole characters of `text` it covers, even when it starts or
    // ends inside what one character lowered to.
    let to_text = |at: usize, len: usize| match &origin {
        None => at..at + len,
        Some(origin) => {
            let last = origin[at + len - 1] as usize;
            let last_len = text[last..].chars().next().map_or(0, char::len_utf8);
            origin[at] as usize..last + last_len
        }
    };
    // The line being collected: its number, where it starts, and its matches so far.
    let mut current: Option<(usize, usize, Vec<Range<usize>>)> = None;
    let (mut line, mut line_start, mut counted_to) = (1, 0, 0);
    let mut matched_to = 0;
    for (at, piece) in haystack.match_indices(query.needle.as_str()) {
        let Range { start, end } = to_text(at, piece.len());
        // Two matches inside one such character would cover it twice.
        let start = start.max(matched_to);
        if start >= end {
            continue;
        }
        matched_to = end;
        for (offset, _) in text[counted_to..start].match_indices('\n') {
            line += 1;
            line_start = counted_to + offset + 1;
        }
        counted_to = start;
        match &mut current {
            Some((number, _, ranges)) if *number == line => {
                // A long line full of matches would otherwise keep them all.
                if ranges.len() < SNIPPET_CHARS {
                    ranges.push(start..end);
                }
            }
            _ => {
                if let Some(done) = current.take() {
                    found.push(line_match(text, done));
                    if found.len() == limit {
                        return found;
                    }
                }
                current = Some((line, line_start, std::iter::once(start..end).collect()));
            }
        }
    }
    if let Some(done) = current {
        found.push(line_match(text, done));
    }
    found
}

/// Builds the result for one line from its matches, given as offsets into the whole text.
fn line_match(text: &str, (line, start, ranges): (usize, usize, Vec<Range<usize>>)) -> LineMatch {
    let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
    let line_text = &text[start..end];
    let ranges: Vec<Range<usize>> = ranges
        .into_iter()
        .map(|range| range.start - start..range.end.min(end) - start)
        .collect();
    let columns = ranges[0].clone();
    let (snippet, marks) = snippet(line_text, &ranges);
    LineMatch {
        line,
        columns,
        snippet,
        marks,
    }
}

/// The part of `line` a row shows: without its indent, from its start when the first match
/// fits in the row that way and from a little before the match otherwise, and not much longer
/// than a row can hold. `marks` are moved to match.
fn snippet(line: &str, marks: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    // A match in the indent (a query starting with spaces) keeps it.
    let indent = (line.len() - line.trim_start().len())
        .min(marks.first().map_or(usize::MAX, |mark| mark.start));
    let first = marks.first().map_or(indent, |mark| mark.start.max(indent));
    let mut start = indent;
    let before = line[indent..first].chars().count();
    let shown_to = marks.first().map_or(first, |mark| mark.end.max(first));
    if before > CONTEXT_CHARS && half_widths(&line[indent..shown_to]) > ROW_HALF_WIDTHS {
        start = line[..first]
            .char_indices()
            .rev()
            .nth(CONTEXT_CHARS - 1)
            .map_or(indent, |(at, _)| at);
    }
    let end = line[start..]
        .char_indices()
        .nth(SNIPPET_CHARS)
        .map_or(line.len(), |(at, _)| start + at);
    let prefix = if start > indent { "…" } else { "" };
    // A tab would draw as nothing in a row; a space keeps the byte offsets.
    let shown = format!("{prefix}{}", line[start..end].replace('\t', " "));
    let shift = |at: usize| at - start + prefix.len();
    // A match running past the end of the row is marked as far as the row goes.
    let marks = marks
        .iter()
        .filter(|mark| mark.start < end && mark.end > start)
        .map(|mark| shift(mark.start.max(start))..shift(mark.end.min(end)))
        .collect();
    (shown, marks)
}

/// Roughly how wide `text` is drawn: 1 for an ASCII character and 2 for any other.
fn half_widths(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

/// One character lowered for comparing. A final sigma becomes the ordinary one: which of
/// the two "Σ" lowers to depends on where it stands in a word.
fn lower(ch: char) -> impl Iterator<Item = char> {
    ch.to_lowercase().map(|ch| if ch == 'ς' { 'σ' } else { ch })
}

/// `text` lowered, with the offset in `text` of the character each byte of the result
/// came from, when lowering changed the length of some character; otherwise the offsets
/// are the same and no table is needed. `text` is under 4 GiB.
fn lower_with_origin(text: &str) -> (String, Option<Vec<u32>>) {
    let mut folded = String::with_capacity(text.len());
    let mut same_length = true;
    for ch in text.chars() {
        let before = folded.len();
        folded.extend(lower(ch));
        same_length &= folded.len() - before == ch.len_utf8();
    }
    if same_length {
        return (folded, None);
    }
    // Rare (such as "İ"), so the table, four bytes for each byte, is built only then.
    let mut origin = Vec::with_capacity(folded.len());
    for (at, ch) in text.char_indices() {
        let grown = lower(ch).map(char::len_utf8).sum();
        origin.extend(std::iter::repeat_n(at as u32, grown));
    }
    (folded, Some(origin))
}

/// The text of the file at `path`, or `None` when it is not a text file the search reads:
/// too large, unreadable, or binary (a picture or a PDF beside the notes), which is told by
/// its first bytes before the rest is read.
pub fn read_text(path: &Path) -> Option<String> {
    // The scan does not follow links, and a file swapped for one since is not read either.
    if std::fs::symlink_metadata(path)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    (&mut file).take(SNIFF_BYTES).read_to_end(&mut bytes).ok()?;
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
    if !utf16 && bytes.contains(&0) {
        return None;
    }
    // A file another program is still writing stops at the limit too.
    let room = MAX_FILE_BYTES + 1 - bytes.len() as u64;
    file.take(room).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    document::decode(&bytes, LineEnding::Lf)
        .ok()
        .map(|decoded| decoded.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Found = (usize, Range<usize>, String, Vec<Range<usize>>);

    fn lines(text: &str, query: &str) -> Vec<Found> {
        find_lines(text, &Query::new(query).unwrap(), usize::MAX)
            .into_iter()
            .map(|found| (found.line, found.columns, found.snippet, found.marks))
            .collect()
    }

    #[test]
    fn an_empty_query_searches_nothing() {
        assert!(Query::new("").is_none());
        assert!(Query::new("  \t").is_none());
        assert!(Query::new(" 会議 ").is_some());
    }

    #[test]
    fn lines_are_counted_from_one_and_each_line_is_listed_once() {
        let text = "一行目\n会議の議事録\n\n会議と会議\n終わり";
        assert_eq!(
            lines(text, "会議"),
            vec![
                (
                    2,
                    0..6,
                    "会議の議事録".to_string(),
                    std::iter::once(0..6).collect()
                ),
                (4, 0..6, "会議と会議".to_string(), vec![0..6, 9..15]),
            ]
        );
    }

    #[test]
    fn case_is_ignored_for_ascii_and_other_letters() {
        assert_eq!(lines("Rust and rust\nRUST", "rust").len(), 2);
        assert_eq!(lines("Rust and rust\nRUST", "RUST")[0].3, vec![0..4, 9..13]);
        assert_eq!(lines("Élan\nélan", "ÉLAN").len(), 2);
        // A Japanese query is compared as it is, and a Latin letter beside it still matches.
        assert_eq!(lines("会議A\n会議a", "会議a").len(), 2);
    }

    #[test]
    fn a_character_that_grows_when_lowered_keeps_the_offsets_right() {
        // "İ" lowers to two characters, which moves every later byte of the lowered text.
        let text = "İİ Mémo\nMÉMO";
        let found = lines(text, "mémo");
        assert_eq!(found[0].0, 1);
        assert_eq!(&text[found[0].1.clone()], "Mémo");
        assert_eq!(&found[0].2[found[0].3[0].clone()], "Mémo");
        assert_eq!(found[1].0, 2);
    }

    #[test]
    fn a_match_covers_the_whole_characters_it_falls_in() {
        // "İ" lowers to "i" and a combining dot: "i" ends inside it, and still selects it.
        let text = "会İ";
        let found = lines(text, "会i");
        assert_eq!(&text[found[0].1.clone()], "会İ");
        assert_eq!(&found[0].2[found[0].3[0].clone()], "会İ");
        // The Kelvin sign lowers to "k", so an ASCII query finds it as "K" does.
        let text = "\u{212A}elvin";
        assert_eq!(lines(text, "kelvin")[0].1, 0..text.len());
        assert_eq!(lines(text, "\u{212A}ELVIN")[0].1, 0..text.len());
    }

    #[test]
    fn a_final_sigma_matches_the_ordinary_one() {
        assert_eq!(lines("ΟΣ", "ΟΣ").len(), 1);
        assert_eq!(lines("ος\nοσ", "ΟΣ").len(), 2);
        assert_eq!(lines("ΟΣ", "ος").len(), 1);
    }

    #[test]
    fn a_long_line_keeps_only_the_matches_a_row_can_show() {
        let found = lines(&"a".repeat(100_000), "a");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].3.len(), SNIPPET_CHARS);
        // A match longer than the row is marked as far as the row goes.
        let line = format!("{}{}", "x".repeat(10), "y".repeat(300));
        let found = lines(&line, &"y".repeat(300));
        assert_eq!(found[0].3, vec![10..SNIPPET_CHARS]);
    }

    #[test]
    fn the_limit_counts_lines() {
        let text = "a\na\na\na";
        let found = find_lines(text, &Query::new("a").unwrap(), 2);
        assert_eq!(found.iter().map(|f| f.line).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn a_row_starts_shortly_before_a_match_too_far_in_to_show() {
        // A match the row has room for leaves the line whole.
        for near in ["前".repeat(30), "a".repeat(60)] {
            let near = format!("{near}目的");
            assert_eq!(lines(&near, "目的")[0].2, near);
        }
        let long = format!("\t{}目的の語{}", "前".repeat(40), "後".repeat(400));
        let found = lines(&long, "目的");
        let (_, columns, snippet, marks) = &found[0];
        assert_eq!(&long[columns.clone()], "目的");
        assert!(snippet.starts_with('…'));
        assert_eq!(&snippet[marks[0].clone()], "目的");
        assert_eq!(snippet.chars().count(), 1 + SNIPPET_CHARS);
        // The indent is dropped and a tab inside the line becomes a space.
        let found = lines("    a\tb", "b");
        assert_eq!(found[0].2, "a b");
        assert_eq!(&found[0].2[found[0].3[0].clone()], "b");
    }

    #[test]
    fn binary_and_text_files_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("a.png");
        std::fs::write(&picture, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").unwrap();
        let note = dir.path().join("会議.md");
        std::fs::write(&note, "見出し\r\n本文").unwrap();
        assert_eq!(read_text(&picture), None);
        // Line breaks come as the editor holds them.
        assert_eq!(read_text(&note).as_deref(), Some("見出し\n本文"));
        // A link is not read, as the scan does not follow it. Making one needs a right that
        // not every account has; without it there is nothing to check.
        #[cfg(windows)]
        {
            let link = dir.path().join("link.md");
            if std::os::windows::fs::symlink_file(&note, &link).is_ok() {
                assert_eq!(read_text(&link), None);
            }
        }
    }
}
