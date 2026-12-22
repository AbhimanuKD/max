# Max

**Your media. Your machine.** Max is an offline-first desktop media library written in Rust. It organizes local music and video and opens selected files with your system's default media player.

[Project landing page](index.html) · [Latest GitHub release](https://github.com/AbhimanuKD/max/releases/latest) · [Source code](https://github.com/AbhimanuKD/max)

## Features

- Local audio library with embedded title metadata when available
- Audio file support: MP3, WAV, FLAC, OGG, M4A, AAC, OPUS, and WMA
- Video library support: MP4, MKV, AVI, MOV, WebM, M4V, and WMV
- Open media with the operating system's default player
- Direct media URL downloads for offline use
- Local queue and optional shuffle for the next library selection
- Configurable Instagram and LinkedIn links
- No account or cloud-library requirement

> **Playback:** Max is a local library and launcher, not an embedded VLC replacement. Audio and video play in your system's default media player; use that player for pause, stop, and volume.

## Downloads

The latest public release has:

- Linux x86_64: Debian/Ubuntu `.deb` and portable archive
- Windows x86_64: `Max.exe` and ZIP package

Download the latest builds from [GitHub Releases](https://github.com/AbhimanuKD/max/releases/latest). Build scripts and source are included in this repository.

## Install on Linux

Install the Debian package:

```bash
sudo apt install ./release/linux/max-player_0.1.0_amd64.deb
```

Or build and install from source:

```bash
chmod +x install.sh
./install.sh
```

The installer supports apt, dnf, and pacman-based distributions. It installs desktop build dependencies, builds Max, and adds a launcher in the user's application menu.

## Build from source

Install Rust and the desktop development libraries required by eframe and your platform, then run:

```bash
cargo build --locked --release
cargo run
```

On Debian/Ubuntu, the Linux build libraries can be installed with:

```bash
sudo apt install build-essential pkg-config libx11-dev libxcursor-dev \
  libxkbcommon-dev libwayland-dev libasound2-dev
```

## Build release packages

### Linux

Build the release binary, then make the `.deb` and portable archive:

```bash
cargo build --locked --release
scripts/package-linux.sh
```

Outputs are written to `release/linux/`.

### Windows

On a Windows machine with Rust installed, run in PowerShell:

```powershell
.\scripts\package-windows.ps1
```

This builds `Max.exe` and a ZIP archive under `release\windows\`. The current public Windows release is built on GitHub Actions' Windows runner.

## Download safety

Direct downloads accept HTTPS audio URLs only, follow HTTPS redirects only, and are limited to 512 MiB and five redirects. Filenames are sanitized, existing files are never overwritten, and incomplete downloads stay in hidden temporary files rather than appearing as finished tracks. Importing local files also preserves existing same-named files.

## Usage

1. Launch Max.
2. Open **Library** and use **Add files** to copy media into the library, or choose a folder to scan.
3. Use **Music** or **Video** to browse the discovered local files.
4. Select a media item to open it with your system's default player.
5. In **Download**, enter a direct HTTPS audio-file URL to save it to the library. Respect copyright and the source site's terms; only download from sources you trust.
6. In **About**, add your own Instagram and LinkedIn profile URLs and save.

## Privacy and social links

Your media library is stored locally. The app does not need an account or cloud service. Instagram and LinkedIn links are not preset; add your own in **About**. Direct downloads require an internet connection.

## Project and license

Max is written in Rust with egui/eframe. Contributions and forks are welcome. Licensed under the [MIT License](LICENSE).

