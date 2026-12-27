// SPDX-License-Identifier: GPL-3.0-only

//! Arch Linux and everything made from it: pacman, and the AUR, where users
//! share recipes for more packages. Building those needs a helper: paru or yay.

use std::{env, path::PathBuf, sync::OnceLock};

use anyhow::{Context, Result};
use serde_json::Value;

use super::{Do, Package, Source, arrows, ids};
use crate::run::{Step, ask, has};

/// Which one the settings want, if both are there.
pub static WANTED: OnceLock<String> = OnceLock::new();

/// The program that builds packages from the AUR.
pub fn helper() -> Option<&'static str> {
    let mut all = ["paru", "yay"];
    if WANTED.get().is_some_and(|name| name == "yay") {
        all.reverse();
    }
    all.into_iter().find(|name| has(name))
}

pub struct Pacman;

impl Source for Pacman {
    fn id(&self) -> &'static str {
        "pacman"
    }
    fn name(&self) -> &'static str {
        "pacman"
    }
    fn found(&self) -> bool {
        // Other systems have a game with this name.
        has("pacman") && std::path::Path::new("/etc/pacman.conf").exists()
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        // Every word has to be in it.
        let mut args = vec!["-Ss", "--color", "never", "--"];
        args.extend(text.split_whitespace());
        Ok(found(&ask("pacman", &args)?.text))
    }
    fn installed(&self) -> Result<Vec<Package>> {
        Ok(listed(&ask("pacman", &["-Qn"])?.text, "pacman"))
    }
    fn updates(&self) -> Result<Vec<Package>> {
        // The list of pacman itself is only as new as the last update.
        let said = match fresh_lists() {
            Some(lists) => ask("pacman", &["-Qu", "--dbpath", &lists.to_string_lossy()])?,
            None => ask("pacman", &["-Qu"])?,
        };
        Ok(arrows(&said.text, "pacman"))
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let what = if package.installed.is_some() {
            "-Qi"
        } else {
            "-Si"
        };
        ("pacman", vec![what.into(), package.id.clone()])
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let step = match what {
            Do::Install => Step::new(true, "pacman", &["-S", "--needed"]),
            Do::Remove => Step::new(true, "pacman", &["-Rs"]),
            // Arch doesn't support updating only some packages.
            Do::Update => return self.update_all(yes),
        };
        vec![quiet(step, yes).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        vec![quiet(Step::new(true, "pacman", &["-Syu"]), yes)]
    }
    fn clean(&self, yes: bool) -> Vec<Step> {
        let unused = ask("pacman", &["-Qdtq"])
            .map(|said| said.text)
            .unwrap_or_default();
        let unused: Vec<String> = unused.split_whitespace().map(Into::into).collect();
        match unused.is_empty() {
            true => Vec::new(),
            false => vec![quiet(Step::new(true, "pacman", &["-Rns"]), yes).and(unused)],
        }
    }
}

/// A copy of the lists that can be renewed without root. Renewing the real
/// ones without updating the system would break the next installation.
fn fresh_lists() -> Option<PathBuf> {
    let home = || Some(PathBuf::from(env::var_os("HOME")?).join(".cache"));
    let folder = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(home)?;
    let folder = folder.join("allpack/pacman");
    std::fs::create_dir_all(folder.join("sync")).ok()?;
    if !folder.join("local").exists() {
        std::os::unix::fs::symlink("/var/lib/pacman/local", folder.join("local")).ok()?;
    }
    // A lock that is left over from a program that was stopped.
    let lock = folder.join("db.lck");
    let old = |about: std::fs::Metadata| about.modified().ok()?.elapsed().ok();
    if lock
        .metadata()
        .ok()
        .and_then(old)
        .is_some_and(|age| age.as_secs() > 120)
    {
        let _ = std::fs::remove_file(&lock);
    }
    let path = folder.to_string_lossy().into_owned();
    let args = [
        "--",
        "pacman",
        "-Sy",
        "--disable-sandbox",
        "--dbpath",
        &path,
        "--logfile",
        "/dev/null",
    ];
    let done = ask("fakeroot", &args).ok()?;
    (done.code == 0).then_some(folder)
}

fn quiet(step: Step, yes: bool) -> Step {
    step.and(yes.then(|| "--noconfirm".to_string()))
}

/// "extra/firefox 1.0-1 (group) [installed: 0.9-1]" and a line about it.
fn found(text: &str) -> Vec<Package> {
    let mut all: Vec<Package> = Vec::new();
    for line in text.lines() {
        if line.starts_with(' ') {
            if let Some(last) = all.last_mut() {
                last.about = line.trim().into();
            }
            continue;
        }
        let mut words = line.split(' ');
        let Some((part, name)) = words.next().and_then(|word| word.split_once('/')) else {
            continue;
        };
        let version = words.next().unwrap_or("").to_string();
        let installed = line.rsplit_once(" [installed").map(|(_, rest)| {
            let old = rest.trim_start_matches(':').trim_end_matches(']').trim();
            if old.is_empty() {
                version.clone()
            } else {
                old.into()
            }
        });
        all.push(Package {
            id: name.into(),
            name: name.into(),
            version,
            installed,
            source: "pacman",
            part: part.into(),
            ..Default::default()
        });
    }
    all
}

fn listed(text: &str, source: &'static str) -> Vec<Package> {
    let lines = text.lines().filter_map(|line| line.split_once(' '));
    lines
        .map(|(name, version)| Package {
            id: name.into(),
            name: name.into(),
            version: version.into(),
            installed: Some(version.into()),
            source,
            ..Default::default()
        })
        .collect()
}

pub struct Aur;

impl Source for Aur {
    fn id(&self) -> &'static str {
        "aur"
    }
    fn name(&self) -> &'static str {
        "AUR"
    }
    fn found(&self) -> bool {
        Pacman.found() && (helper().is_some() || has("curl"))
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        // It searches for one word, the others are looked for here.
        let mut words = text.split_whitespace();
        let first = words.next().unwrap_or(text);
        if first.chars().count() < 2 {
            return Ok(Vec::new());
        }
        let address = format!(
            "https://aur.archlinux.org/rpc/v5/search/{}?by=name-desc",
            escaped(first)
        );
        let said = ask(
            "curl",
            &["-sS", "--max-time", "20", "--proto", "=https", &address],
        )?;
        let mut all = answers(&said.text)?;
        let words: Vec<String> = words.map(str::to_lowercase).collect();
        all.retain(|package| {
            let text = format!("{} {}", package.name, package.about).to_lowercase();
            words.iter().all(|word| text.contains(word))
        });
        let known = self.installed().unwrap_or_default();
        for package in &mut all {
            let old = known.iter().find(|old| old.id == package.id);
            package.installed = old.and_then(|old| old.installed.clone());
        }
        Ok(all)
    }
    fn installed(&self) -> Result<Vec<Package>> {
        Ok(listed(&ask("pacman", &["-Qm"])?.text, "aur"))
    }
    fn updates(&self) -> Result<Vec<Package>> {
        match helper() {
            Some(helper) => Ok(arrows(&ask(helper, &["-Qua"])?.text, "aur")),
            None => Ok(Vec::new()),
        }
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        match (package.installed.is_some(), helper()) {
            (false, Some(helper)) => (helper, vec!["-Si".into(), package.id.clone()]),
            _ => ("pacman", vec!["-Qi".into(), package.id.clone()]),
        }
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        // Without one, the command says itself that it is missing.
        let helper = helper().unwrap_or("paru");
        match what {
            Do::Remove => Pacman.change(what, packages, yes),
            // The helper asks for root rights when it needs them.
            Do::Install | Do::Update => {
                let step = Step::new(false, helper, &["-S", "--needed"]);
                vec![quiet(step, yes).and(ids(packages))]
            }
        }
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        vec![quiet(
            Step::new(false, helper().unwrap_or("paru"), &["-Sua"]),
            yes,
        )]
    }
}

fn escaped(text: &str) -> String {
    let byte = |byte: u8| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (byte as char).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(byte).collect()
}

fn answers(text: &str) -> Result<Vec<Package>> {
    let answer: Value = serde_json::from_str(text).context("The AUR didn't answer")?;
    if let Some(problem) = answer["error"].as_str() {
        // One letter finds too much. That is no reason to worry anybody.
        if problem.contains("Too many") {
            return Ok(Vec::new());
        }
        anyhow::bail!("AUR: {problem}");
    }
    let results = answer["results"].as_array().cloned().unwrap_or_default();
    let packages = results.iter().filter_map(|one| {
        let name = one["Name"].as_str()?;
        Some(Package {
            id: name.into(),
            name: name.into(),
            version: one["Version"].as_str().unwrap_or("").into(),
            about: one["Description"].as_str().unwrap_or("").into(),
            source: "aur",
            votes: one["NumVotes"].as_u64().unwrap_or(0) as u32,
            ..Default::default()
        })
    });
    Ok(packages.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pacman() {
        let text = "extra/firefox 1.0-1 [installed]\n    A browser\ncore/bash 5-2 (base) [installed: 5-1]\n    A shell\nextra/x 1-1\n    X\n";
        let all = found(text);
        assert_eq!(all[0].installed.as_deref(), Some("1.0-1"));
        assert_eq!(
            (all[1].installed.as_deref(), all[1].part.as_str()),
            (Some("5-1"), "core")
        );
        assert_eq!((all[2].about.as_str(), &all[2].installed), ("X", &None));
        let updates = arrows("a 1-1 -> 2-1\nb 1 -> 2 [ignored]\nnonsense\n", "pacman");
        assert_eq!((updates.len(), updates[0].version.as_str()), (2, "2-1"));
    }

    #[test]
    fn reads_the_aur() {
        let text = r#"{"resultcount":1,"results":[{"Name":"paru","Version":"2-1","Description":null,"NumVotes":9}]}"#;
        let all = answers(text).unwrap();
        assert_eq!((all[0].name.as_str(), all[0].votes), ("paru", 9));
        assert!(answers("<html>").is_err());
        assert!(
            answers(r#"{"error":"Too many package results."}"#)
                .unwrap()
                .is_empty()
        );
        assert_eq!(escaped("c++/č"), "c%2B%2B%2F%C4%8D");
    }
}
