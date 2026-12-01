use serde_json::Value;

use crate::models::{Album, Artist, Playlist, Song};

pub fn media_duration_seconds(url_info: &Value) -> u64 {
    url_info
        .get("time")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
        .unwrap_or(0)
        / 1000
}

fn song_url_by_id(sid: u64) -> (String, String) {
    (
        format!("http://music.163.com/song/media/outer/url?id={sid}.mp3"),
        "LD 128k".into(),
    )
}

pub fn parse_song_url(song: &Value) -> (String, String) {
    let sid = song.get("id").and_then(Value::as_u64).unwrap_or(0);
    if let Some(url_val) = song.get("url") {
        let Some(url) = url_val.as_str().filter(|s| !s.is_empty()) else {
            return song_url_by_id(sid);
        };
        let level = song
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_uppercase();
        let song_type = song
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_uppercase();

        if matches!(level.as_str(), "LOSSLESS" | "HIRES" | "JYMASTER") && !song_type.is_empty() {
            return (url.to_owned(), format!("{level} {song_type}"));
        }
        if song_type == "FLAC" && !level.is_empty() {
            return (url.to_owned(), format!("{level} FLAC"));
        }
        if song_type == "FLAC" {
            return (url.to_owned(), "LOSSLESS FLAC".into());
        }
        let br = song.get("br").and_then(Value::as_u64).unwrap_or(0);
        if br >= 999_000 {
            return (url.to_owned(), "LOSSLESS".into());
        }
        let quality = if br >= 320_000 {
            "HD"
        } else if br >= 192_000 {
            "MD"
        } else {
            "LD"
        };
        return (url.to_owned(), format!("{quality} {}k", br / 1000));
    }
    song_url_by_id(sid)
}

pub fn parse_song_album(song: &Value) -> (String, Value) {
    if let Some(al) = song.get("al") {
        if let Some(obj) = al.as_object() {
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("未知专辑")
                .to_owned();
            let id = obj.get("id").cloned().unwrap_or(Value::String(String::new()));
            return (name, id);
        }
        return ("未知专辑".into(), Value::String(String::new()));
    }
    if let Some(album) = song.get("album") {
        if let Some(obj) = album.as_object() {
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("未知专辑")
                .to_owned();
            let id = obj.get("id").cloned().unwrap_or(Value::String(String::new()));
            return (name, id);
        }
        return ("未知专辑".into(), Value::String(String::new()));
    }
    ("未知专辑".into(), Value::String(String::new()))
}

pub fn parse_song_artist(song: &Value) -> String {
    if let Some(ar) = song.get("ar").and_then(Value::as_array) {
        let names: Vec<&str> = ar
            .iter()
            .filter_map(|a| a.get("name").and_then(Value::as_str))
            .collect();
        let joined = names.join(", ");
        if !joined.is_empty() {
            return joined;
        }
        if let Some(pc_ar) = song.get("pc").and_then(|pc| pc.get("ar")) {
            return pc_ar
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| "未知艺术家".into());
        }
        return joined;
    }
    if let Some(artists) = song.get("artists").and_then(Value::as_array) {
        let names: Vec<&str> = artists
            .iter()
            .filter_map(|a| a.get("name").and_then(Value::as_str))
            .collect();
        return names.join(", ");
    }
    "未知艺术家".into()
}

pub fn parse_songs(raw_songs: &[Value]) -> Vec<Song> {
    let mut out = Vec::with_capacity(raw_songs.len());
    for song in raw_songs {
        let (url, quality) = parse_song_url(song);
        if url.is_empty() {
            continue;
        }
        let song_id = match song.get("id").and_then(Value::as_u64) {
            Some(id) => id,
            None => continue,
        };
        let (album_name, album_id) = parse_song_album(song);
        let duration_ms = song
            .get("dt")
            .and_then(Value::as_u64)
            .or_else(|| song.get("duration").and_then(Value::as_u64))
            .unwrap_or(0);

        out.push(Song {
            song_id,
            artist: parse_song_artist(song),
            song_name: song
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            album_name,
            album_id,
            mp3_url: url,
            song_type: song
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            level: song
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            duration: duration_ms / 1000,
            quality,
            audio_quality: String::new(),
            expires: song.get("expires").and_then(Value::as_i64).unwrap_or(-1),
            get_time: song.get("get_time").and_then(Value::as_f64).unwrap_or(0.0),
            free_trial: song
                .get("free_trial")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            media_duration: song
                .get("media_duration")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            cache: None,
            lyric: Vec::new(),
            tlyric: Vec::new(),
        });
    }
    out
}

pub fn parse_cloud_songs(data: &[Value]) -> Vec<Value> {
    data.iter()
        .filter_map(|item| {
            let song = item
                .get("simpleSong")
                .or_else(|| item.get("song"))
                .or_else(|| item.get("simple_song"))
                .unwrap_or(item);
            if song.get("id").and_then(Value::as_u64).is_some() {
                Some(song.clone())
            } else {
                None
            }
        })
        .collect()
}

pub fn parse_artists(artists: &[Value]) -> Vec<Artist> {
    artists
        .iter()
        .filter_map(|a| {
            let artist_id = a.get("id")?.as_u64()?;
            let artists_name = a.get("name")?.as_str()?.to_owned();
            let alias = a
                .get("alias")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            Some(Artist {
                artist_id,
                artists_name,
                alias,
            })
        })
        .collect()
}

pub fn parse_albums(albums: &[Value]) -> Vec<Album> {
    albums
        .iter()
        .filter_map(|a| {
            let album_id = a.get("id")?.as_u64()?;
            let albums_name = a.get("name")?.as_str()?.to_owned();
            let artists_name = a
                .get("artist")
                .and_then(|ar| ar.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("未知艺术家")
                .to_owned();
            Some(Album {
                album_id,
                albums_name,
                artists_name,
            })
        })
        .collect()
}

pub fn parse_playlists(playlists: &[Value]) -> Vec<Playlist> {
    playlists
        .iter()
        .filter_map(|p| {
            let playlist_id = p.get("id")?.as_u64()?;
            let playlist_name = p.get("name")?.as_str()?.to_owned();
            let creator_name = p
                .get("creator")
                .and_then(|c| c.get("nickname"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            Some(Playlist {
                playlist_id,
                playlist_name,
                creator_name,
            })
        })
        .collect()
}
