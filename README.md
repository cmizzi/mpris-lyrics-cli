# spotify-lyrics-cli

A small Rust command-line tool that streams the currently playing Spotify lyric line directly to stdout. The tool relies on the Spotify web client cookie (`sp_dc`) so it works without needing a traditional OAuth application. It is designed to integrate with status bars such as Polybar by emitting a single line whenever the active lyric changes.

## Features

- Fetches Spotify access and client tokens from the Web Player using your `sp_dc` cookie.
- Polls the now playing endpoint and keeps lyrics in sync with the song progress.
- Alternative "mpris" mode that watches any local player (e.g. the official Spotify desktop app) and looks up lyrics from LRCLIB.
- Streams output and only emits a new line when the lyric changes (great for Polybar `tail = true`).
- Optional `--once` mode for one-off invocations (ideal for shell scripts).
- Can prepend `Track – Artist` metadata to each line with `--show-track`.
- Custom idle text when playback is paused or lyrics are unavailable.
- When run without `--pipe`, prints the full lyric sheet with the active line highlighted.

## Installation

```bash
cargo install --path .
```

Or run it directly with `cargo run`.

## Getting the `sp_dc` cookie

1. Open https://open.spotify.com in your browser and log in.
2. Open the browser's developer tools, go to the **Application**/**Storage** tab, and inspect cookies for `open.spotify.com`.
3. Either copy the entire **Cookie** header or grab the `sp_dc` (and optionally `sp_key`) entries individually. Spotify recently added a TOTP challenge to this endpoint, so make sure you copy a fresh header – the CLI will generate the matching code automatically as long as the cookie bundle is valid.
4. Provide them to the CLI in whichever way is simpler:

   - Paste the whole header with `--cookie "<Cookie header>"` or `SPOTIFY_COOKIE="<Cookie header>"`.
   - OR pass the individual values via `--sp-dc` / `--sp-key` (or the matching env vars).

```bash
export SPOTIFY_SP_DC="<your-cookie-value>"
# optional, only if Spotify rejects the request without it
export SPOTIFY_SP_KEY="<your-sp_key>"
```

> ⚠️ Treat the cookie like a password. Anyone with the value can act as your Spotify account.

## Usage

```bash
# Web player mode (requires cookies + TOTP capable session)
spotify-lyrics-cli --cookie "$SPOTIFY_COOKIE"

# Local player mode (reads metadata via MPRIS and fetches lyrics from LRCLIB)
spotify-lyrics-cli --source mpris --show-track --pipe
```

Common options:

- `--once` – print the current lyric once and exit.
- `--poll-ms <ms>` – adjust the polling interval when streaming (default: 1000ms).
- `--show-track` – include `Track – Artists` before the lyric.
- `--idle-text "No music"` – override the fallback text when nothing is playing.
- `--source` – choose between `spotify-web` (default) and `mpris`.
- `--sp-key` – supply the optional `sp_key` cookie if the access token call returns 403 (implicit when using `--cookie`).
- `--cookie` – paste the full Cookie header copied from open.spotify.com.
- `--mpris-player` – override the player name when using the MPRIS backend (defaults to `spotify`).
- `--pipe` – output only the current lyric line (ideal for piping into Polybar or other status bars).

Run `spotify-lyrics-cli --help` for the full CLI reference.

## Polybar integration

Example module configuration (`~/.config/polybar/config`):

```ini
[module/spotify-lyrics]
type = custom/script
exec = spotify-lyrics-cli --source mpris --show-track --pipe
interval = 0
tail = true
click-left = xdg-open https://open.spotify.com
```

With `tail = true`, Polybar keeps the process running and updates the bar whenever a new lyric line is emitted.

## Limitations

- The tool depends on Spotify's undocumented web APIs; endpoints may change without notice.
- Lyrics are unavailable for some tracks or regions, in which case the idle text is shown.
- Network access is required at runtime to reach Spotify; no credentials are stored between runs.
- The `mpris` backend relies on the MPRIS DBus interface and is therefore limited to Linux/BSD desktops.

## Development

```bash
cargo fmt
cargo check
cargo test
```

Feel free to submit pull requests or open issues for improvements.
