//! Asynchronous client for retrieving lyrics from the LRCLIB API.

use anyhow::{Context, Result};
use reqwest::StatusCode;
use serde::Deserialize;

use crate::lyrics::PreparedLyrics;
use crate::playback::PlaybackState;

/// Thin wrapper around `reqwest` that fetches lyrics data from LRCLIB.
pub struct LrclibClient {
    http: reqwest::Client,
}

impl LrclibClient {
    /// Builds a new client with a static user agent string.
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .user_agent("mpris-lyrics-cli/0.1.0 (https://github.com/cmizzi/mpris-lyrics-cli)")
                .build()
                .expect("failed to build LRCLIB client"),
        }
    }

    /// Retrieves lyrics for the provided playback state.
    ///
    /// Returns `Ok(None)` when LRCLIB has no data for the requested track, or
    /// when the playback metadata is insufficient to look up a song.
    pub async fn lyrics_for(&self, playback: &PlaybackState) -> Result<Option<PreparedLyrics>> {
        if playback.track_name.trim().is_empty() {
            return Ok(None);
        }

        let artist = playback.artists.first().cloned().unwrap_or_default();

        let mut query: Vec<(String, String)> = vec![
            ("track_name".to_string(), playback.track_name.clone()),
            ("artist_name".to_string(), artist),
        ];

        if let Some(album) = &playback.album_name {
            if !album.is_empty() {
                query.push(("album_name".to_string(), album.clone()));
            }
        }

        if playback.duration_ms > 0 {
            query.push((
                "duration".to_string(),
                format!("{}", playback.duration_ms / 1000),
            ));
        }

        let res = self
            .http
            .get("https://lrclib.net/api/get")
            .query(&query)
            .send()
            .await
            .context("failed to request LRCLIB lyrics")?;

        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }

        if !res.status().is_success() {
            return Err(anyhow::anyhow!(
                "LRCLIB request failed with status {}",
                res.status()
            ));
        }

        let payload: LrclibResponse = res
            .json()
            .await
            .context("failed to parse LRCLIB response")?;

        let prepared = PreparedLyrics::from_lrclib(&payload);
        if prepared.is_empty() {
            Ok(None)
        } else {
            Ok(Some(prepared))
        }
    }
}

#[derive(Debug, Deserialize)]
/// Minimal LRCLIB payload containing synced and unsynced lyrics variants.
pub struct LrclibResponse {
    #[serde(rename = "syncedLyrics")]
    /// Raw LRC formatted lyrics with per-line timestamps.
    pub synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    /// Fallback plain-text lyrics when no timestamps are available.
    pub plain_lyrics: Option<String>,
}
