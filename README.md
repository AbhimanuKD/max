# Max

Max is an open-source, offline-first music and video player written in Rust.

## Features

- Local music library with metadata titles
- MP3, WAV, FLAC, OGG, M4A, AAC, OPUS, and WMA playback via the system player
- Direct URL music downloads
- MP4, MKV, AVI, MOV, WebM, M4V, and WMV library support
- Native system-player integration for hardware-accelerated audio and video playback
- Shuffle, repeat, queue, and volume controls
- MPRIS-compatible desktop player controls for play/pause, stop, next, volume, repeat, and shuffle
- Configurable creator social links
- Local library with no accounts or cloud dependency

## Build

```bash
cargo build --release
cargo run
```

## Install

Linux users can run:

```bash
chmod +x install.sh
./install.sh
```

The installer installs desktop build libraries and VLC/FFmpeg on the supported Linux package managers, builds Max in release mode, and adds it to `~/.local/bin` and the application menu.

## Usage

1. Use **Add files** or place media in the library folder.
2. Open **Music** to play audio.
3. Open **Video** to launch video files in the system media player.
4. Use **Download** with a direct media URL.
5. Enter Instagram and LinkedIn URLs under **About**, then save them.

## Social links

Instagram and LinkedIn links are not prefilled because they were not provided. Set them in the app's About tab or in `social-links.json` inside the library folder.

## License

MIT. Contributions and forks are welcome.

