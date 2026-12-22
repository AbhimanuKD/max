#!/usr/bin/env bash
set -euo pipefail

if [[ ! -f Cargo.toml ]]; then
    echo "Run this installer from the Max project directory."
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "Rust and Cargo are required. Install Rust from https://rustup.rs, then run this installer again."
    exit 1
fi

if command -v apt-get >/dev/null 2>&1; then
    sudo apt-get update
    sudo apt-get install -y build-essential pkg-config libx11-dev libxcursor-dev \
        libxkbcommon-dev libwayland-dev libasound2-dev
elif command -v dnf >/dev/null 2>&1; then
    sudo dnf install -y gcc pkg-config libX11-devel libXcursor-devel libxkbcommon-devel \
        wayland-devel alsa-lib-devel
elif command -v pacman >/dev/null 2>&1; then
    sudo pacman -Sy --needed --noconfirm base-devel pkgconf libx11 libxcursor libxkbcommon \
        wayland alsa-lib
else
    echo "Unsupported package manager. Install Rust and the Linux desktop build libraries manually."
    exit 1
fi

cargo build --release

install_dir="${HOME}/.local/bin"
mkdir -p "${install_dir}"
install -m 0755 target/release/max "${install_dir}/max"

desktop_dir="${HOME}/.local/share/applications"
mkdir -p "${desktop_dir}"
cat > "${desktop_dir}/max-player.desktop" <<EOF
[Desktop Entry]
Name=Max
Comment=Offline music and video player
Exec=${install_dir}/max
Terminal=false
Type=Application
Categories=AudioVideo;Player;
EOF

echo "Max installed to ${install_dir}/max"
echo "Application menu entry: ${desktop_dir}/max-player.desktop"
