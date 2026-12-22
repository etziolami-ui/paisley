#!/bin/sh
# Builds the Linux program that people download, and puts it on this version's GitHub release.
# It is linked statically, so it needs nothing that Tab. doesn't.
set -eu
cd "$(dirname "$0")/.."
target=x86_64-unknown-linux-musl
version=v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rustup target add "$target"
cargo test --quiet --workspace
cargo build --quiet --release --package paisley --target "$target"
file=target/paisley-Linux-x86_64
cp "target/$target/release/paisley" "$file"
strip "$file"
gh release view "$version" >/dev/null 2>&1 || gh release create "$version" --title "$version" --target "$(git rev-parse HEAD)" --notes "See the README."
gh release upload "$version" "$file" --clobber
