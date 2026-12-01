use std::path::PathBuf;
use std::time::Duration;

use musicbox_core::qr::render_qr_ascii;
use musicbox_core::{
    AppPaths, Config, NetEaseApi, Song, Storage, is_supported_music_quality,
    supported_quality_inputs,
};
use musicbox_daemon::{
    ClientError, MusicboxDaemon, is_daemon_running, send_request, spawn_daemon, stop_daemon,
};
use musicbox_player::downloader::download_song_to_dir;
use serde_json::{Value, json};

use crate::args::{
    AuthCommands, Commands, ConfigCommands, DaemonAction, DownloadArgs, PlayArgs, PlaylistCommands,
    QueueCommands, RecommendTarget, SearchTypeArg, SongCommands,
};
use crate::output::{
    CliContext, EXIT_CONFIRM_REQUIRED, EXIT_DAEMON_NOT_RUNNING, EXIT_GENERIC, EXIT_INVALID_ARGS,
    EXIT_NOT_LOGGED_IN, EXIT_OK, error_type_to_exit_code,
};

const RPC_TIMEOUT: Duration = Duration::from_secs(10);
const SPAWN_TIMEOUT: Duration = Duration::from_secs(8);

pub async fn dispatch(
    paths: &AppPaths,
    api: &NetEaseApi,
    ctx: CliContext,
    cmd: Commands,
) -> i32 {
    match cmd {
        Commands::Search {
            keyword,
            search_type,
            limit,
        } => cmd_search(api, ctx, &keyword, search_type, limit).await,
        Commands::Song { sub } => match sub {
            SongCommands::Info { id } => cmd_song_info(api, ctx, id).await,
            SongCommands::Url { id, quality } => cmd_song_url(api, ctx, id, quality).await,
        },
        Commands::Playlist { sub } => match sub {
            PlaylistCommands::Show { id } => cmd_playlist_show(api, ctx, id).await,
        },
        Commands::Toplist { index } => cmd_toplist(api, ctx, index).await,
        Commands::Recommend { target, limit } => cmd_recommend(api, ctx, target, limit).await,
        Commands::Fm => cmd_fm(api, ctx).await,
        Commands::Comments { id, limit } => cmd_comments(api, ctx, id, limit).await,
        Commands::Like { id } => cmd_like(api, ctx, id).await,
        Commands::Artist { id, limit } => cmd_artist(api, ctx, id, limit).await,
        Commands::Album { id, limit } => cmd_album(api, ctx, id, limit).await,
        Commands::Auth { sub } => match sub {
            AuthCommands::Status => cmd_auth_status(paths, api, ctx).await,
            AuthCommands::Login { no_wait, check } => {
                cmd_auth_login(paths, api, ctx, no_wait, check).await
            }
            AuthCommands::Logout { yes } => cmd_auth_logout(api, ctx, yes).await,
        },
        Commands::Config { sub } => match sub {
            ConfigCommands::Get { key } => cmd_config_get(paths, ctx, &key),
            ConfigCommands::List => cmd_config_list(paths, ctx),
        },
        Commands::Download(args) => cmd_download(api, ctx, args).await,
        Commands::Play(args) => cmd_play(paths, api, ctx, args).await,
        Commands::Pause => rpc_status(paths, ctx, "player.pause", json!({})).await,
        Commands::Resume => rpc_status(paths, ctx, "player.resume", json!({})).await,
        Commands::Toggle => rpc_status(paths, ctx, "player.toggle", json!({})).await,
        Commands::Stop => rpc_status(paths, ctx, "player.stop", json!({})).await,
        Commands::Next { n } => rpc_status(paths, ctx, "player.next", json!({ "n": n })).await,
        Commands::Prev { n } => rpc_status(paths, ctx, "player.prev", json!({ "n": n })).await,
        Commands::Volume { value } => cmd_volume(paths, ctx, &value).await,
        Commands::Mode { mode } => {
            rpc_status(paths, ctx, "player.mode", json!({ "mode": mode.as_str() })).await
        }
        Commands::Seek { position } => cmd_seek(paths, ctx, &position).await,
        Commands::Status => rpc_status(paths, ctx, "player.status", json!({})).await,
        Commands::Lyrics { .. } => cmd_lyrics(paths, ctx).await,
        Commands::Queue { sub } => match sub {
            QueueCommands::List => rpc_queue(paths, ctx, "queue.list", json!({})).await,
            QueueCommands::Add { ids } => {
                rpc_queue(paths, ctx, "queue.add", json!({ "ids": ids })).await
            }
            QueueCommands::Play { index } => {
                rpc_status(paths, ctx, "queue.play", json!({ "index": index })).await
            }
            QueueCommands::Clear { yes } => {
                if !yes {
                    return ctx.emit_err(
                        "confirmation_required",
                        "清空播放队列将丢弃当前队列，需确认后执行",
                        Some("musicbox queue clear --yes"),
                        EXIT_CONFIRM_REQUIRED,
                    );
                }
                rpc_queue(paths, ctx, "queue.clear", json!({})).await
            }
        },
        Commands::Daemon { action } => cmd_daemon(paths, ctx, action).await,
    }
}

fn format_song_line(s: &Song) -> String {
    format!("{}\t{} — {}", s.song_id, s.song_name, s.artist)
}

fn format_songs_human(songs: &[Song]) -> String {
    if songs.is_empty() {
        "(无结果)".into()
    } else {
        songs.iter().map(format_song_line).collect::<Vec<_>>().join("\n")
    }
}

fn format_time(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn format_status_human(data: &Value) -> String {
    let state = data.get("state").and_then(Value::as_str).unwrap_or("stopped");
    let prefix = match state {
        "playing" => "▶",
        "paused" => "⏸",
        "stopped" => "■",
        _ => "?",
    };
    let vol = data.get("volume").and_then(Value::as_u64).unwrap_or(60);
    let song = data.get("song").filter(|v| v.is_object());
    let name = song
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if name.is_empty() {
        return format!("{prefix} {state}  (空队列)  vol {vol}");
    }
    let artist = song
        .and_then(|s| s.get("artist"))
        .and_then(Value::as_str)
        .unwrap_or("?");
    let pos = format_time(data.get("position").and_then(Value::as_f64).unwrap_or(0.0));
    let len = format_time(data.get("length").and_then(Value::as_f64).unwrap_or(0.0));
    let mode = data.get("mode").and_then(Value::as_str).unwrap_or("ordered");
    format!("{prefix} {state}  {name} — {artist} [{pos} / {len}]  vol {vol}  mode {mode}")
}

fn format_queue_human(data: &Value) -> String {
    let Some(items) = data.get("items").and_then(Value::as_array) else {
        return "(队列为空)".into();
    };
    if items.is_empty() {
        return "(队列为空)".into();
    }
    items
        .iter()
        .map(|item| {
            let marker = if item.get("current").and_then(Value::as_bool).unwrap_or(false) {
                "▶"
            } else {
                " "
            };
            let idx = item.get("index").and_then(Value::as_u64).unwrap_or(0);
            let sid = item.get("song_id").and_then(Value::as_u64).unwrap_or(0);
            let name = item.get("name").and_then(Value::as_str).unwrap_or("?");
            let artist = item.get("artist").and_then(Value::as_str).unwrap_or("?");
            format!("{marker} {idx}\t{sid}\t{name} — {artist}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn require_logged_in(api: &NetEaseApi, ctx: CliContext) -> bool {
    let info = api.get_account_info().await;
    if info.get("account").is_some_and(|v| !v.is_null())
        || info.get("profile").is_some_and(|v| !v.is_null())
    {
        return true;
    }
    ctx.emit_err(
        "not_logged_in",
        "未登录或登录已过期",
        Some("musicbox auth login --no-wait --json"),
        EXIT_NOT_LOGGED_IN,
    );
    false
}

async fn cmd_search(
    api: &NetEaseApi,
    ctx: CliContext,
    keyword: &str,
    search_type: SearchTypeArg,
    limit: u32,
) -> i32 {
    let (stype, cat_key) = match search_type {
        SearchTypeArg::Song => (1, "songs"),
        SearchTypeArg::Artist => (100, "artists"),
        SearchTypeArg::Album => (10, "albums"),
        SearchTypeArg::Playlist => (1000, "playlists"),
        SearchTypeArg::Dj => (1009, "djRadios"),
    };
    let res = api.search(keyword, stype, 0, limit).await;
    let raw = res
        .get(cat_key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    match search_type {
        SearchTypeArg::Song => {
            let items = api.dig_songs(&raw, false).await;
            let q = items.first().map(|s| s.song_id.to_string());
            ctx.emit_ok(&items, &format_songs_human(&items), q.as_deref())
        }
        SearchTypeArg::Artist => {
            let items = NetEaseApi::dig_artists(&raw);
            let human = if items.is_empty() {
                "(无结果)".into()
            } else {
                items
                    .iter()
                    .map(|a| format!("{}\t{}", a.artist_id, a.artists_name))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let q = items.first().map(|a| a.artist_id.to_string());
            ctx.emit_ok(&items, &human, q.as_deref())
        }
        SearchTypeArg::Album => {
            let items = NetEaseApi::dig_albums(&raw);
            let human = if items.is_empty() {
                "(无结果)".into()
            } else {
                items
                    .iter()
                    .map(|a| format!("{}\t{} — {}", a.album_id, a.albums_name, a.artists_name))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let q = items.first().map(|a| a.album_id.to_string());
            ctx.emit_ok(&items, &human, q.as_deref())
        }
        SearchTypeArg::Playlist => {
            let items = NetEaseApi::dig_playlists(&raw);
            let human = if items.is_empty() {
                "(无结果)".into()
            } else {
                items
                    .iter()
                    .map(|p| format!("{}\t{}", p.playlist_id, p.playlist_name))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let q = items.first().map(|p| p.playlist_id.to_string());
            ctx.emit_ok(&items, &human, q.as_deref())
        }
        SearchTypeArg::Dj => {
            let human = if raw.is_empty() {
                "(无结果)".into()
            } else {
                raw.iter()
                    .map(|v| serde_json::to_string(v).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let q = raw
                .first()
                .and_then(|v| v.get("id"))
                .and_then(Value::as_u64)
                .map(|id| id.to_string());
            ctx.emit_ok(&raw, &human, q.as_deref())
        }
    }
}

async fn cmd_song_info(api: &NetEaseApi, ctx: CliContext, id: u64) -> i32 {
    let songs = api.songs_detail(&[id]).await;
    let Some(song) = songs.first() else {
        return ctx.emit_err("api_error", &format!("未找到歌曲 {id}"), None, EXIT_GENERIC);
    };
    let name = song.get("name").and_then(Value::as_str).unwrap_or("?");
    let artists = song
        .get("ar")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let human = format!("{id}\t{name} — {artists}");
    let id_str = id.to_string();
    ctx.emit_ok(song, &human, Some(&id_str))
}

async fn cmd_song_url(
    api: &NetEaseApi,
    ctx: CliContext,
    id: u64,
    quality: Option<String>,
) -> i32 {
    if let Some(ref q) = quality
        && !is_supported_music_quality(q)
    {
        let norm = q.trim().to_ascii_lowercase();
        let msg = if norm == "vivid" {
            "音质 vivid 需要 XEAPI，当前版本暂不支持".to_owned()
        } else {
            format!("不支持的音质: {q}")
        };
        let hint = format!("可用音质: {}", supported_quality_inputs().join("|"));
        return ctx.emit_err("invalid_args", &msg, Some(&hint), EXIT_INVALID_ARGS);
    }

    let urls = api.songs_url_with_quality(&[id], quality.as_deref()).await;
    let Some(info) = urls.first() else {
        return ctx.emit_err(
            "api_error",
            &format!("无法获取歌曲 {id} 的播放链接"),
            None,
            EXIT_GENERIC,
        );
    };
    let url = info.get("url").and_then(Value::as_str);
    let human = url.unwrap_or("(无链接)");
    ctx.emit_ok(info, human, url)
}

async fn cmd_playlist_show(api: &NetEaseApi, ctx: CliContext, id: u64) -> i32 {
    let track_ids = api.playlist_songlist(id).await;
    if track_ids.is_empty() {
        return ctx.emit_err(
            "api_error",
            &format!("歌单 {id} 为空或不存在"),
            None,
            EXIT_GENERIC,
        );
    }
    let songs = api.dig_songs(&track_ids, false).await;
    ctx.emit_ok(&songs, &format_songs_human(&songs), None)
}

async fn cmd_toplist(api: &NetEaseApi, ctx: CliContext, index: Option<usize>) -> i32 {
    let charts = api.fetch_toplists().await;
    if let Some(idx) = index {
        if idx >= charts.len() {
            return ctx.emit_err(
                "invalid_args",
                &format!(
                    "索引 {idx} 超出范围 (0-{})",
                    charts.len().saturating_sub(1)
                ),
                Some("musicbox toplist --help"),
                EXIT_INVALID_ARGS,
            );
        }
        let tracks = api.playlist_songlist(charts[idx].id).await;
        let songs = api.dig_songs(&tracks, false).await;
        return ctx.emit_ok(&songs, &format_songs_human(&songs), None);
    }
    let human = if charts.is_empty() {
        "(无榜单)".into()
    } else {
        charts
            .iter()
            .map(|c| format!("{}\t{} ({})", c.index, c.name, c.id))
            .collect::<Vec<_>>()
            .join("\n")
    };
    ctx.emit_ok(&charts, &human, None)
}

async fn cmd_recommend(
    api: &NetEaseApi,
    ctx: CliContext,
    target: RecommendTarget,
    limit: usize,
) -> i32 {
    if !require_logged_in(api, ctx).await {
        return EXIT_NOT_LOGGED_IN;
    }
    match target {
        RecommendTarget::Songs => {
            let raw = api.recommend_playlist(0, limit).await;
            let songs = api.dig_songs(&raw, false).await;
            ctx.emit_ok(&songs, &format_songs_human(&songs), None)
        }
        RecommendTarget::Playlists => {
            let data = api.recommend_resource().await;
            let human = if data.is_empty() {
                "(无推荐歌单)".into()
            } else {
                data.iter()
                    .map(|p| {
                        format!(
                            "{}\t{}",
                            p.get("id").and_then(Value::as_u64).unwrap_or(0),
                            p.get("name").and_then(Value::as_str).unwrap_or("?")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            ctx.emit_ok(&data, &human, None)
        }
    }
}

async fn cmd_fm(api: &NetEaseApi, ctx: CliContext) -> i32 {
    if !require_logged_in(api, ctx).await {
        return EXIT_NOT_LOGGED_IN;
    }
    let raw = api.personal_fm().await;
    let songs = api.dig_songs(&raw, false).await;
    ctx.emit_ok(&songs, &format_songs_human(&songs), None)
}

async fn cmd_comments(api: &NetEaseApi, ctx: CliContext, id: u64, limit: u32) -> i32 {
    let res = api.song_comments(id, 0, limit).await;
    let comments = res
        .get("comments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let human = if comments.is_empty() {
        "(无评论)".into()
    } else {
        comments
            .iter()
            .map(|c| {
                let nick = c
                    .get("user")
                    .and_then(|u| u.get("nickname"))
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                let text = c.get("content").and_then(Value::as_str).unwrap_or("");
                format!("{nick}: {text}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let payload = json!({
        "comments": comments,
        "total": res.get("total").cloned().unwrap_or(Value::Null),
    });
    ctx.emit_ok(&payload, &human, None)
}

async fn cmd_like(api: &NetEaseApi, ctx: CliContext, id: u64) -> i32 {
    if !require_logged_in(api, ctx).await {
        return EXIT_NOT_LOGGED_IN;
    }
    if !api.song_like(id, true).await {
        return ctx.emit_err("api_error", &format!("红心歌曲 {id} 失败"), None, EXIT_GENERIC);
    }
    ctx.emit_ok(
        &json!({"song_id": id, "liked": true}),
        &format!("已红心 {id}"),
        None,
    )
}

async fn cmd_artist(api: &NetEaseApi, ctx: CliContext, id: u64, limit: Option<usize>) -> i32 {
    let raw = api.artist_hot_songs(id).await;
    if raw.is_empty() {
        return ctx.emit_err("api_error", &format!("歌手 {id} 没有歌曲"), None, EXIT_GENERIC);
    }
    let lim = limit.unwrap_or(20);
    let songs = api.dig_songs(&raw[..raw.len().min(lim)], false).await;
    if songs.is_empty() {
        return ctx.emit_err(
            "api_error",
            &format!("无法获取歌手 {id} 的歌曲信息"),
            None,
            EXIT_GENERIC,
        );
    }
    ctx.emit_ok(&songs, &format_songs_human(&songs), None)
}

async fn cmd_album(api: &NetEaseApi, ctx: CliContext, id: u64, limit: Option<usize>) -> i32 {
    let raw = api.album_songs(id).await;
    if raw.is_empty() {
        return ctx.emit_err(
            "api_error",
            &format!("专辑 {id} 的歌曲为空"),
            None,
            EXIT_GENERIC,
        );
    }
    let slice = match limit {
        Some(lim) => &raw[..raw.len().min(lim)],
        None => &raw[..],
    };
    let songs = api.dig_songs(slice, false).await;
    if songs.is_empty() {
        return ctx.emit_err(
            "api_error",
            &format!("无法获取专辑 {id} 的歌曲信息"),
            None,
            EXIT_GENERIC,
        );
    }
    ctx.emit_ok(&songs, &format_songs_human(&songs), None)
}

async fn cmd_auth_status(paths: &AppPaths, api: &NetEaseApi, ctx: CliContext) -> i32 {
    let storage = Storage::load(paths).ok();
    let info = api.get_account_info().await;
    let account = info.get("account").filter(|v| v.is_object());
    let profile = info.get("profile").filter(|v| v.is_object());
    let logged_in = account.is_some() || profile.is_some();

    let user_id = account
        .and_then(|a| a.get("id"))
        .and_then(Value::as_u64)
        .or_else(|| storage.as_ref().and_then(|s| s.db.user.uid_u64()));
    let nickname = profile
        .and_then(|p| p.get("nickname"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            storage
                .as_ref()
                .map(|s| s.db.user.nickname.clone())
                .filter(|n| !n.is_empty())
        });

    let data = json!({
        "logged_in": logged_in,
        "user_id": user_id,
        "nickname": nickname,
    });
    let human = if logged_in {
        format!(
            "已登录: {} (id={})",
            nickname.as_deref().unwrap_or(""),
            user_id.map(|u| u.to_string()).unwrap_or_default()
        )
    } else {
        "未登录".into()
    };
    let quiet = user_id.map(|u| u.to_string());
    ctx.emit_ok(&data, &human, quiet.as_deref())
}

async fn cmd_auth_login(
    paths: &AppPaths,
    api: &NetEaseApi,
    ctx: CliContext,
    no_wait: bool,
    check: Option<String>,
) -> i32 {
    if let Some(unikey) = check {
        let resp = api.login_qr_check(&unikey).await;
        let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let status = match code {
            800 => "expired",
            801 => "waiting_scan",
            802 => "waiting_confirm",
            803 => "success",
            _ => "unknown",
        };
        if code == 803 {
            let info = api.get_account_info().await;
            let uid = info
                .get("account")
                .and_then(|a| a.get("id"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let nick = info
                .get("profile")
                .and_then(|p| p.get("nickname"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if let Ok(mut storage) = Storage::load(paths) {
                storage.login(nick.clone(), uid, nick.clone());
                let _ = storage.save();
            }
            let data = json!({
                "status": status,
                "code": code,
                "user_id": uid,
                "nickname": nick,
            });
            return ctx.emit_ok(&data, &format!("登录成功: {nick}"), None);
        }
        let msg = resp.get("message").and_then(Value::as_str).unwrap_or("");
        let data = json!({
            "status": status,
            "code": code,
            "message": msg,
        });
        return ctx.emit_ok(&data, &format!("登录状态: {status} (code={code})"), None);
    }

    if !no_wait {
        if ctx.json_mode || ctx.quiet {
            return ctx.emit_err(
                "invalid_args",
                "请使用 --no-wait 发起登录，或 --check <unikey> 检查扫码结果",
                Some("musicbox auth login --no-wait --json"),
                EXIT_INVALID_ARGS,
            );
        }
        // Interactive terminal QR login for human users (polls until scanned or expired)
        let Some(unikey) = api.login_qr_key().await else {
            return ctx.emit_err("api_error", "获取登录二维码失败", None, EXIT_GENERIC);
        };
        let qr_ascii = match render_qr_ascii(&NetEaseApi::login_qr_url(&unikey)) {
            Ok(s) => s,
            Err(e) => return ctx.emit_err("api_error", &e.to_string(), None, EXIT_GENERIC),
        };
        println!("{qr_ascii}\n\n请使用网易云音乐 App 扫描二维码并在手机上确认（Ctrl+C 取消）...");
        let deadline = std::time::Instant::now() + Duration::from_secs(300);
        let mut last_code: i64 = -1;
        while std::time::Instant::now() < deadline {
            let resp = api.login_qr_check(&unikey).await;
            let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
            if code == 803 {
                let info = api.get_account_info().await;
                let uid = info
                    .get("account")
                    .and_then(|a| a.get("id"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let nick = info
                    .get("profile")
                    .and_then(|p| p.get("nickname"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if let Ok(mut storage) = Storage::load(paths) {
                    storage.login(nick.clone(), uid, nick.clone());
                    let _ = storage.save();
                }
                println!("登录成功: {nick} (id={uid})");
                return EXIT_OK;
            }
            if code == 800 {
                return ctx.emit_err("api_error", "二维码已过期，请重新运行 `musicbox auth login`", None, EXIT_GENERIC);
            }
            if code != last_code {
                match code {
                    801 => println!("状态: 等待扫码..."),
                    802 => println!("状态: 已扫码，请在手机上点击确认"),
                    _ => {}
                }
                last_code = code;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        return ctx.emit_err("api_error", "扫码登录超时，请重试", None, EXIT_GENERIC);
    }

    let Some(unikey) = api.login_qr_key().await else {
        return ctx.emit_err("api_error", "获取登录二维码失败", None, EXIT_GENERIC);
    };
    let qr_ascii = match render_qr_ascii(&NetEaseApi::login_qr_url(&unikey)) {
        Ok(s) => s,
        Err(e) => return ctx.emit_err("api_error", &e.to_string(), None, EXIT_GENERIC),
    };
    let data = json!({
        "unikey": unikey,
        "qr_ascii": qr_ascii,
    });
    let human = format!(
        "{qr_ascii}\n\n请使用网易云音乐 App 扫描二维码登录。\nunikey: {unikey}\n扫码确认后执行: musicbox auth login --check {unikey}"
    );
    ctx.emit_ok(&data, &human, Some(&unikey))
}

async fn cmd_auth_logout(api: &NetEaseApi, ctx: CliContext, yes: bool) -> i32 {
    if !yes {
        return ctx.emit_err(
            "confirmation_required",
            "登出将清除 cookie 与账号缓存，需确认后执行",
            Some("musicbox auth logout --yes"),
            EXIT_CONFIRM_REQUIRED,
        );
    }
    api.logout().await;
    ctx.emit_ok(&json!({"logged_out": true}), "已登出", None)
}

fn cmd_config_get(paths: &AppPaths, ctx: CliContext, key: &str) -> i32 {
    let Ok(cfg) = Config::load(paths) else {
        return ctx.emit_err("api_error", "无法读取配置文件", None, EXIT_GENERIC);
    };
    let Some(val) = cfg.get_value(key) else {
        return ctx.emit_err(
            "invalid_args",
            &format!("未知配置项: {key}"),
            Some("musicbox config list"),
            EXIT_INVALID_ARGS,
        );
    };
    let human = format!("{key} = {}", serde_json::to_string(&val).unwrap_or_default());
    ctx.emit_ok(&json!({ key: val }), &human, None)
}

fn cmd_config_list(paths: &AppPaths, ctx: CliContext) -> i32 {
    let Ok(cfg) = Config::load(paths) else {
        return ctx.emit_err("api_error", "无法读取配置文件", None, EXIT_GENERIC);
    };
    let map = cfg.list_values();
    let human = map
        .iter()
        .map(|(k, v)| format!("{k} = {}", serde_json::to_string(v).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n");
    ctx.emit_ok(&map, &human, None)
}

async fn ensure_daemon(paths: &AppPaths, ctx: CliContext) -> Option<i32> {
    if is_daemon_running(paths).await {
        return None;
    }
    if ctx.no_daemon_autostart {
        return Some(ctx.emit_err(
            "daemon_not_running",
            "daemon 未运行，且已禁用自动启动",
            Some("musicbox daemon start"),
            EXIT_DAEMON_NOT_RUNNING,
        ));
    }
    if !spawn_daemon(paths, SPAWN_TIMEOUT).await {
        return Some(ctx.emit_err(
            "daemon_not_running",
            "daemon 自动启动失败",
            Some("musicbox daemon start"),
            EXIT_DAEMON_NOT_RUNNING,
        ));
    }
    None
}

async fn rpc_call(
    paths: &AppPaths,
    ctx: CliContext,
    method: &str,
    params: Value,
    human_fn: impl Fn(&Value) -> String,
) -> i32 {
    if ctx.dry_run {
        let preview = json!({ "method": method, "params": params });
        let human = format!(
            "[dry-run] {method} {}",
            serde_json::to_string(&params).unwrap_or_default()
        );
        return ctx.emit_ok(&preview, &human, None);
    }

    if let Some(code) = ensure_daemon(paths, ctx).await {
        return code;
    }

    match send_request(paths, method, params, RPC_TIMEOUT).await {
        Ok(resp) if resp.ok => {
            let data = resp.data.unwrap_or(Value::Null);
            let human = human_fn(&data);
            ctx.emit_ok(&data, &human, None)
        }
        Ok(resp) => {
            let err = resp.error.unwrap_or(musicbox_daemon::RpcError {
                error_type: "api_error".into(),
                message: "daemon 返回错误".into(),
                hint: None,
            });
            let code = error_type_to_exit_code(&err.error_type);
            ctx.emit_err(&err.error_type, &err.message, err.hint.as_deref(), code)
        }
        Err(ClientError::NotRunning) => ctx.emit_err(
            "daemon_not_running",
            "无法连接 daemon",
            Some("musicbox daemon start"),
            EXIT_DAEMON_NOT_RUNNING,
        ),
        Err(e) => ctx.emit_err("api_error", &format!("daemon 通信失败: {e}"), None, EXIT_GENERIC),
    }
}

async fn rpc_status(paths: &AppPaths, ctx: CliContext, method: &str, params: Value) -> i32 {
    rpc_call(paths, ctx, method, params, format_status_human).await
}

async fn rpc_queue(paths: &AppPaths, ctx: CliContext, method: &str, params: Value) -> i32 {
    rpc_call(paths, ctx, method, params, format_queue_human).await
}

async fn cmd_play(paths: &AppPaths, api: &NetEaseApi, ctx: CliContext, args: PlayArgs) -> i32 {
    let src = args.source;
    if src.id.is_some() || src.playlist.is_some() || src.index.is_some() {
        let mut p = serde_json::Map::new();
        if let Some(id) = src.id {
            p.insert("id".into(), json!(id));
        }
        if let Some(pl) = src.playlist {
            p.insert("playlist".into(), json!(pl));
        }
        if let Some(idx) = src.index {
            p.insert("index".into(), json!(idx));
        }
        return rpc_status(paths, ctx, "player.play", Value::Object(p)).await;
    }

    let ids: Vec<u64> = if let Some(artist_id) = src.artist {
        let raw = api.artist_hot_songs(artist_id).await;
        if raw.is_empty() {
            return ctx.emit_err(
                "api_error",
                &format!("歌手 {artist_id} 没有歌曲"),
                None,
                EXIT_GENERIC,
            );
        }
        let lim = args.limit.unwrap_or(20);
        raw.iter()
            .take(lim)
            .filter_map(|s| s.get("id").and_then(Value::as_u64))
            .collect()
    } else if let Some(album_id) = src.album {
        let raw = api.album_songs(album_id).await;
        if raw.is_empty() {
            return ctx.emit_err(
                "api_error",
                &format!("专辑 {album_id} 的歌曲为空"),
                None,
                EXIT_GENERIC,
            );
        }
        raw.iter()
            .filter_map(|s| s.get("id").and_then(Value::as_u64))
            .collect()
    } else if let Some(songs) = src.songs {
        songs
    } else {
        return rpc_status(paths, ctx, "player.play", json!({})).await;
    };

    if ids.is_empty() {
        return ctx.emit_err("api_error", "无法获取歌曲 ID 列表", None, EXIT_GENERIC);
    }

    if ctx.dry_run {
        let preview = json!([
            { "method": "queue.clear", "params": {} },
            { "method": "queue.add", "params": { "ids": ids } },
            { "method": "player.play", "params": { "index": 0 } }
        ]);
        return ctx.emit_ok(
            &preview,
            &serde_json::to_string(&preview).unwrap_or_default(),
            None,
        );
    }

    if let Some(code) = ensure_daemon(paths, ctx).await {
        return code;
    }

    for (method, params) in [
        ("queue.clear", json!({})),
        ("queue.add", json!({ "ids": ids })),
    ] {
        match send_request(paths, method, params, RPC_TIMEOUT).await {
            Ok(resp) if resp.ok => {}
            Ok(resp) => {
                let err = resp.error.unwrap_or(musicbox_daemon::RpcError {
                    error_type: "api_error".into(),
                    message: "daemon 返回错误".into(),
                    hint: None,
                });
                let code = error_type_to_exit_code(&err.error_type);
                return ctx.emit_err(&err.error_type, &err.message, err.hint.as_deref(), code);
            }
            Err(_) => {
                return ctx.emit_err(
                    "daemon_not_running",
                    "无法连接 daemon",
                    Some("musicbox daemon start"),
                    EXIT_DAEMON_NOT_RUNNING,
                );
            }
        }
    }

    rpc_status(paths, ctx, "player.play", json!({ "index": 0 })).await
}

async fn cmd_download(api: &NetEaseApi, ctx: CliContext, args: DownloadArgs) -> i32 {
    let songs = if let Some(artist_id) = args.source.artist {
        let raw = api.artist_hot_songs(artist_id).await;
        let lim = args.limit.unwrap_or(20);
        api.dig_songs(&raw[..raw.len().min(lim)], false).await
    } else if let Some(album_id) = args.source.album {
        let raw = api.album_songs(album_id).await;
        api.dig_songs(&raw, false).await
    } else if let Some(ids) = args.source.songs {
        api.dig_songs_by_ids(&ids).await
    } else if let Some(playlist_id) = args.source.playlist {
        let track_ids = api.playlist_songlist(playlist_id).await;
        if track_ids.is_empty() {
            return ctx.emit_err(
                "api_error",
                &format!("歌单 {playlist_id} 为空或不存在"),
                None,
                EXIT_GENERIC,
            );
        }
        api.dig_songs(&track_ids, false).await
    } else {
        return ctx.emit_err(
            "invalid_args",
            "请指定 --artist / --album / --playlist / --songs",
            Some("musicbox download --artist 6452 --path ./music"),
            EXIT_INVALID_ARGS,
        );
    };

    if songs.is_empty() {
        return ctx.emit_err("api_error", "未找到可下载的歌曲", None, EXIT_GENERIC);
    }

    let dest = PathBuf::from(&args.path);
    let mut results = Vec::new();
    let mut ok_count = 0usize;

    for song in &songs {
        match download_song_to_dir(api.http_client(), song, &dest, "-").await {
            Ok(path) => {
                ok_count += 1;
                if !ctx.json_mode && !ctx.quiet {
                    println!("  OK  {} -> {}", song.song_name, path.display());
                }
                results.push(json!({
                    "song_id": song.song_id,
                    "song_name": song.song_name,
                    "artist": song.artist,
                    "ok": true,
                    "path": path.to_string_lossy(),
                }));
            }
            Err(e) => {
                if !ctx.json_mode && !ctx.quiet {
                    println!("  FAIL {}: {e}", song.song_name);
                }
                results.push(json!({
                    "song_id": song.song_id,
                    "song_name": song.song_name,
                    "ok": false,
                    "error": e.to_string(),
                }));
            }
        }
    }

    if ok_count == 0 {
        return ctx.emit_err("download_failed", "所有歌曲下载失败", None, EXIT_GENERIC);
    }

    let summary = format!("下载完成: {ok_count}/{} 首", songs.len());
    if ctx.json_mode {
        ctx.emit_ok(&results, &summary, None)
    } else {
        if !ctx.quiet {
            println!("{summary}");
        }
        EXIT_OK
    }
}

async fn cmd_volume(paths: &AppPaths, ctx: CliContext, spec: &str) -> i32 {
    let params = if spec.starts_with('+') || spec.starts_with('-') {
        match spec.parse::<i64>() {
            Ok(d) => json!({ "delta": d }),
            Err(_) => {
                return ctx.emit_err(
                    "invalid_args",
                    &format!("无效音量增量: {spec}"),
                    Some("musicbox volume +10 | -10 | 50"),
                    EXIT_INVALID_ARGS,
                );
            }
        }
    } else {
        match spec.parse::<i64>() {
            Ok(v) => json!({ "value": v }),
            Err(_) => {
                return ctx.emit_err(
                    "invalid_args",
                    &format!("无效音量值: {spec}"),
                    Some("musicbox volume 50"),
                    EXIT_INVALID_ARGS,
                );
            }
        }
    };
    rpc_status(paths, ctx, "player.volume", params).await
}

async fn cmd_seek(paths: &AppPaths, ctx: CliContext, spec: &str) -> i32 {
    let relative = spec.starts_with('+') || spec.starts_with('-');
    let Ok(seconds) = spec.parse::<i64>() else {
        return ctx.emit_err(
            "invalid_args",
            &format!("无效 seek 值: {spec}"),
            Some("musicbox seek 90 | +15 | -15"),
            EXIT_INVALID_ARGS,
        );
    };
    rpc_status(
        paths,
        ctx,
        "player.seek",
        json!({ "seconds": seconds, "relative": relative }),
    )
    .await
}

async fn cmd_lyrics(paths: &AppPaths, ctx: CliContext) -> i32 {
    rpc_call(
        paths,
        ctx,
        "player.lyrics",
        json!({ "current": true }),
        |data| {
            data.get("lyric")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(无歌词)".into())
        },
    )
    .await
}

async fn cmd_daemon(paths: &AppPaths, ctx: CliContext, action: DaemonAction) -> i32 {
    match action {
        DaemonAction::Serve => match MusicboxDaemon::new(paths.clone()) {
            Ok(daemon) => daemon.serve().await,
            Err(e) => {
                eprintln!("daemon init failed: {e}");
                EXIT_GENERIC
            }
        },
        DaemonAction::Status => {
            let running = is_daemon_running(paths).await;
            let mut pid = None;
            if running
                && let Ok(resp) = send_request(paths, "daemon.ping", json!({}), RPC_TIMEOUT).await
                && resp.ok
            {
                pid = resp
                    .data
                    .and_then(|d| d.get("pid").and_then(Value::as_u64));
            }
            let data = if let Some(p) = pid {
                json!({ "running": running, "pid": p })
            } else {
                json!({ "running": running })
            };
            let human = if running {
                match pid {
                    Some(p) => format!("daemon 正在运行 (pid={p})"),
                    None => "daemon 正在运行".into(),
                }
            } else {
                "daemon 未运行".into()
            };
            let quiet = if running { "running" } else { "stopped" };
            ctx.emit_ok(&data, &human, Some(quiet))
        }
        DaemonAction::Start => {
            if is_daemon_running(paths).await {
                return ctx.emit_ok(
                    &json!({"running": true, "started": false}),
                    "daemon 已在运行",
                    None,
                );
            }
            if spawn_daemon(paths, SPAWN_TIMEOUT).await {
                ctx.emit_ok(
                    &json!({"running": true, "started": true}),
                    "daemon 已启动",
                    None,
                )
            } else {
                ctx.emit_err("api_error", "daemon 启动失败", None, EXIT_GENERIC)
            }
        }
        DaemonAction::Stop => {
            let stopped = stop_daemon(paths, Duration::from_secs(5)).await;
            let human = if stopped {
                "daemon 已停止"
            } else {
                "daemon 未运行"
            };
            ctx.emit_ok(
                &json!({"running": false, "stopped": stopped}),
                human,
                None,
            )
        }
        DaemonAction::Restart => {
            let _ = stop_daemon(paths, Duration::from_secs(5)).await;
            if spawn_daemon(paths, SPAWN_TIMEOUT).await {
                ctx.emit_ok(&json!({"running": true}), "daemon 已重启", None)
            } else {
                ctx.emit_err("api_error", "daemon 重启失败", None, EXIT_GENERIC)
            }
        }
    }
}
