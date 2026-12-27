use std::cmp::Reverse;
use std::ops::Range;

use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Matcher, Utf32Str};
use regex::{Regex, RegexBuilder};

use crate::screen::Line;

/// The most matching lines to keep per pane, counted from the newest.
pub const MAX_HITS: usize = 500;
/// The lines to show before and after a match.
const CONTEXT_LINES: usize = 3;
/// What nucleo-matcher gives a matching letter, before bonuses and penalties.
const LETTER_SCORE: u32 = 16;

/// The words of a query. A pane has to match all of them, in any order.
pub struct Query {
    words: Vec<Word>,
    /// Matches any of the words, as they appear on a screen.
    pub regex: Regex,
}

struct Word {
    /// Finds the letters in order in a name, even with others in between.
    fuzzy: Atom,
    regex: Regex,
    /// What the letters are worth in a row, away from the start of a word. The word
    /// counts this much on the screen, and at least this much in a name.
    score: u32,
}

#[derive(Default)]
pub struct Match {
    /// How many words only match letters in a name with others in between.
    scattered: usize,
    score: u32,
    /// The positions of the letters that matched in each name.
    pub letters: [Vec<usize>; 2],
    /// The newest lines that match the most words, newest first.
    pub hits: Vec<usize>,
}

impl Query {
    /// Fails when the query is too long, such as a large paste.
    pub fn new(query: &str) -> Result<Self, regex::Error> {
        let build = |pattern: &str| RegexBuilder::new(pattern).case_insensitive(true).build();
        let patterns: Vec<_> = query.split_whitespace().map(loose_pattern).collect();
        let words = query
            .split_whitespace()
            .zip(&patterns)
            .map(|(word, pattern)| {
                Ok(Word {
                    fuzzy: Atom::new(
                        word,
                        CaseMatching::Ignore,
                        Normalization::Smart,
                        AtomKind::Fuzzy,
                        false,
                    ),
                    regex: build(pattern)?,
                    score: LETTER_SCORE * word.chars().count() as u32,
                })
            });
        Ok(Self {
            words: words.collect::<Result<_, regex::Error>>()?,
            regex: build(&patterns.join("|"))?,
        })
    }

    pub fn find(&self, names: [&str; 2], lines: &[Line], matcher: &mut Matcher) -> Option<Match> {
        let characters = names.map(|name| name.chars().collect::<Vec<_>>());
        let mut found = Match::default();
        let mut screen_words = Vec::new();
        for word in &self.words {
            let matches = names.iter().enumerate().filter_map(|(index, name)| {
                let mut letters = Vec::new();
                let characters = Utf32Str::Unicode(&characters[index]);
                let score = word.fuzzy.indices(characters, matcher, &mut letters)?;
                let whole = word.regex.is_match(name);
                Some((whole, u32::from(score), Reverse(index), letters))
            });
            let best = matches.max();
            let on_screen = || lines.iter().any(|line| word.regex.is_match(&line.text));
            match best {
                Some((true, score, Reverse(index), letters)) => found.add(score, index, &letters),
                _ if on_screen() => {
                    found.score += word.score;
                    screen_words.push(word);
                }
                // Letters with others in between can match by chance, so they don't
                // count when they are far apart.
                Some((false, score, Reverse(index), letters)) if score >= word.score => {
                    found.scattered += 1;
                    found.add(score, index, &letters);
                }
                _ => return None,
            }
        }
        if screen_words.is_empty() {
            screen_words.extend(&self.words);
        }
        found.hits = hits(lines, &screen_words);
        Some(found)
    }
}

impl Match {
    /// The best match has the greatest rank.
    pub fn rank(&self) -> (Reverse<usize>, u32) {
        (Reverse(self.scattered), self.score)
    }

    fn add(&mut self, score: u32, name: usize, letters: &[u32]) {
        self.score += score;
        self.letters[name].extend(letters.iter().map(|&letter| letter as usize));
    }
}

/// Matches a word whether or not its parts are separated: `rexsearch` finds
/// "rex-search" and "rex search".
fn loose_pattern(word: &str) -> String {
    let letters = word
        .chars()
        .map(|letter| regex::escape(&letter.to_string()));
    letters.collect::<Vec<_>>().join(r"[\s\-_./]?")
}

fn hits(lines: &[Line], words: &[&Word]) -> Vec<usize> {
    let matched = |line: &Line| {
        words
            .iter()
            .filter(|word| word.regex.is_match(&line.text))
            .count()
    };
    let counts: Vec<_> = lines.iter().map(matched).collect();
    let most = counts.iter().copied().max().unwrap_or(0).max(1);
    let best = (0..lines.len())
        .rev()
        .filter(|&index| counts[index] == most);
    best.take(MAX_HITS).collect()
}

/// Adds context around each hit and joins the ranges that touch. Takes and
/// returns the newest first.
pub fn excerpts(hits: &[usize], line_count: usize) -> Vec<Range<usize>> {
    let mut excerpts: Vec<Range<usize>> = Vec::new();
    for &hit in hits {
        let start = hit.saturating_sub(CONTEXT_LINES);
        let end = (hit + CONTEXT_LINES + 1).min(line_count);
        match excerpts.last_mut() {
            Some(newer) if end >= newer.start => newer.start = start,
            _ => excerpts.push(start..end),
        }
    }
    excerpts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(query: &str, names: [&str; 2], screen: &[&str]) -> Option<Match> {
        let lines: Vec<_> = screen
            .iter()
            .map(|&text| Line {
                text: text.to_owned(),
                ..Line::default()
            })
            .collect();
        let query = Query::new(query).ok()?;
        query.find(names, &lines, &mut Matcher::default())
    }

    fn rank(query: &str, title: &str, screen: &str) -> Option<(Reverse<usize>, u32)> {
        find(query, [title, ""], &[screen]).map(|found| found.rank())
    }

    #[test]
    fn finds_names_loosely() {
        assert!(rank("rxsrch", "rex-session-search", "").is_some());
        assert!(rank("결제오류", "API 장바구니 결제 오류 수정", "").is_some());
        assert!(rank("오류 api", "API 장바구니 결제 오류 수정", "").is_some());
        assert!(rank("api mongo", "API 문서", "MongoDB index").is_some());
        assert!(rank("api mongo", "API 문서", "").is_none());
    }

    #[test]
    fn finds_whole_words_on_the_screen() {
        assert!(rank("rexsearch", "", "run rex-search now").is_some());
        assert!(rank("결제오류", "", "장바구니 결제 오류").is_some());
        assert!(rank("rxsrch", "", "run rex-search now").is_none());
    }

    #[test]
    fn ranks_names_over_screens_over_letters_in_a_name() {
        for (word, title) in [
            ("cart", "cargo test"),
            ("log", "Look at the graph"),
            ("test", "The next step"),
            ("ab", "axb"),
        ] {
            let name = rank(word, &format!("my{word}s"), "");
            let screen = rank(word, "", &format!("my{word}s"));
            let letters = rank(word, title, "");
            assert!(name >= screen && screen > letters, "{word}");
            assert!(letters.is_some(), "{word}");
            // The word on the screen counts, not the letters in the name.
            assert_eq!(rank(word, title, word), screen);
        }
        for (query, title, screen) in [
            ("cart api", "cargo test api", "GET /api/cart 200"),
            ("api ab", "api: axb", "ab api"),
        ] {
            let screen = rank(query, "", screen);
            let letters = rank(query, title, "");
            assert!(screen > letters && letters.is_some(), "{query}");
        }
    }

    #[test]
    fn ignores_letters_that_are_far_apart() {
        for abbreviation in ["stpdbl", "dblchrg", "stopcharges"] {
            assert!(rank(abbreviation, "Stop double charges", "").is_some());
        }
        assert!(
            rank(
                "redis",
                "A very long title that a coding agent wrote this morning",
                ""
            )
            .is_none()
        );
        assert!(rank("mongo", "summary of long running jobs", "").is_none());
    }

    #[test]
    fn says_which_letters_of_a_name_matched() {
        let letters = |query, names, screen| find(query, names, screen).map(|found| found.letters);
        let expected =
            |title: &[usize], session: &[usize]| Some([title.to_vec(), session.to_vec()]);
        assert_eq!(
            letters("검색", ["세션 검색", "검색"], &[]),
            expected(&[3, 4], &[])
        );
        assert_eq!(
            letters("api", ["zsh", "my api"], &[]),
            expected(&[], &[3, 4, 5])
        );
        assert_eq!(
            letters("api mongo", ["api", ""], &["mongo"]),
            expected(&[0, 1, 2], &[])
        );
    }

    #[test]
    fn keeps_the_newest_lines_with_the_most_words() {
        let screen = ["rex MongoDB", "mongo", "rex mongo", "other"];
        let hits = |query| find(query, ["", ""], &screen).map(|found| found.hits);
        assert_eq!(hits("mongo"), Some(vec![2, 1, 0]));
        assert_eq!(hits("Mongo REX"), Some(vec![2, 0]));
        assert_eq!(hits("missing"), None);
    }

    #[test]
    fn joins_excerpts_that_touch() {
        assert_eq!(excerpts(&[20, 10, 6, 0], 22), [17..22, 0..14]);
    }
}
