// SPDX-License-Identifier: GPL-3.0-only

//! Allpack: one package manager for every Linux. It finds the package managers
//! that are there, asks all of them, and lets them do the work.

mod config;
mod extras;
mod run;
mod search;
mod sources;
mod tui;

use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Result, bail};
use config::{Config, t};
use run::Step;
use search::Question;
use sources::{Do, Package, Source};
use unicode_width::UnicodeWidthStr;

const HELP: &str = "\
Allpack: one package manager for every Linux

  allpack                      the program with a list and search
  allpack WORDS                search, and choose what to install
  allpack search WORDS         only search
  allpack install PACKAGE...   install, also as source/package
  allpack remove PACKAGE...    remove
  allpack update [PACKAGE...]  update everything, or only these
  allpack updates              what can be updated
  allpack list [WORD]          what is installed
  allpack info PACKAGE         everything about a package
  allpack clean                remove what nothing needs anymore
  allpack sources              which package managers were found
  allpack add NAME             add paru, yay, flatpak or snap

  -y, --yes          don't ask
  -n, --dry-run      only show the commands
  -s, --source NAME  use only this source
  -h, --help         this text
  -V, --version      the version

Short: s, i, r, u, l. Settings: ";

struct Args {
    words: Vec<String>,
    yes: bool,
    dry: bool,
    source: Option<String>,
}

fn main() {
    // "allpack list | head" closes the pipe early, which is fine.
    std::panic::set_hook(Box::new(|info| {
        let text = info.to_string();
        if !text.contains("Broken pipe") {
            eprintln!("{text}");
        }
        std::process::exit(if text.contains("Broken pipe") { 0 } else { 101 });
    }));
    let config = Config::read();
    let _ = sources::WANTED.set(config.text("install.helper").to_string());
    if let Err(err) = start(config) {
        eprintln!("{} {err:#}", paint("31;1", t("Error:", "Chyba:")));
        std::process::exit(1);
    }
}

fn start(config: Config) -> Result<()> {
    let mut args = Args {
        words: Vec::new(),
        yes: false,
        dry: false,
        source: None,
    };
    let mut given = std::env::args().skip(1);
    while let Some(arg) = given.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}{}", config::path().display());
                return Ok(());
            }
            "-V" | "--version" => {
                println!("allpack {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-y" | "--yes" => args.yes = true,
            "-n" | "--dry-run" => args.dry = true,
            "-s" | "--source" => args.source = given.next(),
            _ if arg.starts_with('-') => bail!("{} {arg}", t("Unknown option:", "Neznámá volba:")),
            _ => args.words.push(arg),
        }
    }
    let mut found: Vec<&'static dyn Source> = sources::all()
        .into_iter()
        .filter(|source| source.found())
        .collect();
    let there = found.len();
    found.retain(|source| config.on(&format!("sources.{}", source.id())));
    if let Some(name) = &args.source {
        found.retain(|source| source.id() == name.as_str());
        if found.is_empty() {
            bail!("{} {name}", t("There is no source", "Není tu zdroj"));
        }
    }
    if found.is_empty() {
        bail!(
            "{}",
            match there {
                0 => t(
                    "No known package manager was found.",
                    "Nenašel se žádný známý správce balíčků."
                ),
                _ => t(
                    "All sources are switched off in the settings.",
                    "Všechny zdroje jsou v nastavení vypnuté."
                ),
            }
        );
    }
    let Some(command) = args.words.first().cloned() else {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            bail!(
                "{}",
                t(
                    "This needs a terminal. See allpack --help",
                    "Potřebuje terminál. Viz allpack --help"
                )
            );
        }
        return tui::run(config, found);
    };
    let rest = &args.words[1..];
    let needs = |what: &str| -> Result<()> {
        if rest.is_empty() {
            bail!("allpack {command} {what}");
        }
        Ok(())
    };
    match command.as_str() {
        "search" | "s" => {
            needs("WORDS")?;
            let (all, problems) = search::ask_and_wait(&found, &Question::Search(rest.join(" ")));
            show(&all, false);
            complain(&problems);
            if all.is_empty() {
                bail!("{}", t("Nothing found.", "Nic se nenašlo."));
            }
        }
        "install" | "i" => {
            needs("PACKAGE...")?;
            change(&args, &found, Do::Install, rest)?;
        }
        "remove" | "uninstall" | "r" => {
            needs("PACKAGE...")?;
            change(&args, &found, Do::Remove, rest)?;
        }
        "update" | "upgrade" | "u" if !rest.is_empty() => change(&args, &found, Do::Update, rest)?,
        "update" | "upgrade" | "u" => {
            let mut steps: Vec<Step> = found
                .iter()
                .flat_map(|source| {
                    usable(*source)
                        .then(|| source.update_all(args.yes))
                        .unwrap_or_default()
                })
                .collect();
            if config.get_on("update.clean") {
                steps.extend(found.iter().flat_map(|source| source.clean(args.yes)));
            }
            each(&steps, args.dry)?;
        }
        "updates" => {
            let (all, problems) = search::ask_and_wait(&found, &Question::Updates);
            show(&all, true);
            complain(&problems);
            if all.is_empty() && problems.is_empty() {
                println!("{}", t("Everything is up to date.", "Všechno je aktuální."));
            }
        }
        "list" | "l" => {
            let (mut all, problems) = search::ask_and_wait(&found, &Question::Installed);
            let words: Vec<String> = rest.iter().map(|word| word.to_lowercase()).collect();
            all.retain(|package| {
                let name = format!("{} {}", package.name, package.id).to_lowercase();
                words.iter().all(|word| name.contains(word))
            });
            let mut out = io::stdout().lock();
            for package in &all {
                writeln!(
                    out,
                    "{}/{} {}",
                    paint("36", package.source),
                    paint("1", &package.id),
                    package.version
                )?;
            }
            complain(&problems);
        }
        "info" => {
            needs("PACKAGE")?;
            for name in rest {
                let package = pick(&found, name, Do::Install, true)?;
                let Some(source) = sources::by_id(package.source) else {
                    continue;
                };
                let (program, words) = source.info(&package);
                let words: Vec<&str> = words.iter().map(String::as_str).collect();
                println!("{}", run::ask(program, &words)?.text.trim_end());
            }
        }
        "clean" => {
            let steps: Vec<Step> = found
                .iter()
                .flat_map(|source| source.clean(args.yes))
                .collect();
            if steps.is_empty() {
                println!("{}", t("There is nothing to clean.", "Není co uklízet."));
            }
            each(&steps, args.dry)?;
        }
        "sources" => {
            for source in sources::all() {
                let there = source.found();
                let mark = if there {
                    paint("32", "✓")
                } else {
                    paint("90", "–")
                };
                let off = there && !config.on(&format!("sources.{}", source.id()));
                let note = if off {
                    t(" (switched off)", " (vypnuto)")
                } else {
                    ""
                };
                println!("{mark} {}{note}", source.name());
            }
            println!(
                "\n{}",
                t(
                    "Can be added with \"allpack add\":",
                    "Dá se přidat pomocí „allpack add“:"
                )
            );
            for extra in extras::all() {
                let mark = if extra.there {
                    paint("32", "✓")
                } else {
                    paint("90", "–")
                };
                println!("{mark} {:8} {}", extra.id, extra.about);
            }
        }
        "add" => {
            needs("paru | yay | flatpak | snap")?;
            for name in rest {
                let extras = extras::all();
                let Some(extra) = extras.iter().find(|extra| extra.id == name) else {
                    let names: Vec<&str> = extras.iter().map(|extra| extra.id).collect();
                    bail!(
                        "{} {}",
                        t("Here you can add:", "Tady se dá přidat:"),
                        names.join(", ")
                    );
                };
                if extra.there {
                    println!("{name}: {}", t("already installed", "už je nainstalovaný"));
                    continue;
                }
                let steps = extras::steps(extra.id, args.yes);
                if args.dry || args.yes || agree(&steps)? {
                    each(&steps, args.dry)?;
                }
            }
        }
        _ => {
            // Just words: search and choose.
            let (mut all, problems) =
                search::ask_and_wait(&found, &Question::Search(args.words.join(" ")));
            complain(&problems);
            if all.is_empty() {
                bail!("{} allpack --help", t("Nothing found.", "Nic se nenašlo."));
            }
            all.truncate(30);
            if !io::stdin().is_terminal() {
                show(&all, false);
                return Ok(());
            }
            numbers(&all);
            let packages = choose(
                &all,
                t(
                    "Install which? (1 2 3, Enter for none)",
                    "Co nainstalovat? (1 2 3, Enter nic)",
                ),
            )?;
            each(&steps(Do::Install, &packages, args.yes), args.dry)?;
        }
    }
    Ok(())
}

impl Config {
    /// Off until somebody switches it on.
    fn get_on(&self, key: &str) -> bool {
        self.has(key) && self.on(key)
    }
}

/// The AUR can be searched without a helper, but not used.
fn usable(source: &dyn Source) -> bool {
    source.id() != "aur" || sources::helper().is_some()
}

fn change(args: &Args, found: &[&'static dyn Source], what: Do, names: &[String]) -> Result<()> {
    let mut packages = Vec::new();
    for name in names {
        packages.push(pick(found, name, what, args.yes || args.dry)?);
    }
    if what == Do::Install
        && packages.iter().any(|package| package.source == "aur")
        && sources::helper().is_none()
    {
        bail!(
            "{}",
            t(
                "Packages from the AUR need a helper: allpack add paru",
                "Balíčky z AUR potřebují pomocníka: allpack add paru"
            )
        );
    }
    each(&steps(what, &packages, args.yes), args.dry)
}

/// The commands for packages from several sources.
pub fn steps(what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    for source in sources::all() {
        let ours: Vec<Package> = packages
            .iter()
            .filter(|package| package.source == source.id())
            .cloned()
            .collect();
        if !ours.is_empty() {
            steps.extend(source.change(what, &ours, yes));
        }
    }
    steps
}

/// Finds the package that somebody means, and asks if there are more.
fn pick(found: &[&'static dyn Source], name: &str, what: Do, quietly: bool) -> Result<Package> {
    let prefix = name
        .split_once('/')
        .and_then(|(id, rest)| Some((sources::by_id(id)?, rest)));
    let (from, name) = match prefix {
        Some((source, rest)) => {
            if !source.found() {
                bail!(
                    "{} {}",
                    t("This is not installed:", "Tohle není nainstalované:"),
                    source.name()
                );
            }
            (vec![source], rest)
        }
        None => (found.to_vec(), name),
    };
    if !sources::is_name(name) {
        bail!(
            "{} {name}",
            t("This is no name of a package:", "Tohle není název balíčku:")
        );
    }
    let question = match what {
        Do::Install => Question::Search(name.into()),
        _ => Question::Installed,
    };
    let (all, problems) = search::ask_and_wait(&from, &question);
    complain(&problems);
    let mut exact: Vec<Package> = all
        .iter()
        .filter(|package| package.id == name)
        .cloned()
        .collect();
    if exact.is_empty() || what == Do::Install {
        exact = all
            .iter()
            .filter(|package| search::is_exact(package, name))
            .cloned()
            .collect();
    }
    match exact.len() {
        0 => {
            search_help(&all, name);
            bail!("{} {name}", t("There is no package", "Není tu balíček"));
        }
        1 => Ok(exact.remove(0)),
        _ if quietly || !io::stdin().is_terminal() => {
            // The very same name before a similar one.
            exact.sort_by_key(|package| package.id != name);
            Ok(exact.remove(0))
        }
        _ => {
            numbers(&exact);
            let chosen = choose(&exact, t("Which one?", "Který?"))?;
            match chosen.into_iter().next() {
                Some(package) => Ok(package),
                None => bail!("{}", t("Nothing was chosen.", "Nic nebylo vybráno.")),
            }
        }
    }
}

/// Similar names, if there is nothing with this one.
fn search_help(all: &[Package], name: &str) {
    let name = name.to_lowercase();
    let similar = all
        .iter()
        .filter(|package| package.id.to_lowercase().contains(&name))
        .take(5);
    let similar: Vec<String> = similar
        .map(|package| format!("{}/{}", package.source, package.id))
        .collect();
    if !similar.is_empty() {
        eprintln!("{} {}", t("Similar:", "Podobné:"), similar.join(", "));
    }
}

/// Runs commands one after another, and shows each of them.
fn each(steps: &[Step], dry: bool) -> Result<()> {
    for step in steps {
        println!("{} {}", paint("36;1", "→"), paint("1", &step.text()));
        if !dry {
            step.run()?;
        }
    }
    Ok(())
}

fn agree(steps: &[Step]) -> Result<bool> {
    println!("{}", t("This will run:", "Tohle se spustí:"));
    for step in steps {
        println!("  {}", step.text());
    }
    let answer = line(t("Continue? [Y/n]", "Pokračovat? [A/n]"))?;
    Ok(!answer.to_lowercase().starts_with('n'))
}

fn line(question: &str) -> Result<String> {
    print!("{} ", paint("1", question));
    io::stdout().flush()?;
    let mut answer = String::new();
    if io::stdin().lock().read_line(&mut answer)? == 0 {
        bail!("{}", t("Nobody answered.", "Nikdo neodpověděl."));
    }
    Ok(answer.trim().to_string())
}

fn choose(all: &[Package], question: &str) -> Result<Vec<Package>> {
    let answer = line(question)?;
    let mut chosen = Vec::new();
    for word in answer.split([' ', ',']).filter(|word| !word.is_empty()) {
        let number = word
            .parse::<usize>()
            .ok()
            .filter(|number| (1..=all.len()).contains(number));
        let Some(number) = number else {
            bail!("{} {word}", t("There is no number", "Není tu číslo"));
        };
        chosen.push(all[number - 1].clone());
    }
    Ok(chosen)
}

fn numbers(all: &[Package]) {
    // The best one is the lowest, right above the question.
    for (index, package) in all.iter().enumerate().rev() {
        println!(
            "{} {}",
            paint("35", &format!("{:>2}", index + 1)),
            describe(package)
        );
        about(package);
    }
}

fn describe(package: &Package) -> String {
    let mut text = format!(
        "{}/{} {}",
        paint("36", package.source),
        paint("1", &package.id),
        paint("32", &package.version)
    );
    if let Some(old) = &package.installed {
        let note = match *old == package.version || package.version.is_empty() {
            true => t("installed", "nainstalováno").to_string(),
            false => format!("{} {old}", t("installed", "nainstalováno")),
        };
        text += &paint("33", &format!(" [{note}]"));
    }
    text
}

fn about(package: &Package) {
    if !package.about.is_empty() {
        println!("     {}", package.about);
    }
}

fn show(all: &[Package], updates: bool) {
    if updates {
        let wide = all
            .iter()
            .map(|package| package.id.width())
            .max()
            .unwrap_or(0);
        for package in all {
            let space = " ".repeat(wide - package.id.width());
            let old = package.installed.as_deref().unwrap_or("");
            let source = paint("36", &format!("{:8}", package.source));
            println!(
                "{source} {}{space}  {old} → {}",
                paint("1", &package.id),
                paint("32", &package.version)
            );
        }
        return;
    }
    // In a terminal the best one is the lowest, where one looks first.
    let mut all: Vec<&Package> = all.iter().collect();
    if io::stdout().is_terminal() {
        all.reverse();
    }
    for package in all {
        println!("{}", describe(package));
        about(package);
    }
}

fn complain(problems: &[String]) {
    for problem in problems {
        eprintln!("{} {problem}", paint("33", "!"));
    }
}

/// Colors only for people, not for files and other programs.
fn paint(color: &str, text: &str) -> String {
    let plain = !io::stdout().is_terminal()
        || std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    if plain {
        text.into()
    } else {
        format!("\x1b[{color}m{text}\x1b[0m")
    }
}
