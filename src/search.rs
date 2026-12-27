// SPDX-License-Identifier: GPL-3.0-only

//! Asks all sources at the same time and puts the best answers first.

use std::{sync::mpsc::Sender, thread};

use anyhow::Result;

use crate::sources::{Package, Source};

/// What one source answered.
pub struct Answer {
    pub source: &'static dyn Source,
    /// Which question it belongs to, as older ones may still be answered.
    pub question: usize,
    pub packages: Result<Vec<Package>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    Search(String),
    Installed,
    Updates,
}

/// Every source answers on its own, so a slow one doesn't hold up the others.
pub fn ask(
    sources: &[&'static dyn Source],
    question: &Question,
    number: usize,
    sender: &Sender<Answer>,
) {
    for source in sources.iter().copied() {
        let (question, sender) = (question.clone(), sender.clone());
        thread::spawn(move || {
            let packages = match &question {
                Question::Search(text) => source.search(text),
                Question::Installed => source.installed(),
                Question::Updates => source.updates(),
            };
            let _ = sender.send(Answer {
                source,
                question: number,
                packages,
            });
        });
    }
}

/// All answers, and what went wrong.
pub fn ask_and_wait(
    sources: &[&'static dyn Source],
    question: &Question,
) -> (Vec<Package>, Vec<String>) {
    let (sender, answers) = std::sync::mpsc::channel();
    ask(sources, question, 0, &sender);
    drop(sender);
    let (mut all, mut problems) = (Vec::new(), Vec::new());
    for answer in answers {
        match answer.packages {
            Ok(packages) => all.extend(packages),
            Err(err) => problems.push(format!("{}: {err:#}", answer.source.name())),
        }
    }
    match question {
        Question::Search(text) => sort(&mut all, text),
        _ => all.sort_by(|a, b| {
            (a.name.to_lowercase(), a.source).cmp(&(b.name.to_lowercase(), b.source))
        }),
    }
    (all, problems)
}

/// The last part of a name, such as "vim" in "app-editors/vim" or "Firefox" in
/// "org.mozilla.Firefox".
fn short(package: &Package) -> String {
    let last = match package.source {
        "flatpak" => package.id.rsplit('.').next(),
        _ => package.id.rsplit('/').next(),
    };
    last.unwrap_or(&package.id).to_lowercase()
}

pub fn is_exact(package: &Package, text: &str) -> bool {
    let text = text.trim().to_lowercase();
    package.id.to_lowercase() == text
        || package.name.to_lowercase() == text
        || short(package) == text
}

/// Smaller is better.
fn rank(package: &Package, text: &str) -> u32 {
    let (name, id) = (package.name.to_lowercase(), package.id.to_lowercase());
    let start = |name: &str| name.starts_with(text);
    let word = |name: &str| {
        let mut words = name.split(|char: char| !char.is_alphanumeric());
        words.any(|word| word == text)
    };
    if is_exact(package, text) {
        0
    } else if start(&name) || start(&short(package)) {
        1
    } else if word(&name) || word(&id) {
        2
    } else if name.contains(text) || id.contains(text) {
        3
    } else {
        4
    }
}

pub fn sort(packages: &mut [Package], text: &str) {
    let text = text.trim().to_lowercase();
    packages.sort_by_cached_key(|package| {
        // Popular ones first, but only where the source knows that.
        let votes = u32::MAX - package.votes;
        let order = crate::sources::all()
            .iter()
            .position(|source| source.id() == package.source);
        let rank = rank(package, &text);
        let there = package.installed.is_none();
        (
            rank,
            there,
            order,
            votes,
            package.name.chars().count(),
            package.name.clone(),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(id: &str, source: &'static str) -> Package {
        Package {
            id: id.into(),
            name: id.into(),
            source,
            ..Default::default()
        }
    }

    #[test]
    fn the_best_is_first() {
        let mut all = vec![
            package("libfirefox", "pacman"),
            package("other", "pacman"),
            package("firefox-i18n", "pacman"),
            package("org.mozilla.firefox", "flatpak"),
            package("my-firefox", "aur"),
            package("firefox", "pacman"),
        ];
        sort(&mut all, "Firefox ");
        let names: Vec<&str> = all.iter().map(|package| package.id.as_str()).collect();
        let wanted = [
            "firefox",
            "org.mozilla.firefox",
            "firefox-i18n",
            "my-firefox",
            "libfirefox",
            "other",
        ];
        assert_eq!(names, wanted);
    }
}
