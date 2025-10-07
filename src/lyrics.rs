//! Helpers for normalising and presenting lyric data.

use std::str::FromStr;

use crate::lrclib::LrclibResponse;

/// Representation of lyrics ready for playback highlighting.
pub struct PreparedLyrics {
    kind: LyricsKind,
}

enum LyricsKind {
    LineSynced(Vec<TimedLine>),
    Unsynced(Vec<String>),
    Empty,
}

#[derive(Clone)]
/// Single lyric line with optional timing metadata.
struct TimedLine {
    start_ms: u64,
    end_ms: Option<u64>,
    text: String,
}

impl PreparedLyrics {
    /// Returns the lyric line that should be highlighted for the given
    /// progress.
    ///
    /// `progress_ms` is the current playback position, and `duration_ms` is the
    /// total track length. The fallback behaviour for unsynced lyrics uses the
    /// duration to interpolate progress between lines.
    pub fn current_line<'a>(&'a self, progress_ms: u64, duration_ms: u64) -> Option<&'a str> {
        match &self.kind {
            LyricsKind::LineSynced(lines) => {
                let idx = self.highlight_index(progress_ms, duration_ms)?;
                lines.get(idx).map(|line| line.text.as_str())
            }
            LyricsKind::Unsynced(lines) => {
                let idx = self.highlight_index(progress_ms, duration_ms)?;
                lines.get(idx).map(|line| line.as_str())
            }
            LyricsKind::Empty => None,
        }
    }

    /// Indicates whether any lyrics were found for the track.
    pub fn is_empty(&self) -> bool {
        matches!(self.kind, LyricsKind::Empty)
    }

    /// Returns all lyric lines in display order.
    pub fn lines_vec(&self) -> Vec<String> {
        match &self.kind {
            LyricsKind::LineSynced(lines) => lines.iter().map(|line| line.text.clone()).collect(),
            LyricsKind::Unsynced(lines) => lines.clone(),
            LyricsKind::Empty => Vec::new(),
        }
    }

    /// Calculates which lyric index should be highlighted.
    pub fn highlight_index(&self, progress_ms: u64, duration_ms: u64) -> Option<usize> {
        match &self.kind {
            LyricsKind::LineSynced(lines) => {
                if lines.is_empty() {
                    return None;
                }

                for (idx, line) in lines.iter().enumerate() {
                    let next_start = lines.get(idx + 1).map(|l| l.start_ms).or(line.end_ms);
                    let fallback_end = if duration_ms > line.start_ms {
                        duration_ms
                    } else {
                        line.start_ms.saturating_add(2000)
                    };
                    let end = next_start.unwrap_or(fallback_end);

                    if progress_ms >= line.start_ms && progress_ms < end {
                        return Some(idx);
                    }
                }

                Some(lines.len() - 1)
            }
            LyricsKind::Unsynced(lines) => {
                if lines.is_empty() {
                    return None;
                }

                if duration_ms == 0 {
                    return Some(0);
                }

                let segments = lines.len();
                let segment_ms = (duration_ms as f64 / segments as f64).max(1.0);
                let index = ((progress_ms as f64 / segment_ms).floor() as usize).min(segments - 1);
                Some(index)
            }
            LyricsKind::Empty => None,
        }
    }

    /// Builds a prepared set of lyrics from the LRCLIB API payload.
    pub fn from_lrclib(response: &LrclibResponse) -> Self {
        if let Some(ref lrc) = response.synced_lyrics {
            let mut lines = parse_lrc(lrc);
            if !lines.is_empty() {
                lines.sort_by_key(|line| line.start_ms);
                set_line_endings(&mut lines);
                return Self {
                    kind: LyricsKind::LineSynced(lines),
                };
            }
        }

        if let Some(ref plain) = response.plain_lyrics {
            let unsynced = plain
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| line.to_string())
                .collect::<Vec<_>>();
            if !unsynced.is_empty() {
                return Self {
                    kind: LyricsKind::Unsynced(unsynced),
                };
            }
        }

        Self {
            kind: LyricsKind::Empty,
        }
    }
}

#[cfg(test)]
impl PreparedLyrics {
    /// Returns the first lyric line when running in tests.
    pub fn first_line(&self) -> Option<&str> {
        match &self.kind {
            LyricsKind::LineSynced(lines) => lines.first().map(|line| line.text.as_str()),
            LyricsKind::Unsynced(lines) => lines.first().map(|line| line.as_str()),
            LyricsKind::Empty => None,
        }
    }
}

/// Parses an LRCLIB synced lyric block into individual timed lines.
fn parse_lrc(lrc: &str) -> Vec<TimedLine> {
    let mut lines = Vec::new();

    for raw in lrc.lines() {
        let mut rest = raw.trim();
        if rest.is_empty() {
            continue;
        }

        let mut timestamps = Vec::new();

        while let Some(end) = rest.find(']') {
            if !rest.starts_with('[') {
                break;
            }
            let tag = &rest[1..end];
            if let Some(ms) = parse_timestamp(tag) {
                timestamps.push(ms);
            }
            rest = rest[end + 1..].trim_start();
        }

        let text = rest.trim();
        if text.is_empty() {
            continue;
        }

        for start_ms in timestamps {
            lines.push(TimedLine {
                start_ms,
                end_ms: None,
                text: text.to_string(),
            });
        }
    }

    lines
}

/// Converts an LRC-style timestamp into milliseconds.
fn parse_timestamp(tag: &str) -> Option<u64> {
    let mut parts = tag.split(':');
    let minutes = parts.next()?;
    let seconds = parts.next()?;

    let minutes: u64 = minutes.parse().ok()?;
    let seconds = f64::from_str(seconds).ok()?;

    let total_ms = minutes * 60_000 + (seconds * 1000.0).round() as u64;
    Some(total_ms)
}

/// Populates missing end timestamps using the start of the next line.
fn set_line_endings(lines: &mut [TimedLine]) {
    for idx in 0..lines.len() {
        if lines[idx].end_ms.is_none() {
            if let Some(next) = lines.get(idx + 1) {
                lines[idx].end_ms = Some(next.start_ms);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_line_synced() -> PreparedLyrics {
        PreparedLyrics {
            kind: LyricsKind::LineSynced(vec![
                TimedLine {
                    start_ms: 0,
                    end_ms: Some(4000),
                    text: "First line".to_string(),
                },
                TimedLine {
                    start_ms: 4000,
                    end_ms: Some(8000),
                    text: "Second line".to_string(),
                },
            ]),
        }
    }

    #[test]
    fn current_line_tracks_progress_for_synced_lyrics() {
        let prepared = sample_line_synced();

        assert_eq!(prepared.current_line(1500, 8000), Some("First line"));
        assert_eq!(prepared.current_line(6000, 8000), Some("Second line"));
    }

    #[test]
    fn first_line_fallback_for_synced_lyrics() {
        let prepared = sample_line_synced();
        assert_eq!(prepared.first_line(), Some("First line"));
    }

    #[test]
    fn unsynced_lyrics_are_evenly_distributed() {
        let prepared = PreparedLyrics {
            kind: LyricsKind::Unsynced(vec![
                "Alpha".to_string(),
                "Beta".to_string(),
                "Gamma".to_string(),
            ]),
        };
        assert_eq!(prepared.current_line(0, 9000), Some("Alpha"));
        assert_eq!(prepared.current_line(4500, 9000), Some("Beta"));
        assert_eq!(prepared.current_line(8999, 9000), Some("Gamma"));
    }

    #[test]
    fn empty_lyrics_yield_none() {
        let prepared = PreparedLyrics {
            kind: LyricsKind::Empty,
        };
        assert!(prepared.is_empty());
        assert_eq!(prepared.current_line(0, 1000), None);
        assert_eq!(prepared.first_line(), None);
    }
}
