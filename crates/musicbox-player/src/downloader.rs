use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use musicbox_core::{Song, is_lossless_level, music_quality_to_level};
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::error::{PlayerError, Result};

/// Infers `.flac` or `.mp3` extension matching `NEMbox/cache.py:infer_cache_extension`.
pub fn infer_extension(
    url: &str,
    song_type: &str,
    level: &str,
    configured_quality: Option<&serde_json::Value>,
) -> &'static str {
    if song_type.eq_ignore_ascii_case("flac") {
        return ".flac";
    }
    if let Ok(parsed) = Url::parse(url) {
        let path_lower = parsed.path().to_ascii_lowercase();
        if path_lower.ends_with(".flac") {
            return ".flac";
        }
        if path_lower.ends_with(".mp3") {
            return ".mp3";
        }
    } else if url.to_ascii_lowercase().contains(".flac") {
        return ".flac";
    }
    if is_lossless_level(level) {
        return ".flac";
    }
    if let Some(q) = configured_quality
        && is_lossless_level(&music_quality_to_level(q))
    {
        return ".flac";
    }
    ".mp3"
}

pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect()
}

/// Streams a remote audio URL directly to `dest_dir/<artist>-<song><ext>`.
pub async fn download_song_to_dir(
    client: &reqwest::Client,
    song: &Song,
    dest_dir: &Path,
    separator: &str,
) -> Result<PathBuf> {
    if song.mp3_url.is_empty() {
        return Err(PlayerError::Api("无播放链接".into()));
    }
    tokio::fs::create_dir_all(dest_dir).await?;
    let ext = infer_extension(&song.mp3_url, &song.song_type, &song.level, None);
    let raw_name = format!("{}{separator}{}{ext}", song.artist, song.song_name);
    let filename = sanitize_filename(&raw_name);
    let filepath = dest_dir.join(filename);
    let tmp_path = dest_dir.join(format!(".{}.part", sanitize_filename(&raw_name)));

    let resp = client
        .get(&song.mp3_url)
        .timeout(std::time::Duration::from_secs(120))
        .send()
        .await
        .map_err(|e| PlayerError::Api(e.to_string()))?
        .error_for_status()
        .map_err(|e| PlayerError::Api(e.to_string()))?;

    let mut file = tokio::fs::File::create(&tmp_path).await?;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| PlayerError::Api(e.to_string()))?;
        file.write_all(&bytes).await?;
    }
    file.flush().await?;
    drop(file);
    tokio::fs::rename(&tmp_path, &filepath).await?;
    Ok(filepath)
}
