/// LRC parser and bilingual lyric synchronizer.
#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct SyncedLyrics {
    pub lines: Vec<LyricLine>,
}

/// Filter out word-by-word JSON metadata lines (e.g. `{"t":14000,"c":[...]}`).
pub fn parse_raw_lyric_lines(raw: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split('\n')
        .filter(|line| !line.trim_start().starts_with('{'))
        .map(str::to_owned)
        .collect()
}

/// Parse timestamped LRC lines and optionally merge translated lyrics (`tlyric`).
pub fn build_synced_lyrics(lyrics: &[String], tlyrics: &[String], show_translation: bool) -> SyncedLyrics {
    let orig = parse_lrc(lyrics);
    if !show_translation || tlyrics.is_empty() {
        return SyncedLyrics { lines: orig };
    }
    let trans = parse_lrc(tlyrics);
    if trans.is_empty() {
        return SyncedLyrics { lines: orig };
    }

    let merged = orig
        .into_iter()
        .map(|line| {
            // Find closest translated line within 0.6s
            let matched = trans.iter().find(|t| (t.time_secs - line.time_secs).abs() < 0.6);
            let text = match matched {
                Some(t) if !t.text.is_empty() && !line.text.is_empty() => {
                    format!("{} || {}", t.text, line.text)
                }
                Some(t) if !t.text.is_empty() => t.text.clone(),
                _ => line.text,
            };
            LyricLine {
                time_secs: line.time_secs,
                text,
            }
        })
        .collect();

    SyncedLyrics { lines: merged }
}

impl SyncedLyrics {
    /// Returns `Some((index, current_lyric, next_lyric))` for playback time `now_secs` with 0.5s lead offset.
    pub fn at_time_indexed(&self, now_secs: f64) -> Option<(usize, &str, &str)> {
        if self.lines.is_empty() {
            return None;
        }
        let target = now_secs + 0.5;
        let idx = self
            .lines
            .partition_point(|l| l.time_secs <= target)
            .saturating_sub(1);
        let cur = self.lines.get(idx).map(|l| l.text.as_str()).unwrap_or("");
        let next = self
            .lines
            .get(idx + 1)
            .map(|l| l.text.as_str())
            .unwrap_or("");
        Some((idx, cur, next))
    }

    /// Returns `(current_lyric, next_lyric)` for playback time `now_secs` with 0.5s lead offset.
    pub fn at_time(&self, now_secs: f64) -> (&str, &str) {
        match self.at_time_indexed(now_secs) {
            Some((_, cur, next)) => (cur, next),
            None => ("", ""),
        }
    }
}

fn parse_lrc(lines: &[String]) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in lines {
        let mut rest = line.as_str();
        let mut timestamps = Vec::new();

        while let Some(after_open) = rest.strip_prefix('[') {
            if let Some(close_pos) = after_open.find(']') {
                let tag = &after_open[..close_pos];
                if let Some(secs) = parse_timestamp(tag) {
                    timestamps.push(secs);
                    rest = &after_open[close_pos + 1..];
                    continue;
                }
            }
            break;
        }

        let text = rest.trim().to_owned();
        for t in timestamps {
            out.push(LyricLine {
                time_secs: t,
                text: text.clone(),
            });
        }
    }
    out.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    out
}

fn parse_timestamp(tag: &str) -> Option<f64> {
    let (mm, ss_part) = tag.split_once(':')?;
    let mins: u64 = mm.parse().ok()?;
    let secs: f64 = ss_part.parse().ok()?;
    Some(mins as f64 * 60.0 + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_json_metadata_lines() {
        let raw = "{\"t\":0,\"c\":[]}\n[00:01.50]Hello\n[00:05.00]World";
        let lines = parse_raw_lyric_lines(raw);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "[00:01.50]Hello");
    }

    #[test]
    fn test_synced_bilingual_lookup() {
        let lrc = vec![
            "[00:01.00]Hello".into(),
            "[00:05.00]World".into(),
        ];
        let tlrc = vec![
            "[00:01.00]你好".into(),
            "[00:05.00]世界".into(),
        ];
        let synced = build_synced_lyrics(&lrc, &tlrc, true);
        assert_eq!(synced.at_time(2.0), ("你好 || Hello", "世界 || World"));
        assert_eq!(synced.at_time(6.0), ("世界 || World", ""));
    }
}
