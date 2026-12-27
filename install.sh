#!/bin/sh
# Installs Allpack on any Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/hans-1337/allpack/main/install.sh | sh
#   ./install.sh               the same; with the sources and Rust here, it builds them
#   ./install.sh --uninstall   removes it again, your settings stay
#
# PREFIX=~/.local installs it only for you, without a password.
set -e
repo=https://github.com/hans-1337/allpack
prefix=${PREFIX:-/usr/local}
files="bin/allpack share/applications/allpack.desktop share/icons/hicolor/scalable/apps/allpack.svg
share/rusty-desktop/apps/allpack.toml share/licenses/allpack/LICENSE"

fail() { echo "$*" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

# Only ask for the password if this folder belongs to somebody else.
root=
folder=$DESTDIR$prefix
while [ ! -e "$folder" ]; do folder=$(dirname "$folder"); done
if [ ! -w "$folder" ]; then
    for tool in sudo doas run0; do
        if has $tool; then root=$tool; break; fi
    done
    [ -n "$root" ] || fail "$prefix needs root rights. Run this as root, or with PREFIX=~/.local"
fi

if [ "$1" = --uninstall ]; then
    for file in $files; do $root rm -f "$DESTDIR$prefix/$file"; done
    echo "Removed Allpack. The settings are still in ~/.config/allpack."
    exit
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
here=$(dirname "$0")
if [ -f "$here/Cargo.toml" ] && has cargo; then
    cd "$here"
    cargo build --release --locked
    mkdir -p "$work/bin" "$work/share/licenses/allpack"
    cp "${CARGO_TARGET_DIR:-target}/release/allpack" "$work/bin/"
    cp -r share "$work/"
    cp LICENSE "$work/share/licenses/allpack/"
else
    case $(uname -m) in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) fail "There is no finished program for $(uname -m). Build it with Rust: $repo" ;;
    esac
    name=allpack-$arch.tar.gz
    for file in "$name" SHA256SUMS; do
        from=$repo/releases/latest/download/$file
        if has curl; then curl -fsSL -o "$work/$file" "$from"
        elif has wget; then wget -q -O "$work/$file" "$from"
        else fail "This needs curl or wget."; fi
    done
    (cd "$work" && grep " $name\$" SHA256SUMS | sha256sum -c - >/dev/null) || fail "The download is damaged."
    tar -xzf "$work/$name" -C "$work"
fi

for file in $files; do
    mode=644
    [ "$file" = bin/allpack ] && mode=755
    $root mkdir -p "$(dirname "$DESTDIR$prefix/$file")"
    # Taken away first, as a program that is running can't be written to.
    $root rm -f "$DESTDIR$prefix/$file"
    $root cp "$work/$file" "$DESTDIR$prefix/$file"
    $root chmod $mode "$DESTDIR$prefix/$file"
done
echo "Allpack is installed. Start it with: allpack"
case ":$PATH:" in
    *":$prefix/bin:"*) ;;
    *) echo "Put $prefix/bin into your PATH first." ;;
esac
