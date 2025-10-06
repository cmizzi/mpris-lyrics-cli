use anyhow::{Context, Result};
use mpris::{PlaybackStatus, PlayerFinder};

use crate::playback::PlaybackState;

pub struct MprisClient {
    player_name: String,
}

impl MprisClient {
    pub fn new(player_name: String) -> Result<Self> {
        Ok(Self { player_name })
    }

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
