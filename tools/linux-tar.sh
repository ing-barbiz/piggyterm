#!/bin/sh
# Builds piggyterm and packs it with the licenses. Runs on Linux, from the project folder.
set -eu

version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)
name=piggyterm-$version-linux-x64
out=target/linux
rm -rf "$out"
mkdir -p "$out/$name"

cargo build --release --locked
cp target/release/piggyterm LICENSE tools/69-piggyterm.rules "$out/$name/"
python3 tools/licenses.py "$out/$name/THIRD-PARTY-LICENSES.txt" x86_64-unknown-linux-gnu
tar -C "$out" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"
