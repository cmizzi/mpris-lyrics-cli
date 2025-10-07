# mpris-lyrics-cli

![CI](https://github.com/cmizzi/mpris-lyrics-cli/actions/workflows/ci.yml/badge.svg)

`mpris-lyrics-cli` streams the lyric line for whatever your desktop MPRIS player is currently performing. It watches the player over D-Bus, pulls synced or plain lyrics from [LRCLIB](https://lrclib.net), and prints friendly output that is easy to script into bars and overlays.

## Features

- Highlights the active lyric line while streaming updates in real time.
- `--pipe` mode emits only the current line, ideal for status bars (`tail = true`).
- `--once` mode prints a single line and exits for use in shell scripts.
- Optional `--show-track` metadata header and customizable idle text.
- Automatically caches lyrics for the current track to avoid unnecessary requests.
- Works anywhere MPRIS is available (Spotify, VLC, Celluloid, etc. on Linux desktops).

> **Note:** MPRIS is a Linux technology. The CLI officially targets Linux; on other systems the binary will simply report that MPRIS is unsupported.

## Requirements

- Rust 1.80+ (edition 2024).
- A desktop player that exposes the [MPRIS](https://specifications.freedesktop.org/mpris-spec/latest/) interface (e.g. Spotify, VLC, Rhythmbox) on Linux.
- Outbound network access to reach LRCLIB.

## Installation

```bash
cargo install --path .
```

Or run it directly from the workspace:

```bash
cargo run --release -- --pipe
```

## Usage

```bash
# Show the current lyric once and exit
mpris-lyrics-cli --once

# Continuous stream with metadata header, printing only the active line
mpris-lyrics-cli --show-track --pipe

# Target a different player name (e.g. vlc) and use a faster poll interval
mpris-lyrics-cli --mpris-player vlc --poll-ms 500 --pipe
```

Key options:

- `--mpris-player <name>` – D-Bus name to watch (defaults to `spotify`).
- `--poll-ms <ms>` – Poll interval while streaming (min 200ms, default 1000ms).
- `--idle-text <text>` – Message to display when nothing is playing.
- `--show-track` – Print `Title · Artist` before the lyric output.
- `--pipe` – Emit a single line (no extra formatting) suitable for piping.
- `--once` – Fetch one lyric update and exit immediately.

Run `mpris-lyrics-cli --help` for the full CLI reference.

## Polybar (or any status bar) integration

Example module configuration (`~/.config/polybar/config`):

```ini
[module/mpris-lyrics]
type = custom/script
exec = mpris-lyrics-cli --show-track --pipe
interval = 0
tail = true
```

With `tail = true`, Polybar keeps the process alive and refreshes the widget only when a lyric update arrives.

## How it works

1. Polls the target MPRIS player for playback state and metadata.
2. Builds a cache key from track metadata to minimize LRCLIB lookups.
3. Fetches synced lyrics first, falling back to unsynced/plain text when necessary.
4. Tracks time offsets so the active lyric line follows playback progress.

## Development

```bash
cargo fmt
cargo clippy --all-targets --all-features
cargo test
```

Pull requests and issues are welcome.

## License

Licensed under the [MIT License](LICENSE).
