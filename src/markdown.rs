//! Markdown headings and marks, found without a full parser so the editor can tint them as the
//! user types. Does not depend on GPUI.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

/// Whether `path` names a Markdown file. Only these get heading highlights: in a `.txt`, a
/// script or `config.toml`, a line starting with `#` is usually a comment.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// What Enter does at the end of a list item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListEnter {
    /// Starts the next item: type a line break and this after it.
    Next(String),
    /// The item has no text, so it ends the list: take out this many bytes before the caret,
    /// the item's marker.
    End(usize),
}

/// What Enter does with the caret after `before`, the text of its line up to the caret, when
/// that line is a list item (`-`, `*`, `+`, `1.`, `1)`) or a quote (`>`); `None` for any other
/// line. A task's box starts empty on the next line, and a number goes up by one.
pub fn list_enter(before: &str) -> Option<ListEnter> {
    let body = before.trim_start_matches([' ', '\t']);
    let indent = &before[..before.len() - body.len()];
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let (marker, rest) = if let Some(rest) = body.strip_prefix("> ") {
        ("> ".to_string(), rest)
    } else if let Some(mark @ ('-' | '*' | '+')) = body.chars().next() {
        let rest = body[1..].strip_prefix(' ')?;
        let boxed = ["[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|task| rest.strip_prefix(task));
        match boxed {
            Some(rest) => (format!("{mark} [ ] "), rest),
            None => (format!("{mark} "), rest),
        }
    } else if (1..=9).contains(&digits) {
        // CommonMark allows nine digits, which also keeps the next number within range.
        let next = body[..digits].parse::<u64>().ok()? + 1;
        let mark = body[digits..]
            .chars()
            .next()
            .filter(|c| matches!(c, '.' | ')'))?;
        (
            format!("{next}{mark} "),
            body[digits + 1..].strip_prefix(' ')?,
        )
    } else {
        return None;
    };
    Some(if rest.trim().is_empty() {
        ListEnter::End(body.len())
    } else {
        ListEnter::Next(format!("{indent}{marker}"))
    })
}

/// A heading line, as UTF-8 byte offsets into the whole text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    /// The `#` characters.
    pub marker: Range<usize>,
    /// The text after them up to the end of the line; empty for a bare `#`.
    pub title: Range<usize>,
}

/// A piece of Markdown syntax that the editor colors, besides headings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// A list item's marker with its task box, or a quote's `>`.
    Marker,
    /// Inline code with its backticks.
    Code,
    /// A web address.
    Link,
}

/// Finds the marks of `text`, as UTF-8 byte ranges in order, none overlapping. Headings and
/// fenced code blocks have none. Gives up with `None` past `limit` marks. Each line is read by
/// itself, so code that runs over a line break is left plain.
pub fn marks(text: &str, limit: usize) -> Option<Vec<(Range<usize>, MarkKind)>> {
    let mut found = Vec::new();
    let mut fences = Fences::default();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        if !fences.hides(FenceLine::of(body)) && !is_heading(body) {
            line_marks(body, start, limit, &mut found);
            if found.len() > limit {
                return None;
            }
        }
        start += line.len();
    }
    Some(found)
}

/// Whether a line that follows `before`, whole lines from the top of the text, sits in a
/// fenced code block.
pub fn in_code_block(before: &str) -> bool {
    let mut fences = Fences::default();
    for line in before.split_inclusive('\n') {
        fences.hides(FenceLine::of(line.trim_end_matches(['\n', '\r'])));
    }
    fences.open.is_some()
}

/// Close enough to [`Scanner`]'s rule to keep marks out of headings.
fn is_heading(line: &str) -> bool {
    let body = line.trim_start_matches(' ');
    let after = body.trim_start_matches('#');
    let hashes = body.len() - after.len();
    line.len() - body.len() <= 3
        && (1..=6).contains(&hashes)
        && (after.is_empty() || after.starts_with([' ', '\t']))
}

/// Stops once `found` is past `limit`, as one line can hold a great many marks.
fn line_marks(line: &str, start: usize, limit: usize, found: &mut Vec<(Range<usize>, MarkKind)>) {
    let mut at = line.len() - line.trim_start_matches([' ', '\t']).len();
    // Quotes nest, and a list can sit in a quote.
    while line[at..].starts_with('>') && found.len() <= limit {
        found.push((start + at..start + at + 1, MarkKind::Marker));
        at += 1;
        at += usize::from(line[at..].starts_with(' '));
    }
    if let Some(length) = list_marker_len(&line[at..]) {
        found.push((start + at..start + at + length, MarkKind::Marker));
        at += length;
    }
    let bytes = line.as_bytes();
    let mut last_runs = None;
    while at < bytes.len() && found.len() <= limit {
        match bytes[at] {
            b'`' => {
                let ticks = bytes[at..].iter().take_while(|&&b| b == b'`').count();
                let closes = last_runs
                    .get_or_insert_with(|| last_tick_runs(bytes, at))
                    .get(&ticks)
                    .is_some_and(|&last| last > at);
                match closes
                    .then(|| closing_ticks(bytes, at + ticks, ticks))
                    .flatten()
                {
                    Some(end) => {
                        found.push((start + at..start + end, MarkKind::Code));
                        at = end;
                    }
                    None => at += ticks,
                }
            }
            b'h' => {
                let length = link_len(&line[at..]);
                if length > 0 {
                    found.push((start + at..start + at + length, MarkKind::Link));
                }
                at += length.max(1);
            }
            _ => at += 1,
        }
    }
}

/// The length of the marker `body` starts with, its task box included and the space after it
/// not: `-`, `*`, `+`, `1.`, `1)`, `- [ ]`.
fn list_marker_len(body: &str) -> Option<usize> {
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match body.as_bytes().get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => 1,
        b'.' | b')' if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    let rest = body[marker..].strip_prefix(' ')?;
    let boxed = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .any(|task| rest.starts_with(task));
    Some(if boxed { marker + 4 } else { marker })
}

/// Where the last run of each length of backticks starts, from `from` on. Without it, a line of
/// many runs that nothing closes would be read to its end once for each of them.
fn last_tick_runs(bytes: &[u8], from: usize) -> HashMap<usize, usize> {
    let mut last = HashMap::new();
    let mut at = from;
    while at < bytes.len() {
        let run = bytes[at..].iter().take_while(|&&b| b == b'`').count();
        if run > 0 {
            last.insert(run, at);
        }
        at += run.max(1);
    }
    last
}

/// Where a run of exactly `ticks` backticks, looked for from `from`, ends.
fn closing_ticks(bytes: &[u8], from: usize, ticks: usize) -> Option<usize> {
    let mut at = from;
    while at < bytes.len() {
        let run = bytes[at..].iter().take_while(|&&b| b == b'`').count();
        if run == ticks {
            return Some(at + run);
        }
        at += run.max(1);
    }
    None
}

/// The length of the web address `text` starts with, or 0. It ends before anything but the
/// ASCII an address is made of, as Japanese often goes on right after one, and leaves out the
/// punctuation of the sentence around it.
fn link_len(text: &str) -> usize {
    let Some(scheme) = ["https://", "http://"]
        .iter()
        .find(|scheme| text.starts_with(**scheme))
    else {
        return 0;
    };
    let length = text
        .bytes()
        .take_while(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>' | b'"' | b'`' | b')'))
        .count();
    let address = text[..length].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', ']']);
    if address.len() > scheme.len() {
        address.len()
    } else {
        0
    }
}

/// Which lines sit in a fenced code block, told line by line from the top.
#[derive(Default)]
struct Fences {
    /// The open code fence: its character and how many of them opened it.
    open: Option<(u8, usize)>,
}

impl Fences {
    /// Takes the next line; whether it is a fence or in the block of one.
    fn hides(&mut self, line: FenceLine) -> bool {
        if let FenceLine::Fence {
            c,
            count,
            backtick,
            text,
            ..
        } = line
            && count >= 3
        {
            match self.open {
                None if !(c == b'`' && backtick) => {
                    self.open = Some((c, count));
                    return true;
                }
                Some((open, opened_with)) if open == c && count >= opened_with && !text => {
                    self.open = None;
                    return true;
                }
                _ => {}
            }
        }
        self.open.is_some()
    }
}

/// Bytes kept from the start of each line, enough for three spaces, six `#` and the space
/// after them.
const PREFIX: usize = 16;

/// Finds the headings in a text given in pieces, such as a rope's chunks. Follows
/// CommonMark's ATX headings: up to three spaces, one to six `#`, then a space, a tab or the
/// end of the line, so a tag like `#memo` is not a heading. Lines inside fenced code blocks
/// are skipped, since a `#` there is usually a comment. A CR before a line break, which a
/// paste can bring in, is part of the break. Gives up with `None` past `limit` headings.
pub fn headings<'a>(
    chunks: impl IntoIterator<Item = &'a str>,
    limit: usize,
) -> Option<Vec<Heading>> {
    let mut scanner = Scanner {
        limit,
        ..Scanner::default()
    };
    let mut offset = 0;
    for chunk in chunks {
        scanner.feed(offset, chunk.as_bytes());
        if scanner.over {
            return None;
        }
        offset += chunk.len();
    }
    scanner.end_line(offset);
    (!scanner.over).then_some(scanner.headings)
}

/// How far the current line can be a code fence, followed byte by byte from its start.
#[derive(Clone, Copy)]
enum FenceLine {
    /// Only this many spaces so far.
    Indent(u8),
    /// `count` fence characters `c`; `in_run` while the line is still on them. After them,
    /// a backtick rules out opening a backtick fence, and anything but blanks rules out
    /// closing one (CommonMark 4.5).
    Fence {
        c: u8,
        count: usize,
        in_run: bool,
        backtick: bool,
        text: bool,
    },
    /// Cannot be a fence.
    No,
}

impl FenceLine {
    fn of(line: &str) -> Self {
        let mut state = Self::Indent(0);
        for b in line.bytes() {
            state = state.step(b);
            // Only a line that begins like a fence is worth following to its end.
            if matches!(state, Self::No) {
                break;
            }
        }
        state
    }

    fn step(self, b: u8) -> Self {
        match self {
            Self::Indent(n) => match b {
                b' ' if n < 3 => Self::Indent(n + 1),
                b'`' | b'~' => Self::Fence {
                    c: b,
                    count: 1,
                    in_run: true,
                    backtick: false,
                    text: false,
                },
                _ => Self::No,
            },
            Self::Fence {
                c,
                count,
                in_run: true,
                ..
            } if b == c => Self::Fence {
                c,
                count: count + 1,
                in_run: true,
                backtick: false,
                text: false,
            },
            Self::Fence {
                count,
                in_run: true,
                ..
            } if count < 3 => Self::No,
            Self::Fence {
                c,
                count,
                backtick,
                text,
                ..
            } => Self::Fence {
                c,
                count,
                in_run: false,
                backtick: backtick || b == b'`',
                text: text || !matches!(b, b' ' | b'\t' | b'\r'),
            },
            Self::No => Self::No,
        }
    }
}

struct Scanner {
    headings: Vec<Heading>,
    line_start: usize,
    prefix: [u8; PREFIX],
    prefix_len: usize,
    fence_line: FenceLine,
    /// The last byte of the current line so far, to tell a CR before the line break.
    last: u8,
    fences: Fences,
    limit: usize,
    /// More than `limit` headings were found.
    over: bool,
}

impl Default for Scanner {
    fn default() -> Self {
        Self {
            headings: Vec::new(),
            line_start: 0,
            prefix: [0; PREFIX],
            prefix_len: 0,
            fence_line: FenceLine::Indent(0),
            last: 0,
            fences: Fences::default(),
            limit: usize::MAX,
            over: false,
        }
    }
}

impl Scanner {
    /// `bytes` start at `offset` in the whole text.
    fn feed(&mut self, offset: usize, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() && !self.over {
            // Follow the start of the line, and all of a line that may be a code fence.
            while i < bytes.len()
                && bytes[i] != b'\n'
                && (self.prefix_len < PREFIX || !matches!(self.fence_line, FenceLine::No))
            {
                let b = bytes[i];
                if self.prefix_len < PREFIX {
                    self.prefix[self.prefix_len] = b;
                    self.prefix_len += 1;
                }
                self.fence_line = self.fence_line.step(b);
                self.last = b;
                i += 1;
            }
            // The rest of any other line only matters for where it ends.
            let Some(n) = bytes[i..].iter().position(|&b| b == b'\n') else {
                if i < bytes.len() {
                    self.last = bytes[bytes.len() - 1];
                }
                return;
            };
            if n > 0 {
                self.last = bytes[i + n - 1];
            }
            self.end_line(offset + i + n);
            i += n + 1;
            self.line_start = offset + i;
        }
    }

    /// The current line ends at `end`, before its line break.
    fn end_line(&mut self, end: usize) {
        let end = if self.last == b'\r' { end - 1 } else { end };
        let len = end - self.line_start;
        let line = &self.prefix[..self.prefix_len.min(len)];
        let fence_line = self.fence_line;
        self.prefix_len = 0;
        self.fence_line = FenceLine::Indent(0);
        self.last = 0;
        if self.fences.hides(fence_line) {
            return;
        }
        let indent = line.iter().take_while(|&&b| b == b' ').count();
        if indent > 3 {
            return;
        }
        let hashes = line[indent..].iter().take_while(|&&b| b == b'#').count();
        if !(1..=6).contains(&hashes) {
            return;
        }
        let after = indent + hashes;
        match line.get(after) {
            Some(b' ' | b'\t') => {}
            None if after == len => {}
            _ => return,
        }
        let gap = line[after..]
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        if self.headings.len() == self.limit {
            self.over = true;
            return;
        }
        let marker = self.line_start + indent;
        let title = (self.line_start + after + gap).min(end);
        self.headings.push(Heading {
            marker: marker..marker + hashes,
            title: title..end,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<Heading> {
        headings([text], usize::MAX).unwrap()
    }

    fn find(text: &str) -> Vec<(&str, &str)> {
        all(text)
            .into_iter()
            .map(|h| (&text[h.marker], &text[h.title]))
            .collect()
    }

    #[test]
    fn enter_carries_a_list_on_and_an_empty_item_ends_it() {
        let next = |text: &str| Some(ListEnter::Next(text.to_string()));
        assert_eq!(list_enter("- 牛乳"), next("- "));
        assert_eq!(list_enter("  * a"), next("  * "));
        assert_eq!(list_enter("- [x] 本を返す"), next("- [ ] "));
        assert_eq!(list_enter("9. a"), next("10. "));
        assert_eq!(list_enter("1) a"), next("2) "));
        assert_eq!(list_enter("> 引用"), next("> "));
        assert_eq!(list_enter("- "), Some(ListEnter::End(2)));
        assert_eq!(list_enter("  - [ ] "), Some(ListEnter::End(6)));
        assert_eq!(list_enter("10. "), Some(ListEnter::End(4)));
        for plain in ["", "text", "-", "-a", "---", "2026.12", "1.5", "2026年"] {
            assert_eq!(list_enter(plain), None, "{plain:?}");
        }
    }

    #[test]
    fn list_quote_code_and_address_are_marked() {
        use MarkKind::*;
        let find = |text: &'static str| -> Vec<(&str, MarkKind)> {
            (marks(text, usize::MAX).unwrap().into_iter())
                .map(|(range, kind)| (&text[range], kind))
                .collect()
        };
        assert_eq!(
            find("- 牛乳\r\n  - [x] `済`み\n12) a\n> > 引用\n> - b"),
            [
                ("-", Marker),
                ("- [x]", Marker),
                ("`済`", Code),
                ("12)", Marker),
                (">", Marker),
                (">", Marker),
                (">", Marker),
                ("-", Marker)
            ]
        );
        assert_eq!(
            find(
                "詳細はhttps://example.com/a?b=1を見る（http://example.com）。\n[x](https://a.example/)."
            ),
            [
                ("https://example.com/a?b=1", Link),
                ("http://example.com", Link),
                ("https://a.example/", Link)
            ]
        );
        assert_eq!(find("``a`b`` ` c"), [("``a`b``", Code)]);
        // Headings, fenced code and what only looks like a mark stay plain.
        assert!(find("# `a`\n```\n- a\n```\n---\n-a\n2026.12\nhttps://\n**太字**").is_empty());
        assert_eq!(find("```\n- a\n```\n- b"), [("-", Marker)]);
        assert_eq!(marks("- a\n- b", 1), None);
    }

    #[test]
    fn a_line_after_an_open_fence_is_in_a_code_block() {
        assert!(in_code_block("a\n```text\n- b\n"));
        assert!(!in_code_block("a\n```text\n- b\n```\n"));
        assert!(!in_code_block("- a `b`\n"));
        assert!(!in_code_block(""));
    }

    #[test]
    fn one_line_of_too_many_marks_gives_none() {
        assert_eq!(marks(&">".repeat(1000), 10), None);
        assert_eq!(marks(&"`a` ".repeat(1000), 10), None);
        assert_eq!(marks(&">".repeat(10), 10).unwrap().len(), 10);
    }

    #[test]
    fn runs_of_backticks_that_nothing_closes_are_not_code() {
        assert_eq!(marks("``` `` `a", 10), Some(vec![]));
        let text = "`` ` ``` `a` ``";
        assert_eq!(marks(text, 10), Some(vec![(0..text.len(), MarkKind::Code)]));
        let open: String = (1..200).map(|n| "`".repeat(n) + " ").collect();
        assert_eq!(marks(&open, 10), Some(vec![]));
    }

    #[test]
    fn atx_headings_are_found_with_byte_offsets() {
        let text = "前置き\n# 12月14日\n本文\n## 読んだ本\n###\tタブ";
        assert_eq!(
            find(text),
            [("#", "12月14日"), ("##", "読んだ本"), ("###", "タブ")]
        );
        assert_eq!(
            all(text)[0],
            Heading {
                marker: 10..11,
                title: 12..22
            }
        );
    }

    #[test]
    fn tags_and_other_hash_lines_are_not_headings() {
        assert!(find("#memo\n####### seven\n    # indented\n#!shebang\n x # y").is_empty());
        assert_eq!(find("   # three spaces"), [("#", "three spaces")]);
    }

    #[test]
    fn a_bare_marker_is_a_heading_with_an_empty_title() {
        assert_eq!(find("#\n## \nbody"), [("#", ""), ("##", "")]);
    }

    #[test]
    fn code_fences_hide_their_lines() {
        let text = "```sh\n# comment\n```\n# yes\n~~~~\n# no\n~~~\n```\n# still no\n~~~~\n## yes";
        assert_eq!(find(text), [("#", "yes"), ("##", "yes")]);
        // An unclosed fence runs to the end of the text.
        assert!(find("```\n# no").is_empty());
    }

    #[test]
    fn inline_code_at_the_start_of_a_line_opens_no_fence() {
        assert_eq!(find("```code``` text\n# yes"), [("#", "yes")]);
        // A tilde fence may carry backticks in its info string.
        assert!(find("~~~ `x`\n# no").is_empty());
    }

    #[test]
    fn only_a_bare_fence_closes_one() {
        let text = "```\n```rust\n# no\n```  \n# yes";
        assert_eq!(find(text), [("#", "yes")]);
        // A fence longer than the start of a line kept for headings still counts in full.
        let long = "`".repeat(20);
        let text = format!("{long}\n```\n# no\n{long}\n# yes");
        assert_eq!(find(&text), [("#", "yes")]);
    }

    #[test]
    fn a_cr_before_a_line_break_belongs_to_the_break() {
        let text = "# a\r\n#\r\n```\r\n# no\r\n```\r\n## b\r\n";
        assert_eq!(find(text), [("#", "a"), ("#", ""), ("##", "b")]);
    }

    #[test]
    fn chunk_boundaries_do_not_matter() {
        let text = "# 見出し\r\n本文の行はとても長くて十六バイトを超える\n```\n# no\n```rust\n```\r\n### 三\n#tag\n## 終わり";
        let pieces: Vec<String> = text.chars().map(String::from).collect();
        assert_eq!(
            headings(pieces.iter().map(String::as_str), usize::MAX).unwrap(),
            all(text)
        );
        assert_eq!(all(text).len(), 3);
    }

    #[test]
    fn more_headings_than_the_limit_give_none() {
        assert_eq!(headings(["# a\n# b"], 2).map(|h| h.len()), Some(2));
        assert_eq!(headings(["# a\n# b\n# c"], 2), None);
        assert_eq!(headings(["# a\n", "# b\n", "# c"], 2), None);
    }

    #[test]
    fn only_markdown_files_are_markdown() {
        for name in ["a.md", "A.MD", "b.markdown"] {
            assert!(is_markdown(Path::new(name)), "{name}");
        }
        for name in ["c.txt", "config.toml", "README", "e.md.txt"] {
            assert!(!is_markdown(Path::new(name)), "{name}");
        }
    }
}
