//! Subsequence matching for Vault-relative paths. All highlight offsets count chars.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub index: usize,
    pub score: i32,
    pub positions: Vec<usize>,
}

// A word that matches inside the file name gains IN_FILENAME once. A run of consecutive
// characters gains more than that and a match at the file name's start together, so a
// typed word such as "2026" found whole in a folder name ranks above the same characters
// strewn over a file name such as "2025-12-16.md".
const IN_FILENAME: i32 = 12;
const FILENAME_START: i32 = 10;
const WORD_START: i32 = 5;
const CONSECUTIVE: i32 = 32;

fn word_start(previous: Option<char>, current: char) -> bool {
    let Some(prev) = previous else { return true };
    matches!(prev, '/' | '\\' | '_' | '-' | '.')
        || prev.is_whitespace()
        || (prev.is_lowercase() && current.is_uppercase())
}

// Keep one comparison key per original char so offsets never drift.
fn lowercase(ch: char) -> char {
    if ch.is_ascii() {
        ch.to_ascii_lowercase()
    } else {
        ch.to_lowercase().next().unwrap_or(ch)
    }
}

#[derive(Clone, Copy, Default)]
struct Hit {
    points: i32, // Zero means no match.
    link: usize,
}

#[derive(Clone, Copy, Default)]
struct Prefix {
    best: Hit,
    adjacent: Hit,
}

#[derive(Default)]
struct Matcher {
    prefixes: Vec<Prefix>,
    // (char index, previous link). Only needed when returning highlights.
    links: Vec<(usize, usize)>,
}

impl Matcher {
    // For each query prefix keep both the best match so far and the best
    // ending at the previous char. Only the latter can earn a consecutive bonus.
    // Only chars at or after byte `from` take part.
    fn word(
        &mut self,
        word: &[char],
        path: &str,
        from: usize,
        filename: usize,
        trace: bool,
    ) -> Option<Hit> {
        if word.len() > path.len() {
            return None;
        }
        self.prefixes.clear();
        self.prefixes.resize(word.len(), Prefix::default());
        self.links.clear();
        let mut previous = None;
        let mut reachable = 1;
        for (pos, (byte, ch)) in path.char_indices().enumerate() {
            if byte < from {
                previous = Some(ch);
                continue;
            }
            let key = lowercase(ch);
            // Descend so a single candidate character cannot match twice.
            for i in (0..reachable).rev() {
                if word[i] != key {
                    self.prefixes[i].adjacent = Hit::default();
                    continue;
                }
                let mut hit = Hit::default();
                if i > 0 {
                    let prev = self.prefixes[i - 1];
                    hit = prev.best;
                    if prev.adjacent.points > 0 && prev.adjacent.points + CONSECUTIVE >= hit.points
                    {
                        hit = prev.adjacent;
                        hit.points += CONSECUTIVE;
                    }
                }
                hit.points += 1;
                if byte == filename {
                    hit.points += FILENAME_START;
                }
                if word_start(previous, ch) {
                    hit.points += WORD_START;
                }
                if trace {
                    self.links.push((pos, hit.link));
                    hit.link = self.links.len();
                }
                let prefix = &mut self.prefixes[i];
                prefix.adjacent = hit;
                if hit.points > prefix.best.points {
                    prefix.best = hit;
                }
                if i + 1 == reachable && reachable < word.len() {
                    reachable += 1;
                }
            }
            previous = Some(ch);
        }
        let best = self.prefixes.last()?.best;
        (best.points > 0).then_some(best)
    }

    fn evaluate(
        &mut self,
        words: &[Vec<char>],
        path: &str,
        mut positions: Option<&mut Vec<usize>>,
    ) -> Option<i32> {
        let filename = path.rfind(['/', '\\']).map_or(0, |i| i + 1);
        let mut total = 0i32;
        for word in words {
            // The word inside the file name, or anywhere in the path, whichever scores more.
            let in_name = self
                .word(word, path, filename, filename, false)
                .map(|hit| hit.points + IN_FILENAME);
            let anywhere = (filename > 0)
                .then(|| self.word(word, path, 0, filename, false))
                .flatten()
                .map(|hit| hit.points);
            let (points, from) = match (in_name, anywhere) {
                (Some(name), Some(whole)) if whole > name => (whole, 0),
                (Some(name), _) => (name, filename),
                (None, Some(whole)) => (whole, 0),
                (None, None) => return None,
            };
            total = total.saturating_add(points);
            if let Some(out) = &mut positions {
                let hit = self.word(word, path, from, filename, true)?;
                let mut link = hit.link;
                while link != 0 {
                    let (pos, prev) = self.links[link - 1];
                    out.push(pos);
                    link = prev;
                }
            }
        }
        if let Some(out) = positions {
            out.sort_unstable();
            out.dedup();
        }
        Some(total)
    }
}

fn split_query(query: &str) -> Vec<Vec<char>> {
    query
        .split_whitespace()
        .map(|w| w.chars().map(lowercase).collect())
        .collect()
}

/// Words are independent. Overlapping highlights are returned once, in path order.
/// The window ranks with [`rank`]; this scores one candidate, for the tests.
#[cfg(test)]
pub fn score(query: &str, candidate: &str) -> Option<(i32, Vec<usize>)> {
    let mut positions = Vec::new();
    let points =
        Matcher::default().evaluate(&split_query(query), candidate, Some(&mut positions))?;
    Some((points, positions))
}

/// Keep the worst retained match at the heap root. Reconstruct positions only
/// for the final results, so the first pass uses O(query length + limit) space.
pub fn rank(query: &str, candidates: &[String], limit: usize) -> Vec<Match> {
    let limit = limit.min(candidates.len());
    if limit == 0 {
        return Vec::new();
    }
    let words = split_query(query);
    if words.is_empty() {
        return (0..limit)
            .map(|index| Match {
                index,
                score: 0,
                positions: Vec::new(),
            })
            .collect();
    }
    let mut matcher = Matcher::default();
    let mut top = BinaryHeap::with_capacity(limit);
    for (index, path) in candidates.iter().enumerate() {
        let Some(points) = matcher.evaluate(&words, path, None) else {
            continue;
        };
        let key = (Reverse(points), path.chars().count(), index);
        if top.len() < limit {
            top.push(key);
        } else if let Some(mut worst) = top.peek_mut()
            && key < *worst
        {
            *worst = key;
        }
    }
    top.into_sorted_vec()
        .into_iter()
        .map(|(Reverse(score), _, index)| {
            let mut positions = Vec::new();
            matcher.evaluate(&words, &candidates[index], Some(&mut positions));
            Match {
                index,
                score,
                positions,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(query: &str, path: &str) -> i32 {
        score(query, path).unwrap().0
    }

    #[test]
    fn prefers_filename_and_its_start() {
        assert!(points("todo", "a/mytodo.md") > points("todo", "todo/a.md"));
        assert!(points("todo", "a/todo.md") > points("todo", "a/x-todo.md"));
        // A greedy left-to-right match would highlight the directory.
        assert_eq!(score("td", "todo/todo.md").unwrap().1, [5, 7]);
    }

    #[test]
    fn a_whole_run_in_a_folder_beats_a_file_name_match_with_gaps() {
        // Daily notes: "2026" names a folder, while "2025-12-16.md" holds 2, 0, 2 and a 6.
        assert!(points("2026", "2026/01-05.md") > points("2026", "notes/2025-12-16.md"));
        assert!(points("2026", "2026/01-05.md") > points("2026", "2025/12-16.md"));
        assert_eq!(score("2026", "2026/01-05.md").unwrap().1, [0, 1, 2, 3]);
        let paths = ["notes/2025-12-16.md", "2026/01-05.md"].map(String::from);
        assert_eq!(rank("2026", &paths, 2)[0].index, 1);
        // Found whole in both, the file name still wins.
        assert!(points("2026", "a/2026.md") > points("2026", "2026/a.md"));
    }

    #[test]
    fn consecutive_matches_and_word_boundaries() {
        assert!(points("ab", "abc") > points("ab", "acb"));
        assert!(points("ab", "xab") > points("ab", "xa-b"));
        for separator in ["_", "-", ".", " ", "\t"] {
            assert!(points("b", &format!("x{separator}b")) > points("b", "xxb"));
        }
        assert!(points("b", "myBook") > points("b", "mybook"));
        assert!(points("b", "bar/x") > points("b", "abar/x"));
        assert!(points("b", "a/bar/x") > points("b", "a/abar/x"));
        assert!(points("b", r"a\bar\x") > points("b", r"a\abar\x"));
        // An earlier word boundary loses to a later consecutive run.
        assert_eq!(score("abc", "x-axabc").unwrap().1, [4, 5, 6]);
    }

    #[test]
    fn respects_order_and_counts_unicode_chars() {
        assert_eq!(score("TdO", "ToDo.md").unwrap().1, [0, 2, 3]);
        assert_eq!(
            score("日めモ", "📁/日本語めもメモ.md").unwrap().1,
            [2, 5, 8]
        );
        assert_eq!(score("é", "École").unwrap().1, [0]);
        assert_eq!(score("メ", "ﾒﾓ"), None);
        assert_eq!(score("a", "ａ"), None);
        assert_eq!(score("ba", "abc"), None);
        assert_eq!(score("aa", "abc"), None);
        assert_eq!(score("a", ""), None);
    }

    #[test]
    fn every_word_must_match_and_scores_add_in_any_order() {
        let path = "notes/todo.md";
        let sum = points("td", path) + points("ns", path);
        assert_eq!(score(" td\t ns  ", path), Some((sum, vec![0, 4, 6, 8])));
        assert_eq!(score("ns　td", path), score("td ns", path));
        assert_eq!(score("td nt", path).unwrap().1, [0, 6, 8]);
        assert_eq!(score("td todo", path).unwrap().1, [6, 7, 8, 9]);
        assert_eq!(score("nt xxx", path), None);
    }

    #[test]
    fn rank_breaks_ties_by_char_length_then_input_order() {
        let paths = ["xt", "txxx", "t日", "ta", "t", "z"].map(String::from);
        let results = rank("t", &paths, 3);
        assert_eq!(
            results.iter().map(|m| m.index).collect::<Vec<_>>(),
            [4, 2, 3]
        );
        let all = rank("t", &paths, usize::MAX);
        assert_eq!(
            all.iter().map(|m| m.index).collect::<Vec<_>>(),
            [4, 2, 3, 1, 0]
        );
        for m in all {
            assert_eq!(score("t", &paths[m.index]), Some((m.score, m.positions)));
        }
        assert!(rank("t", &paths, 0).is_empty());
        assert!(rank("tx y", &paths, 10).is_empty());
    }

    #[test]
    fn empty_query_keeps_the_first_candidates() {
        let paths = ["zzz", "x", "a"].map(String::from);
        assert_eq!(score("", "a"), Some((0, Vec::new())));
        for query in ["", " \t "] {
            let results = rank(query, &paths, 2);
            assert_eq!(results.iter().map(|m| m.index).collect::<Vec<_>>(), [0, 1]);
            assert!(
                results
                    .iter()
                    .all(|m| m.score == 0 && m.positions.is_empty())
            );
        }
    }
}
