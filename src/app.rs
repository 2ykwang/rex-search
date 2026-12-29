use std::cmp::Reverse;

use jiff::Timestamp;
use nucleo_matcher::Matcher;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use rayon::prelude::*;
use regex::Regex;
use unicode_normalization::{UnicodeNormalization, is_nfc};

use crate::rex::{self, Pane};
use crate::screen::{self, Line};
use crate::search::Query;
use crate::visits::Visits;

const SCROLL_LINES: isize = 3;
const SCREEN_LINES: usize = 1000;

/// A pane in the list and everything known about it.
pub struct Entry {
    pub pane: Pane,
    pub screen: Vec<Line>,
    /// When the user last visited the pane or its program's status last changed.
    pub last_active: Option<Timestamp>,
}

impl Entry {
    pub fn new(mut pane: Pane, last_visit: Option<Timestamp>) -> Self {
        // A Mac's file names can have letters in parts, unlike what is typed.
        for text in [&mut pane.title, &mut pane.session_label, &mut pane.screen] {
            if !is_nfc(text) {
                *text = text.nfc().collect();
            }
        }
        let changed = pane.status.as_ref().map(|status| status.updated_at);
        Self {
            screen: screen::lines(&pane.screen),
            last_active: last_visit.max(changed),
            pane,
        }
    }

    pub fn title(&self) -> &str {
        if self.pane.title.is_empty() {
            &self.pane.session_label
        } else {
            &self.pane.title
        }
    }

    pub fn program(&self) -> &str {
        let program = self.pane.program.trim_start_matches('-');
        program.rsplit('/').next().unwrap_or(program)
    }

    /// The first line that the preview can show without excerpts.
    pub fn preview_start(&self) -> usize {
        self.screen.len().saturating_sub(SCREEN_LINES)
    }
}

/// An entry in the results.
pub struct Found {
    pub entry: usize,
    /// The positions of the letters that matched in the title and the session.
    pub letters: [Vec<usize>; 2],
    /// The lines of the screen that matched, newest first.
    pub hits: Vec<usize>,
    /// Whether the newest match is too far back for the preview of the screen.
    old: bool,
    rank: (Reverse<usize>, u32),
}

#[derive(Default)]
pub struct App {
    pub entries: Option<Vec<Entry>>,
    /// Whether some of the screens haven't been read yet.
    pub loading: bool,
    pub query: String,
    pub regex: Option<Regex>,
    pub found: Vec<Found>,
    pub selected: usize,
    /// Whether to preview the screen instead of the excerpts, or the other way
    /// around, for the selected pane.
    pub switched: bool,
    /// Where the list was last drawn, and the first row it showed.
    pub list_area: Rect,
    pub list_offset: usize,
    /// Rows scrolled from where the preview starts.
    pub scroll: isize,
    pub page: usize,
    pub error: Option<String>,
    pub quit: bool,
}

impl App {
    pub fn set_entries(&mut self, mut entries: Vec<Entry>) {
        entries.sort_by_key(|entry| Reverse(entry.last_active));
        self.entries = Some(entries);
        self.search();
        self.select(0);
    }

    pub fn add_screens(&mut self, loaded: Vec<Entry>) {
        if loaded.is_empty() {
            return;
        }
        for new in loaded {
            let mut entries = self.entries.iter_mut().flatten();
            if let Some(entry) = entries.find(|old| old.pane.block_id == new.pane.block_id) {
                *entry = new;
            }
        }

        let before = self.found.get(self.selected).map(|found| found.entry);
        self.search();
        let now = self
            .found
            .iter()
            .position(|found| Some(found.entry) == before);
        if self.selected > 0 {
            // Stay on the pane that the user went to.
            self.selected = now.unwrap_or(0);
        } else if now != Some(0) {
            self.select(0);
        }
    }

    pub fn selected(&self) -> Option<(&Entry, &Found)> {
        let found = self.found.get(self.selected)?;
        Some((&self.entries.as_ref()?[found.entry], found))
    }

    /// Previews the screen when it shows a match, and otherwise the excerpts.
    pub fn shows_screen(&self, found: &Found) -> bool {
        found.hits.is_empty() || found.old == self.switched
    }

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            Event::Paste(text) => {
                self.edit(|query| query.extend(text.lines().next().unwrap_or_default().nfc()));
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let page = self.page as isize;

        match key.code {
            KeyCode::Esc => self.quit = true,
            KeyCode::Char('c') if ctrl => self.quit = true,
            KeyCode::Enter => self.jump(),
            KeyCode::Tab => {
                self.switched ^= true;
                self.scroll = 0;
            }
            KeyCode::Up if shift => self.scroll -= SCROLL_LINES,
            KeyCode::Down if shift => self.scroll += SCROLL_LINES,
            KeyCode::PageUp => self.scroll -= page,
            KeyCode::PageDown => self.scroll += page,
            KeyCode::Up => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down => self.select(self.selected + 1),
            KeyCode::Char('p') if ctrl => self.select(self.selected.saturating_sub(1)),
            KeyCode::Char('n') if ctrl => self.select(self.selected + 1),
            KeyCode::Char('u') if ctrl => self.edit(String::clear),
            KeyCode::Char('w') if ctrl => self.edit(delete_word),
            KeyCode::Backspace if alt => self.edit(delete_word),
            KeyCode::Backspace => self.edit(|query| {
                query.pop();
            }),
            KeyCode::Char(character) if !ctrl && !alt => self.edit(|query| query.push(character)),
            _ => {}
        }
    }

    fn edit(&mut self, change: impl FnOnce(&mut String)) {
        change(&mut self.query);
        self.search();
        self.select(0);
    }

    /// A click selects a pane, and a click on the selected pane goes to it.
    fn handle_mouse(&mut self, mouse: MouseEvent) {
        let over_list = self
            .list_area
            .contains(Position::new(mouse.column, mouse.row));
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if over_list => {
                let index = self.list_offset + usize::from(mouse.row - self.list_area.y);
                if index == self.selected {
                    self.jump();
                } else if index < self.found.len() {
                    self.select(index);
                }
            }
            MouseEventKind::ScrollUp if over_list => self.select(self.selected.saturating_sub(1)),
            MouseEventKind::ScrollDown if over_list => self.select(self.selected + 1),
            MouseEventKind::ScrollUp => self.scroll -= SCROLL_LINES,
            MouseEventKind::ScrollDown => self.scroll += SCROLL_LINES,
            _ => {}
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.found.len().saturating_sub(1));
        self.scroll = 0;
        self.switched = false;
        // Without entries, the error says why.
        if self.entries.is_some() {
            self.error = None;
        }
    }

    fn jump(&mut self) {
        let Some((entry, _)) = self.selected() else {
            return;
        };
        match rex::jump(&entry.pane) {
            Ok(()) => {
                Visits::record(&entry.pane.block_id);
                self.quit = true;
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn search(&mut self) {
        let Some(entries) = &self.entries else {
            return;
        };
        self.regex = None;
        self.found = if self.query.trim().is_empty() {
            (0..entries.len())
                .map(|entry| Found {
                    entry,
                    letters: Default::default(),
                    hits: Vec::new(),
                    old: false,
                    rank: Default::default(),
                })
                .collect()
        } else if let Ok(query) = Query::new(&self.query) {
            let found = find(entries, &query);
            self.regex = Some(query.regex);
            found
        } else {
            Vec::new()
        };
    }
}

fn delete_word(query: &mut String) {
    let kept = query.trim_end().rfind(' ').map_or(0, |space| space + 1);
    query.truncate(kept);
}

fn find(entries: &[Entry], query: &Query) -> Vec<Found> {
    let mut found: Vec<_> = entries
        .par_iter()
        .enumerate()
        .map_init(Matcher::default, |matcher, (index, entry)| {
            let names = [entry.title(), &entry.pane.session_label];
            let found = query.find(names, &entry.screen, matcher)?;
            let newest = found.hits.first();
            Some(Found {
                entry: index,
                rank: found.rank(),
                old: newest.is_some_and(|&hit| hit < entry.preview_start()),
                letters: found.letters,
                hits: found.hits,
            })
        })
        .flatten()
        .collect();
    // Equal ranks keep the order of the entries, the last active first.
    found.sort_by_key(|found| Reverse(found.rank));
    found
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use super::*;

    #[test]
    fn finds_letters_in_parts() {
        let parts = |text: &str| text.nfd().collect::<String>();
        let pane = |title, screen| Pane {
            title: parts(title),
            screen: parts(screen),
            ..Pane::default()
        };
        let mut app = App::default();
        app.set_entries(vec![
            Entry::new(pane("zsh", "한글 보고서.txt"), None),
            Entry::new(pane("보고서", ""), None),
            Entry::new(pane("zsh", "Résumé"), None),
        ]);
        for (query, count) in [("보고서", 2), ("한글", 1), ("résumé", 1)] {
            for query in [query.to_owned(), parts(query)] {
                app.query.clear();
                app.handle(Event::Paste(query));
                assert_eq!(app.found.len(), count, "{}", app.query);
            }
        }
    }

    #[test]
    fn lists_the_last_active_first_and_then_the_best_matches() -> Result<()> {
        let entry = |title: &str, screen: &str, last_visit| {
            let pane = Pane {
                title: title.to_owned(),
                screen: screen.to_owned(),
                ..Pane::default()
            };
            Entry::new(pane, Some(last_visit))
        };
        let mut app = App::default();
        app.set_entries(vec![
            entry("cargo test", "", Timestamp::from_second(4)?),
            entry("shop", "GET /cart", Timestamp::from_second(1)?),
            entry("Empty the cart", "", Timestamp::from_second(2)?),
            entry("web", "/cart/page", Timestamp::from_second(3)?),
        ]);
        let titles = |app: &App| -> Vec<String> {
            let entries = app.entries.iter().flatten().collect::<Vec<_>>();
            let found = app.found.iter();
            found
                .map(|found| entries[found.entry].title().to_owned())
                .collect()
        };
        assert_eq!(
            titles(&app),
            ["cargo test", "web", "Empty the cart", "shop"]
        );
        app.handle(Event::Paste("cart".to_owned()));
        assert_eq!(
            titles(&app),
            ["Empty the cart", "web", "shop", "cargo test"]
        );
        Ok(())
    }

    #[test]
    fn keeps_the_place_of_the_user_when_screens_arrive() {
        let entry = |title: &str, screen: &str| {
            let pane = Pane {
                block_id: title.to_owned(),
                title: title.to_owned(),
                screen: screen.to_owned(),
                ..Pane::default()
            };
            Entry::new(pane, None)
        };
        let selected = |app: &App| app.selected().map(|(entry, _)| entry.title().to_owned());
        let mut app = App::default();
        let titles = ["cargo test", "shop", "web"];
        app.set_entries(titles.map(|title| entry(title, "")).into());
        app.handle(Event::Paste("cart".to_owned()));
        assert_eq!(selected(&app).as_deref(), Some("cargo test"));

        // A better match becomes the first, which is still the selected one.
        app.add_screens(vec![entry("web", "GET /cart")]);
        assert_eq!(selected(&app).as_deref(), Some("web"));

        app.handle(Event::Key(KeyEvent::from(KeyCode::Down)));
        app.handle(Event::Key(KeyEvent::from(KeyCode::Tab)));
        app.add_screens(vec![entry("shop", "/cart/page")]);
        assert_eq!(selected(&app).as_deref(), Some("cargo test"));
        assert!(app.selected == 2 && app.switched);
    }

    #[test]
    fn lists_a_pane_by_its_status_when_that_changed_last() -> Result<()> {
        let status = r#"{"state":"done","updated_at":"2026-01-02T03:04:05Z"}"#;
        let pane = Pane {
            status: Some(serde_json::from_str(status)?),
            ..Pane::default()
        };
        let changed = Some("2026-01-02T03:04:05Z".parse()?);
        let visited = Some(Timestamp::from_second(1)?);
        assert_eq!(Entry::new(pane, visited).last_active, changed);
        assert_eq!(Entry::new(Pane::default(), visited).last_active, visited);
        Ok(())
    }

    #[test]
    fn moves_through_the_list() {
        let mut app = App::default();
        app.set_entries((0..3).map(|_| Entry::new(Pane::default(), None)).collect());
        app.list_area = Rect::new(0, 3, 80, 3);
        let mut select = |event| {
            app.handle(event);
            app.selected
        };
        let key = |code| Event::Key(KeyEvent::from(code));
        assert_eq!(select(key(KeyCode::Up)), 0);
        assert_eq!(select(key(KeyCode::Down)), 1);
        assert_eq!(select(key(KeyCode::Down)), 2);
        assert_eq!(select(key(KeyCode::Down)), 2);
        assert_eq!(select(key(KeyCode::Up)), 1);

        let mouse = |kind, row| {
            Event::Mouse(MouseEvent {
                kind,
                column: 1,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        let click = MouseEventKind::Down(MouseButton::Left);
        assert_eq!(select(mouse(click, 5)), 2);
        assert_eq!(select(mouse(click, 3)), 0);
        assert_eq!(select(mouse(click, 6)), 0);
        assert_eq!(select(mouse(MouseEventKind::ScrollDown, 4)), 1);
        assert_eq!(select(mouse(MouseEventKind::ScrollUp, 4)), 0);
        assert_eq!(select(mouse(MouseEventKind::ScrollDown, 10)), 0);
        assert_eq!(app.scroll, SCROLL_LINES);
        app.list_offset = 1;
        app.handle(mouse(click, 4));
        assert_eq!(app.selected, 2);

        app.handle(key(KeyCode::Tab));
        assert!(app.switched && app.scroll == 0);
        // Another pane starts with its own preview.
        app.handle(key(KeyCode::Down));
        assert!(!app.switched);
    }

    #[test]
    fn keeps_the_reason_that_there_is_no_list() {
        let mut app = App {
            error: Some("no server".to_owned()),
            ..App::default()
        };
        let down = || Event::Key(KeyEvent::from(KeyCode::Down));
        app.handle(down());
        assert!(app.error.is_some());
        app.set_entries(vec![Entry::new(Pane::default(), None)]);
        app.error = Some("refused".to_owned());
        app.handle(down());
        assert!(app.error.is_none());
    }

    #[test]
    fn previews_the_screen_only_when_it_shows_a_match() {
        let mut app = App::default();
        let found = |hits: &[usize], old| Found {
            entry: 0,
            letters: Default::default(),
            hits: hits.to_vec(),
            old,
            rank: Default::default(),
        };
        assert!(app.shows_screen(&found(&[], false)));
        assert!(app.shows_screen(&found(&[3], false)));
        assert!(!app.shows_screen(&found(&[3], true)));

        app.switched = true;
        assert!(!app.shows_screen(&found(&[3], false)));
        assert!(app.shows_screen(&found(&[3], true)));
        assert!(app.shows_screen(&found(&[], false)));
    }
}
