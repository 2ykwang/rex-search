use std::ops::Range;
use std::sync::LazyLock;

use ansi_to_tui::IntoText;
use ratatui::style::Style;
use regex::{Captures, Regex};

/// A line of a terminal's screen.
#[derive(Debug, Default)]
pub struct Line {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
}

impl Line {
    fn push(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        let text = text.replace('\t', "    ").replace(char::is_control, "");
        self.text.push_str(&text);
        if style != Style::new() && start < self.text.len() {
            self.styles.push((start..self.text.len(), style));
        }
    }
}

/// The sequences besides styles. The first moves the cursor right over cells that
/// were never written. The others erase characters, or open and close a link.
#[expect(clippy::unwrap_used, reason = "the pattern never changes")]
static SEQUENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[(\d*)C|\x1b\[\d*X|\x1b\]8;[^\x07\x1b]*(?:\x07|\x1b\\)").unwrap()
});

/// Turns a terminal's screen, as Rex's `vt` format describes it, into lines.
pub fn lines(screen: &str) -> Vec<Line> {
    let screen = SEQUENCE.replace_all(screen, |sequence: &Captures| match sequence.get(1) {
        Some(columns) => " ".repeat(columns.as_str().parse().unwrap_or(1)),
        None => String::new(),
    });
    let Ok(text) = screen.as_bytes().into_text() else {
        return Vec::new();
    };

    let mut lines: Vec<_> = text
        .lines
        .iter()
        .map(|line| {
            let mut content = Line::default();
            for span in &line.spans {
                content.push(&span.content, line.style.patch(span.style));
            }
            content
        })
        .collect();
    let used = lines.iter().rposition(|line| !line.text.trim().is_empty());
    lines.truncate(used.map_or(0, |last| last + 1));
    lines
}

#[cfg(test)]
mod tests {
    use ratatui::style::Color;

    use super::*;

    #[test]
    fn keeps_columns_and_colors() {
        let lines = lines(
            "a\x1b[3Cb\r\n\x1b[31mred\x1b[0m \x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\\r\n\r\n  \r\n",
        );
        let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["a   b", "red link"]);
        let (range, style) = &lines[1].styles[0];
        assert_eq!((range.clone(), style.fg), (0..3, Some(Color::Red)));
    }
}
