//! Helpers for talking to desktop media players through the MPRIS DBus API.

use crate::playback::PlaybackState;

#[cfg(target_os = "linux")]
use anyhow::{Context, Result};
#[cfg(target_os = "linux")]
use mpris::{PlaybackStatus, PlayerFinder};

#[cfg(not(target_os = "linux"))]
use anyhow::{Result, anyhow};

#[cfg(target_os = "linux")]
/// MPRIS-backed playback client available on Linux systems.
pub struct MprisClient {
    player_name: String,
}

#[cfg(target_os = "linux")]
impl MprisClient {
    /// Creates a new client bound to the provided MPRIS player name.
    pub fn new(player_name: String) -> Result<Self> {
        Ok(Self { player_name })
    }

    /// Fetches the current playback state for the configured MPRIS player.
    ///
    /// Returns `Ok(None)` when the player is not available on the session
    /// bus, or when mandatory metadata fields are missing.
    pub async fn current_playback(&self) -> Result<Option<PlaybackState>> {
        let finder = PlayerFinder::new().context("failed to connect to MPRIS bus")?;
        let player = match finder.find_by_name(&self.player_name) {
            Ok(player) => player,
            Err(_) => return Ok(None),
        };

        let status = player
            .get_playback_status()
            .context("failed to read MPRIS playback status")?;

        let metadata = player
            .get_metadata()
            .context("failed to read MPRIS metadata")?;

        let title = metadata
            .title()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty());

        let title = match title {
            Some(t) => t,
            None => return Ok(None),
        };

        let artists = metadata
            .artists()
            .map(|list| list.iter().map(|s| s.to_string()).collect())
            .unwrap_or_else(Vec::new);

        let album = metadata
            .album_name()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());

        let duration_ms = metadata
            .length()
            .map(|dur| (dur.as_micros() / 1000) as u64)
            .unwrap_or(0);

        let progress_ms = player
            .get_position()
            .map(|dur| (dur.as_micros() / 1000) as u64)
            .unwrap_or(0);

        let track_id = metadata.track_id().map(|s| s.to_string());

        Ok(Some(PlaybackState {
            track_id,
            track_name: title,
            artists,
            album_name: album,
            progress_ms,
            duration_ms,
            is_playing: matches!(status, PlaybackStatus::Playing),
        }))
    }
}

#[cfg(not(target_os = "linux"))]
/// Placeholder client for non-Linux platforms where MPRIS is unavailable.
pub struct MprisClient {
    _player_name: String,
}

#[cfg(not(target_os = "linux"))]
impl MprisClient {
    /// Creates a stub client that carries the requested player name.
    pub fn new(player_name: String) -> Result<Self> {
        Ok(Self {
            _player_name: player_name,
        })
    }

    /// Always returns an error because MPRIS is Linux-only.
    pub async fn current_playback(&self) -> Result<Option<PlaybackState>> {
        Err(anyhow!("MPRIS is only supported on Linux"))
    }
}
