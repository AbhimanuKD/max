#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
if [[ -z "$VERSION" ]]; then
    echo "Could not read package version from Cargo.toml" >&2
    exit 1
fi
HOST="$(rustc -vV | sed -n 's/^host: //p')"
if [[ "$HOST" != x86_64-unknown-linux-gnu ]]; then
    echo "This release script packages x86_64 Linux only; detected Rust host: ${HOST:-unknown}" >&2
    exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

install -Dm755 target/release/max "$STAGE/usr/bin/max"
install -Dm644 LICENSE "$STAGE/usr/share/doc/max-player/copyright"

mkdir -p "$STAGE/DEBIAN"
cat > "$STAGE/DEBIAN/control" <<EOF
Package: max-player
Version: $VERSION
Section: sound
Priority: optional
Architecture: amd64
Depends: libasound2 | libasound2t64, libx11-6, libxcursor1, libxkbcommon0, libwayland-client0, libgl1
Maintainer: Max contributors
Description: Offline-first Rust music and video library
 Max is a desktop media library for local audio and video files.
EOF

mkdir -p release/linux
dpkg-deb --build --root-owner-group "$STAGE" "release/linux/max-player_${VERSION}_amd64.deb"

ARCHIVE_DIR="$STAGE/max-linux-x86_64"
install -Dm755 target/release/max "$ARCHIVE_DIR/max"
install -Dm644 README.md "$ARCHIVE_DIR/README.txt"
install -Dm644 LICENSE "$ARCHIVE_DIR/LICENSE.txt"
tar -czf release/linux/Max-Linux-x86_64.tar.gz -C "$STAGE" max-linux-x86_64
