//! Command-line interface for the `mpris-lyrics-cli` application.

mod lrclib;
mod lyrics;
mod mpris;
mod playback;

use std::io::{self, Write};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use log::debug;
use lrclib::LrclibClient;
use lyrics::PreparedLyrics;
use mpris::MprisClient;
use playback::PlaybackState;
use tokio::time::sleep;

#[derive(Debug, Parser)]
/// Command-line arguments accepted by the CLI.
#[command(author, version, about = "Stream lyrics from your local MPRIS player", long_about = None)]
struct Cli {
    /// DBus player name exposed via MPRIS (e.g. spotify, spotifyd, vlc)
    #[arg(long = "mpris-player", default_value = "spotify")]
    mpris_player: String,

    /// Polling interval (milliseconds) when streaming updates
    #[arg(long, default_value_t = 1000)]
    poll_ms: u64,

    /// Show current lyric once and exit instead of streaming updates
    #[arg(long)]
    once: bool,

    /// Text to display when no lyrics are available or playback is idle
    #[arg(long, default_value = "♫ Nothing playing")]
    idle_text: String,

    /// Include track title and artists before each lyric line
    #[arg(long)]
    show_track: bool,

    /// Emit only the current lyric line (suitable for piping into status bars)
    #[arg(long)]
    pipe: bool,
}

#[tokio::main]
/// Entry point for the CLI.
async fn main() -> Result<()> {
    pretty_env_logger::init();

    let args = Cli::parse();
    let mpris = MprisClient::new(args.mpris_player.clone())?;
    let lrclib = LrclibClient::new();

    if args.once {
        run_once(&mpris, &lrclib, &args).await
    } else {
        stream_loop(&mpris, &lrclib, &args).await
    }
}

/// Fetches a single lyric snapshot and prints it to stdout.
async fn run_once(mpris: &MprisClient, lrclib: &LrclibClient, args: &Cli) -> Result<()> {
    let playback = match mpris.current_playback().await? {
        Some(playback) => playback,
        None => {
            println!("{}", args.idle_text);
            return Ok(());
        }
    };

    let prepared = lrclib.lyrics_for(&playback).await?;

    let output = if args.pipe {
        let line = prepared
            .as_ref()
            .and_then(|lyrics| lyrics.current_line(playback.progress_ms, playback.duration_ms))
            .unwrap_or_else(|| args.idle_text.as_str());
        format_output(args.show_track, &playback, line)
    } else {
        prepared
            .as_ref()
            .and_then(|lyrics| render_block(args.show_track, &playback, lyrics))
            .unwrap_or_else(|| fallback_display(args.show_track, &playback, &args.idle_text))
    };

    println!("{}", output);
    Ok(())
}

/// Continuously polls playback and emits lyric updates.
async fn stream_loop(mpris: &MprisClient, lrclib: &LrclibClient, args: &Cli) -> Result<()> {
    let poll = Duration::from_millis(args.poll_ms.max(200));
    let mut cached: Option<CachedLyrics> = None;
    let mut last_output: Option<String> = None;

    loop {
        match mpris.current_playback().await {
            Ok(Some(playback)) => {
                if !playback.is_playing {
                    maybe_print(&mut last_output, &args.idle_text, !args.pipe)?;
                } else {
                    let track_key = playback.cache_key();
                    if cached
                        .as_ref()
                        .map(|cache| cache.track_key != track_key)
                        .unwrap_or(true)
                    {
                        cached = match lrclib.lyrics_for(&playback).await? {
                            Some(lyrics) if !lyrics.is_empty() => {
                                Some(CachedLyrics { track_key, lyrics })
                            }
                            _ => None,
                        };
                        debug!("lyrics cache refreshed");
                    }

                    if args.pipe {
                        let line = cached
                            .as_ref()
                            .and_then(|cache| {
                                cache
                                    .lyrics
                                    .current_line(playback.progress_ms, playback.duration_ms)
                            })
                            .unwrap_or_else(|| args.idle_text.as_str());

                        let output = format_output(args.show_track, &playback, line);
                        maybe_print(&mut last_output, &output, false)?;
                    } else {
                        let output = cached
                            .as_ref()
                            .and_then(|cache| {
                                render_block(args.show_track, &playback, &cache.lyrics)
                            })
                            .unwrap_or_else(|| {
                                fallback_display(args.show_track, &playback, &args.idle_text)
                            });

                        maybe_print(&mut last_output, &output, true)?;
                    }
                }
            }
            Ok(None) => {
                maybe_print(&mut last_output, &args.idle_text, !args.pipe)?;
            }
            Err(err) => {
                log::info!("failed to refresh playback: {err:?}");
                maybe_print(&mut last_output, &args.idle_text, !args.pipe)?;
            }
        }

        sleep(poll).await;
    }
}

/// Formats a single-line lyric output.
fn format_output(show_track: bool, playback: &PlaybackState, line: &str) -> String {
    if show_track {
        let header = track_header(playback);
        format!("{} · {}", header, line)
    } else {
        line.to_string()
    }
}

/// Renders a multi-line lyric block with highlighting for the active line.
fn render_block(
    show_track: bool,
    playback: &PlaybackState,
    lyrics: &PreparedLyrics,
) -> Option<String> {
    let lines = lyrics.lines_vec();
    if lines.is_empty() {
        return None;
    }

    let highlight_idx = lyrics.highlight_index(playback.progress_ms, playback.duration_ms);
    let mut output = String::new();

    if show_track {
        let header = track_header(playback);
        output.push_str(&header);
        output.push_str("\n\n");
    }

    for (idx, line) in lines.iter().enumerate() {
        if Some(idx) == highlight_idx {
            output.push_str("> ");
        } else {
            output.push_str("  ");
        }
        output.push_str(line);
        if idx + 1 < lines.len() {
            output.push('\n');
        }
    }

    Some(output)
}

/// Builds the fallback text when no lyrics are available.
fn fallback_display(show_track: bool, playback: &PlaybackState, idle_text: &str) -> String {
    if show_track {
        let header = track_header(playback);
        format!("{}\n\n{}", header, idle_text)
    } else {
        idle_text.to_string()
    }
}

/// Returns a user-facing header describing the current track.
fn track_header(playback: &PlaybackState) -> String {
    let artists = playback.artists.join(", ");
    if artists.is_empty() {
        playback.track_name.clone()
    } else {
        format!("{} – {}", playback.track_name, artists)
    }
}

/// Cached lyrics for the currently tracked song.
struct CachedLyrics {
    track_key: String,
    lyrics: PreparedLyrics,
}

/// Prints a string if it differs from the previous output, optionally clearing the screen first.
fn maybe_print(last_output: &mut Option<String>, next: &str, clear_screen: bool) -> Result<()> {
    if last_output.as_deref() != Some(next) {
        if clear_screen {
            print!("\x1b[2J\x1b[H");
        }
        println!("{}", next);
        io::stdout().flush().context("failed to flush stdout")?;
        *last_output = Some(next.to_string());
    }
    Ok(())
}
