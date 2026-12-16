//! Markdown headings, found without a full parser so the editor can tint them as the user
//! types. Does not depend on GPUI.

use std::ops::Range;
use std::path::Path;

/// Whether `path` names a Markdown file. Only these get heading highlights: in a `.txt`, a
/// script or `config.toml`, a line starting with `#` is usually a comment.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// A heading line, as UTF-8 byte offsets into the whole text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    /// The `#` characters.
    pub marker: Range<usize>,
    /// The text after them up to the end of the line; empty for a bare `#`.
    pub title: Range<usize>,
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
    /// The open code fence: its character and how many of them opened it.
    fence: Option<(u8, usize)>,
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
            fence: None,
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
        if let FenceLine::Fence {
            c,
            count,
            backtick,
            text,
            ..
        } = fence_line
            && count >= 3
        {
            match self.fence {
                None if !(c == b'`' && backtick) => {
                    self.fence = Some((c, count));
                    return;
                }
                Some((open, opened_with)) if open == c && count >= opened_with && !text => {
                    self.fence = None;
                    return;
                }
                _ => {}
            }
        }
        if self.fence.is_some() {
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
