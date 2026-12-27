// SPDX-License-Identifier: GPL-3.0-only

//! Debian, Ubuntu, Mint, Pop!_OS and others: apt.

use std::collections::HashMap;

use anyhow::Result;

use super::{Do, Package, Source, ids};
use crate::run::{Step, ask, has};

pub struct Apt;

impl Source for Apt {
    fn id(&self) -> &'static str {
        "apt"
    }
    fn name(&self) -> &'static str {
        "apt"
    }
    fn found(&self) -> bool {
        has("apt-get") && has("dpkg-query")
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let mut args = vec!["search", "--"];
        args.extend(text.split_whitespace());
        let mut all = found(&ask("apt-cache", &args)?.text);
        // It only tells names. Looking up all versions would take long, so the
        // best ones are enough.
        crate::search::sort(&mut all, text);
        all.truncate(300);
        let names: Vec<&str> = all
            .iter()
            .take(100)
            .map(|package| package.id.as_str())
            .collect();
        if !names.is_empty() {
            let mut args = vec!["show", "--no-all-versions", "--"];
            args.extend(names);
            let versions = versions(&ask("apt-cache", &args)?.text);
            for package in &mut all {
                package.version = versions.get(&package.id).cloned().unwrap_or_default();
            }
        }
        let known: HashMap<String, String> = (self.installed()?.into_iter())
            .map(|package| (package.id, package.version))
            .collect();
        for package in &mut all {
            package.installed = known.get(&package.id).cloned();
        }
        Ok(all)
    }
    fn installed(&self) -> Result<Vec<Package>> {
        let format = "${db:Status-Abbrev}\t${Package}\t${Version}\t${binary:Summary}\n";
        Ok(installed(&ask("dpkg-query", &["-W", "-f", format])?.text))
    }
    fn updates(&self) -> Result<Vec<Package>> {
        Ok(updates(&ask("apt", &["list", "--upgradable"])?.text))
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let args = ["show", "--no-all-versions", &package.id];
        ("apt-cache", args.map(Into::into).to_vec())
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let step = match what {
            Do::Install => Step::new(true, "apt-get", &["install"]),
            Do::Remove => Step::new(true, "apt-get", &["remove"]),
            Do::Update => Step::new(true, "apt-get", &["install", "--only-upgrade"]),
        };
        vec![quiet(step, yes).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        vec![
            Step::new(true, "apt-get", &["update"]),
            quiet(
                Step::new(true, "apt-get", &["upgrade", "--with-new-pkgs"]),
                yes,
            ),
        ]
    }
    fn clean(&self, yes: bool) -> Vec<Step> {
        vec![quiet(Step::new(true, "apt-get", &["autoremove"]), yes)]
    }
}

fn quiet(step: Step, yes: bool) -> Step {
    step.and(yes.then(|| "-y".to_string()))
}

/// "firefox - A browser"
fn found(text: &str) -> Vec<Package> {
    let lines = text.lines().filter_map(|line| line.split_once(" - "));
    lines
        .map(|(name, about)| Package {
            id: name.trim().into(),
            name: name.trim().into(),
            about: about.trim().into(),
            source: "apt",
            ..Default::default()
        })
        .collect()
}

fn versions(text: &str) -> HashMap<String, String> {
    let mut all = HashMap::new();
    let mut name = "";
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Package: ") {
            name = value.trim();
        } else if let Some(value) = line.strip_prefix("Version: ") {
            all.entry(name.to_string())
                .or_insert_with(|| value.trim().to_string());
        }
    }
    all
}

fn installed(text: &str) -> Vec<Package> {
    // "ii" means that it is wanted and there.
    let lines = text.lines().filter_map(|line| {
        let (state, rest) = line.split_once('\t')?;
        state.starts_with("ii").then_some(rest)
    });
    super::tabs(&lines.collect::<Vec<_>>().join("\n"), "apt", true)
}

/// "firefox/stable 2.0 amd64 [upgradable from: 1.0]"
fn updates(text: &str) -> Vec<Package> {
    let lines = text.lines().filter_map(|line| {
        let (name, rest) = line.split_once('/')?;
        let old = rest.rsplit_once("from: ")?.1.trim_end_matches(']');
        Some(Package {
            id: name.into(),
            name: name.into(),
            version: rest.split(' ').nth(1)?.into(),
            installed: Some(old.into()),
            source: "apt",
            ..Default::default()
        })
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_apt() {
        let all = found("vlc - media player - and more\nvlc-data - data\n");
        assert_eq!(
            (all[0].id.as_str(), all[0].about.as_str()),
            ("vlc", "media player - and more")
        );
        let numbers =
            versions("Package: vlc\nVersion: 3.0-1\nDepends: x\n\nPackage: b\nVersion: 1\n");
        assert_eq!(numbers["vlc"], "3.0-1");
        let here = installed("ii \tbash\t5.2\tGNU shell\nrc \told\t1\tgone\n");
        assert_eq!((here.len(), here[0].installed.as_deref()), (1, Some("5.2")));
        let new = updates("Listing...\nfirefox/stable,now 2.0 amd64 [upgradable from: 1.0]\n");
        assert_eq!(
            (new[0].version.as_str(), new[0].installed.as_deref()),
            ("2.0", Some("1.0"))
        );
    }
}
