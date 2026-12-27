// SPDX-License-Identifier: GPL-3.0-only

//! Everything with rpm packages: Fedora, RHEL, Rocky, Alma and others with dnf,
//! and openSUSE with zypper.

use std::{collections::HashMap, path::Path};

use anyhow::Result;

use super::{Do, Package, Source, ids, only_with, tabs};
use crate::run::{Step, ask, has};

fn rpms(source: &'static str) -> Result<Vec<Package>> {
    let format = "%{NAME}\\t%{VERSION}-%{RELEASE}\\t%{SUMMARY}\\n";
    Ok(tabs(
        &ask("rpm", &["-qa", "--qf", format])?.text,
        source,
        true,
    ))
}

fn add_installed(all: &mut [Package], source: &'static str) -> Result<()> {
    let known: HashMap<String, String> = rpms(source)?
        .into_iter()
        .map(|package| (package.id, package.version))
        .collect();
    for package in all {
        package.installed = known.get(&package.id).cloned();
    }
    Ok(())
}

fn quiet(step: Step, yes: bool) -> Step {
    step.and(yes.then(|| "-y".to_string()))
}

pub struct Dnf;

/// Systems such as Silverblue, where packages are added in layers.
fn is_layered() -> bool {
    Path::new("/run/ostree-booted").exists() && has("rpm-ostree")
}

impl Dnf {
    fn program(&self) -> &'static str {
        if has("dnf") { "dnf" } else { "yum" }
    }
}

impl Source for Dnf {
    fn id(&self) -> &'static str {
        "dnf"
    }
    fn name(&self) -> &'static str {
        "dnf"
    }
    fn found(&self) -> bool {
        has("rpm") && (has("dnf") || has("yum")) && !Zypper.found()
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let mut args = vec!["-q", "search"];
        args.extend(
            text.split_whitespace()
                .filter(|word| !word.starts_with('-')),
        );
        let mut all = found(&ask(self.program(), &args)?.text);
        crate::search::sort(&mut all, text);
        all.truncate(300);
        // The versions of the best ones.
        // Not all versions of dnf know the same signs for the end of a line.
        let format = "%{name}|%{version}-%{release}|\\n";
        let mut args = vec!["-q", "repoquery", "--latest-limit=1", "--qf", format];
        args.extend(all.iter().take(60).map(|package| package.id.as_str()));
        if !all.is_empty()
            && let Ok(said) = ask(self.program(), &args)
        {
            let text = said.text.replace("\\n", "\n").replace('|', "\t");
            let versions = tabs(&text, "dnf", false).into_iter();
            let versions: HashMap<String, String> =
                versions.map(|one| (one.id, one.version)).collect();
            for package in &mut all {
                package.version = versions.get(&package.id).cloned().unwrap_or_default();
            }
        }
        add_installed(&mut all, "dnf")?;
        Ok(all)
    }
    fn installed(&self) -> Result<Vec<Package>> {
        rpms("dnf")
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let mut all = updates(&ask(self.program(), &["-q", "check-update"])?.text);
        add_installed(&mut all, "dnf")?;
        Ok(all)
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let args = ["-q", "info", &package.id];
        (self.program(), args.map(Into::into).to_vec())
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        if is_layered() {
            let word = match what {
                Do::Install => "install",
                Do::Remove => "uninstall",
                Do::Update => return self.update_all(yes),
            };
            return vec![Step::new(false, "rpm-ostree", &[word]).and(ids(packages))];
        }
        let word = match what {
            Do::Install => "install",
            Do::Remove => "remove",
            Do::Update => "upgrade",
        };
        vec![quiet(Step::new(true, self.program(), &[word]), yes).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        match is_layered() {
            true => vec![Step::new(false, "rpm-ostree", &["upgrade"])],
            false => vec![quiet(
                Step::new(true, self.program(), &["upgrade", "--refresh"]),
                yes,
            )],
        }
    }
    fn clean(&self, yes: bool) -> Vec<Step> {
        match is_layered() {
            true => Vec::new(),
            false => vec![quiet(Step::new(true, self.program(), &["autoremove"]), yes)],
        }
    }
}

/// "firefox.x86_64 : A browser", and in dnf 5 with a tab or without the space.
fn found(text: &str) -> Vec<Package> {
    let mut all: Vec<Package> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let parts = line
            .split_once('\t')
            .or_else(|| line.split_once(" : "))
            .or_else(|| line.split_once(": "));
        let Some((name, about)) = parts else {
            continue;
        };
        // Titles such as "Name Matched: x" have spaces and no architecture.
        let Some((name, arch)) = name.trim().rsplit_once('.') else {
            continue;
        };
        let known = [
            "noarch", "x86_64", "i686", "aarch64", "ppc64le", "s390x", "src", "riscv64", "armv7hl",
        ];
        if known.contains(&arch) && arch != "src" && !all.iter().any(|other| other.id == name) {
            all.push(Package {
                id: name.into(),
                name: name.into(),
                about: about.trim().into(),
                source: "dnf",
                ..Default::default()
            });
        }
    }
    all
}

/// "firefox.x86_64   2.0-1.fc43   updates"
fn updates(text: &str) -> Vec<Package> {
    let lines = text
        .lines()
        .take_while(|line| !line.starts_with("Obsoleting"));
    let packages = lines.filter_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [name, version, part] = words[..] else {
            return None;
        };
        let (name, _) = name.rsplit_once('.')?;
        version
            .starts_with(|char: char| char.is_ascii_digit())
            .then(|| Package {
                id: name.into(),
                name: name.into(),
                version: version.into(),
                source: "dnf",
                part: part.into(),
                ..Default::default()
            })
    });
    packages.collect()
}

pub struct Zypper;

impl Source for Zypper {
    fn id(&self) -> &'static str {
        "zypper"
    }
    fn name(&self) -> &'static str {
        "zypper"
    }
    fn found(&self) -> bool {
        has("zypper") && has("rpm")
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        // It would find those with any of the words.
        let first = text.split_whitespace().next().unwrap_or(text);
        let common = [
            "-q",
            "--non-interactive",
            "--no-refresh",
            "search",
            "-t",
            "package",
        ];
        let rows = table(&ask("zypper", &[&common[..], &["--", first]].concat())?.text);
        // Either texts or versions, but never both. The newest one is first.
        let mut versions: HashMap<String, String> = HashMap::new();
        for mut row in table(&ask("zypper", &[&common[..], &["-s", "--", first]].concat())?.text) {
            if let (Some(name), Some(version)) = (row.remove("Name"), row.remove("Version")) {
                versions.entry(name).or_insert(version);
            }
        }
        let mut all: Vec<Package> = (rows.into_iter())
            .filter_map(|row| {
                let name = row.get("Name")?;
                Some(Package {
                    id: name.clone(),
                    name: name.clone(),
                    about: row.get("Summary").cloned().unwrap_or_default(),
                    source: "zypper",
                    ..Default::default()
                })
            })
            .collect();
        add_installed(&mut all, "zypper")?;
        for package in &mut all {
            package.version = versions.remove(&package.id).unwrap_or_default();
        }
        only_with(&mut all, text);
        Ok(all)
    }
    fn installed(&self) -> Result<Vec<Package>> {
        rpms("zypper")
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let rows = table(&ask("zypper", &["-q", "--non-interactive", "list-updates"])?.text);
        let packages = rows.into_iter().filter_map(|row| {
            let name = row.get("Name")?;
            Some(Package {
                id: name.clone(),
                name: name.clone(),
                version: row.get("Available Version").cloned().unwrap_or_default(),
                installed: row.get("Current Version").cloned(),
                source: "zypper",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let args = ["-q", "--no-refresh", "info", &package.id];
        ("zypper", args.map(Into::into).to_vec())
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let step = match what {
            Do::Install => Step::new(true, "zypper", &["install"]),
            Do::Remove => Step::new(true, "zypper", &["remove", "--clean-deps"]),
            Do::Update => Step::new(true, "zypper", &["update"]),
        };
        vec![quiet(step, yes).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        // Tumbleweed changes all the time and wants the larger kind of update.
        let system = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let word = if system.to_lowercase().contains("tumbleweed") {
            "dist-upgrade"
        } else {
            "update"
        };
        vec![
            Step::new(true, "zypper", &["refresh"]),
            quiet(Step::new(true, "zypper", &[word]), yes),
        ]
    }
}

/// A table with " | " between the columns and a line below their names.
fn table(text: &str) -> Vec<HashMap<String, String>> {
    let mut names: Vec<String> = Vec::new();
    let mut rows = Vec::new();
    let mut before: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with("--") && line.contains('+') {
            names = std::mem::take(&mut before);
            continue;
        }
        let cells: Vec<String> = line
            .split('|')
            .map(|cell| cell.trim().to_string())
            .collect();
        if !names.is_empty() && cells.len() == names.len() {
            rows.push(names.iter().cloned().zip(cells).collect());
        } else {
            before = cells;
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dnf() {
        let old = "=== Name Exactly Matched: vim ===\nvim.x86_64 : The editor: vim\nvim.i686 : The same\nx.src : source\n";
        let all = found(old);
        assert_eq!((all.len(), all[0].about.as_str()), (1, "The editor: vim"));
        let new =
            "Matched fields: name (exact)\n vim-enhanced.x86_64\tThe editor\n nano.x86_64: Small\n";
        let names: Vec<String> = found(new).into_iter().map(|one| one.id).collect();
        assert_eq!(names, ["vim-enhanced", "nano"]);
        let text = "\nfirefox.x86_64   2.0-1.fc43   updates\nObsoleting Packages\na.x86_64 1 b\n";
        assert_eq!(updates(text).len(), 1);
    }

    #[test]
    fn reads_zypper() {
        let text = "\nS  | Name | Summary   | Type\n---+------+-----------+--------\ni+ | vim  | An editor | package\n   | vim2 | Another   | package\n";
        let rows = table(text);
        assert_eq!((rows.len(), rows[1]["Name"].as_str()), (2, "vim2"));
        assert!(table("No matching items found.").is_empty());
    }
}
