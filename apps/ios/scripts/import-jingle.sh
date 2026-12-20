#!/bin/sh
# Brings the welcome reveal's jingle into the app.
#
# Make the file in the Spiral Logo Motion Lab: Logo reveal › Sound design ›
# Export jingle saves spiral-reveal-jingle.mp3. Then, from apps/ios:
#
#   scripts/import-jingle.sh ~/Downloads/spiral-reveal-jingle.mp3
#
# It starts on beat 0 of the reveal, so keep the lab's reveal timing in step
# with RevealChoreography (Welcome/LogoReveal.swift).
set -eu
src=${1:?usage: scripts/import-jingle.sh <exported jingle (.mp3 or .wav)>}
dest="$(dirname "$0")/../Spiral/Welcome/RevealJingle.m4a"
afconvert -f m4af -d aac -b 256000 "$src" "$dest"
afinfo "$dest" | grep -E "estimated duration"
echo "Wrote $dest"
