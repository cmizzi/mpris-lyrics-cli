#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackState {
    pub track_id: Option<String>,
    pub track_name: String,
    pub artists: Vec<String>,
    pub album_name: Option<String>,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub is_playing: bool,
}

impl PlaybackState {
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
