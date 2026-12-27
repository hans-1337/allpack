// SPDX-License-Identifier: GPL-3.0-only

//! The program with lists: search, what is installed, updates and sources.

use std::{
    collections::HashMap,
    io::Write,
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::{
        event::{
            self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
            KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        },
        execute,
    },
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthChar;

use crate::{
    config::{Config, t},
    extras, run,
    run::Step,
    search::{self, Answer, Question},
    sources::{self, Do, Package, Source},
    steps,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Search,
    Installed,
    Updates,
    Sources,
}

const PAGES: [Page; 4] = [Page::Search, Page::Installed, Page::Updates, Page::Sources];

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Search => t("Search", "Hledat"),
            Page::Installed => t("Installed", "Nainstalované"),
            Page::Updates => t("Updates", "Aktualizace"),
            Page::Sources => t("Sources", "Zdroje"),
        }
    }
}

/// One page with packages.
#[derive(Default)]
struct List {
    all: Vec<Package>,
    /// The ones that are shown, after filtering.
    shown: Vec<usize>,
    at: usize,
    top: usize,
    /// The question it answers, and the sources that still think.
    question: usize,
    waiting: Vec<&'static str>,
    problems: Vec<String>,
    asked: bool,
}

enum Dialog {
    /// Commands that wait for a yes.
    Confirm {
        title: String,
        steps: Vec<Step>,
        scroll: u16,
    },
    Text {
        title: String,
        text: String,
        scroll: u16,
    },
}

struct App {
    config: Config,
    sources: Vec<&'static dyn Source>,
    page: Page,
    lists: [List; 3],
    /// The text at the top of the first two pages.
    texts: [String; 2],
    /// Letters go into the text, and not to the shortcuts.
    typing: bool,
    /// When the search has to start by itself.
    search_at: Option<Instant>,
    searched: String,
    marked: Vec<Package>,
    source_at: usize,
    /// What the sources say about packages, once somebody asked.
    known: HashMap<(&'static str, String), String>,
    info: (
        Sender<(&'static str, String, String)>,
        Receiver<(&'static str, String, String)>,
    ),
    answers: (Sender<Answer>, Receiver<Answer>),
    questions: usize,
    dialog: Option<Dialog>,
    accent: Color,
    /// Where things were drawn, for the mouse.
    tabs: Vec<(Rect, Page)>,
    rows: Rect,
    field: Rect,
    /// These run in the terminal as soon as the drawing is put away.
    run: Vec<Step>,
    quit: bool,
}

pub fn run(config: Config, sources: Vec<&'static dyn Source>) -> Result<()> {
    let accent = color(config.text("look.accent")).unwrap_or(Color::Rgb(76, 194, 255));
    let mut app = App {
        config,
        sources,
        page: Page::Search,
        lists: Default::default(),
        texts: Default::default(),
        typing: true,
        search_at: None,
        searched: String::new(),
        marked: Vec::new(),
        source_at: 0,
        known: HashMap::new(),
        info: mpsc::channel(),
        answers: mpsc::channel(),
        questions: 0,
        dialog: None,
        accent,
        tabs: Vec::new(),
        rows: Rect::default(),
        field: Rect::default(),
        run: Vec::new(),
        quit: false,
    };
    // So that the number of updates is there without asking.
    app.ask(Page::Updates);
    let mut terminal = ratatui::try_init()?;
    let _ = execute!(std::io::stdout(), EnableMouseCapture);
    let result = app.work(&mut terminal);
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// "#4cc2ff"
fn color(text: &str) -> Option<Color> {
    let number = u32::from_str_radix(text.strip_prefix('#')?, 16).ok()?;
    (text.len() == 7).then(|| Color::from_u32(number))
}

impl App {
    fn work(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.quit {
            terminal.draw(|frame| self.draw(frame))?;
            // Without anything to wait for, it sleeps until a key comes.
            let busy =
                self.lists.iter().any(|list| !list.waiting.is_empty()) || self.search_at.is_some();
            let wait = Duration::from_millis(if busy { 50 } else { 250 });
            if event::poll(wait)? {
                // All that came at once, and one drawing after it.
                loop {
                    match event::read()? {
                        Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
                        Event::Mouse(mouse) => self.mouse(mouse),
                        Event::Paste(text) if self.typing => self.write(&text),
                        _ => {}
                    }
                    if self.quit || !self.run.is_empty() || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
            self.collect();
            if !self.run.is_empty() {
                let steps = std::mem::take(&mut self.run);
                let _ = execute!(std::io::stdout(), DisableMouseCapture);
                ratatui::restore();
                in_terminal(&steps);
                *terminal = ratatui::try_init()?;
                let _ = execute!(std::io::stdout(), EnableMouseCapture);
                self.changed();
            }
        }
        Ok(())
    }

    /// Packages came or went, so everything has to be asked again.
    fn changed(&mut self) {
        self.known.clear();
        self.marked.clear();
        self.sources = sources::all()
            .into_iter()
            .filter(|source| source.found())
            .collect();
        self.sources
            .retain(|source| self.config.on(&format!("sources.{}", source.id())));
        self.lists[1].asked = false;
        self.ask(Page::Updates);
        self.ask(Page::Search);
        if self.page == Page::Installed {
            self.ask(Page::Installed);
        }
    }

    fn ask(&mut self, page: Page) {
        let question = match page {
            Page::Search => {
                self.search_at = None;
                self.searched = self.texts[0].trim().to_string();
                Question::Search(self.searched.clone())
            }
            Page::Installed => Question::Installed,
            Page::Updates => Question::Updates,
            Page::Sources => return,
        };
        self.questions += 1;
        let list = &mut self.lists[page as usize];
        let (at, top) = (list.at, list.top);
        *list = List {
            question: self.questions,
            asked: true,
            // The place stays when the same is asked again.
            at: if page == Page::Search { 0 } else { at },
            top: if page == Page::Search { 0 } else { top },
            ..Default::default()
        };
        if question == Question::Search(String::new()) {
            return;
        }
        list.waiting = self.sources.iter().map(|source| source.name()).collect();
        search::ask(&self.sources, &question, self.questions, &self.answers.0);
    }

    /// Takes the answers that came in the meantime.
    fn collect(&mut self) {
        while let Ok(answer) = self.answers.1.try_recv() {
            let Some(index) = self
                .lists
                .iter()
                .position(|list| list.question == answer.question)
            else {
                continue;
            };
            let list = &mut self.lists[index];
            // What is chosen stays chosen, even if better ones come before it.
            let chosen = list
                .shown
                .get(list.at)
                .map(|at| list.all[*at].clone())
                .filter(|_| list.at > 0);
            list.waiting.retain(|name| *name != answer.source.name());
            match answer.packages {
                Ok(packages) => list.all.extend(packages),
                Err(err) => list
                    .problems
                    .push(format!("{}: {err:#}", answer.source.name())),
            }
            match index {
                0 => search::sort(&mut list.all, &self.searched),
                _ => list
                    .all
                    .sort_by_cached_key(|package| (package.name.to_lowercase(), package.source)),
            }
            self.filter(index);
            let list = &mut self.lists[index];
            if let Some(chosen) = chosen {
                let same = |at: &usize| {
                    list.all[*at].id == chosen.id && list.all[*at].source == chosen.source
                };
                list.at = list.shown.iter().position(same).unwrap_or(list.at);
            }
        }
        while let Ok((source, id, text)) = self.info.1.try_recv() {
            self.known.insert((source, id), text);
        }
        if self.search_at.is_some_and(|at| Instant::now() >= at) {
            self.ask(Page::Search);
        }
    }

    fn filter(&mut self, index: usize) {
        let list = &mut self.lists[index];
        let text = if index == 1 {
            self.texts[1].to_lowercase()
        } else {
            String::new()
        };
        let words: Vec<&str> = text.split_whitespace().collect();
        let fits = |package: &Package| {
            let name = format!("{} {} {}", package.name, package.id, package.about).to_lowercase();
            words.iter().all(|word| name.contains(word))
        };
        list.shown = (0..list.all.len())
            .filter(|at| fits(&list.all[*at]))
            .collect();
        list.at = list.at.min(list.shown.len().saturating_sub(1));
    }

    fn list(&self) -> Option<&List> {
        self.lists.get(self.page as usize)
    }

    fn current(&self) -> Option<&Package> {
        let list = self.list()?;
        list.all.get(*list.shown.get(list.at)?)
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.typing = page == Page::Search;
        if page == Page::Installed && !self.lists[1].asked {
            self.ask(page);
        }
    }

    fn write(&mut self, text: &str) {
        let Some(field) = self.texts.get_mut(self.page as usize) else {
            return;
        };
        field.extend(text.chars().filter(|char| !char.is_control()));
        self.text_changed();
    }

    fn text_changed(&mut self) {
        match self.page {
            Page::Search if self.config.on("search.live") => {
                // A little later, so that not every letter asks.
                self.search_at = Some(Instant::now() + Duration::from_millis(300));
            }
            Page::Installed => {
                self.lists[1].at = 0;
                self.filter(1);
            }
            _ => {}
        }
    }

    fn step(&mut self, by: isize) {
        let (at, count) = match self.page {
            Page::Sources => (&mut self.source_at, here().len() + extras::all().len()),
            page => {
                let list = &mut self.lists[page as usize];
                let count = list.shown.len();
                (&mut list.at, count)
            }
        };
        *at = at.saturating_add_signed(by).min(count.saturating_sub(1));
    }

    fn key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && matches!(key.code, KeyCode::Char('c' | 'q')) {
            self.quit = true;
            return;
        }
        if self.dialog.is_some() {
            return self.dialog_key(key);
        }
        let height = self.rows.height.max(2) as isize - 1;
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                let step = if key.code == KeyCode::Tab {
                    1
                } else {
                    PAGES.len() - 1
                };
                return self.go(PAGES[(self.page as usize + step) % PAGES.len()]);
            }
            KeyCode::F(1) => return self.help(),
            KeyCode::F(number @ 2..=5) => return self.go(PAGES[number as usize - 2]),
            KeyCode::Up if self.typing => return,
            KeyCode::Up
                if self.at_top() && self.page != Page::Updates && self.page != Page::Sources =>
            {
                self.typing = true;
                return;
            }
            KeyCode::Up => return self.step(-1),
            KeyCode::Down if self.typing => {
                self.typing = false;
                return;
            }
            KeyCode::Down => return self.step(1),
            KeyCode::PageUp => return self.step(-height),
            KeyCode::PageDown => {
                self.typing = false;
                return self.step(height);
            }
            _ => {}
        }
        if self.typing {
            match key.code {
                KeyCode::Char('u' | 'w') if control => {
                    let field = &mut self.texts[self.page as usize];
                    let kept = match key.code {
                        KeyCode::Char('w') => field.trim_end().rfind(' ').map_or(0, |at| at + 1),
                        _ => 0,
                    };
                    field.truncate(kept);
                    self.text_changed();
                }
                KeyCode::Char(char) if !control => self.write(&char.to_string()),
                KeyCode::Backspace => {
                    self.texts[self.page as usize].pop();
                    self.text_changed();
                }
                KeyCode::Enter => {
                    if self.page == Page::Search && self.texts[0].trim() != self.searched {
                        self.ask(Page::Search);
                    }
                    self.typing = false;
                }
                KeyCode::Esc if self.texts[self.page as usize].is_empty() => self.quit = true,
                KeyCode::Esc => {
                    self.texts[self.page as usize].clear();
                    self.text_changed();
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                if self.marked.is_empty() {
                    self.quit = true;
                }
                self.marked.clear();
            }
            KeyCode::Char('?') => self.help(),
            KeyCode::Char('/') if (self.page as usize) < 2 => self.typing = true,
            KeyCode::Char('/') => self.go(Page::Search),
            KeyCode::Char(number @ '1'..='4') => self.go(PAGES[number as usize - '1' as usize]),
            KeyCode::Char('k') => self.step(-1),
            KeyCode::Char('j') => self.step(1),
            KeyCode::Home | KeyCode::Char('g') => self.step(isize::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => self.step(isize::MAX / 2),
            KeyCode::Char('u') => self.update_all(),
            KeyCode::Char('c') => {
                let steps = self
                    .sources
                    .iter()
                    .flat_map(|source| source.clean(false))
                    .collect();
                self.confirm(
                    t("Remove what nothing needs", "Odstranit nepotřebné"),
                    steps,
                );
            }
            KeyCode::Char('R') | KeyCode::F(5) => match self.page {
                Page::Sources => self.changed(),
                page => self.ask(page),
            },
            KeyCode::Char(' ') if self.page == Page::Sources => self.switch(),
            KeyCode::Char(' ') => self.mark(),
            KeyCode::Enter if self.page == Page::Sources => self.switch(),
            KeyCode::Enter => self.act(None),
            KeyCode::Char('x') | KeyCode::Delete => self.act(Some(Do::Remove)),
            KeyCode::Char('i') => self.show_info(),
            _ => {}
        }
    }

    fn at_top(&self) -> bool {
        self.list().is_some_and(|list| list.at == 0)
    }

    fn mark(&mut self) {
        let Some(package) = self.current().cloned() else {
            return;
        };
        let same = |other: &Package| other.id == package.id && other.source == package.source;
        match self.marked.iter().position(same) {
            Some(at) => drop(self.marked.remove(at)),
            None => self.marked.push(package),
        }
        self.step(1);
    }

    /// Installs, removes or updates the marked packages, or the current one.
    fn act(&mut self, what: Option<Do>) {
        let packages = match self.marked.is_empty() {
            true => self.current().cloned().into_iter().collect(),
            false => self.marked.clone(),
        };
        if packages.is_empty() {
            return;
        }
        let there = packages.iter().all(|package| package.installed.is_some());
        let newer = |package: &Package| {
            !package.version.is_empty()
                && package
                    .installed
                    .as_ref()
                    .is_some_and(|old| *old != package.version)
        };
        let what = what.unwrap_or(match self.page {
            Page::Updates => Do::Update,
            Page::Installed => Do::Remove,
            _ if there && packages.iter().all(newer) => Do::Update,
            _ if there => Do::Remove,
            _ => Do::Install,
        });
        let packages: Vec<Package> = packages
            .into_iter()
            .filter(|package| what == Do::Install || package.installed.is_some())
            .collect();
        if packages.is_empty() {
            return;
        }
        let aur = packages.iter().any(|package| package.source == "aur");
        if what != Do::Remove && aur && sources::helper().is_none() {
            let steps = extras::steps("paru", false);
            return self.confirm(
                t(
                    "The AUR needs a helper first. Install paru?",
                    "AUR nejdřív potřebuje pomocníka. Nainstalovat paru?",
                ),
                steps,
            );
        }
        let title = match what {
            Do::Install => t("Install", "Nainstalovat"),
            Do::Remove => t("Remove", "Odstranit"),
            Do::Update => t("Update", "Aktualizovat"),
        };
        let names: Vec<&str> = packages
            .iter()
            .take(4)
            .map(|package| package.name.as_str())
            .collect();
        let more = if packages.len() > 4 {
            format!(" + {}", packages.len() - 4)
        } else {
            String::new()
        };
        self.confirm(
            &format!("{title}: {}{more}", names.join(", ")),
            steps(what, &packages, false),
        );
    }

    fn update_all(&mut self) {
        let usable =
            |source: &&&'static dyn Source| source.id() != "aur" || sources::helper().is_some();
        let mut steps: Vec<Step> = self
            .sources
            .iter()
            .filter(usable)
            .flat_map(|source| source.update_all(false))
            .collect();
        if self.config.has("update.clean") && self.config.on("update.clean") {
            steps.extend(self.sources.iter().flat_map(|source| source.clean(false)));
        }
        self.confirm(t("Update everything", "Aktualizovat všechno"), steps);
    }

    fn confirm(&mut self, title: &str, steps: Vec<Step>) {
        self.dialog = Some(match steps.is_empty() {
            true => Dialog::Text {
                title: title.into(),
                text: t("There is nothing to do.", "Není co dělat.").into(),
                scroll: 0,
            },
            false => Dialog::Confirm {
                title: title.into(),
                steps,
                scroll: 0,
            },
        });
    }

    /// Switches a source on or off, or adds one that is missing.
    fn switch(&mut self) {
        let all = here();
        if let Some(source) = all.get(self.source_at) {
            let key = format!("sources.{}", source.id());
            let on = self.config.on(&key);
            if let Err(err) = self.config.set(&key, (!on).into()) {
                self.dialog = Some(Dialog::Text {
                    title: t("The settings can't be saved", "Nastavení nejde uložit").into(),
                    text: err.to_string(),
                    scroll: 0,
                });
            }
            self.changed();
        } else if let Some(extra) = extras::all().get(self.source_at - all.len())
            && !extra.there
        {
            let title = format!("{} {}", t("Add", "Přidat"), extra.id);
            self.confirm(&title, extras::steps(extra.id, false));
        }
    }

    fn show_info(&mut self) {
        let Some(package) = self.current().cloned() else {
            return;
        };
        self.look_up(&package);
        self.dialog = Some(Dialog::Text {
            title: package.name.clone(),
            text: String::new(),
            scroll: 0,
        });
    }

    fn look_up(&mut self, package: &Package) {
        let key = (package.source, package.id.clone());
        if self.known.contains_key(&key) {
            return;
        }
        self.known
            .insert(key, t("Looking it up…", "Zjišťuje se…").into());
        let (sender, package) = (self.info.0.clone(), package.clone());
        thread::spawn(move || {
            let Some(source) = sources::by_id(package.source) else {
                return;
            };
            let (program, args) = source.info(&package);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let text = match run::ask(program, &args) {
                Ok(said) if !said.text.trim().is_empty() => said.text.replace('\t', "    "),
                Ok(_) => t("Nothing is known about it.", "Nic se o něm neví.").into(),
                Err(err) => format!("{err:#}"),
            };
            let _ = sender.send((package.source, package.id, text));
        });
    }

    fn help(&mut self) {
        let text = t(
            "Tab, F2 – F5     other page\n\
             ↑ ↓ PgUp PgDn    move\n\
             /                search\n\
             Enter            install, update or remove\n\
             Space            mark more packages\n\
             x, Delete        remove\n\
             i                everything about the package\n\
             u                update everything\n\
             c                remove what nothing needs anymore\n\
             R                ask again\n\
             Esc, q           back, quit\n\
             Ctrl+C           quit\n\n\
             Every change shows its commands first.\n\
             The same works without this window: allpack --help",
            "Tab, F2 – F5     jiná stránka\n\
             ↑ ↓ PgUp PgDn    pohyb\n\
             /                hledat\n\
             Enter            instalovat, aktualizovat nebo odstranit\n\
             mezerník         označit více balíčků\n\
             x, Delete        odstranit\n\
             i                vše o balíčku\n\
             u                aktualizovat všechno\n\
             c                odstranit, co už nic nepotřebuje\n\
             R                zeptat se znovu\n\
             Esc, q           zpět, konec\n\
             Ctrl+C           konec\n\n\
             Každá změna nejdřív ukáže své příkazy.\n\
             To samé jde i bez tohoto okna: allpack --help",
        );
        self.dialog = Some(Dialog::Text {
            title: t("Keys", "Klávesy").into(),
            text: text.into(),
            scroll: 0,
        });
    }

    fn dialog_key(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let (steps, scroll) = match dialog {
            Dialog::Confirm { steps, scroll, .. } => (Some(steps), scroll),
            Dialog::Text { scroll, .. } => (None, scroll),
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => *scroll += 1,
            KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => *scroll += 10,
            // "a" is the Czech yes.
            KeyCode::Enter | KeyCode::Char('y' | 'a') => {
                if let Some(steps) = steps {
                    self.run = std::mem::take(steps);
                }
                self.dialog = None;
            }
            KeyCode::Esc | KeyCode::Char('q' | 'n' | 'i') => self.dialog = None,
            _ => {}
        }
    }

    fn mouse(&mut self, mouse: MouseEvent) {
        let place = Position::new(mouse.column, mouse.row);
        let by = match mouse.kind {
            MouseEventKind::ScrollDown => 3,
            MouseEventKind::ScrollUp => -3,
            _ => 0,
        };
        if by != 0 {
            match &mut self.dialog {
                Some(Dialog::Confirm { scroll, .. } | Dialog::Text { scroll, .. }) => {
                    *scroll = scroll.saturating_add_signed(by);
                }
                None => {
                    self.typing = false;
                    self.step(by as isize);
                }
            }
            return;
        }
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) || self.dialog.is_some() {
            return;
        }
        if let Some((_, page)) = self.tabs.iter().find(|(area, _)| area.contains(place)) {
            let page = *page;
            self.go(page);
        } else if self.field.contains(place) && (self.page as usize) < 2 {
            self.typing = true;
        } else if self.rows.contains(place) {
            let row = (place.y - self.rows.y) as usize;
            self.typing = false;
            if self.page == Page::Sources {
                // The title between the two lists isn't a row.
                let all = here().len();
                self.source_at = match row {
                    row if row < all => row,
                    row => (row.saturating_sub(2)).max(all),
                };
                self.step(0);
                return;
            }
            let list = &mut self.lists[self.page as usize];
            let at = list.top + row;
            if at < list.shown.len() {
                // The second click on the same one is like Enter.
                let again = at == list.at;
                list.at = at;
                if again {
                    self.act(None);
                }
            }
        }
    }

    // ---- Drawing ----

    fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let [top, field, main, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(if (self.page as usize) < 2 { 3 } else { 1 }),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        self.draw_tabs(frame, top);
        self.field = field;
        if (self.page as usize) < 2 {
            self.draw_field(frame, field);
        }
        match self.page {
            Page::Sources => self.draw_sources(frame, main),
            _ => self.draw_list(frame, main),
        }
        self.draw_bottom(frame, bottom);
        self.draw_dialog(frame, area);
    }

    fn dim(&self) -> Style {
        Style::new().fg(Color::DarkGray)
    }

    fn draw_tabs(&mut self, frame: &mut Frame, area: Rect) {
        self.tabs.clear();
        let mut x = area.x + 1;
        let title = Span::styled(
            "Allpack",
            Style::new().fg(self.accent).add_modifier(Modifier::BOLD),
        );
        frame.render_widget(
            Line::from(title),
            Rect::new(x, area.y, 8.min(area.width), 1),
        );
        x += 10;
        for page in PAGES {
            let updates = &self.lists[2];
            let name = match page {
                Page::Updates if !updates.all.is_empty() => {
                    format!(" {} {} ", page.name(), updates.all.len())
                }
                page => format!(" {} ", page.name()),
            };
            let wide = name.chars().count() as u16;
            if x + wide > area.right() {
                break;
            }
            let place = Rect::new(x, area.y, wide, 1);
            let style = match page == self.page {
                true => Style::new()
                    .bg(self.accent)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
                false => Style::new(),
            };
            frame.render_widget(Line::styled(name, style), place);
            self.tabs.push((place, page));
            x += wide + 1;
        }
    }

    fn draw_field(&mut self, frame: &mut Frame, area: Rect) {
        let text = &self.texts[self.page as usize];
        let border = if self.typing {
            Style::new().fg(self.accent)
        } else {
            self.dim()
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(border);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let room = inner.width.saturating_sub(3) as usize;
        // The end of a long text is what one is writing.
        let mut wide = 0;
        let mut from = text.len();
        for (at, char) in text.char_indices().rev() {
            wide += char.width().unwrap_or(0);
            if wide > room {
                break;
            }
            from = at;
        }
        let line = match text.is_empty() {
            true => Line::styled(
                match self.page {
                    Page::Search => t(" Search in all sources", " Hledat ve všech zdrojích"),
                    _ => t(" Filter", " Filtrovat"),
                },
                self.dim(),
            ),
            false => Line::raw(format!(" {}", &text[from..])),
        };
        frame.render_widget(line, inner);
        if self.typing && self.dialog.is_none() {
            let wide: usize = text[from..]
                .chars()
                .map(|char| char.width().unwrap_or(0))
                .sum();
            frame.set_cursor_position((inner.x + 1 + wide as u16, inner.y));
        }
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        let page = self.page as usize;
        let details = self.config.on("look.details")
            && area.width >= 90
            && !self.lists[page].shown.is_empty();
        let [left, right] = match details {
            true => {
                Layout::horizontal([Constraint::Percentage(58), Constraint::Min(1)]).areas(area)
            }
            false => [area, Rect::default()],
        };
        self.rows = left;
        let height = left.height as usize;
        let list = &mut self.lists[page];
        list.top = list
            .top
            .min(list.at)
            .max((list.at + 1).saturating_sub(height));
        let list = &self.lists[page];
        if list.shown.is_empty() {
            let text = self.empty_text();
            let place = Rect::new(
                left.x + 2,
                left.y + 1,
                left.width.saturating_sub(4),
                left.height.saturating_sub(1),
            );
            frame.render_widget(
                Paragraph::new(text)
                    .style(self.dim())
                    .wrap(Wrap { trim: true }),
                place,
            );
            return;
        }
        let versions = left.width as usize / 3;
        for (row, at) in list.shown.iter().skip(list.top).take(height).enumerate() {
            let package = &list.all[*at];
            let chosen = list.top + row == list.at;
            let marked = self
                .marked
                .iter()
                .any(|other| other.id == package.id && other.source == package.source);
            let place = Rect::new(left.x, left.y + row as u16, left.width, 1);
            let mark = match (marked, package.installed.is_some()) {
                (true, _) => Span::styled(" ● ", Style::new().fg(self.accent)),
                (_, true) if self.page == Page::Search => {
                    Span::styled(" ✓ ", Style::new().fg(Color::Green))
                }
                _ => Span::raw("   "),
            };
            let version = match (&package.installed, self.page) {
                (Some(old), Page::Updates) => format!("{old} → {}", package.version),
                _ => package.version.clone(),
            };
            let version = cut(&version, versions);
            let source = format!("{:8}", package.source);
            let room = (left.width as usize).saturating_sub(3 + 9 + width(&version) + 2);
            let name = cut(&package.name, room);
            let space = " ".repeat(room.saturating_sub(width(&name)) + 1);
            let bold = if chosen {
                Modifier::BOLD
            } else {
                Modifier::empty()
            };
            let line = Line::from(vec![
                mark,
                Span::styled(source, Style::new().fg(tint(package.source))),
                Span::raw(" "),
                Span::styled(name, Style::new().add_modifier(bold)),
                Span::raw(space),
                Span::styled(version, self.dim()),
            ]);
            // Reversed works with dark and light colors of the terminal.
            let style = match chosen && !self.typing {
                true => Style::new().bg(self.accent).fg(Color::Black),
                false => Style::new(),
            };
            match chosen && !self.typing {
                true => {
                    let plain: String = line
                        .spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect();
                    let all = format!(
                        "{plain}{}",
                        " ".repeat((left.width as usize).saturating_sub(width(&plain)))
                    );
                    frame.render_widget(
                        Line::styled(all, style.add_modifier(Modifier::BOLD)),
                        place,
                    );
                }
                false => frame.render_widget(line, place),
            }
        }
        if details {
            self.draw_details(frame, right);
        }
    }

    fn empty_text(&self) -> String {
        let Some(list) = self.list() else {
            return String::new();
        };
        if !list.waiting.is_empty() {
            return format!("{} {}", t("Asking", "Ptám se:"), list.waiting.join(", "));
        }
        let text = match self.page {
            Page::Search if self.texts[0].trim().is_empty() => {
                let names: Vec<&str> = self.sources.iter().map(|source| source.name()).collect();
                return format!(
                    "{}\n\n{} {}\n\n{}",
                    t("Write what you are looking for.", "Napište, co hledáte."),
                    t("Found on this system:", "V tomto systému se našlo:"),
                    names.join(", "),
                    t(
                        "Tab goes to the other pages, F1 shows all keys.",
                        "Tab přejde na další stránky, F1 ukáže klávesy."
                    )
                );
            }
            Page::Search if self.search_at.is_some() => "",
            Page::Search if self.texts[0].trim() != self.searched => {
                t("Enter starts the search.", "Enter spustí hledání.")
            }
            Page::Updates => t("Everything is up to date.", "Všechno je aktuální."),
            _ => t("Nothing found.", "Nic se nenašlo."),
        };
        match list.problems.is_empty() {
            true => text.into(),
            false => list.problems.join("\n"),
        }
    }

    fn draw_details(&mut self, frame: &mut Frame, area: Rect) {
        let Some(package) = self.current().cloned() else {
            return;
        };
        let block = Block::new()
            .borders(ratatui::widgets::Borders::LEFT)
            .border_style(self.dim());
        let mut inner = block.inner(area);
        frame.render_widget(block, area);
        inner.x += 1;
        inner.width = inner.width.saturating_sub(2);
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let mut lines = vec![Line::styled(package.name.clone(), bold.fg(self.accent))];
        if package.id != package.name {
            lines.push(Line::styled(package.id.clone(), self.dim()));
        }
        lines.push(Line::raw(""));
        if !package.about.is_empty() {
            lines.push(Line::raw(package.about.clone()));
            lines.push(Line::raw(""));
        }
        let source = sources::by_id(package.source).map_or("", |source| source.name());
        let from = match package.part.is_empty() {
            true => source.to_string(),
            false => format!("{source} ({})", package.part),
        };
        let mut rows = vec![(t("From", "Zdroj"), from)];
        if !package.version.is_empty() {
            rows.push((t("Version", "Verze"), package.version.clone()));
        }
        if let Some(old) = &package.installed {
            rows.push((t("Installed", "Nainstalováno"), old.clone()));
        }
        if package.votes > 0 {
            rows.push((t("Votes", "Hlasů"), package.votes.to_string()));
        }
        for (name, value) in rows {
            lines.push(Line::from(vec![
                Span::styled(format!("{name}  "), self.dim()),
                Span::raw(value),
            ]));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            t("i  shows everything about it", "i  ukáže vše o balíčku"),
            self.dim(),
        ));
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }

    fn draw_sources(&mut self, frame: &mut Frame, area: Rect) {
        self.rows = area;
        let mut row = 0;
        let mut line = |frame: &mut Frame, line: Line, chosen: bool| {
            if row < area.height {
                let style = match chosen {
                    true => Style::new()
                        .bg(self.accent)
                        .fg(Color::Black)
                        .add_modifier(Modifier::BOLD),
                    false => Style::new(),
                };
                let place = Rect::new(area.x, area.y + row, area.width, 1);
                frame.render_widget(Paragraph::new(line).style(style), place);
            }
            row += 1;
        };
        let all = here();
        for (index, source) in all.iter().enumerate() {
            let (mark, note) = match self.config.on(&format!("sources.{}", source.id())) {
                true => (" ● ", t("used", "používá se")),
                false => (" ○ ", t("switched off", "vypnuto")),
            };
            line(
                frame,
                Line::raw(format!("{mark}{:12}{note}", source.name())),
                index == self.source_at,
            );
        }
        line(frame, Line::raw(""), false);
        line(
            frame,
            Line::styled(t(" Can be added here", " Dá se sem přidat"), self.dim()),
            false,
        );
        for (index, extra) in extras::all().iter().enumerate() {
            let mark = if extra.there { " ✓ " } else { " + " };
            let chosen = all.len() + index == self.source_at;
            line(
                frame,
                Line::raw(format!("{mark}{:12}{}", extra.id, extra.about)),
                chosen,
            );
        }
        let others = sources::all().into_iter().filter(|source| !source.found());
        let others: Vec<&str> = others.map(|source| source.name()).collect();
        line(frame, Line::raw(""), false);
        let text = format!(
            " {} {}",
            t("Known, but not here:", "Zná také:"),
            others.join(", ")
        );
        line(frame, Line::styled(text, self.dim()), false);
    }

    fn draw_bottom(&self, frame: &mut Frame, area: Rect) {
        let mut parts: Vec<String> = Vec::new();
        if let Some(list) = self.list() {
            if !list.waiting.is_empty() && !list.shown.is_empty() {
                parts.push(format!(
                    "{} {}",
                    t("Asking", "Ptám se:"),
                    list.waiting.join(", ")
                ));
            } else if let Some(problem) = list.problems.first() {
                parts.push(format!("! {problem}"));
            } else if !list.shown.is_empty() {
                parts.push(format!("{} / {}", list.at + 1, list.shown.len()));
            }
        }
        if !self.marked.is_empty() {
            parts.push(format!(
                "{}: {}",
                t("marked", "označeno"),
                self.marked.len()
            ));
        }
        let keys = match self.page {
            _ if self.typing => t(
                "↓ list   Tab page   Esc clear",
                "↓ seznam   Tab stránka   Esc smazat",
            ),
            Page::Search => t(
                "Enter install   Space mark   i info   / search   ? keys",
                "Enter instalovat   mezerník označit   i info   / hledat   ? klávesy",
            ),
            Page::Installed => t(
                "Enter remove   Space mark   i info   ? keys",
                "Enter odstranit   mezerník označit   i info   ? klávesy",
            ),
            Page::Updates => t(
                "u update everything   Enter only this   ? keys",
                "u aktualizovat vše   Enter jen tento   ? klávesy",
            ),
            Page::Sources => t(
                "Enter on, off or add   ? keys",
                "Enter zapnout, vypnout, přidat   ? klávesy",
            ),
        };
        let left = cut(&format!(" {}", parts.join("   ")), area.width as usize);
        let room = (area.width as usize).saturating_sub(width(&left) + width(keys) + 1);
        let mut line = vec![Span::raw(left)];
        if room > 0 {
            line.push(Span::raw(" ".repeat(room)));
            line.push(Span::styled(keys, self.dim()));
        }
        frame.render_widget(Line::from(line), area);
    }

    fn draw_dialog(&mut self, frame: &mut Frame, area: Rect) {
        let info = self
            .current()
            .and_then(|package| self.known.get(&(package.source, package.id.clone())));
        let info = info.cloned().unwrap_or_default();
        let accent = self.accent;
        let dim = self.dim();
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let (title, text, keys, scroll) = match dialog {
            Dialog::Confirm {
                title,
                steps,
                scroll,
            } => {
                let commands: Vec<String> = steps
                    .iter()
                    .map(|step| format!("→ {}", step.text()))
                    .collect();
                let text = format!(
                    "{}\n\n{}",
                    t("This will run:", "Tohle se spustí:"),
                    commands.join("\n")
                );
                (
                    title,
                    text,
                    t("Enter run   Esc cancel", "Enter spustit   Esc zrušit"),
                    scroll,
                )
            }
            Dialog::Text {
                title,
                text,
                scroll,
            } => {
                // An empty one shows what is known about the package.
                let text = if text.is_empty() { info } else { text.clone() };
                (
                    title,
                    text,
                    t("↑ ↓ scroll   Esc close", "↑ ↓ posun   Esc zavřít"),
                    scroll,
                )
            }
        };
        let wide = area.width.saturating_sub(4).min(100);
        let inside = wide.saturating_sub(4).max(1);
        let paragraph = Paragraph::new(text.trim_end().to_string()).wrap(Wrap { trim: false });
        let lines: usize = text
            .trim_end()
            .lines()
            .map(|line| width(line).div_ceil(inside as usize).max(1) + width(line) / 60)
            .sum();
        let high = (lines as u16)
            .saturating_add(4)
            .min(area.height.saturating_sub(2))
            .max(5);
        let place = Rect::new(
            area.x + (area.width - wide) / 2,
            area.y + (area.height.saturating_sub(high)) / 2,
            wide,
            high,
        );
        *scroll = (*scroll).min((lines as u16 + 4).saturating_sub(high));
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(accent))
            .title(Line::styled(
                format!(" {title} "),
                Style::new().add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::styled(format!(" {keys} "), dim).right_aligned());
        let mut inner = block.inner(place);
        inner.x += 1;
        inner.width = inner.width.saturating_sub(2);
        inner.y += 1;
        inner.height = inner.height.saturating_sub(1);
        frame.render_widget(Clear, place);
        frame.render_widget(block, place);
        frame.render_widget(paragraph.scroll((*scroll, 0)), inner);
    }
}

/// The package managers of this system.
fn here() -> Vec<&'static dyn Source> {
    sources::all()
        .into_iter()
        .filter(|source| source.found())
        .collect()
}

/// Every source has its own color, so that one sees it before reading.
fn tint(source: &str) -> Color {
    match source {
        "pacman" | "apt" | "dnf" | "zypper" | "apk" | "xbps" | "portage" => Color::Cyan,
        "aur" => Color::Yellow,
        "flatpak" => Color::Blue,
        "snap" => Color::Red,
        "brew" => Color::Magenta,
        _ => Color::Green,
    }
}

fn width(text: &str) -> usize {
    text.chars().map(|char| char.width().unwrap_or(0)).sum()
}

fn cut(text: &str, room: usize) -> String {
    if width(text) <= room {
        return text.into();
    }
    let mut short = String::new();
    for char in text.chars() {
        if width(&short) + char.width().unwrap_or(0) + 1 > room {
            break;
        }
        short.push(char);
    }
    short + "…"
}

/// Runs the commands where they can ask questions, and waits at the end so
/// that one can read what they said.
fn in_terminal(steps: &[Step]) {
    // Ctrl+C stops the other program, and we only take note of it.
    let stopped = Arc::new(AtomicBool::new(false));
    let signal = signal_hook::flag::register(signal_hook::consts::SIGINT, stopped);
    let mut fine = true;
    for step in steps {
        println!("\x1b[36;1m→\x1b[0m \x1b[1m{}\x1b[0m", step.text());
        if let Err(err) = step.run() {
            println!(
                "\n\x1b[31;1m{}\x1b[0m {err:#}",
                t("It didn't work:", "Nepovedlo se:")
            );
            fine = false;
            break;
        }
        println!();
    }
    if fine {
        println!("\x1b[32;1m{}\x1b[0m", t("Done.", "Hotovo."));
    }
    print!("{} ", t("Enter goes back.", "Enter se vrátí zpět."));
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().read_line(&mut String::new());
    if let Ok(signal) = signal {
        signal_hook::low_level::unregister(signal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_fit() {
        assert_eq!(cut("žluťoučký", 5), "žluť…");
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(color("#ff8000"), Some(Color::Rgb(255, 128, 0)));
        assert_eq!(color("#fff"), None);
    }
}
