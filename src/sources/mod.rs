// SPDX-License-Identifier: GPL-3.0-only

//! All package managers that Allpack can use. Each one is a `Source`: it can
//! search, list, and say which commands change something. To add one, implement
//! `Source` and put it into `all`.

mod arch;
mod debian;
mod others;
mod redhat;
mod universal;

use anyhow::Result;

pub use arch::{WANTED, helper};

use crate::run::Step;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    /// What the package manager calls it.
    pub id: String,
    /// For people. Mostly the same.
    pub name: String,
    /// The newest one that can be installed.
    pub version: String,
    /// The one that is there now.
    pub installed: Option<String>,
    pub about: String,
    /// Which source it is from.
    pub source: &'static str,
    /// The part of the source, such as "extra".
    pub part: String,
    /// How many people like it, if the source knows.
    pub votes: u32,
    /// Something this source needs to know for installing.
    pub special: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Install,
    Remove,
    /// Only these packages.
    Update,
}

pub trait Source: Sync {
    /// Also the name in the settings, and in front of a package: "snap/firefox".
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn found(&self) -> bool;
    /// Belongs to the distribution. The others work everywhere.
    fn native(&self) -> bool {
        true
    }
    /// Without colons or spaces at the ends, and never empty.
    fn search(&self, text: &str) -> Result<Vec<Package>>;
    fn installed(&self) -> Result<Vec<Package>>;
    fn updates(&self) -> Result<Vec<Package>>;
    /// The program and arguments that show everything about a package.
    fn info(&self, package: &Package) -> (&'static str, Vec<String>);
    /// `yes` means without any question.
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step>;
    fn update_all(&self, yes: bool) -> Vec<Step>;
    /// Removes what nothing needs anymore.
    fn clean(&self, _yes: bool) -> Vec<Step> {
        Vec::new()
    }
}

pub fn all() -> [&'static dyn Source; 12] {
    [
        &arch::Pacman,
        &debian::Apt,
        &redhat::Dnf,
        &redhat::Zypper,
        &others::Apk,
        &others::Xbps,
        &others::Portage,
        &arch::Aur,
        &universal::Flatpak,
        &universal::Snap,
        &universal::Brew,
        &universal::Nix,
    ]
}

pub fn by_id(id: &str) -> Option<&'static dyn Source> {
    all().into_iter().find(|source| source.id() == id)
}

/// Names go to other programs, so they may not look like an option or worse.
pub fn is_name(text: &str) -> bool {
    let fine = |char: char| char.is_ascii_alphanumeric() || "@._+:/~-".contains(char);
    text.chars().all(fine)
        && text.starts_with(|char: char| char.is_ascii_alphanumeric() || char == '@')
}

fn ids(packages: &[Package]) -> Vec<String> {
    let ids = packages.iter().map(|package| package.id.clone());
    ids.filter(|id| is_name(id)).collect()
}

/// Keeps those that have all words somewhere in their name or text.
fn only_with(all: &mut Vec<Package>, text: &str) {
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    all.retain(|package| {
        let text = format!("{} {}", package.id, package.about).to_lowercase();
        words.iter().all(|word| text.contains(word))
    });
}

/// Splits "name-1.2-r3" where the version starts: `parts` dashes from the end.
fn split_version(text: &str, parts: usize) -> Option<(&str, &str)> {
    let (at, _) = text.rmatch_indices('-').nth(parts - 1)?;
    Some((&text[..at], &text[at + 1..]))
}

/// "name old -> new", as pacman, yay and others write it.
fn arrows(text: &str, source: &'static str) -> Vec<Package> {
    let lines = text.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let (name, old, arrow, new) = (words.next()?, words.next()?, words.next()?, words.next()?);
        (arrow == "->").then(|| Package {
            id: name.into(),
            name: name.into(),
            version: new.into(),
            installed: Some(old.into()),
            source,
            ..Default::default()
        })
    });
    lines.collect()
}

/// Lines with "id", "version" and "about" between tabs.
fn tabs(text: &str, source: &'static str, installed: bool) -> Vec<Package> {
    let lines = text.lines().filter_map(|line| {
        let mut parts = line.split('\t').map(str::trim);
        let id = parts.next().filter(|id| !id.is_empty())?;
        let version = parts.next().unwrap_or("").to_string();
        Some(Package {
            id: id.into(),
            name: id.into(),
            installed: installed.then(|| version.clone()),
            version,
            about: parts.next().unwrap_or("").into(),
            source,
            ..Default::default()
        })
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(
            is_name("gtk+3.0") && is_name("org.x.Y") && is_name("cat/name") && is_name("@group")
        );
        for bad in ["", "-y", "--root=x", "a b", "a;rm", "$(x)", "a\nb", "/etc"] {
            assert!(!is_name(bad), "{bad}");
        }
    }

    #[test]
    fn versions() {
        assert_eq!(split_version("py3-x-1.2-r3", 2), Some(("py3-x", "1.2-r3")));
        assert_eq!(split_version("a-b-1.0_1", 1), Some(("a-b", "1.0_1")));
        assert_eq!(split_version("nothing", 1), None);
    }

    #[test]
    fn every_source_says_what_it_does() {
        let package = Package {
            id: "x".into(),
            ..Default::default()
        };
        let bad = Package {
            id: "--bad".into(),
            ..Default::default()
        };
        for source in all() {
            assert_eq!(
                by_id(source.id()).map(|found| found.name()),
                Some(source.name())
            );
            for what in [Do::Install, Do::Remove, Do::Update] {
                let steps = source.change(what, &[package.clone(), bad.clone()], false);
                assert!(!steps.is_empty(), "{}", source.id());
                let args = steps.iter().flat_map(|step| &step.args);
                assert!(!args.clone().any(|arg| arg == "--bad"), "{}", source.id());
            }
            assert!(!source.update_all(true).is_empty());
        }
    }
}
