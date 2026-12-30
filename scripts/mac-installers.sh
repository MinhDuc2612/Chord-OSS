#!/bin/bash
# Builds the two Mac installers (Apple chip and Intel) into chord/site/download.
# With no paid Apple certificate they are signed "ad hoc": macOS asks the person
# to allow the app once. Set APPLE_SIGNING_IDENTITY to use a real certificate.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH" # the Rust from rustup: only that one can build for both chips
cd "$(dirname "$0")/../crates/openfang-desktop"
out=../../site/download
mkdir -p "$out"
for pair in aarch64:Apple x86_64:Intel; do
  target="${pair%%:*}-apple-darwin"
  rustup target add "$target"
  npx --yes @tauri-apps/cli@2 build --target "$target" --bundles app
  app="../../target/$target/release/bundle/macos/UAS Chord.app"
  codesign --verify --deep --strict "$app"
  # A plain disk image: the app and a shortcut to Applications.
  # (Tauri's own maker drives Finder windows, which fails with no screen.)
  box=$(mktemp -d)
  cp -R "$app" "$box/"
  ln -s /Applications "$box/Applications"
  hdiutil create -quiet -ov -volname "UAS Chord" -srcfolder "$box" -format UDZO "$out/UAS-Chord-Mac-${pair##*:}.dmg"
  rm -rf "$box"
done
(cd "$out" && shasum -a 256 UAS-Chord-* > SHA256SUMS.txt)
ls -la "$out"
