#!/bin/sh
# Tries Allpack with the real package manager of a fresh system. It installs and
# removes packages, so only run it in a container.
set -ex
case $1 in
    pacman) pacman -Sy --noconfirm ;;
    apt) apt-get update -qq ;;
    dnf) dnf -q makecache ;;
    zypper) zypper -q --non-interactive refresh ;;
    apk) apk update ;;
    xbps) xbps-install -Syu xbps ;;
esac
want=$1
pick=${2:-nano}
allpack --version
allpack sources
allpack sources | grep "✓ $want"
# The best answer is the first one, and it has a version.
allpack -s "$want" search "$pick" > /tmp/found
head -4 /tmp/found
head -1 /tmp/found | grep "^$want/$pick [0-9v]" || [ "$want" = zypper ]
allpack -s "$want" list | grep -c .
allpack -s "$want" install -y "$pick"
command -v "$pick"
allpack -s "$want" list "$pick" | grep "^$want/$pick [0-9]"
allpack -s "$want" search "$pick" | head -1 | grep installed
allpack -s "$want" info "$pick" | head -5
allpack -s "$want" remove -y "$pick"
! command -v "$pick"
allpack -s "$want" updates | tail -5
allpack -n update
allpack -n -y update
if allpack install -y does-not-exist-at-all; then exit 1; fi
echo "All fine with $want"
