use anyhow::{Context, Result};
use reqwest::StatusCode;
use serde::Deserialize;

use crate::lyrics::PreparedLyrics;
use crate::playback::PlaybackState;

pub struct LrclibClient {
    http: reqwest::Client,
}

impl LrclibClient {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .user_agent("spotify-lyrics-cli/0.1.0")
                .build()
                .expect("failed to build LRCLIB client"),
        }
    }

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
pub struct LrclibResponse {
    #[serde(rename = "syncedLyrics")]
    pub synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    pub plain_lyrics: Option<String>,
}
