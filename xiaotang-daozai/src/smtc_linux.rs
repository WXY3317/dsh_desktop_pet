//! Ubuntu 24.04 / Linux MPRIS2 媒体控制与播放信息读取（Session D-Bus `org.mpris.MediaPlayer2.*`）。
//!
//! 原生支持 Spotify、Firefox、Chrome/Edge、VLC、Rhythmbox、YesPlayMusic、网易云音乐 Linux、
//! QQ 音乐 Linux、mpv 等一切标准 MPRIS2 播放器。

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io::Read;
use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::smtc::{ArtworkCache, MediaKind, NowPlaying, Transport};

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

fn list_players(conn: &Connection) -> Vec<String> {
    let Ok(reply) = conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "ListNames",
        &(),
    ) else {
        return Vec::new();
    };
    let Ok(names) = reply.body().deserialize::<Vec<String>>() else {
        return Vec::new();
    };
    names
        .into_iter()
        .filter(|n| n.starts_with(MPRIS_PREFIX))
        .collect()
}

fn get_prop(conn: &Connection, bus: &str, iface: &str, prop: &str) -> Option<OwnedValue> {
    let reply = conn
        .call_method(Some(bus), MPRIS_PATH, Some(PROPS_IFACE), "Get", &(iface, prop))
        .ok()?;
    reply.body().deserialize::<OwnedValue>().ok()
}

fn get_all_props(conn: &Connection, bus: &str, iface: &str) -> Option<HashMap<String, OwnedValue>> {
    let reply = conn
        .call_method(Some(bus), MPRIS_PATH, Some(PROPS_IFACE), "GetAll", &(iface,))
        .ok()?;
    reply.body().deserialize::<HashMap<String, OwnedValue>>().ok()
}

fn val_str(v: &OwnedValue) -> Option<String> {
    <&str>::try_from(v).ok().map(str::to_string)
}

fn val_i64(v: &OwnedValue) -> Option<i64> {
    i64::try_from(v)
        .ok()
        .or_else(|| u64::try_from(v).ok().map(|x| x as i64))
        .or_else(|| i32::try_from(v).ok().map(i64::from))
}

fn val_f64(v: &OwnedValue) -> Option<f64> {
    f64::try_from(v).ok()
}

fn val_str_list(v: &OwnedValue) -> Vec<String> {
    if let Ok(arr) = Vec::<String>::try_from(v.clone()) {
        return arr;
    }
    if let Some(s) = val_str(v) {
        return vec![s];
    }
    Vec::new()
}

fn fetch_art_bytes(art_url: &str) -> Option<Vec<u8>> {
    let trimmed = art_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(path_str) = trimmed.strip_prefix("file://") {
        let path = url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .unwrap_or_else(|| std::path::PathBuf::from(path_str));
        let meta = std::fs::metadata(&path).ok()?;
        if meta.len() > 8 * 1024 * 1024 {
            return None;
        }
        return std::fs::read(path).ok();
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        let resp = ureq::get(trimmed)
            .timeout(Duration::from_secs(4))
            .call()
            .ok()?;
        let mut buf = Vec::new();
        resp.into_reader().take(4 * 1024 * 1024).read_to_end(&mut buf).ok()?;
        if !buf.is_empty() {
            return Some(buf);
        }
    }
    None
}

fn read_player(conn: &Connection, bus: &str) -> Option<(NowPlaying, Option<String>)> {
    let props = get_all_props(conn, bus, PLAYER_IFACE)?;
    let status = props
        .get("PlaybackStatus")
        .and_then(val_str)
        .unwrap_or_default();
    if status.eq_ignore_ascii_case("Stopped") {
        return None;
    }
    let playing = status.eq_ignore_ascii_case("Playing");

    let meta_val = props.get("Metadata")?;
    let meta: HashMap<String, OwnedValue> = HashMap::try_from(meta_val.clone()).ok()?;

    let title = meta
        .get("xesam:title")
        .and_then(val_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let artist = meta
        .get("xesam:artist")
        .map(val_str_list)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    let album = meta
        .get("xesam:album")
        .and_then(val_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let duration = meta
        .get("mpris:length")
        .and_then(val_i64)
        .filter(|&us| us > 0)
        .map(|us| us as f64 / 1_000_000.0)
        .unwrap_or(0.0);
    let art_url = meta.get("mpris:artUrl").and_then(val_str);

    // 实时读取 Position（部分播放器只在单属性 Get 时更新 Position）
    let position_us = get_prop(conn, bus, PLAYER_IFACE, "Position")
        .and_then(|v| val_i64(&v))
        .or_else(|| props.get("Position").and_then(val_i64));
    let (position, sampled_at) = match position_us {
        Some(us) if us >= 0 => (us as f64 / 1_000_000.0, Some(Instant::now())),
        _ => (0.0, None),
    };

    let volume = props.get("Volume").and_then(val_f64).map(|v| {
        let pct = (v.clamp(0.0, 1.0) * 100.0).round() as u32;
        (pct, pct == 0)
    });

    let lower = bus.to_ascii_lowercase();
    let playback_type = if lower.contains("firefox")
        || lower.contains("chromium")
        || lower.contains("chrome")
        || lower.contains("mpv")
        || lower.contains("vlc")
    {
        if duration > 600.0 && artist.is_empty() {
            MediaKind::Video
        } else {
            MediaKind::Music
        }
    } else {
        MediaKind::Music
    };

    let _identity = get_prop(conn, bus, ROOT_IFACE, "Identity").and_then(|v| val_str(&v));
    let np = NowPlaying {
        title,
        artist,
        album,
        source: bus.to_string(),
        song_id: None,
        playing,
        position,
        sampled_at,
        event_time_ms: None,
        duration,
        artwork: None,
        playback_type,
        volume,
    };
    Some((np, art_url))
}

pub fn query(artwork: &mut ArtworkCache) -> Option<NowPlaying> {
    let conn = Connection::session().ok()?;
    let players = list_players(&conn);
    if players.is_empty() {
        return None;
    }
    let mut best: Option<(NowPlaying, Option<String>)> = None;
    for bus in players {
        let Some((np, art_url)) = read_player(&conn, &bus) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some((cur, _)) => !cur.playing && np.playing,
        };
        if replace {
            let is_playing = np.playing;
            best = Some((np, art_url));
            if is_playing {
                break;
            }
        }
    }
    let (mut np, art_url) = best?;
    if let Some(url) = art_url.filter(|u| !u.trim().is_empty()) {
        let key = format!("{}|{}|{}", np.source, np.title, url);
        np.artwork = artwork.poll(key, move || fetch_art_bytes(&url));
    }
    Some(np)
}

pub fn control(cmd: Transport, source: &str) {
    if let Transport::SetVolume(percent) = cmd {
        crate::music_volume::set_volume(source, percent);
        return;
    }
    if let Transport::SetMute(muted) = cmd {
        crate::music_volume::set_mute(source, muted);
        return;
    }
    if let Transport::Seek(seconds) = cmd {
        let _ = seek(seconds, source);
        return;
    }
    let Ok(conn) = Connection::session() else {
        return;
    };
    let target = resolve_bus(&conn, source);
    let Some(bus) = target else {
        return;
    };
    let method = match cmd {
        Transport::Toggle => "PlayPause",
        Transport::Next => "Next",
        Transport::Prev => "Previous",
        _ => return,
    };
    let _ = conn.call_method(Some(bus.as_str()), MPRIS_PATH, Some(PLAYER_IFACE), method, &());
}

pub fn seek(seconds: f64, source: &str) -> bool {
    if !seconds.is_finite() || seconds < 0.0 {
        return false;
    }
    let Ok(conn) = Connection::session() else {
        return false;
    };
    let Some(bus) = resolve_bus(&conn, source) else {
        return false;
    };
    let Some(meta_val) = get_prop(&conn, &bus, PLAYER_IFACE, "Metadata") else {
        return false;
    };
    let Ok(meta) = HashMap::<String, OwnedValue>::try_from(meta_val) else {
        return false;
    };
    let track_id_str = meta
        .get("mpris:trackid")
        .and_then(|v| {
            zbus::zvariant::OwnedObjectPath::try_from(v.clone())
                .ok()
                .map(|p| p.to_string())
                .or_else(|| val_str(v))
        })
        .unwrap_or_else(|| "/org/mpris/MediaPlayer2/TrackList/NoTrack".into());
    let Ok(track_path) = ObjectPath::try_from(track_id_str.as_str()) else {
        return false;
    };
    let pos_us = (seconds.max(0.0) * 1_000_000.0).round() as i64;
    conn.call_method(
        Some(bus.as_str()),
        MPRIS_PATH,
        Some(PLAYER_IFACE),
        "SetPosition",
        &(track_path, pos_us),
    )
    .is_ok()
}

pub fn read_player_volume(source: &str) -> Option<(u32, bool)> {
    let conn = Connection::session().ok()?;
    let bus = resolve_bus(&conn, source)?;
    let vol = get_prop(&conn, &bus, PLAYER_IFACE, "Volume").and_then(|v| val_f64(&v))?;
    let pct = (vol.clamp(0.0, 1.0) * 100.0).round() as u32;
    Some((pct, pct == 0))
}

pub fn set_player_volume(source: &str, percent: u32) -> bool {
    let Ok(conn) = Connection::session() else {
        return false;
    };
    let Some(bus) = resolve_bus(&conn, source) else {
        return false;
    };
    let val = (percent.min(100) as f64) / 100.0;
    conn.call_method(
        Some(bus.as_str()),
        MPRIS_PATH,
        Some(PROPS_IFACE),
        "Set",
        &(PLAYER_IFACE, "Volume", Value::F64(val)),
    )
    .is_ok()
}

fn resolve_bus(conn: &Connection, source: &str) -> Option<String> {
    if source.starts_with(MPRIS_PREFIX) {
        return Some(source.to_string());
    }
    list_players(conn).into_iter().next()
}
