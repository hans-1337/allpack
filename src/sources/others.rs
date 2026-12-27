// SPDX-License-Identifier: GPL-3.0-only

//! Alpine, postmarketOS and Chimera with apk, Void with xbps, and Gentoo.

use std::collections::HashMap;

use anyhow::Result;

use super::{Do, Package, Source, ids, split_version};
use crate::run::{Step, ask, has};

pub struct Apk;

impl Source for Apk {
    fn id(&self) -> &'static str {
        "apk"
    }
    fn name(&self) -> &'static str {
        "apk"
    }
    fn found(&self) -> bool {
        has("apk") && std::path::Path::new("/etc/apk").exists()
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        // It would find those with any of the words.
        let mut words = text.split_whitespace().map(str::to_lowercase);
        let first = words.next().unwrap_or_default();
        let mut all = found_apk(&ask("apk", &["search", "-v", "-d", "--", &first])?.text);
        let words: Vec<String> = words.collect();
        all.retain(|package| {
            let text = format!("{} {}", package.id, package.about).to_lowercase();
            words.iter().all(|word| text.contains(word))
        });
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
        let said = ask("apk", &["info", "-v"])?;
        let packages = said.text.lines().filter_map(|line| {
            let (name, version) = split_version(line.trim(), 2)?;
            Some(Package {
                id: name.into(),
                name: name.into(),
                version: version.into(),
                installed: Some(version.into()),
                source: "apk",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let said = ask("apk", &["version", "-l", "<"])?;
        let packages = said.text.lines().filter_map(|line| {
            let (old, new) = line.split_once('<')?;
            let (name, version) = split_version(old.trim(), 2)?;
            Some(Package {
                id: name.into(),
                name: name.into(),
                version: new.split_whitespace().next()?.into(),
                installed: Some(version.into()),
                source: "apk",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let args = ["info", "-d", "-w", "-s", "-R", &package.id];
        ("apk", args.map(Into::into).to_vec())
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let args: &[&str] = match what {
            Do::Install => &["add"],
            Do::Remove => &["del"],
            Do::Update => &["add", "-u"],
        };
        vec![ask_first(Step::new(true, "apk", args), yes).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        vec![ask_first(Step::new(true, "apk", &["upgrade", "-U"]), yes)]
    }
}

/// apk does everything right away, unless it is told to ask.
fn ask_first(step: Step, yes: bool) -> Step {
    step.and((!yes).then(|| "-i".to_string()))
}

/// "vim-9.1-r0 - An editor"
fn found_apk(text: &str) -> Vec<Package> {
    let packages = text.lines().filter_map(|line| {
        let (name, about) = line.split_once(" - ").unwrap_or((line, ""));
        let (name, version) = split_version(name.trim(), 2)?;
        Some(Package {
            id: name.into(),
            name: name.into(),
            version: version.into(),
            about: about.trim().into(),
            source: "apk",
            ..Default::default()
        })
    });
    packages.collect()
}

pub struct Xbps;

impl Source for Xbps {
    fn id(&self) -> &'static str {
        "xbps"
    }
    fn name(&self) -> &'static str {
        "xbps"
    }
    fn found(&self) -> bool {
        has("xbps-install")
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let said = ask("xbps-query", &["-R", "-s", text])?;
        Ok(lines_xbps(&said.text, "[*]"))
    }
    fn installed(&self) -> Result<Vec<Package>> {
        Ok(lines_xbps(&ask("xbps-query", &["-l"])?.text, "ii"))
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let said = ask("xbps-install", &["-M", "-u", "-n"])?;
        let known: HashMap<String, String> = self
            .installed()?
            .into_iter()
            .map(|package| (package.id, package.version))
            .collect();
        // "vim-9.1_2 update x86_64 …"
        let packages = said.text.lines().filter_map(|line| {
            let mut words = line.split_whitespace();
            let (name, version) = split_version(words.next()?, 1)?;
            (words.next() == Some("update")).then(|| Package {
                id: name.into(),
                name: name.into(),
                version: version.into(),
                installed: Some(known.get(name).cloned().unwrap_or_default()),
                source: "xbps",
                ..Default::default()
            })
        });
        Ok(packages.collect())
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        (
            "xbps-query",
            ["-R", "-S", &package.id].map(Into::into).to_vec(),
        )
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let step = match what {
            Do::Install => Step::new(true, "xbps-install", &["-S"]),
            Do::Remove => Step::new(true, "xbps-remove", &["-R"]),
            Do::Update => Step::new(true, "xbps-install", &["-S", "-u"]),
        };
        vec![step.and(yes.then(|| "-y".to_string())).and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        let step = Step::new(true, "xbps-install", &["-S", "-u"]);
        vec![step.and(yes.then(|| "-y".to_string()))]
    }
    fn clean(&self, yes: bool) -> Vec<Step> {
        let step = Step::new(true, "xbps-remove", &["-o"]);
        vec![step.and(yes.then(|| "-y".to_string()))]
    }
}

/// "[*] vim-9.1_2     An editor"
fn lines_xbps(text: &str, mark: &str) -> Vec<Package> {
    let packages = text.lines().filter_map(|line| {
        let (state, rest) = line.split_once(' ')?;
        let rest = rest.trim_start();
        let (full, about) = rest.split_once(' ').unwrap_or((rest, ""));
        let (name, version) = split_version(full, 1)?;
        Some(Package {
            id: name.into(),
            name: name.into(),
            version: version.into(),
            installed: (state == mark).then(|| version.into()),
            about: about.trim().into(),
            source: "xbps",
            ..Default::default()
        })
    });
    packages.collect()
}

pub struct Portage;

impl Source for Portage {
    fn id(&self) -> &'static str {
        "portage"
    }
    fn name(&self) -> &'static str {
        "Portage"
    }
    fn found(&self) -> bool {
        has("emerge")
    }
    fn search(&self, text: &str) -> Result<Vec<Package>> {
        let said = ask("emerge", &["--color=n", "--nospinner", "--search", text])?;
        Ok(found_portage(&said.text))
    }
    fn installed(&self) -> Result<Vec<Package>> {
        // The folders say it, without any other tool.
        let mut all = Vec::new();
        for group in std::fs::read_dir("/var/db/pkg")?.flatten() {
            for entry in std::fs::read_dir(group.path())?.flatten() {
                let group = group.file_name().to_string_lossy().into_owned();
                let full = format!("{group}/{}", entry.file_name().to_string_lossy());
                if let Some((name, version)) = atom(&full) {
                    all.push(Package {
                        id: name.clone(),
                        name,
                        installed: Some(version.clone()),
                        version,
                        source: "portage",
                        ..Default::default()
                    });
                }
            }
        }
        all.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(all)
    }
    fn updates(&self) -> Result<Vec<Package>> {
        let args = [
            "--color=n",
            "--nospinner",
            "--pretend",
            "--update",
            "--deep",
            "--newuse",
            "@world",
        ];
        Ok(updates_portage(&ask("emerge", &args)?.text))
    }
    fn info(&self, package: &Package) -> (&'static str, Vec<String>) {
        let name = package.id.rsplit('/').next().unwrap_or(&package.id);
        (
            "emerge",
            vec![
                "--color=n".into(),
                "--nospinner".into(),
                "--search".into(),
                format!("%^{name}$"),
            ],
        )
    }
    fn change(&self, what: Do, packages: &[Package], yes: bool) -> Vec<Step> {
        let args: &[&str] = match what {
            Do::Install => &[],
            Do::Remove => &["--depclean"],
            Do::Update => &["--update"],
        };
        let step = Step::new(true, "emerge", args).and((!yes).then(|| "--ask".to_string()));
        vec![step.and(ids(packages))]
    }
    fn update_all(&self, yes: bool) -> Vec<Step> {
        let step = Step::new(
            true,
            "emerge",
            &["--update", "--deep", "--newuse", "@world"],
        );
        vec![
            Step::new(true, "emerge", &["--sync"]),
            step.and((!yes).then(|| "--ask".to_string())),
        ]
    }
    fn clean(&self, yes: bool) -> Vec<Step> {
        let step = Step::new(true, "emerge", &["--depclean"]);
        vec![step.and((!yes).then(|| "--ask".to_string()))]
    }
}

/// "app-editors/vim-9.1-r2" is the name and the version, which starts with the
/// last dash before a number.
fn atom(text: &str) -> Option<(String, String)> {
    let starts =
        |(at, _): &(usize, &str)| text[at + 1..].starts_with(|char: char| char.is_ascii_digit());
    let (at, _) = text.match_indices('-').filter(starts).last()?;
    Some((text[..at].into(), text[at + 1..].into()))
}

fn found_portage(text: &str) -> Vec<Package> {
    let mut all: Vec<Package> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("*  ") {
            let name = name.split_whitespace().next().unwrap_or("");
            all.push(Package {
                id: name.into(),
                name: name.into(),
                source: "portage",
                ..Default::default()
            });
        }
        let (Some(last), Some((key, value))) = (all.last_mut(), line.split_once(": ")) else {
            continue;
        };
        let value = value.trim();
        match key {
            "Latest version available" => last.version = value.into(),
            "Latest version installed" if !value.starts_with('[') => {
                last.installed = Some(value.into())
            }
            "Description" => last.about = value.into(),
            _ => {}
        }
    }
    all
}

/// "[ebuild     U  ] app-editors/vim-9.1::gentoo [9.0::gentoo] USE=…"
fn updates_portage(text: &str) -> Vec<Package> {
    let packages = text.lines().filter_map(|line| {
        let (state, rest) = line.strip_prefix("[ebuild")?.split_once(']')?;
        let mut words = rest.split_whitespace();
        let plain = |text: &str| {
            text.split("::")
                .next()
                .unwrap_or("")
                .trim_matches(['[', ']'])
                .to_string()
        };
        let (name, version) = atom(&plain(words.next()?))?;
        let old = words.next().filter(|word| word.starts_with('['))?;
        state.contains('U').then(|| Package {
            id: name.clone(),
            name,
            version,
            installed: Some(plain(old)),
            source: "portage",
            ..Default::default()
        })
    });
    packages.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_apk() {
        let all =
            found_apk("py3-vim-9.1-r0 - An editor - small\nvim-9.1-r0 - X\nWARNING: nothing\n");
        assert_eq!(all.len(), 2);
        assert_eq!(
            (all[0].id.as_str(), all[0].version.as_str()),
            ("py3-vim", "9.1-r0")
        );
    }

    #[test]
    fn reads_xbps() {
        let all = lines_xbps(
            "[*] vim-common-9.1_2   An editor\n[-] nano-8_1  Small\n",
            "[*]",
        );
        assert_eq!(
            (all[0].id.as_str(), all[0].installed.as_deref()),
            ("vim-common", Some("9.1_2"))
        );
        assert_eq!(
            (all[1].installed.as_ref(), all[1].about.as_str()),
            (None, "Small")
        );
    }

    #[test]
    fn reads_portage() {
        let text = "[ Results for search key : vim ]\n*  app-editors/vim\n      Latest version available: 9.1\n      Latest version installed: [ Not Installed ]\n      Description:   An editor\n";
        let all = found_portage(text);
        assert_eq!(
            (all[0].version.as_str(), all[0].about.as_str()),
            ("9.1", "An editor")
        );
        assert!(all[0].installed.is_none());
        assert_eq!(
            atom("a/gtk-4-x-1.2-r1"),
            Some(("a/gtk-4-x".into(), "1.2-r1".into()))
        );
        let new = updates_portage(
            "[ebuild     U  ] a/vim-9.1::gentoo [9.0::gentoo] USE=\"x\"\n[ebuild  N     ] a/b-1\n",
        );
        assert_eq!((new.len(), new[0].installed.as_deref()), (1, Some("9.0")));
    }
}
