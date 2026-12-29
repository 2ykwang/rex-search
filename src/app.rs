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

use crate::bookmarks::Bookmarks;
use crate::rex::{self, Pane};
use crate::screen::{self, Line};
use crate::search::Query;
use crate::split::Split;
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

/// How many rows an item in the list takes.
pub const ITEM_ROWS: u16 = 2;

/// An item in the list.
pub enum Item {
    /// Stands for this many panes, which come after it when it is expanded.
    Bookmarks(usize),
    Pane(Found),
}

#[derive(Default)]
pub struct App {
    pub entries: Option<Vec<Entry>>,
    /// Whether some of the screens haven't been read yet.
    pub loading: bool,
    pub query: String,
    pub regex: Option<Regex>,
    pub items: Vec<Item>,
    pub selected: usize,
    pub bookmarks: Bookmarks,
    /// Whether to preview the screen instead of the excerpts, or the other way
    /// around, for the selected pane.
    pub switched: bool,
    /// Where the list was last drawn, and the first item it showed.
    pub list_area: Rect,
    pub list_offset: usize,
    pub preview_area: Rect,
    pub split: Split,
    /// Whether the divider between the list and the preview is being dragged.
    pub dragging: bool,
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
        self.select_first_pane();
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

        let before = self.selected().map(|(_, found)| found.entry);
        self.search();
        let now = before.and_then(|entry| self.item_of(entry));
        if self.selected > 0 {
            // Stay on the pane that the user went to.
            self.selected = now.unwrap_or(0);
        } else if now != Some(0) {
            self.select(0);
        }
    }

    pub fn selected(&self) -> Option<(&Entry, &Found)> {
        let Item::Pane(found) = self.items.get(self.selected)? else {
            return None;
        };
        Some((&self.entries.as_ref()?[found.entry], found))
    }

    fn item_of(&self, entry: usize) -> Option<usize> {
        let mut items = self.items.iter();
        items.position(|item| matches!(item, Item::Pane(found) if found.entry == entry))
    }

    pub fn is_bookmarked(&self, entry: &Entry) -> bool {
        self.bookmarks.panes.contains(&entry.pane.block_id)
    }

    pub fn is_browsing(&self) -> bool {
        self.query.trim().is_empty()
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
        let cmd = key.modifiers.contains(KeyModifiers::SUPER);
        let page = self.page as isize;

        // While the Korean input method is on, a key has the letter that it types there.
        match key.code {
            KeyCode::Esc => self.quit = true,
            KeyCode::Char('c' | 'ㅊ') if ctrl => self.quit = true,
            KeyCode::Enter => self.enter(),
            KeyCode::Char('b' | 'ㅠ') if cmd => self.toggle_bookmark(),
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
            KeyCode::Char('p' | 'ㅔ') if ctrl => self.select(self.selected.saturating_sub(1)),
            KeyCode::Char('n' | 'ㅜ') if ctrl => self.select(self.selected + 1),
            KeyCode::Char('u' | 'ㅕ') if ctrl => self.edit(String::clear),
            KeyCode::Char('w' | 'ㅈ') if ctrl => self.edit(delete_word),
            KeyCode::Backspace if alt => self.edit(delete_word),
            KeyCode::Backspace => self.edit(|query| {
                query.pop();
            }),
            KeyCode::Char(character) if !ctrl && !alt && !cmd => {
                self.edit(|query| query.push(character));
            }
            _ => {}
        }
    }

    fn edit(&mut self, change: impl FnOnce(&mut String)) {
        change(&mut self.query);
        self.search();
        self.select_first_pane();
    }

    /// A click selects a pane, and a click on the selected pane goes to it.
    fn handle_mouse(&mut self, mouse: MouseEvent) {
        let position = Position::new(mouse.column, mouse.row);
        let over_list = self.list_area.contains(position);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if self.divider().contains(position) => {
                self.dragging = true;
            }
            MouseEventKind::Drag(MouseButton::Left) if self.dragging => self.move_divider(position),
            MouseEventKind::Up(MouseButton::Left) if self.dragging => {
                self.dragging = false;
                self.split.save();
            }
            MouseEventKind::Down(MouseButton::Left) if over_list => {
                let Some(index) = self.item_at(position.y) else {
                    return;
                };
                if let Item::Bookmarks(_) = self.items[index] {
                    self.select(index);
                    self.enter();
                } else if index == self.selected {
                    self.jump();
                } else {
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

    fn item_at(&self, row: u16) -> Option<usize> {
        let place = (row - self.list_area.y) / ITEM_ROWS;
        let index = self.list_offset + usize::from(place);
        // The list leaves out an item that doesn't fit at its end.
        let shown = place < self.list_area.height / ITEM_ROWS && index < self.items.len();
        shown.then_some(index)
    }

    /// Whether the preview is under the list instead of beside it.
    pub fn is_stacked(&self) -> bool {
        self.preview_area.y > self.list_area.y
    }

    /// The side of the preview that is next to the list.
    pub fn divider(&self) -> Rect {
        let mut divider = self.preview_area;
        if self.is_stacked() {
            divider.height = 1;
        } else {
            divider.width = 1;
        }
        divider
    }

    fn move_divider(&mut self, to: Position) {
        let area = self.list_area.union(self.preview_area);
        let share = |part: u16, whole: u16| f32::from(part) / f32::from(whole);
        if self.is_stacked() {
            self.split.height = share(to.y.saturating_sub(area.y), area.height);
        } else {
            self.split.width = share(to.x.saturating_sub(area.x), area.width);
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.items.len().saturating_sub(1));
        self.scroll = 0;
        self.switched = false;
        // Without entries, the error says why.
        if self.entries.is_some() {
            self.error = None;
        }
    }

    fn select_first_pane(&mut self) {
        let is_pane = |item: &Item| matches!(item, Item::Pane(_));
        self.select(self.items.iter().position(is_pane).unwrap_or(0));
    }

    fn enter(&mut self) {
        if let Some(Item::Bookmarks(_)) = self.items.get(self.selected) {
            self.change_bookmarks(|bookmarks| bookmarks.expanded ^= true);
        } else {
            self.jump();
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some((entry, found)) = self.selected() else {
            return;
        };
        let id = entry.pane.block_id.clone();
        let index = found.entry;
        let browsing = self.is_browsing();
        self.change_bookmarks(|bookmarks| {
            if bookmarks.panes.contains(&id) {
                bookmarks.panes.retain(|pane| *pane != id);
            } else {
                bookmarks.panes.insert(0, id);
            }
            // The pane stays selected, so it can't be hidden.
            bookmarks.expanded |= browsing;
        });
        self.selected = self.item_of(index).unwrap_or(0);
    }

    fn change_bookmarks(&mut self, change: impl FnOnce(&mut Bookmarks)) {
        // Another search can have changed them in the meantime.
        self.bookmarks = Bookmarks::load();
        change(&mut self.bookmarks);
        let saved = self.bookmarks.save();
        self.error = saved
            .err()
            .map(|error| format!("couldn't save the bookmarks: {error:#}"));
        self.search();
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
        self.items = if self.is_browsing() {
            browse(entries, &self.bookmarks)
        } else if let Ok(query) = Query::new(&self.query) {
            let found = find(entries, &query);
            self.regex = Some(query.regex);
            found.into_iter().map(Item::Pane).collect()
        } else {
            Vec::new()
        };
    }
}

fn delete_word(query: &mut String) {
    let kept = query.trim_end().rfind(' ').map_or(0, |space| space + 1);
    query.truncate(kept);
}

fn browse(entries: &[Entry], bookmarks: &Bookmarks) -> Vec<Item> {
    let item = |index| {
        Item::Pane(Found {
            entry: index,
            letters: Default::default(),
            hits: Vec::new(),
            old: false,
            rank: Default::default(),
        })
    };
    let index = |id: &String| entries.iter().position(|entry| entry.pane.block_id == *id);
    let bookmarked: Vec<_> = bookmarks.panes.iter().filter_map(index).collect();
    let mut items = Vec::new();
    if !bookmarked.is_empty() {
        items.push(Item::Bookmarks(bookmarked.len()));
    }
    if bookmarks.expanded {
        items.extend(bookmarked.iter().copied().map(item));
    }
    let others = (0..entries.len()).filter(|index| !bookmarked.contains(index));
    items.extend(others.map(item));
    items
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

    fn entry(title: &str, screen: &str) -> Entry {
        let pane = Pane {
            block_id: title.to_owned(),
            title: title.to_owned(),
            screen: screen.to_owned(),
            ..Pane::default()
        };
        Entry::new(pane, None)
    }

    fn titles(app: &App) -> Vec<String> {
        let entries: Vec<_> = app.entries.iter().flatten().collect();
        let title = |item: &Item| match item {
            Item::Bookmarks(count) => format!("{count} bookmarks"),
            Item::Pane(found) => entries[found.entry].title().to_owned(),
        };
        app.items.iter().map(title).collect()
    }

    fn selected(app: &App) -> Option<&str> {
        app.selected().map(|(entry, _)| entry.title())
    }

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
                assert_eq!(app.items.len(), count, "{}", app.query);
            }
        }
    }

    #[test]
    fn lists_the_last_active_first_and_then_the_best_matches() -> Result<()> {
        let entry = |title: &str, screen: &str, last_visit| Entry {
            last_active: Some(last_visit),
            ..entry(title, screen)
        };
        let mut app = App::default();
        app.set_entries(vec![
            entry("cargo test", "", Timestamp::from_second(4)?),
            entry("shop", "GET /cart", Timestamp::from_second(1)?),
            entry("Empty the cart", "", Timestamp::from_second(2)?),
            entry("web", "/cart/page", Timestamp::from_second(3)?),
        ]);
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
        let mut app = App::default();
        let titles = ["cargo test", "shop", "web"];
        app.set_entries(titles.map(|title| entry(title, "")).into());
        app.handle(Event::Paste("cart".to_owned()));
        assert_eq!(selected(&app), Some("cargo test"));

        // A better match becomes the first, which is still the selected one.
        app.add_screens(vec![entry("web", "GET /cart")]);
        assert_eq!(selected(&app), Some("web"));

        app.handle(Event::Key(KeyEvent::from(KeyCode::Down)));
        app.handle(Event::Key(KeyEvent::from(KeyCode::Tab)));
        app.add_screens(vec![entry("shop", "/cart/page")]);
        assert_eq!(selected(&app), Some("cargo test"));
        assert!(app.selected == 2 && app.switched);
    }

    #[test]
    fn lists_bookmarks_as_one_item_unless_it_is_expanded() {
        let mut app = App {
            bookmarks: Bookmarks {
                panes: ["web", "closed", "api"].map(str::to_owned).into(),
                expanded: false,
            },
            ..App::default()
        };
        app.set_entries(
            ["api", "docs", "logs", "web"]
                .map(|title| entry(title, ""))
                .into(),
        );
        assert_eq!(titles(&app), ["2 bookmarks", "docs", "logs"]);
        assert_eq!(selected(&app), Some("docs"));

        app.bookmarks.expanded = true;
        app.search();
        assert_eq!(titles(&app), ["2 bookmarks", "web", "api", "docs", "logs"]);

        app.handle(Event::Paste("web".to_owned()));
        assert_eq!(titles(&app), ["web"]);
        assert_eq!(selected(&app), Some("web"));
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
        app.list_area = Rect::new(0, 3, 80, 6);
        app.preview_area = Rect::new(0, 9, 80, 12);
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
        assert_eq!(select(mouse(click, 7)), 2);
        assert_eq!(select(mouse(click, 3)), 0);
        assert_eq!(select(mouse(click, 9)), 0);
        assert_eq!(select(mouse(MouseEventKind::ScrollDown, 4)), 1);
        assert_eq!(select(mouse(MouseEventKind::ScrollUp, 4)), 0);
        assert_eq!(select(mouse(MouseEventKind::ScrollDown, 10)), 0);
        assert_eq!(app.scroll, SCROLL_LINES);
        app.list_offset = 1;
        app.handle(mouse(click, 5));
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
