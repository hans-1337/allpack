# Allpack

One package manager for every Linux. Allpack finds the package managers that are
on your system, searches all of them at the same time, and lets them do the work.

![Searching for a browser](docs/allpack.png)

```
curl -fsSL https://raw.githubusercontent.com/hans-1337/allpack/main/install.sh | sh
```

It is one small file without any dependencies, for x86_64 and aarch64. Add
`PREFIX=~/.local` before `sh` to install it only for yourself, without a password.

## What it works with

| Source | Where |
| --- | --- |
| pacman | Arch Linux, Manjaro, EndeavourOS, CachyOS |
| AUR, through paru or yay | the same |
| apt | Debian, Ubuntu, Linux Mint, Pop!_OS |
| dnf | Fedora, RHEL, Rocky Linux, AlmaLinux |
| zypper | openSUSE |
| apk | Alpine Linux, postmarketOS |
| xbps | Void Linux |
| Portage | Gentoo |
| Flatpak, Snap, Homebrew, Nix | everywhere |

Every change on GitHub is tried in fresh Arch, Debian, Ubuntu, Fedora, Rocky,
openSUSE, Alpine and Void systems, where Allpack installs and removes a real
package. Portage, Snap, Homebrew and Nix are only tested with saved examples of
their output so far. If something is wrong there, please open an issue.

## How to use it

`allpack` alone opens a window with search, installed packages, updates and
sources. `F1` shows all keys. Before anything changes, you see the exact commands.

```
allpack firefox                 search, and choose what to install
allpack install firefox         install; asks if there are more of them
allpack install flatpak/org.gimp.GIMP
allpack remove firefox
allpack update                  update everything, from all sources
allpack updates                 only show what is new
allpack list
allpack info firefox
allpack clean                   remove what nothing needs anymore
allpack sources                 what was found, and what can be added
allpack add paru                or yay, flatpak, snap
```

`-n` only shows the commands, `-y` doesn't ask, `-s pacman` uses only one source.

## Settings

They are in `~/.config/allpack/config.toml`:

```toml
[look]
accent = "#6fdca8"
language = "auto"      # or "english", "czech"
details = true

[sources]
snap = false           # don't use this one

[search]
live = true            # search while typing

[install]
helper = "paru"        # or "yay", if both are there

[update]
clean = false          # also remove unused packages after updates
```

[Rusty Desktop](https://github.com/hans-1337/rusty-desktop) shows them in its Settings.

## Add another package manager

Every one is a `Source` in [`src/sources`](src/sources): it can search, list, and say
which commands change something. Write one, and add it to `all()` in `mod.rs`.

## Build it

```
git clone https://github.com/hans-1337/allpack
cd allpack
./install.sh
```

With Rust installed this builds it, without Rust it downloads the finished program.

GPL-3.0-only
