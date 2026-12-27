// SPDX-License-Identifier: GPL-3.0-only

//! What works on every distribution: Flatpak, Snap, Homebrew and Nix.

use std::collections::HashMap;

use anyhow::Result;
use serde_json::Value;

use super::{Do, Package, Source, ids};
use crate::run::{Step, ask, has};

pub struct Flatpak;

impl Source for Flatpak {
    fn id(&self) -> &'static str {
        "flatpak"
    }
    fn name(&self) -> &'static str {
        "Flatpak"
    }
    fn found(&self) -> bool {
        has("flatpak")
    }
    fn native(&self) -> bool {
        false
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let columns = "--columns=application,name,version,description,remotes";
        let mut all = flatpaks(&ask("flatpak", &["search", columns, text])?.text, false);
        let known: HashMap<String, String> = self
            .installed()?
            .into_iter()
            .map(|package| (package.id, package.version))
            .collect();
        for package in &mut all {
            package.installed = known.get(&package.id).cloned();
        }
        Ok(all)
    }
    fn installed(&self) -> Result<Vec<Package>> {
        let columns = "--columns=application,name,version,description,origin";
        Ok(flatpaks(
            &ask("flatpak", &["list", "--app", columns])?.text,
            true,
        ))
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let columns = "--columns=application,name,version,description,origin";
        let all = flatpaks(
            &ask("flatpak", &["remote-ls", "--updates", columns])?.text,
            false,
        );
        let known = self.installed()?;
        // Parts that apps share have no version, and are updated with them.
        let packages = all.into_iter().filter_map(|mut package| {
            let old = known.iter().find(|old| old.id == package.id)?;
            package.installed = old.installed.clone();
            Some(package)
        });
        Ok(packages.collect())
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        match package.installed.is_some() || package.part.is_empty() {
            true => ("flatpak", vec!["info".into(), package.id.clone()]),
            false => (
                "flatpak",
                vec![
                    "remote-info".into(),
                    package.part.clone(),
                    package.id.clone(),
                ],
            ),
        }
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let word = match what {
            Do::Install => "install",
            Do::Remove => "uninstall",
            Do::Update => "update",
        };
        vec![quiet(Step::new(false, "flatpak", &[word]), yes).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        vec![quiet(Step::new(false, "flatpak", &["update"]), yes)]
    }
    fn clean(&self, yes: bool) -> Vec<Step> {
        vec![quiet(
            Step::new(false, "flatpak", &["uninstall", "--unused"]),
            yes,
        )]
    }
}

fn quiet(step: Step, yes: bool) -> Step {
    step.and(yes.then(|| "-y".to_string()))
}

fn flatpaks(text: &str, installed: bool) -> Vec<Package> {
    let packages = text.lines().filter_map(|line| {
        let mut parts = line.split('\t').map(str::trim);
        let id = parts.next().filter(|id| id.contains('.'))?;
        let name = parts.next().filter(|name| !name.is_empty()).unwrap_or(id);
        let version = parts.next().unwrap_or("").to_string();
        let about = parts.next().unwrap_or("").to_string();
        let part = parts.next().unwrap_or("").split(',').next().unwrap_or("");
        Some(Package {
            id: id.into(),
            name: name.into(),
            installed: installed.then(|| version.clone()),
            version,
            about,
            source: "flatpak",
            part: part.into(),
            ..Default::default()
        })
    });
    packages.collect()
}

pub struct Snap;

impl Source for Snap {
    fn id(&self) -> &'static str {
        "snap"
    }
    fn name(&self) -> &'static str {
        "Snap"
    }
    fn found(&self) -> bool {
        has("snap")
    }
    fn native(&self) -> bool {
        false
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let rows = columns(&ask("snap", &["find", text])?.text);
        let known: HashMap<String, String> = self
            .installed()?
            .into_iter()
            .map(|package| (package.id, package.version))
            .collect();
        let packages = rows.into_iter().map(|row| {
            let get = |name: &str| row.get(name).cloned().unwrap_or_default();
            Package {
                installed: known.get(&get("Name")).cloned(),
                id: get("Name"),
                name: get("Name"),
                version: get("Version"),
                about: get("Summary"),
                source: "snap",
                part: get("Publisher").trim_end_matches(['*', '✓', '✪']).into(),
                // It may do more than others, so snap wants to hear that.
                special: get("Notes").contains("classic"),
                ..Default::default()
            }
        });
        Ok(packages.collect())
    }
    fn installed(&self) -> Result<Vec<Package>> {
        let rows = columns(&ask("snap", &["list"])?.text);
        let packages = rows.into_iter().filter_map(|row| {
            let (name, version) = (row.get("Name")?, row.get("Version")?);
            Some(Package {
                id: name.clone(),
                name: name.clone(),
                version: version.clone(),
                installed: Some(version.clone()),
                source: "snap",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let rows = columns(&ask("snap", &["refresh", "--list"])?.text);
        let known: HashMap<String, String> = self
            .installed()?
            .into_iter()
            .map(|package| (package.id, package.version))
            .collect();
        let packages = rows.into_iter().filter_map(|row| {
            let (name, version) = (row.get("Name")?, row.get("Version")?);
            Some(Package {
                id: name.clone(),
                name: name.clone(),
                version: version.clone(),
                installed: Some(known.get(name).cloned().unwrap_or_default()),
                source: "snap",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        ("snap", vec!["info".into(), package.id.clone()])
    }
    fn change(&self, what: Do, packages: &[Package], _yes: bool) -> Vec<Step> {
        match what {
            Do::Remove => vec![Step::new(true, "snap", &["remove"]).and(ids(packages))],
            Do::Update => vec![Step::new(true, "snap", &["refresh"]).and(ids(packages))],
            // Those with "--classic" only one by one.
            Do::Install => {
                let (special, normal): (Vec<_>, Vec<_>) = packages
                    .iter()
                    .cloned()
                    .partition(|package| package.special);
                let normal = ids(&normal);
                let mut steps = Vec::new();
                if !normal.is_empty() {
                    steps.push(Step::new(true, "snap", &["install"]).and(normal));
                }
                let special = ids(&special).into_iter();
                steps.extend(
                    special.map(|id| Step::new(true, "snap", &["install", "--classic", &id])),
                );
                steps
            }
        }
    }
    fn update_all(&self, _yes: bool) -> Vec<Step> {
        vec![Step::new(true, "snap", &["refresh"])]
    }
}

/// A table where the names at the top say where the columns start.
fn columns(text: &str) -> Vec<HashMap<String, String>> {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let Some(top) = lines.find(|line| line.starts_with("Name")) else {
        return Vec::new();
    };
    let top: Vec<char> = top.chars().collect();
    let start = |at: usize| top[at] != ' ' && (at == 0 || top[at - 1] == ' ');
    let starts: Vec<usize> = (0..top.len()).filter(|at| start(*at)).collect();
    let rows = lines.map(|line| {
        let line: Vec<char> = line.chars().collect();
        let cells = starts.iter().enumerate().map(|(index, from)| {
            let to = starts.get(index + 1).copied();
            let cell = |line: &[char], to: usize| {
                let part = line.get(*from..to.min(line.len())).unwrap_or(&[]);
                part.iter().collect::<String>().trim().to_string()
            };
            (
                cell(&top, to.unwrap_or(top.len())),
                cell(&line, to.unwrap_or(line.len())),
            )
        });
        cells.collect()
    });
    rows.collect()
}

pub struct Brew;

impl Source for Brew {
    fn id(&self) -> &'static str {
        "brew"
    }
    fn name(&self) -> &'static str {
        "Homebrew"
    }
    fn found(&self) -> bool {
        has("brew")
    }
    fn native(&self) -> bool {
        false
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let said = ask("brew", &["search", "--formula", text])?;
        let known: HashMap<String, String> = self
            .installed()?
            .into_iter()
            .map(|package| (package.id, package.version))
            .collect();
        let names = said
            .text
            .split_whitespace()
            .filter(|name| super::is_name(name));
        let packages = names.map(|name| Package {
            id: name.into(),
            name: name.into(),
            version: known.get(name).cloned().unwrap_or_default(),
            installed: known.get(name).cloned(),
            source: "brew",
            ..Default::default()
        });
        Ok(packages.collect())
    }
    fn installed(&self) -> Result<Vec<Package>> {
        let said = ask("brew", &["list", "--formula", "--versions"])?;
        let packages = said.text.lines().filter_map(|line| {
            let (name, versions) = line.split_once(' ')?;
            let version = versions.split_whitespace().last()?;
            Some(Package {
                id: name.into(),
                name: name.into(),
                version: version.into(),
                installed: Some(version.into()),
                source: "brew",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let said = ask("brew", &["outdated", "--formula", "--json=v2"])?;
        Ok(outdated(&said.text))
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        ("brew", vec!["info".into(), package.id.clone()])
    }
    fn change(&self, what: Do, packages: &[Package], _yes: bool) -> Vec<Step> {
        let word = match what {
            Do::Install => "install",
            Do::Remove => "uninstall",
            Do::Update => "upgrade",
        };
        vec![Step::new(false, "brew", &[word]).and(ids(packages))]
    }
    fn update_all(&self, _yes: bool) -> Vec<Step> {
        vec![
            Step::new(false, "brew", &["update"]),
            Step::new(false, "brew", &["upgrade"]),
        ]
    }
    fn clean(&self, _yes: bool) -> Vec<Step> {
        vec![Step::new(false, "brew", &["autoremove"])]
    }
}

fn outdated(text: &str) -> Vec<Package> {
    let all: Value = serde_json::from_str(text).unwrap_or_default();
    let formulae = all["formulae"].as_array().cloned().unwrap_or_default();
    let packages = formulae.iter().filter_map(|one| {
        let name = one["name"].as_str()?;
        Some(Package {
            id: name.into(),
            name: name.into(),
            version: one["current_version"].as_str()?.into(),
            installed: one["installed_versions"][0].as_str().map(Into::into),
            source: "brew",
            ..Default::default()
        })
    });
    packages.collect()
}

pub struct Nix;

impl Source for Nix {
    fn id(&self) -> &'static str {
        "nix"
    }
    fn name(&self) -> &'static str {
        "Nix"
    }
    fn found(&self) -> bool {
        has("nix")
    }
    fn native(&self) -> bool {
        false
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let mut args = NIX.to_vec();
        args.extend(["search", "nixpkgs", "--json"]);
        args.extend(
            text.split_whitespace()
                .filter(|word| !word.starts_with('-')),
        );
        Ok(found_nix(&ask("nix", &args)?.text))
    }
    fn installed(&self) -> Result<Vec<Package>> {
        let args = [&NIX[..], &["profile", "list", "--json"]].concat();
        Ok(profile(&ask("nix", &args)?.text))
    }
    fn updates(&self) -> Result<Vec<Package>> {
        // Nix can't tell before it does it.
        Ok(Vec::new())
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let what = format!("nixpkgs#{}.meta", package.id);
        let args = [&NIX[..], &["eval", "--json", &what]].concat();
        ("nix", args.into_iter().map(Into::into).collect())
    }
    fn change(&self, what: Do, packages: &[Package], _yes: bool) -> Vec<Step> {
        let step = |word: &str| Step::new(false, "nix", &[&NIX[..], &["profile", word]].concat());
        let ids = ids(packages).into_iter();
        match what {
            Do::Install => vec![step("install").and(ids.map(|id| format!("nixpkgs#{id}")))],
            Do::Remove => vec![step("remove").and(ids)],
            Do::Update => vec![step("upgrade").and(ids)],
        }
    }
    fn update_all(&self, _yes: bool) -> Vec<Step> {
        vec![Step::new(
            false,
            "nix",
            &[&NIX[..], &["profile", "upgrade", "--all"]].concat(),
        )]
    }
    fn clean(&self, _yes: bool) -> Vec<Step> {
        vec![Step::new(
            false,
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command",
                "store",
                "gc",
            ],
        )]
    }
}

const NIX: [&str; 2] = ["--extra-experimental-features", "nix-command flakes"];

fn found_nix(text: &str) -> Vec<Package> {
    let all: Value = serde_json::from_str(text).unwrap_or_default();
    let packages = all.as_object().into_iter().flatten().map(|(key, one)| {
        // "legacyPackages.x86_64-linux.firefox"
        let id = key.splitn(3, '.').last().unwrap_or(key);
        Package {
            id: id.into(),
            name: id.into(),
            version: one["version"].as_str().unwrap_or("").into(),
            about: one["description"].as_str().unwrap_or("").into(),
            source: "nix",
            ..Default::default()
        }
    });
    packages.collect()
}

fn profile(text: &str) -> Vec<Package> {
    let all: Value = serde_json::from_str(text).unwrap_or_default();
    let packages = all["elements"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, one)| {
            // "/nix/store/…-firefox-1.0"
            let path = one["storePaths"][0].as_str().unwrap_or("");
            let version = path.rsplit('-').next().unwrap_or("").to_string();
            Package {
                id: name.clone(),
                name: name.clone(),
                version: version.clone(),
                installed: Some(version),
                source: "nix",
                ..Default::default()
            }
        });
    packages.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_flatpak() {
        let all = flatpaks(
            "org.mozilla.firefox\tFirefox\t1.0\tA browser\tflathub,other\nNo matches found\n",
            false,
        );
        assert_eq!(all.len(), 1);
        assert_eq!(
            (all[0].name.as_str(), all[0].part.as_str()),
            ("Firefox", "flathub")
        );
    }

    #[test]
    fn reads_snap() {
        let text = "Name     Version  Publisher   Notes    Summary\ncode     1.2      vscode✓     classic  An editor\nfirefox  9        mozilla✓    -        Čte web\n";
        let rows = columns(text);
        assert_eq!((rows.len(), rows[0]["Notes"].as_str()), (2, "classic"));
        assert_eq!(rows[1]["Summary"], "Čte web");
        assert!(columns("No matching snaps").is_empty());
        let package = |id: &str, special| Package {
            id: id.into(),
            special,
            ..Default::default()
        };
        let steps = Snap.change(
            Do::Install,
            &[package("a", false), package("code", true)],
            false,
        );
        assert_eq!(steps[1].args, ["install", "--classic", "code"]);
    }

    #[test]
    fn reads_json() {
        let all = outdated(
            r#"{"formulae":[{"name":"wget","installed_versions":["1"],"current_version":"2"}]}"#,
        );
        assert_eq!(
            (all[0].version.as_str(), all[0].installed.as_deref()),
            ("2", Some("1"))
        );
        let all = found_nix(
            r#"{"legacyPackages.x86_64-linux.python3.x":{"version":"1","description":"d"}}"#,
        );
        assert_eq!(all[0].id, "python3.x");
        let all = profile(r#"{"elements":{"vim":{"storePaths":["/nix/store/abc-vim-9.1"]}}}"#);
        assert_eq!(all[0].version, "9.1");
    }
}
