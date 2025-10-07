//! Types describing the state of the currently playing track.

#[derive(Clone, Debug, PartialEq)]
/// Snapshot of playback metadata retrieved from an MPRIS player.
pub struct PlaybackState {
    /// Unique identifier for the track (if exposed by the player).
    pub track_id: Option<String>,
    /// Human-readable track title.
    pub track_name: String,
    /// List of contributing artists for display purposes.
    pub artists: Vec<String>,
    /// Album title, if known.
    pub album_name: Option<String>,
    /// Current playback progress in milliseconds.
    pub progress_ms: u64,
    /// Total track duration in milliseconds.
    pub duration_ms: u64,
    /// Whether the player is currently playing (as opposed to paused).
    pub is_playing: bool,
}

impl PlaybackState {
    /// Returns a stable key used to cache lyrics for the active track.
    ///
    /// Prefers the track identifier when provided, otherwise falls back to a
    /// combination of track and album names.
    pub fn cache_key(&self) -> String {
        if let Some(id) = &self.track_id {
            if !id.is_empty() {
                return id.clone();
            }
        }
        format!(
            "{}|{}",
            self.track_name,
            self.album_name.as_deref().unwrap_or("")
        )
    }
}
