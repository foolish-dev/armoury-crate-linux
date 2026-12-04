#!/bin/sh
# Install Armoury Crate for Linux: build the app with cargo and add a launcher
# entry with the ROG icon. Run again to update.
set -eu

repo=https://github.com/foolish-dev/armoury-crate-linux

for tool in git cargo; do
    command -v "$tool" >/dev/null || { echo "armoury-crate: $tool is needed and was not found" >&2; exit 1; }
done

src=$(mktemp -d)
trap 'rm -rf "$src"' EXIT
git clone --quiet --depth 1 "$repo" "$src"
cargo install --path "$src" --locked

bin=${CARGO_HOME:-$HOME/.cargo}/bin/armoury-crate
data=${XDG_DATA_HOME:-$HOME/.local/share}
install -Dm644 "$src/assets/logo.png" "$data/icons/hicolor/512x512/apps/armoury-crate.png"
# Launchers often lack cargo's bin directory on PATH, so point at the binary.
sed "s|^Exec=.*|Exec=$bin|" "$src/armoury-crate.desktop" |
    install -Dm644 /dev/stdin "$data/applications/armoury-crate.desktop"

echo "Installed $bin"
command -v z13ctl >/dev/null || echo "Note: z13ctl is not installed; the app needs it: https://github.com/dahui/z13ctl"
