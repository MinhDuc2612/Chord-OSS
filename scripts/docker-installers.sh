#!/bin/bash
# Builds the Windows or the Linux installers (Intel/AMD 64-bit) in Docker, into chord/site/download.
# Use: scripts/docker-installers.sh windows   or   scripts/docker-installers.sh linux
# It builds the last commit, not unsaved work. Build files stay in the Docker
# volume chord-build-<system>, so the next build is faster.
set -euo pipefail
cd "$(dirname "$0")/.."
system="${1:?windows or linux}"
out="$PWD/site/download"
mkdir -p "$out"
case "$system" in
  windows) image=node:22-trixie platform=linux/$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/') ;;
  # Ubuntu 22.04: the app then also runs on newer systems.
  linux) image=ubuntu:22.04 platform=linux/amd64 ;;
  *) echo "windows or linux" >&2; exit 1 ;;
esac
git archive HEAD | docker run --rm -i --platform "$platform" \
  -v "chord-build-$system:/build" -v "$out:/out" -e SYSTEM="$system" -e JOBS="${JOBS:-4}" "$image" bash -euc '
  # Newer Rust puts build files in other folders, and tauri-build 2.5 does not find them there.
  export RUSTUP_TOOLCHAIN=1.97.1
  export DEBIAN_FRONTEND=noninteractive CARGO_HOME=/build/cargo RUSTUP_HOME=/build/rustup
  export CARGO_TARGET_DIR=/build/target-$RUSTUP_TOOLCHAIN CARGO_BUILD_JOBS=$JOBS
  export CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=8
  export PATH=$CARGO_HOME/bin:$PATH
  mkdir -p /src && tar -x -C /src
  apt-get update -qq
  if [ "$SYSTEM" = windows ]; then
    # The Tauri tool stops without the appindicator library, also when it builds for Windows.
    apt-get install -y -qq mingw-w64 nsis cmake nasm clang pkg-config libayatana-appindicator3-dev >/dev/null
  else
    apt-get install -y -qq curl ca-certificates build-essential pkg-config file wget xdg-utils cmake clang libssl-dev \
      libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf >/dev/null
    curl -fsSL https://deb.nodesource.com/setup_22.x | bash - >/dev/null
    apt-get install -y -qq nodejs >/dev/null
  fi
  command -v cargo >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path --default-toolchain none
  rustup toolchain install $RUSTUP_TOOLCHAIN --profile minimal --no-self-update
  rm -f /src/rust-toolchain.toml
  cd /src/crates/openfang-desktop
  if [ "$SYSTEM" = windows ]; then
    rustup target add x86_64-pc-windows-gnu
    npx --yes @tauri-apps/cli@2 build --target x86_64-pc-windows-gnu --bundles nsis
    cp $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/bundle/nsis/*-setup.exe /out/UAS-Chord-Windows.exe
  else
    npx --yes @tauri-apps/cli@2 build --bundles deb
    cp $CARGO_TARGET_DIR/release/bundle/deb/*.deb /out/UAS-Chord-Linux.deb
  fi'
cd "$out" && shasum -a 256 UAS-Chord-* > SHA256SUMS.txt
ls -la "$out"
