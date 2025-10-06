use std::str::FromStr;

use crate::lrclib::LrclibResponse;
use crate::spotify::LyricResponse;

pub struct PreparedLyrics {
    kind: LyricsKind,
}

enum LyricsKind {
    LineSynced(Vec<TimedLine>),
    Unsynced(Vec<String>),
    Empty,
}

#[derive(Clone)]
struct TimedLine {
    start_ms: u64,
    end_ms: Option<u64>,
    text: String,
}

impl PreparedLyrics {
    pub fn from_color_lyrics(response: LyricResponse) -> Self {
        let sync_type = response.sync_type.to_uppercase();

        match sync_type.as_str() {
            "LINE_SYNCED" | "SYLLABLE_SYNCED" | "WORD_SYNCED" => {
                let mut lines: Vec<TimedLine> = response
                    .lines
                    .into_iter()
                    .filter_map(|line| {
                        let text = line.words.trim().to_string();
                        if text.is_empty() {
                            return None;
                        }

                        let start = line.start_time_ms?;
                        Some(TimedLine {
                            start_ms: start,
                            end_ms: line.end_time_ms,
                            text,
                        })
                    })
                    .collect();

                if lines.is_empty() {
                    return Self {
                        kind: LyricsKind::Empty,
                    };
                }

                lines.sort_by_key(|line| line.start_ms);
                set_line_endings(&mut lines);

                Self {
                    kind: LyricsKind::LineSynced(lines),
                }
            }
            _ => {
                let unsynced: Vec<String> = response
                    .lines
                    .into_iter()
                    .map(|line| line.words.trim().to_string())
                    .filter(|text| !text.is_empty())
                    .collect();

                if unsynced.is_empty() {
                    Self {
                        kind: LyricsKind::Empty,
                    }
                } else {
                    Self {
                        kind: LyricsKind::Unsynced(unsynced),
                    }
                }
            }
        }
    }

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

    pub fn first_line(&self) -> Option<&str> {
        match &self.kind {
            LyricsKind::LineSynced(lines) => lines.first().map(|line| line.text.as_str()),
            LyricsKind::Unsynced(lines) => lines.first().map(|line| line.as_str()),
            LyricsKind::Empty => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self.kind, LyricsKind::Empty)
    }

    pub fn lines_vec(&self) -> Vec<String> {
        match &self.kind {
            LyricsKind::LineSynced(lines) => lines.iter().map(|line| line.text.clone()).collect(),
            LyricsKind::Unsynced(lines) => lines.clone(),
            LyricsKind::Empty => Vec::new(),
        }
    }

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

fn parse_timestamp(tag: &str) -> Option<u64> {
    let mut parts = tag.split(':');
    let minutes = parts.next()?;
    let seconds = parts.next()?;

    let minutes: u64 = minutes.parse().ok()?;
    let seconds = f64::from_str(seconds).ok()?;

    let total_ms = minutes * 60_000 + (seconds * 1000.0).round() as u64;
    Some(total_ms)
}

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
    use crate::spotify::{LyricLine, LyricResponse};

    fn sample_line_synced() -> LyricResponse {
        LyricResponse {
            sync_type: "LINE_SYNCED".to_string(),
            lines: vec![
                LyricLine {
                    start_time_ms: Some(0),
                    end_time_ms: Some(4000),
                    words: "First line".to_string(),
                },
                LyricLine {
                    start_time_ms: Some(4000),
                    end_time_ms: Some(8000),
                    words: "Second line".to_string(),
                },
            ],
        }
    }

    #[test]
    fn current_line_tracks_progress_for_synced_lyrics() {
        let prepared = PreparedLyrics::from_color_lyrics(sample_line_synced());

        assert_eq!(prepared.current_line(1500, 8000), Some("First line"));
        assert_eq!(prepared.current_line(6000, 8000), Some("Second line"));
    }

    #[test]
    fn first_line_fallback_for_synced_lyrics() {
        let prepared = PreparedLyrics::from_color_lyrics(sample_line_synced());
        assert_eq!(prepared.first_line(), Some("First line"));
    }

    #[test]
    fn unsynced_lyrics_are_evenly_distributed() {
        let response = LyricResponse {
            sync_type: "UNSYNCED".to_string(),
            lines: vec![
                LyricLine {
                    start_time_ms: None,
                    end_time_ms: None,
                    words: "Alpha".to_string(),
                },
                LyricLine {
                    start_time_ms: None,
                    end_time_ms: None,
                    words: "Beta".to_string(),
                },
                LyricLine {
                    start_time_ms: None,
                    end_time_ms: None,
                    words: "Gamma".to_string(),
                },
            ],
        };

        let prepared = PreparedLyrics::from_color_lyrics(response);
        assert_eq!(prepared.current_line(0, 9000), Some("Alpha"));
        assert_eq!(prepared.current_line(4500, 9000), Some("Beta"));
        assert_eq!(prepared.current_line(8999, 9000), Some("Gamma"));
    }

    #[test]
    fn empty_lyrics_yield_none() {
        let response = LyricResponse {
            sync_type: "LINE_SYNCED".to_string(),
            lines: vec![],
        };
        let prepared = PreparedLyrics::from_color_lyrics(response);
        assert!(prepared.is_empty());
        assert_eq!(prepared.current_line(0, 1000), None);
        assert_eq!(prepared.first_line(), None);
    }
}
