mod app;
mod bookmarks;
mod install;
mod rex;
mod screen;
mod search;
mod split;
mod state;
mod ui;
mod visits;

use std::io::stdout;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, Sender};
use std::{env, iter, thread};

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;

use crate::app::{App, Entry};
use crate::bookmarks::Bookmarks;
use crate::rex::Pane;
use crate::split::Split;
use crate::visits::Visits;

const HELP: &str = "\
Search every Rex pane by its title, its session and what's on its screen.

Usage:
  rex-search            Search the panes and go to one
  rex-search install    Add rex-search and its shortcut, Shift+Cmd+F, to Rex
  rex-search uninstall  Take it out of Rex again

Options:
  -h, --help     Print this help
  -V, --version  Print the version
";

enum Message {
    Panes(Vec<Entry>),
    Screen(Box<Entry>),
    Loaded(Result<()>),
    Input(Event),
}

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        [] => search(),
        ["install"] => install::install(),
        ["uninstall"] => install::uninstall(),
        ["-h" | "--help"] => {
            print!("{HELP}");
            Ok(())
        }
        ["-V" | "--version"] => {
            println!("rex-search {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprint!("{HELP}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rex-search: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn search() -> Result<()> {
    let (sender, messages) = mpsc::channel();
    let loader = sender.clone();
    // Nobody receives the messages once the program is quitting.
    thread::spawn(move || loader.send(Message::Loaded(load(&loader))));

    let mut terminal = ratatui::try_init()?;
    // A terminal only sends keys with Cmd to programs that ask for them this way.
    let keyboard = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
    execute!(
        stdout(),
        EnableBracketedPaste,
        EnableMouseCapture,
        PushKeyboardEnhancementFlags(keyboard)
    )?;
    thread::spawn(move || {
        while let Ok(event) = event::read() {
            if sender.send(Message::Input(event)).is_err() {
                break;
            }
        }
    });
    let result = run(&mut terminal, &messages);
    execute!(
        stdout(),
        PopKeyboardEnhancementFlags,
        DisableMouseCapture,
        DisableBracketedPaste
    )?;
    ratatui::restore();
    result
}

fn load(sender: &Sender<Message>) -> Result<()> {
    // The shortcut names the pane that it was pressed in.
    let visits = match env::var("REX_SEARCH_FROM") {
        Ok(block_id) => Visits::record(&block_id),
        Err(_) => Visits::load(),
    };
    let entry = |pane: Pane| {
        let last_visit = visits.last(&pane.block_id);
        Entry::new(pane, last_visit)
    };
    rex::read_panes(
        |panes| {
            let entries = panes.into_iter().map(entry).collect();
            Ok(sender.send(Message::Panes(entries))?)
        },
        |pane| Ok(sender.send(Message::Screen(Box::new(entry(pane))))?),
    )
}

fn run(terminal: &mut DefaultTerminal, messages: &Receiver<Message>) -> Result<()> {
    let mut app = App {
        loading: true,
        bookmarks: Bookmarks::load(),
        split: Split::load(),
        ..App::default()
    };
    while !app.quit {
        terminal.draw(|frame| ui::draw(frame, &mut app))?;
        let Ok(message) = messages.recv() else {
            break;
        };
        // Search and draw once for everything that has arrived.
        let mut screens = Vec::new();
        for message in iter::once(message).chain(messages.try_iter()) {
            match message {
                Message::Panes(entries) => app.set_entries(entries),
                Message::Screen(entry) => screens.push(*entry),
                Message::Loaded(result) => {
                    app.loading = false;
                    if let Err(error) = result {
                        app.error = Some(format!("{error:#}"));
                    }
                }
                Message::Input(event) => app.handle(event),
            }
        }
        app.add_screens(screens);
    }
    Ok(())
}
