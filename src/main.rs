mod cookie;
mod lrclib;
mod lyrics;
mod mpris;
mod playback;
mod spotify;

use std::env;
use std::io::{self, Write};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use clap::{Parser, ValueEnum};
use cookie::parse_cookie_header;
use log::{debug, info};
use lyrics::PreparedLyrics;
use playback::PlaybackState;
use spotify::SpotifyClient;

use lrclib::LrclibClient;
use mpris::MprisClient;
use tokio::time::sleep;

#[derive(Copy, Clone, Debug, ValueEnum, Eq, PartialEq)]
enum Source {
    #[clap(alias = "spotify")]
    SpotifyWeb,
    #[clap(alias = "mpris")]
    Mpris,
}

#[derive(Debug, Parser)]
#[command(author, version, about = "Stream Spotify lyrics in your terminal", long_about = None)]
struct Cli {
    /// Playback source
    #[arg(long, value_enum, default_value_t = Source::SpotifyWeb)]
    source: Source,

    /// Value of the Spotify `sp_dc` cookie (use env var SPOTIFY_SP_DC as an alternative)
    #[arg(long = "sp-dc")]
    sp_dc: Option<String>,

    /// Optional value of the Spotify `sp_key` cookie (use env var SPOTIFY_SP_KEY)
    #[arg(long = "sp-key")]
    sp_key: Option<String>,

    /// Raw Cookie header copied from open.spotify.com (use env var SPOTIFY_COOKIE)
    #[arg(long = "cookie")]
    cookie: Option<String>,

    /// MPRIS player name (e.g. spotify, spotifyd)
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

    /// Include track title and artists before the lyric line
    #[arg(long)]
    show_track: bool,

    /// Emit only the current lyric line (suitable for piping into other tools)
    #[arg(long)]
    pipe: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    pretty_env_logger::init();

    let args = Cli::parse();
    match args.source {
        Source::SpotifyWeb => run_spotify(&args).await,
        Source::Mpris => run_mpris(&args).await,
    }
}

async fn run_spotify(args: &Cli) -> Result<()> {
    let cookie_header = args
        .cookie
        .clone()
        .or_else(|| env::var("SPOTIFY_COOKIE").ok());

    let cookie_values = cookie_header
        .as_deref()
        .map(parse_cookie_header)
        .unwrap_or_default();
    let cookie_sp_dc = cookie_values.sp_dc;
    let cookie_sp_key = cookie_values.sp_key;

    let sp_dc = args
        .sp_dc
        .clone()
        .or_else(|| env::var("SPOTIFY_SP_DC").ok())
        .or(cookie_sp_dc)
        .ok_or_else(|| {
            anyhow!(
                "missing Spotify sp_dc cookie; provide it with --sp-dc, --cookie, or SPOTIFY_SP_DC"
            )
        })?;

    let sp_key = args
        .sp_key
        .clone()
        .or_else(|| env::var("SPOTIFY_SP_KEY").ok())
        .or(cookie_sp_key);

    let client = match cookie_header {
        Some(raw_cookie) => {
            SpotifyClient::with_cookie_bundle(sp_dc, sp_key.clone(), Some(raw_cookie))?
        }
        None => SpotifyClient::with_cookies(sp_dc, sp_key)?,
    };

    if args.once {
        run_once_spotify(client, args).await
    } else {
        stream_loop_spotify(client, args).await
    }
}

async fn run_once_spotify(client: SpotifyClient, args: &Cli) -> Result<()> {
    let playback = match client.current_playback().await? {
        Some(playback) => playback,
        None => {
            println!("{}", args.idle_text);
            return Ok(());
        }
    };

    let prepared = fetch_prepared_lyrics(&client, &playback).await?;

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

async fn stream_loop_spotify(client: SpotifyClient, args: &Cli) -> Result<()> {
    let poll = Duration::from_millis(args.poll_ms.max(200));
    let mut cached: Option<CachedLyrics> = None;
    let mut last_output: Option<String> = None;

    loop {
        match client.current_playback().await {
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
                        cached = match fetch_prepared_lyrics(&client, &playback).await? {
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
                info!("failed to refresh playback: {err:?}");
                maybe_print(&mut last_output, &args.idle_text, !args.pipe)?;
            }
        }

        sleep(poll).await;
    }
}

async fn run_mpris(args: &Cli) -> Result<()> {
    let client = MprisClient::new(args.mpris_player.clone())?;
    let lrclib = LrclibClient::new();

    if args.once {
        run_once_mpris(&client, &lrclib, args).await
    } else {
        stream_loop_mpris(&client, &lrclib, args).await
    }
}

async fn run_once_mpris(client: &MprisClient, lrclib: &LrclibClient, args: &Cli) -> Result<()> {
    let playback = match client.current_playback().await? {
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

async fn stream_loop_mpris(client: &MprisClient, lrclib: &LrclibClient, args: &Cli) -> Result<()> {
    let poll = Duration::from_millis(args.poll_ms.max(200));
    let mut cached: Option<CachedLyrics> = None;
    let mut last_output: Option<String> = None;

    loop {
        match client.current_playback().await {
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
                info!("failed to refresh playback: {err:?}");
                maybe_print(&mut last_output, &args.idle_text, !args.pipe)?;
            }
        }

        sleep(poll).await;
    }
}

async fn fetch_prepared_lyrics(
    client: &SpotifyClient,
    playback: &PlaybackState,
) -> Result<Option<PreparedLyrics>> {
    let track_id = playback
        .track_id
        .as_ref()
        .ok_or_else(|| anyhow!("current playback missing track id"))?;

    match client.lyrics(track_id).await? {
        Some(response) => {
            let prepared = PreparedLyrics::from_color_lyrics(response);
            if prepared.is_empty() {
                Ok(None)
            } else {
                Ok(Some(prepared))
            }
        }
        None => Ok(None),
    }
}

fn format_output(show_track: bool, playback: &PlaybackState, line: &str) -> String {
    if show_track {
        let header = track_header(playback);
        format!("{} · {}", header, line)
    } else {
        line.to_string()
    }
}

struct CachedLyrics {
    track_key: String,
    lyrics: PreparedLyrics,
}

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

fn fallback_display(show_track: bool, playback: &PlaybackState, idle_text: &str) -> String {
    if show_track {
        let header = track_header(playback);
        format!("{}\n\n{}", header, idle_text)
    } else {
        idle_text.to_string()
    }
}

fn track_header(playback: &PlaybackState) -> String {
    let artists = playback.artists.join(", ");
    if artists.is_empty() {
        playback.track_name.clone()
    } else {
        format!("{} – {}", playback.track_name, artists)
    }
}
