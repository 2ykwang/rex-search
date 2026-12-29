use std::env;
use std::ops::Range;
use std::path::Path;

use jiff::Timestamp;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, List, ListItem, ListState, Padding, Paragraph};
use regex::Regex;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Entry, Found, ITEM_ROWS, Item};
use crate::rex::{State, Status};
use crate::screen;
use crate::search;

// These can be read on the backgrounds of dark and light themes. The colors of a
// theme often can't be on its own background.
const GRAY: Color = Color::Rgb(129, 129, 129);
const ORANGE: Color = Color::Rgb(204, 100, 20);
const RED: Color = Color::Rgb(232, 70, 74);
const GREEN: Color = Color::Rgb(43, 148, 64);
const BLUE: Color = Color::Rgb(56, 126, 239);
const TEAL: Color = Color::Rgb(32, 141, 158);
const PURPLE: Color = Color::Rgb(178, 94, 205);

const SELECTED: Style = Style::new()
    .fg(Color::Rgb(255, 255, 255))
    .bg(Color::Rgb(38, 79, 120));
const HIT: Style = Style::new()
    .fg(Color::Rgb(0, 0, 0))
    .bg(Color::Rgb(245, 197, 66));
/// Below this width, the preview goes under the list instead of beside it.
const SIDE_BY_SIDE_WIDTH: u16 = 110;
/// The list and the preview are at least this wide when they are side by side.
const MIN_WIDTH: u16 = 40;
/// Enough for the border and the header of the preview, and a row of the pane.
const MIN_PREVIEW_HEIGHT: u16 = 6;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let footer = footer(app, frame.area().width as usize);
    let [input, body, bottom] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Fill(1),
        Constraint::Length(footer.len() as u16),
    ])
    .areas(frame.area());
    let part = |whole: u16, share: f32| (f32::from(whole) * share).round() as u16;
    // A terminal cell is about twice as tall as it is wide.
    let portrait = body.width < body.height * 2;
    let [list, preview] = if portrait || body.width < SIDE_BY_SIDE_WIDTH {
        let room = body.height.saturating_sub(MIN_PREVIEW_HEIGHT);
        let most = part(body.height, app.split.height).min(room) / ITEM_ROWS;
        let rows = (app.items.len() as u16).min(most).max(1) * ITEM_ROWS;
        Layout::vertical([Constraint::Length(rows), Constraint::Fill(1)]).areas(body)
    } else {
        let columns = part(body.width, app.split.width).clamp(MIN_WIDTH, body.width - MIN_WIDTH);
        Layout::horizontal([Constraint::Length(columns), Constraint::Fill(1)]).areas(body)
    };
    app.list_area = list;
    app.preview_area = preview;

    draw_input(frame, app, input);
    draw_list(frame, app, list);
    draw_preview(frame, app, preview);
    draw_grip(frame, app);
    frame.render_widget(Paragraph::new(footer), bottom);
}

fn draw_input(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(BLUE)
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let count = match &app.entries {
        Some(entries) if app.is_browsing() => format!("  {0}/{0}", entries.len()),
        Some(entries) => format!("  {}/{}", app.items.len(), entries.len()),
        None => String::new(),
    };
    let [query, right] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(count.width() as u16),
    ])
    .areas(inner);
    frame.render_widget(count.fg(GRAY), right);

    // The cursor is after the text, which moves left when it doesn't fit.
    let end = app.query.width() as u16;
    let hidden = (end + 1).saturating_sub(query.width);
    let text = if app.query.is_empty() {
        Line::from("Search titles, sessions and screens".fg(GRAY))
    } else {
        Line::from(app.query.as_str())
    };
    frame.render_widget(Paragraph::new(text).scroll((0, hidden)), query);
    frame.set_cursor_position(Position::new(query.x + end - hidden.min(end), query.y));
}

fn draw_list(frame: &mut Frame, app: &mut App, area: Rect) {
    let empty = match &app.entries {
        None if app.error.is_some() => Some(""),
        None => Some(" Loading…"),
        Some(entries) if entries.is_empty() => Some(" There are no other panes"),
        Some(_) if app.items.is_empty() && app.loading => Some(" Loading…"),
        Some(_) if app.items.is_empty() => Some(" No matches"),
        Some(_) => None,
    };
    if let Some(message) = empty {
        frame.render_widget(message.fg(GRAY), area);
    }

    let entries = app.entries.as_deref().unwrap_or_default();
    let items = app.items.iter().enumerate().map(|(index, item)| {
        let mut lines = match item {
            Item::Bookmarks(count) => bookmarks_lines(*count, app.bookmarks.expanded),
            Item::Pane(found) => {
                let entry = &entries[found.entry];
                pane_lines(app, entry, found, area.width as usize)
            }
        };
        if index != app.selected {
            return ListItem::new(lines);
        }
        // Other colors are hard to read on this background.
        let spans = lines.iter_mut().flat_map(|line| &mut line.spans);
        for span in spans.filter(|span| span.style.bg.is_none()) {
            span.style.fg = None;
        }
        ListItem::new(lines).style(SELECTED)
    });
    let mut state = ListState::default()
        .with_offset(app.list_offset)
        .with_selected(Some(app.selected));
    frame.render_stateful_widget(List::new(items), area, &mut state);
    app.list_offset = state.offset();
}

fn bookmarks_lines(count: usize, expanded: bool) -> Vec<Line<'static>> {
    let arrow = if expanded { " ▾" } else { " ▸" };
    let panes = if count == 1 { "pane" } else { "panes" };
    vec![
        Line::from(vec![" ★ ".fg(GRAY), "Bookmarks".bold(), arrow.fg(GRAY)]),
        Line::from(format!("   {count} {panes}").fg(GRAY)),
    ]
}

fn pane_lines(app: &App, entry: &Entry, found: &Found, width: usize) -> Vec<Line<'static>> {
    let status = entry.pane.status.as_ref().map(status_label);
    let status = status.unwrap_or_default();
    let [title_letters, session_letters] = &found.letters;

    let mut title = Line::from(mark(app, entry));
    let indent = title.width();
    // Two spaces before the status, and one at the edge.
    let room = width.saturating_sub(indent + status.width() + 3);
    let bold = Style::new().bold();
    title.extend(name_spans(entry.title(), title_letters, room, bold));
    let gap = " ".repeat(width.saturating_sub(title.width() + status.width() + 1));
    title.extend([gap.into(), status, " ".into()]);

    let mut place = Line::from(" ".repeat(indent));
    let room = width.saturating_sub(indent + 1);
    place.extend(place_spans(entry, session_letters, room));
    vec![title, place]
}

/// The session of a pane, unless the title is the same, and its program.
fn place_spans(entry: &Entry, session_letters: &[usize], width: usize) -> Vec<Span<'static>> {
    let session = &entry.pane.session_label;
    let program = entry.program();
    let gray = GRAY.into();
    if entry.title() == session {
        name_spans(program, &[], width, gray)
    } else if program.is_empty() {
        name_spans(session, session_letters, width, gray)
    } else {
        let place = format!("{session} - {program}");
        name_spans(&place, session_letters, width, gray)
    }
}

/// Cuts a name to the width and highlights the letters that matched.
fn name_spans(name: &str, letters: &[usize], width: usize, style: Style) -> Vec<Span<'static>> {
    let cut = name.width() > width;
    let shown = if cut {
        fit(name, width.saturating_sub(1))
    } else {
        name
    };
    let mut styles = vec![(0..shown.len(), style)];
    let positions = shown.char_indices().enumerate();
    styles.extend(
        positions
            .filter(|(position, _)| letters.contains(position))
            .map(|(_, (start, letter))| (start..start + letter.len_utf8(), HIT)),
    );
    let mut spans = paint(shown, &(0..shown.len()), &styles);
    if cut {
        spans.push(Span::styled("…", style));
    }
    spans
}

fn mark(app: &App, entry: &Entry) -> Span<'static> {
    let mark = match entry.program() {
        "claude" => " ✻ ".fg(ORANGE),
        "codex" => " ◆ ".fg(TEAL),
        "pi" => " π ".fg(PURPLE),
        _ => " ▪ ".fg(GRAY),
    };
    if !app.is_bookmarked(entry) {
        mark
    } else if app.is_browsing() {
        // Indented under the item that stands for the bookmarks.
        Span::styled(format!("  {}", mark.content), mark.style)
    } else {
        Span::styled(" ★ ", mark.style)
    }
}

/// Shows that the divider can be dragged.
fn draw_grip(frame: &mut Frame, app: &App) {
    // A cell is taller than it is wide, so half of one is too thick across the screen.
    let grip = if app.is_stacked() {
        "🬋".repeat(8)
    } else {
        "▐\n".repeat(5)
    };
    let area = app.divider();
    let middle = area.centered(Constraint::Length(8), Constraint::Length(5));
    frame.render_widget(Paragraph::new(grip).fg(GRAY), middle);
}

fn draw_preview(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(GRAY)
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some((entry, found)) = app.selected() else {
        return;
    };
    let [header, body] =
        Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(inner);
    let shows_screen = app.shows_screen(found);
    let width = body.width as usize;
    frame.render_widget(Paragraph::new(preview_header(entry, width)), header);

    let columns = match entry.pane.columns {
        columns @ 1.. if shows_screen => columns.min(width),
        _ => width,
    };
    let rows = if shows_screen {
        draw_pane_edge(frame, body, columns);
        screen_rows(entry, app.regex.as_ref(), columns)
    } else {
        excerpt_rows(&entry.screen, found, width)
    };
    let height = body.height as usize;
    let last = rows.len().saturating_sub(height) as isize;
    // The newest match goes in the middle, or without one the end of the screen.
    let newest = found.hits.first().and_then(|&line| {
        let hit = app.regex.as_ref()?.find(&entry.screen[line].text)?;
        row_of(&rows, line, hit.start())
    });
    let start = newest
        .map_or(last, |row| last.min(row as isize - height as isize / 2))
        .max(0);
    let top = (start + app.scroll).clamp(0, last);
    let visible: Vec<_> = rows
        .iter()
        .skip(top as usize)
        .take(height)
        .map(|row| draw_row(&entry.screen, row, app.regex.as_ref(), width))
        .collect();
    // Spaces at the end of a row can go on after the edge of the pane.
    let text = Rect {
        width: columns as u16,
        ..body
    };
    frame.render_widget(Paragraph::new(visible), text);
    app.scroll = top - start;
    app.page = height;
}

/// Marks where the pane ends when it is narrower than the preview, so that the
/// space next to it doesn't look like missing text.
fn draw_pane_edge(frame: &mut Frame, area: Rect, columns: usize) {
    let edge = Rect {
        x: area.x + columns as u16,
        width: 1,
        ..area
    };
    let edge = edge.intersection(area);
    let line = vec![Line::from("┊").fg(GRAY); edge.height as usize];
    frame.render_widget(Paragraph::new(line), edge);
}

/// Finds the row with a position in a line.
fn row_of(rows: &[Row], line: usize, position: usize) -> Option<usize> {
    rows.iter().position(|row| {
        matches!(row, Row::Text { line: shown, segment, .. }
            if *shown == line && segment.contains(&position))
    })
}

fn preview_header(entry: &Entry, width: usize) -> Vec<Line<'static>> {
    let place = format!(
        "{}   {}",
        entry.pane.session_label,
        short_path(&entry.pane.cwd)
    );
    vec![
        Line::from(truncate(entry.title(), width)).bold(),
        Line::from(truncate(&place, width)).fg(GRAY),
    ]
}

fn short_path(path: &str) -> String {
    let below_home = env::home_dir().and_then(|home| Path::new(path).strip_prefix(home).ok());
    match below_home {
        Some(below) if below.as_os_str().is_empty() => "~".to_owned(),
        Some(below) => format!("~/{}", below.display()),
        None => path.to_owned(),
    }
}

enum Row {
    Separator,
    Text {
        line: usize,
        segment: Range<usize>,
        indent: usize,
    },
}

/// Fits a screen to the width. Lines with borders are cut, because wrapping them
/// would break up tables and panels, unless that would hide a match.
fn screen_rows(entry: &Entry, regex: Option<&Regex>, width: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let start = entry.preview_start();
    for (index, line) in entry.screen.iter().enumerate().skip(start) {
        let text = &line.text;
        let indent = hanging_indent(text).min(width / 2);
        let cut = fit(text, width).len();
        let bordered = text.contains(|character| ('\u{2500}'..='\u{259f}').contains(&character));
        let hides_match =
            || regex.is_some_and(|regex| regex.find_iter(text).any(|hit| hit.end() > cut));
        let segments = if bordered && !hides_match() {
            std::iter::once(0..cut).collect()
        } else {
            wrap(text, width, indent)
        };
        rows.extend(
            segments
                .into_iter()
                .enumerate()
                .map(|(row, segment)| Row::Text {
                    line: index,
                    segment,
                    indent: if row == 0 { 0 } else { indent },
                }),
        );
    }
    rows
}

/// Returns where the text of a line starts, after spaces and a bullet.
fn hanging_indent(line: &str) -> usize {
    let text = line.trim_start();
    let bullet = match text.split_once(' ') {
        Some((bullet, _)) if !bullet.contains(char::is_alphanumeric) => bullet.width() + 1,
        _ => 0,
    };
    line.len() - text.len() + bullet
}

fn excerpt_rows(lines: &[screen::Line], found: &Found, width: usize) -> Vec<Row> {
    let excerpts = search::excerpts(&found.hits, lines.len());

    let mut rows = Vec::new();
    for (index, excerpt) in excerpts.into_iter().enumerate() {
        if index > 0 {
            rows.push(Row::Separator);
        }
        let blank = |line: &usize| lines[*line].text.is_empty();
        let start = excerpt
            .clone()
            .find(|line| !blank(line))
            .unwrap_or(excerpt.start);
        let end = excerpt
            .clone()
            .rfind(|line| !blank(line))
            .map_or(excerpt.end, |line| line + 1);
        for (index, line) in lines.iter().enumerate().take(end).skip(start) {
            let indent = hanging_indent(&line.text).min(width / 2);
            let segments = wrap(&line.text, width, indent);
            rows.extend(
                segments
                    .into_iter()
                    .enumerate()
                    .map(|(row, segment)| Row::Text {
                        line: index,
                        segment,
                        indent: if row == 0 { 0 } else { indent },
                    }),
            );
        }
    }
    rows
}

fn draw_row(
    lines: &[screen::Line],
    row: &Row,
    regex: Option<&Regex>,
    width: usize,
) -> Line<'static> {
    let Row::Text {
        line,
        segment,
        indent,
    } = row
    else {
        return Line::from("─".repeat(width)).fg(GRAY);
    };
    let line = &lines[*line];
    // A line can be very long, so leave out what the row doesn't show.
    let hits = regex
        .into_iter()
        .flat_map(|regex| regex.find_iter(&line.text))
        .take_while(|hit| hit.start() < segment.end)
        .map(|hit| (hit.range(), HIT));
    let styles: Vec<_> = line
        .styles
        .iter()
        .cloned()
        .chain(hits)
        .filter(|(range, _)| range.start < segment.end && segment.start < range.end)
        .collect();
    let mut spans = vec![" ".repeat(*indent).into()];
    spans.extend(paint(&line.text, segment, &styles));
    Line::from(spans)
}

/// Lists the keys, or explains what went wrong.
fn footer(app: &App, width: usize) -> Vec<Line<'static>> {
    if let Some(error) = &app.error {
        let error = error.replace('\n', " ");
        let rows = wrap(&error, width.saturating_sub(2), 0).into_iter();
        return rows
            .map(|row| Line::from(format!(" {}", &error[row])).fg(RED))
            .collect();
    }
    let enter = match app.items.get(app.selected) {
        Some(Item::Bookmarks(_)) if app.bookmarks.expanded => "collapse",
        Some(Item::Bookmarks(_)) => "expand",
        _ => "go",
    };
    let mut hints = vec![("↑↓", "select"), ("enter", enter)];
    if let Some((entry, _)) = app.selected() {
        let bookmark = if app.is_bookmarked(entry) {
            "unbookmark"
        } else {
            "bookmark"
        };
        hints.push(("cmd+b", bookmark));
    }
    hints.extend([("esc", "close"), ("shift+↑↓", "scroll")]);
    if let Some((_, found)) = app.selected()
        && !found.hits.is_empty()
    {
        let other = if app.shows_screen(found) {
            "matches"
        } else {
            "screen"
        };
        hints.push(("tab", other));
    }
    let mut line = Line::default();
    for (key, action) in hints {
        let hint = [format!(" {key} ").bold(), format!("{action} ").fg(GRAY)];
        if line.width() + hint.iter().map(Span::width).sum::<usize>() > width {
            break;
        }
        line.extend(hint);
    }
    vec![line]
}

/// Splits text into the byte ranges that each fit in the width, between words
/// where possible. Rows after the first leave room for the indent.
fn wrap(text: &str, width: usize, indent: usize) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let (mut start, mut used) = (0, 0);
    let mut space = None;
    // What a terminal draws as one letter can be several characters, and wider than
    // each of them.
    for (index, letter) in text.grapheme_indices(true) {
        let room = |start| {
            if start == 0 {
                width
            } else {
                width.saturating_sub(indent)
            }
        };
        // A space can hang over the end of a row, where nobody sees it.
        while used + letter.width() > room(start) && index > start && letter != " " {
            let next = space.filter(|&space| space > start).unwrap_or(index);
            rows.push(start..next);
            used = text[next..index].graphemes(true).map(str::width).sum();
            start = next;
        }
        used += letter.width();
        // A break right after the bullet would leave it alone on its row.
        if letter == " " && (start > 0 || used > indent) {
            space = Some(index + 1);
        }
    }
    rows.push(start..text.len());
    rows
}

/// Splits a segment of text into spans. Later styles go on top of earlier ones.
fn paint(
    text: &str,
    segment: &Range<usize>,
    styles: &[(Range<usize>, Style)],
) -> Vec<Span<'static>> {
    let mut edges: Vec<_> = styles
        .iter()
        .flat_map(|(range, _)| [range.start, range.end])
        .filter(|edge| segment.contains(edge))
        .chain([segment.start, segment.end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    edges
        .windows(2)
        .map(|edge| {
            let covering = styles.iter().filter(|(range, _)| range.contains(&edge[0]));
            let style = covering.fold(Style::new(), |all, (_, style)| all.patch(*style));
            Span::styled(text[edge[0]..edge[1]].to_owned(), style)
        })
        .collect()
}

fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let kept = fit(text, width.saturating_sub(1));
    format!("{}…", kept)
}

/// Returns the start of the text, up to the width.
fn fit(text: &str, width: usize) -> &str {
    let mut used = 0;
    let end = text.grapheme_indices(true).find(|(_, letter)| {
        used += letter.width();
        used > width
    });
    &text[..end.map_or(text.len(), |(index, _)| index)]
}

/// Says what the program is doing, or how long ago it stopped.
fn status_label(status: &Status) -> Span<'static> {
    match status.state {
        State::Blocked => "blocked".fg(ORANGE).bold(),
        State::Error => "error".fg(RED).bold(),
        State::Working => "working".fg(GREEN),
        State::Stopped => ago(status.updated_at).fg(GRAY),
    }
}

fn ago(time: Timestamp) -> String {
    let minutes = Timestamp::now().duration_since(time).as_mins().max(0);
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    use super::*;
    use crate::rex::Pane;

    fn rows(text: &str, width: usize, indent: usize) -> Vec<&str> {
        wrap(text, width, indent)
            .into_iter()
            .map(|row| &text[row])
            .collect()
    }

    /// An app that has searched one pane.
    fn app(query: &str) -> App {
        let screen = "│ redis │ timed out │\n\n  - 응답 시간 초과\n".repeat(50);
        app_with(screen, query)
    }

    fn app_with(screen: String, query: &str) -> App {
        let pane = Pane {
            session_label: "세션 api".to_owned(),
            title: "Fix the timeout".to_owned(),
            program: "/opt/bin/claude".to_owned(),
            columns: 60,
            screen,
            ..Pane::default()
        };
        let mut app = App::default();
        app.set_entries(vec![Entry::new(pane, None)]);
        app.handle(Event::Paste(query.to_owned()));
        app
    }

    /// Returns the text on a screen of the given size.
    fn screen(app: &mut App, width: u16, height: u16) -> Result<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height))?;
        terminal.draw(|frame| draw(frame, app))?;
        Ok(terminal.backend().to_string())
    }

    fn mouse(kind: MouseEventKind, at: Position) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column: at.x,
            row: at.y,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn uses_colors_that_can_be_read_in_dark_and_light_themes() {
        let linear =
            |channel: u8| (f64::from(channel) / 255.0 + 0.055).powf(2.4) / 1.055_f64.powf(2.4);
        let luminance = |red, green, blue| {
            0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
        };
        // Catppuccin Frappé is light for a dark theme, and Nord dark for a light one.
        let dark = luminance(48, 52, 70);
        let light = luminance(229, 233, 240);
        for color in [GRAY, ORANGE, RED, GREEN, BLUE, TEAL, PURPLE] {
            let Color::Rgb(red, green, blue) = color else {
                continue;
            };
            let color_luminance = luminance(red, green, blue);
            // Contrast as WCAG defines it. Large text needs 3.
            assert!((color_luminance + 0.05) / (dark + 0.05) > 3.0, "{color}");
            assert!((light + 0.05) / (color_luminance + 0.05) > 3.0, "{color}");
        }
    }

    #[test]
    fn draws_at_any_size() -> Result<()> {
        let mut failed = app("timed");
        failed.error =
            Some("Turn on Remote Control in its Settings. 설정을 확인하세요.".to_owned());
        let apps = ["", "timed", "시간", "missing"].map(app);
        for mut app in apps.into_iter().chain([App::default(), failed]) {
            for width in [1, 2, 3, 5, 10, 40, 80, 109, 110, 300] {
                for height in [1, 2, 3, 4, 5, 6, 8, 24, 60, 200] {
                    screen(&mut app, width, height)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn puts_the_preview_beside_the_list_when_there_is_room() -> Result<()> {
        let beside = |width| -> Result<bool> {
            let screen = screen(&mut app(""), width, 40)?;
            Ok(screen
                .lines()
                .any(|line| line.contains("Fix the timeout") && line.contains('╭')))
        };
        assert!(beside(160)?);
        assert!(!beside(80)?);
        Ok(())
    }

    #[test]
    fn puts_the_session_and_the_program_below_the_title() -> Result<()> {
        for width in [80, 120] {
            let screen = screen(&mut app(""), width, 40)?;
            let rows: Vec<_> = screen.lines().skip(3).take(2).collect();
            assert!(rows[0].starts_with("\" ✻ Fix the timeout  "), "{rows:?}");
            assert!(rows[1].starts_with("\"   세션 api - claude  "), "{rows:?}");
        }
        Ok(())
    }

    #[test]
    fn selects_the_pane_that_is_drawn_where_the_click_is() -> Result<()> {
        let pane = |id: usize| Pane {
            block_id: id.to_string(),
            ..Pane::default()
        };
        let mut app = App::default();
        app.bookmarks.panes = vec!["0".to_owned()];
        app.bookmarks.expanded = true;
        app.set_entries((0..9).map(|id| Entry::new(pane(id), None)).collect());
        let mut click = |width, height, row| -> Result<usize> {
            screen(&mut app, width, height)?;
            let place = Position::new(1, app.list_area.y + row);
            app.handle(mouse(MouseEventKind::Down(MouseButton::Left), place));
            Ok(app.selected)
        };
        // The bookmarks have two rows too.
        assert_eq!(click(150, 40, 5)?, 2);
        assert_eq!(click(150, 40, 6)?, 3);
        assert_eq!(click(150, 40, 2)?, 1);
        // There is no room for the next pane in the last row.
        assert_eq!(click(150, 11, 6)?, 1);
        Ok(())
    }

    #[test]
    fn says_when_nothing_matches() -> Result<()> {
        assert!(screen(&mut app("redis"), 80, 24)?.contains("1/1"));
        let mut app = app("missing");
        assert!(screen(&mut app, 80, 24)?.contains("No matches"));
        app.loading = true;
        assert!(screen(&mut app, 80, 24)?.contains("Loading"));
        Ok(())
    }

    #[test]
    fn opens_the_preview_at_the_newest_match() -> Result<()> {
        let lines = |count| "lorem ipsum\n".repeat(count);
        let long_line = format!("{} needle {}", "word ".repeat(1000), "word ".repeat(1000));
        let screens = [
            format!("needle, old\n{}needle, new\n{}", lines(100), lines(100)),
            format!("{long_line}, new"),
            // Too far back for a preview of the screen.
            format!("{long_line}, new\n{}", lines(2000)),
        ];
        for text in screens {
            let screen = screen(&mut app_with(text, "needle"), 80, 24)?;
            let preview = screen.lines().skip(4).collect::<String>();
            assert!(preview.contains("needle"), "{screen}");
            assert!(!preview.contains("old"), "{screen}");
        }
        Ok(())
    }

    #[test]
    fn scrolls_the_preview_from_the_end() -> Result<()> {
        let lines = (0..100).map(|line| format!("line {line}\n"));
        let mut app = app_with(lines.collect(), "");
        let mut shows = |keys: &[(KeyCode, KeyModifiers)], line| -> Result<bool> {
            for &(code, modifiers) in keys {
                app.handle(Event::Key(KeyEvent::new(code, modifiers)));
                screen(&mut app, 80, 25)?;
            }
            Ok(screen(&mut app, 80, 25)?.contains(line))
        };
        let up = (KeyCode::Up, KeyModifiers::SHIFT);
        let down = (KeyCode::Down, KeyModifiers::SHIFT);
        assert!(shows(&[], "line 99")?);
        assert!(!shows(&[up], "line 97")?);
        assert!(shows(&[], "line 96")?);
        // Going past the end doesn't have to be undone.
        assert!(shows(&[down, down, down], "line 99")?);
        assert!(!shows(&[up], "line 97")?);
        assert!(!shows(&[(KeyCode::PageUp, KeyModifiers::NONE)], "line 83")?);
        assert!(shows(&[], "line 82")?);
        assert!(shows(
            &[(KeyCode::PageDown, KeyModifiers::NONE)],
            "line 96"
        )?);
        Ok(())
    }

    #[test]
    fn moves_the_divider_to_where_it_is_dragged() -> Result<()> {
        let entry = |_| Entry::new(Pane::default(), None);
        let mut app = App::default();
        app.set_entries((0..50).map(entry).collect());
        let mut drag = |width, height, to| -> Result<Rect> {
            screen(&mut app, width, height)?;
            let divider = app.divider().as_position();
            app.handle(mouse(MouseEventKind::Down(MouseButton::Left), divider));
            app.handle(mouse(MouseEventKind::Drag(MouseButton::Left), to));
            screen(&mut app, width, height)?;
            Ok(app.preview_area)
        };
        assert_eq!(drag(150, 40, Position::new(90, 20))?.x, 90);
        assert_eq!(drag(150, 40, Position::new(3, 20))?.x, MIN_WIDTH);
        assert_eq!(drag(80, 40, Position::new(20, 25))?.y, 25);
        // The list has no room for a part of an item.
        assert_eq!(drag(80, 40, Position::new(20, 26))?.y, 25);
        let preview = drag(80, 40, Position::new(20, 39))?;
        assert_eq!(preview.height, MIN_PREVIEW_HEIGHT);
        Ok(())
    }

    #[test]
    fn leaves_out_hints_that_do_not_fit() -> Result<()> {
        assert!(screen(&mut app("redis"), 78, 24)?.contains("tab matches"));
        assert!(!screen(&mut app("redis"), 77, 24)?.contains("tab"));
        Ok(())
    }

    #[test]
    fn wraps_between_words() {
        assert_eq!(rows("한글 문장 끝", 8, 0), ["한글 ", "문장 끝"]);
        assert_eq!(rows("- ab cd ef", 7, 2), ["- ab cd ", "ef"]);
        assert_eq!(rows("- ab cd ef", 6, 2), ["- ab ", "cd ", "ef"]);
        assert_eq!(rows("- abcdefgh", 6, 2), ["- abcd", "efgh"]);
        assert_eq!(rows("abcdef", 4, 0), ["abcd", "ef"]);
        assert_eq!(rows("ab cd  ef", 5, 0), ["ab cd  ", "ef"]);
        assert_eq!(rows("", 4, 0), [""]);
    }

    #[test]
    fn keeps_every_row_within_the_width() {
        for text in [
            "⏺ 本文、の語ののの日本",
            "⚠️ Warning: the cache is cold, so the first request takes longer",
            "  - 한글과 English가 섞인 긴 문장이 여러 줄로 나뉩니다",
            "https://example.com/a/long/path/without/any/spaces",
            "    \u{644}\u{627}・",
        ] {
            // Some letters are narrower together, but a terminal draws them apart.
            let drawn = |row: &str| -> usize { row.graphemes(true).map(str::width).sum() };
            for width in 4..60 {
                let indent = hanging_indent(text).min(width / 2);
                let rows = rows(text, width, indent);
                assert_eq!(rows.concat(), text);
                assert!(drawn(rows[0].trim_end()) <= width, "{rows:?}");
                for row in &rows[1..] {
                    assert!(indent + drawn(row.trim_end()) <= width, "{rows:?}");
                }
            }
        }
    }

    #[test]
    fn marks_the_edge_of_a_narrower_pane() -> Result<()> {
        let row = "a".repeat(60);
        let mut app = app_with(format!("{row}\u{1b}[44m{}b", " ".repeat(20)), "");
        let mut terminal = Terminal::new(TestBackend::new(100, 30))?;
        terminal.draw(|frame| draw(frame, &mut app))?;
        let screen = terminal.backend();
        assert!(screen.to_string().contains(&format!("{row}┊")));
        // Only the letter in the next row, not the spaces before it.
        let cells = screen.buffer().content.iter();
        assert_eq!(cells.filter(|cell| cell.bg == Color::Blue).count(), 1);
        Ok(())
    }

    #[test]
    fn paints_a_match_over_other_styles_across_rows() -> Result<()> {
        let red = Style::new().red().bold();
        let lines = [screen::Line {
            text: "abcdefgh".to_owned(),
            styles: vec![(0..5, red)],
        }];
        let regex = Regex::new("cdef")?;
        let spans = |segment| {
            let row = Row::Text {
                line: 0,
                segment,
                indent: 0,
            };
            let spans = draw_row(&lines, &row, Some(&regex), 4).spans.into_iter();
            // The indent comes first.
            spans
                .skip(1)
                .map(|span| (span.content.into_owned(), span.style))
                .collect::<Vec<_>>()
        };
        assert_eq!(spans(0..4), [("ab".into(), red), ("cd".into(), HIT.bold())]);
        assert_eq!(
            spans(4..8),
            [
                ("e".into(), HIT.bold()),
                ("f".into(), HIT),
                ("gh".into(), Style::new())
            ]
        );
        Ok(())
    }

    #[test]
    fn highlights_the_letters_of_a_name_that_it_shows() {
        let spans = |width| {
            let spans = name_spans("한글 제목", &[1, 4], width, Style::new());
            spans
                .into_iter()
                .map(|span| (span.content.into_owned(), span.style == HIT))
                .collect::<Vec<_>>()
        };
        let span = |text: &str, hit| (text.to_owned(), hit);
        assert_eq!(
            spans(9),
            [
                span("한", false),
                span("글", true),
                span(" 제", false),
                span("목", true)
            ]
        );
        assert_eq!(
            spans(8),
            [
                span("한", false),
                span("글", true),
                span(" 제", false),
                span("…", false)
            ]
        );
        assert_eq!(spans(0), [span("…", false)]);
    }

    #[test]
    fn cuts_borders_unless_a_match_would_be_hidden() -> Result<()> {
        let pane = Pane {
            screen: "│ one │ two │".to_owned(),
            ..Pane::default()
        };
        let entry = Entry::new(pane, None);
        assert_eq!(screen_rows(&entry, Some(&Regex::new("one")?), 8).len(), 1);
        assert!(screen_rows(&entry, Some(&Regex::new("two")?), 8).len() > 1);
        Ok(())
    }

    #[test]
    fn finds_the_text_after_a_bullet() {
        assert_eq!(hanging_indent("  text here"), 2);
        assert_eq!(hanging_indent("● text here"), 2);
        assert_eq!(hanging_indent("  - text"), 4);
    }

    #[test]
    fn labels_each_status() -> Result<()> {
        let label = |state: &str| -> Result<String> {
            let status =
                format!(r#"{{"state":"{state}","updated_at":"2026-01-02T03:04:05+09:00"}}"#);
            Ok(status_label(&serde_json::from_str(&status)?)
                .content
                .into_owned())
        };
        for state in ["blocked", "error", "working"] {
            assert_eq!(label(state)?, state);
        }
        for stopped in ["done", "idle", "something new"] {
            assert!(label(stopped)?.ends_with('d'));
        }
        Ok(())
    }
}
