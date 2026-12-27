// SPDX-License-Identifier: GPL-3.0-only

//! More package managers that can be added to this system: paru or yay for the
//! AUR, Flatpak and Snap.

use std::env;

use crate::{
    config::t,
    run::{Step, has},
    sources::{Do, Package, Source, by_id, helper},
};

pub struct Extra {
    pub id: &'static str,
    pub about: &'static str,
    pub there: bool,
}

/// Only those that this distribution supports.
pub fn all() -> Vec<Extra> {
    let arch = by_id("pacman").is_some_and(|pacman| pacman.found());
    let mut all = Vec::new();
    if arch {
        all.push(Extra {
            id: "paru",
            about: t(
                "Builds packages from the AUR, written in Rust",
                "Sestavuje balíčky z AUR, napsaný v Rustu",
            ),
            there: has("paru"),
        });
        all.push(Extra {
            id: "yay",
            about: t(
                "Builds packages from the AUR, written in Go",
                "Sestavuje balíčky z AUR, napsaný v Go",
            ),
            there: has("yay"),
        });
    }
    all.push(Extra {
        id: "flatpak",
        about: t(
            "Apps from Flathub, separated from the system",
            "Aplikace z Flathubu, oddělené od systému",
        ),
        there: has("flatpak"),
    });
    let snaps = ["apt", "dnf"]
        .iter()
        .any(|id| by_id(id).is_some_and(|source| source.found()));
    if snaps || (arch && helper().is_some()) {
        all.push(Extra {
            id: "snap",
            about: t("Apps from the Snap Store", "Aplikace ze Snap Store"),
            there: has("snap"),
        });
    }
    all
}

fn native() -> Option<&'static dyn Source> {
    crate::sources::all()
        .into_iter()
        .find(|source| source.native() && source.found())
}

fn package(id: &str) -> [Package; 1] {
    [Package {
        id: id.into(),
        ..Default::default()
    }]
}

/// The commands that add one of them.
pub fn steps(id: &str, yes: bool) -> Vec<Step> {
    let Some(native) = native() else {
        return Vec::new();
    };
    match id {
        "paru" | "yay" => {
            // Some systems made from Arch have them ready.
            let ready = crate::run::ask("pacman", &["-Si", id]).is_ok_and(|said| said.code == 0);
            if ready {
                return native.change(Do::Install, &package(id), yes);
            }
            let folder = env::temp_dir().join(format!("allpack-{id}-{}", std::process::id()));
            let folder = folder.to_string_lossy().into_owned();
            let address = format!("https://aur.archlinux.org/{id}.git");
            let confirm = yes.then(|| "--noconfirm".to_string());
            vec![
                Step::new(true, "pacman", &["-S", "--needed", "base-devel", "git"])
                    .and(confirm.clone()),
                Step::new(false, "git", &["clone", "--depth=1", &address, &folder]),
                Step::new(false, "makepkg", &["-D", &folder, "-sirc"]).and(confirm),
                Step::new(false, "rm", &["-rf", "--", &folder]),
            ]
        }
        "flatpak" => {
            let mut steps = native.change(Do::Install, &package("flatpak"), yes);
            let from = "https://dl.flathub.org/repo/flathub.flatpakrepo";
            steps.push(Step::new(
                true,
                "flatpak",
                &["remote-add", "--if-not-exists", "flathub", from],
            ));
            steps
        }
        "snap" => {
            let from = if native.id() == "pacman" {
                by_id("aur")
            } else {
                Some(native)
            };
            let mut steps = from
                .map(|from| from.change(Do::Install, &package("snapd"), yes))
                .unwrap_or_default();
            steps.push(Step::new(
                true,
                "systemctl",
                &["enable", "--now", "snapd.socket"],
            ));
            if native.id() != "apt" {
                // Snaps with more rights look for their files here.
                steps.push(Step::new(
                    true,
                    "ln",
                    &["-sfn", "/var/lib/snapd/snap", "/snap"],
                ));
            }
            steps
        }
        _ => Vec::new(),
    }
}
