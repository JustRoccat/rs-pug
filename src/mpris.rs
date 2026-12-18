use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use lofty::file::TaggedFileExt;
use lofty::tag::{Accessor, ItemKey};
use tokio::sync::mpsc;
use zbus::object_server::{InterfaceRef, SignalEmitter};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::model::{LocalSong, RepeatMode, Song};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MprisPlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

impl MprisPlaybackStatus {
    fn as_str(self) -> &'static str {
        match self {
            MprisPlaybackStatus::Playing => "Playing",
            MprisPlaybackStatus::Paused => "Paused",
            MprisPlaybackStatus::Stopped => "Stopped",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MprisTrack {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub length_micros: i64,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub lyricist: Option<String>,
    pub comment: Option<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub bpm: Option<i32>,
    pub content_created: Option<String>,
    pub use_count: Option<i32>,
    pub last_used: Option<String>,
    pub url: Option<String>,
    pub lyrics_text: Option<String>,
    pub art_url: Option<String>,
}

/// Tag and library fields a `Song` loses when a `LocalSong` is converted into one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MprisLocalMeta {
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub lyricist: Option<String>,
    pub comment: Option<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub bpm: Option<i32>,
    pub content_created: Option<String>,
    pub use_count: Option<i32>,
    pub last_used: Option<String>,
}

fn known(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
        .map(str::to_owned)
}

fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // civil-from-days conversion, Howard Hinnant's algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let (month, year) = if mp < 10 {
        (mp + 3, year)
    } else {
        (mp - 9, year + 1)
    };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        tod / 3_600,
        (tod % 3_600) / 60,
        tod % 60
    )
}

impl MprisLocalMeta {
    pub fn from_local(song: &Song, local: Option<&LocalSong>) -> Self {
        let mut meta = Self::default();
        if let Some(local) = local {
            meta.artist = known(Some(&local.artist));
            meta.album = known(Some(&local.album));
            meta.genre = known(Some(&local.genre));
            meta.content_created = local
                .year
                .filter(|year| *year > 0)
                .map(|year| format!("{year:04}-01-01T00:00:00"));
            meta.use_count = Some(local.play_count.min(i32::MAX as u32) as i32);
            meta.last_used = local.last_played.filter(|t| *t > 0).map(iso_from_unix);
        }
        if let Some(path) = crate::cover::local_path_for(song)
            && let Ok(tagged) = lofty::read_from_path(&path)
            && let Some(tag) = tagged.primary_tag()
        {
            let artist = tag.artist();
            let album = tag.album();
            let genre = tag.genre();
            let comment = tag.comment();
            meta.artist = known(artist.as_deref()).or(meta.artist.take());
            meta.album = known(album.as_deref()).or(meta.album.take());
            meta.genre = known(genre.as_deref()).or(meta.genre.take());
            meta.comment = known(comment.as_deref());
            meta.album_artist =
                known(tag.get_string(ItemKey::AlbumArtist)).or(meta.album_artist.take());
            meta.composer = known(tag.get_string(ItemKey::Composer)).or(meta.composer.take());
            meta.lyricist = known(tag.get_string(ItemKey::Lyricist)).or(meta.lyricist.take());
            meta.track_number = tag
                .track()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| *n > 0)
                .or(meta.track_number.take());
            meta.disc_number = tag
                .disk()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| *n > 0)
                .or(meta.disc_number.take());
            meta.bpm = tag
                .get_string(ItemKey::Bpm)
                .or_else(|| tag.get_string(ItemKey::IntegerBpm))
                .and_then(|raw| raw.trim().parse::<f64>().ok())
                .map(|bpm| bpm.round() as i32)
                .filter(|bpm| *bpm > 0)
                .or(meta.bpm.take());
            if let Some(ts) = tag.date()
                && ts.year > 0
            {
                meta.content_created = Some(format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                    ts.year,
                    ts.month.unwrap_or(1),
                    ts.day.unwrap_or(1),
                    ts.hour.unwrap_or(0),
                    ts.minute.unwrap_or(0),
                    ts.second.unwrap_or(0)
                ));
            }
        }
        meta
    }
}

pub fn file_url(path: &Path) -> String {
    let mut out = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn song_url(song: &Song) -> Option<String> {
    let local_path = crate::cover::local_path_for(song);
    for cand in [&song.webpage_url, &song.id] {
        let raw = cand.trim();
        if raw.is_empty() {
            continue;
        }
        if raw.starts_with("http://") || raw.starts_with("https://") || raw.starts_with("file://") {
            return Some(raw.to_owned());
        }
        if let Some(path) = &local_path {
            return Some(file_url(path));
        }
        if Path::new(raw).is_absolute() {
            return Some(file_url(Path::new(raw)));
        }
    }
    None
}

pub fn art_url_for_cover(key: &str, bytes: &[u8]) -> Option<String> {
    art_url_in_dir(&crate::paths::covers_dir(), key, bytes)
}

fn art_url_in_dir(dir: &Path, key: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let ext = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::Png => "png",
        image::ImageFormat::Gif => "gif",
        image::ImageFormat::WebP => "webp",
        image::ImageFormat::Bmp => "bmp",
        image::ImageFormat::Tiff => "tif",
        image::ImageFormat::Ico => "ico",
        image::ImageFormat::Avif => "avif",
        _ => "img",
    };
    let path = dir.join(format!("{}.{}", digest_hex(key), ext));
    if !std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
        std::fs::create_dir_all(dir).ok()?;
        std::fs::write(&path, bytes).ok()?;
        prune_old_covers(dir);
    }
    Some(file_url(&path))
}

fn prune_old_covers(dir: &Path) {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(30 * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|mtime| mtime < cutoff);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn track_from_song(
    song: &Song,
    local: &MprisLocalMeta,
    art_url: Option<String>,
    lyrics_text: Option<String>,
) -> MprisTrack {
    MprisTrack {
        id: song.id.clone(),
        title: song.title.clone(),
        artist: known(song.uploader.as_deref()).or_else(|| local.artist.clone()),
        length_micros: song
            .duration
            .map(|d| (d.max(0.0) * 1_000_000.0) as i64)
            .unwrap_or(0),
        album: local.album.clone(),
        album_artist: local.album_artist.clone(),
        genre: local.genre.clone(),
        composer: local.composer.clone(),
        lyricist: local.lyricist.clone(),
        comment: local.comment.clone(),
        track_number: local.track_number,
        disc_number: local.disc_number,
        bpm: local.bpm,
        content_created: local.content_created.clone(),
        use_count: local.use_count,
        last_used: local.last_used.clone(),
        url: song_url(song),
        lyrics_text: lyrics_text.filter(|text| !text.trim().is_empty()),
        art_url: art_url.or_else(|| crate::discord::youtube_artwork(&song.webpage_url)),
    }
}

fn metadata_map(track: &MprisTrack) -> HashMap<String, OwnedValue> {
    let mut map: HashMap<String, OwnedValue> = HashMap::new();
    let mut put = |key: &str, value: Value| {
        if let Ok(value) = OwnedValue::try_from(value) {
            map.insert(key.to_owned(), value);
        }
    };
    put("mpris:trackid", Value::from(track_object_path(&track.id)));
    if track.length_micros > 0 {
        put("mpris:length", Value::from(track.length_micros));
    }
    if let Some(art_url) = &track.art_url {
        put("mpris:artUrl", Value::from(art_url.clone()));
    }
    if !track.title.trim().is_empty() {
        put("xesam:title", Value::from(track.title.clone()));
    }
    if let Some(artist) = &track.artist {
        put("xesam:artist", Value::from(vec![artist.clone()]));
    }
    if let Some(album) = &track.album {
        put("xesam:album", Value::from(album.clone()));
    }
    if let Some(album_artist) = &track.album_artist {
        put("xesam:albumArtist", Value::from(vec![album_artist.clone()]));
    }
    if let Some(genre) = &track.genre {
        put("xesam:genre", Value::from(vec![genre.clone()]));
    }
    if let Some(composer) = &track.composer {
        put("xesam:composer", Value::from(vec![composer.clone()]));
    }
    if let Some(lyricist) = &track.lyricist {
        put("xesam:lyricist", Value::from(vec![lyricist.clone()]));
    }
    if let Some(comment) = &track.comment {
        put("xesam:comment", Value::from(vec![comment.clone()]));
    }
    if let Some(lyrics) = &track.lyrics_text {
        put("xesam:asText", Value::from(lyrics.clone()));
    }
    if let Some(url) = &track.url {
        put("xesam:url", Value::from(url.clone()));
    }
    if let Some(track_number) = track.track_number {
        put("xesam:trackNumber", Value::from(track_number));
    }
    if let Some(disc_number) = track.disc_number {
        put("xesam:discNumber", Value::from(disc_number));
    }
    if let Some(bpm) = track.bpm {
        put("xesam:audioBPM", Value::from(bpm));
    }
    if let Some(created) = &track.content_created {
        put("xesam:contentCreated", Value::from(created.clone()));
    }
    if let Some(use_count) = track.use_count {
        put("xesam:useCount", Value::from(use_count));
    }
    if let Some(last_used) = &track.last_used {
        put("xesam:lastUsed", Value::from(last_used.clone()));
    }
    map
}

#[derive(Debug, Clone)]
struct MprisSharedState {
    playback_status: MprisPlaybackStatus,
    track: Option<MprisTrack>,
    position_micros: i64,
    volume: f64,
    loop_status: String,
}

impl Default for MprisSharedState {
    fn default() -> Self {
        Self {
            playback_status: MprisPlaybackStatus::Stopped,
            track: None,
            position_micros: 0,
            volume: 0.7,
            loop_status: "None".to_owned(),
        }
    }
}

type SharedState = Arc<Mutex<MprisSharedState>>;

pub enum MprisAction {
    Next,
    Previous,
    Play,
    Pause,
    PlayPause,
    Stop,
    SeekRelative(i64),
    SetPositionAbsolute(i64),
    OpenUri(String),
    SetVolume(f64),
    SetLoopStatus(String),
}

fn digest_hex(id: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn track_object_path(id: &str) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/org/mpris/MediaPlayer2/Track/{}", digest_hex(id)))
        .unwrap_or_else(|_| {
            ObjectPath::try_from("/org/mpris/MediaPlayer2/Track/0").expect("valid path")
        })
}

struct RootIface;

#[interface(name = "org.mpris.MediaPlayer2")]
impl RootIface {
    async fn raise(&self) -> zbus::fdo::Result<()> {
        Ok(())
    }

    async fn quit(&self) -> zbus::fdo::Result<()> {
        Ok(())
    }

    #[zbus(property)]
    async fn can_quit(&self) -> bool {
        false
    }

    #[zbus(property)]
    async fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    async fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    async fn identity(&self) -> String {
        "rs-pug".to_owned()
    }

    #[zbus(property)]
    async fn desktop_entry(&self) -> String {
        "rs-pug".to_owned()
    }

    #[zbus(property)]
    async fn supported_uri_schemes(&self) -> Vec<String> {
        vec!["http".to_owned(), "https".to_owned(), "file".to_owned()]
    }

    #[zbus(property)]
    async fn supported_mime_types(&self) -> Vec<String> {
        [
            "audio/mpeg",
            "audio/flac",
            "audio/x-flac",
            "audio/ogg",
            "application/ogg",
            "audio/opus",
            "audio/wav",
            "audio/x-wav",
            "audio/mp4",
            "audio/x-m4a",
            "audio/aac",
        ]
        .iter()
        .map(|mime| mime.to_string())
        .collect()
    }
}

struct PlayerIface {
    state: SharedState,
    action_tx: mpsc::UnboundedSender<MprisAction>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl PlayerIface {
    async fn next(&self) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::Next);
        Ok(())
    }

    async fn previous(&self) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::Previous);
        Ok(())
    }

    async fn pause(&self) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::Pause);
        Ok(())
    }

    #[zbus(name = "PlayPause")]
    async fn play_pause(&self) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::PlayPause);
        Ok(())
    }

    async fn stop(&self) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::Stop);
        Ok(())
    }

    async fn play(&self) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::Play);
        Ok(())
    }

    async fn seek(&self, offset: i64) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::SeekRelative(offset));
        Ok(())
    }

    #[zbus(name = "SetPosition")]
    async fn set_position(&self, track_id: ObjectPath<'_>, position: i64) -> zbus::fdo::Result<()> {
        // spec: SetPosition for a track that is not current must be ignored
        let current = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .track
                .as_ref()
                .map(|track| track_object_path(&track.id).as_str().to_owned())
        };
        if current.as_deref() != Some(track_id.as_str()) {
            return Ok(());
        }
        let _ = self
            .action_tx
            .send(MprisAction::SetPositionAbsolute(position));
        Ok(())
    }

    #[zbus(name = "OpenUri")]
    async fn open_uri(&self, uri: String) -> zbus::fdo::Result<()> {
        let _ = self.action_tx.send(MprisAction::OpenUri(uri));
        Ok(())
    }

    #[zbus(signal)]
    async fn seeked(ctxt: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    async fn playback_status(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .playback_status
            .as_str()
            .to_owned()
    }

    #[zbus(property)]
    async fn loop_status(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .loop_status
            .clone()
    }

    #[zbus(property)]
    async fn set_loop_status(&self, value: String) -> zbus::Result<()> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .loop_status = value.clone();
        let _ = self.action_tx.send(MprisAction::SetLoopStatus(value));
        Ok(())
    }

    #[zbus(property)]
    async fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    async fn set_rate(&self, _value: f64) -> zbus::Result<()> {
        Ok(())
    }

    #[zbus(property)]
    async fn metadata(&self) -> HashMap<String, OwnedValue> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.track.as_ref().map(metadata_map).unwrap_or_default()
    }

    #[zbus(property)]
    async fn volume(&self) -> f64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).volume
    }

    #[zbus(property)]
    async fn set_volume(&self, value: f64) -> zbus::Result<()> {
        let clamped = value.clamp(0.0, 1.3);
        self.state.lock().unwrap_or_else(|e| e.into_inner()).volume = clamped;
        let _ = self.action_tx.send(MprisAction::SetVolume(clamped));
        Ok(())
    }

    #[zbus(property(emits_changed_signal = "false"))]
    async fn position(&self) -> i64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .position_micros
    }

    #[zbus(property)]
    async fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    async fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    async fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn can_seek(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn can_control(&self) -> bool {
        true
    }
}

/// MPRIS2 daemon handle. Safe to hold onto forever, if theres no session bus, sync and notify calls just quietly do nothing lmao
pub struct MprisServer {
    state: SharedState,
    iface: Option<InterfaceRef<PlayerIface>>,

    _conn: Option<Connection>,
}

impl MprisServer {
    // Connect MPRIS2
    pub async fn start(enabled: bool) -> (Self, mpsc::UnboundedReceiver<MprisAction>) {
        let (action_tx, action_rx) = mpsc::unbounded_channel();
        let state: SharedState = Arc::new(Mutex::new(MprisSharedState::default()));
        if !enabled {
            return (
                Self {
                    state,
                    iface: None,
                    _conn: None,
                },
                action_rx,
            );
        }
        match Self::try_start(state.clone(), action_tx).await {
            Ok((conn, iface)) => {
                log::info!("native MPRIS2 daemon registered on the session bus");
                (
                    Self {
                        state,
                        iface: Some(iface),
                        _conn: Some(conn),
                    },
                    action_rx,
                )
            }
            Err(err) => {
                log::warn!("MPRIS2 daemon not started: {err:#}");
                (
                    Self {
                        state,
                        iface: None,
                        _conn: None,
                    },
                    action_rx,
                )
            }
        }
    }

    async fn try_start(
        state: SharedState,
        action_tx: mpsc::UnboundedSender<MprisAction>,
    ) -> anyhow::Result<(Connection, InterfaceRef<PlayerIface>)> {
        let conn = Connection::session().await?;
        let path = "/org/mpris/MediaPlayer2";
        conn.object_server()
            .at(
                path,
                PlayerIface {
                    state: state.clone(),
                    action_tx,
                },
            )
            .await?;
        conn.object_server().at(path, RootIface).await?;
        let base_name = "org.mpris.MediaPlayer2.rs_pug";
        if conn.request_name(base_name).await.is_err() {
            let fallback = format!("{base_name}.instance{}", std::process::id());
            conn.request_name(fallback.as_str()).await?;
        }
        let iface = conn
            .object_server()
            .interface::<_, PlayerIface>(path)
            .await?;
        Ok((conn, iface))
    }

    pub fn sync(
        &self,
        playback_status: MprisPlaybackStatus,
        track: Option<MprisTrack>,
        position_seconds: f64,
        volume_percent: u8,
    ) {
        let Some(iface) = self.iface.clone() else {
            return;
        };
        let position_micros = (position_seconds.max(0.0) * 1_000_000.0) as i64;
        let volume = (volume_percent as f64 / 100.0).clamp(0.0, 1.3);
        let mut changed_status = false;
        let mut changed_track = false;
        let mut changed_volume = false;
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.position_micros = position_micros;
            if guard.playback_status != playback_status {
                guard.playback_status = playback_status;
                changed_status = true;
            }
            if guard.track != track {
                guard.track = track;
                changed_track = true;
            }
            if (guard.volume - volume).abs() > f64::EPSILON {
                guard.volume = volume;
                changed_volume = true;
            }
        }
        if changed_status || changed_track || changed_volume {
            tokio::spawn(async move {
                let ctxt = iface.signal_emitter();
                let player = iface.get().await;
                if changed_status {
                    let _ = player.playback_status_changed(ctxt).await;
                }
                if changed_track {
                    let _ = player.metadata_changed(ctxt).await;
                }
                if changed_volume {
                    let _ = player.volume_changed(ctxt).await;
                }
            });
        }
    }

    pub fn sync_loop_status(&self, mode: RepeatMode) {
        let Some(iface) = self.iface.clone() else {
            return;
        };
        let value = match mode {
            RepeatMode::Off => "None",
            RepeatMode::One => "Track",
            RepeatMode::All => "Playlist",
        }
        .to_owned();
        let changed = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.loop_status != value {
                guard.loop_status = value.clone();
                true
            } else {
                false
            }
        };
        if changed {
            tokio::spawn(async move {
                let ctxt = iface.signal_emitter();
                let player = iface.get().await;
                let _ = player.loop_status_changed(ctxt).await;
            });
        }
    }

    pub fn notify_seeked(&self, position_seconds: f64) {
        let Some(iface) = self.iface.clone() else {
            return;
        };
        let position_micros = (position_seconds.max(0.0) * 1_000_000.0) as i64;
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.position_micros = position_micros;
        }
        tokio::spawn(async move {
            let ctxt = iface.signal_emitter();
            let _ = PlayerIface::seeked(ctxt, position_micros).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, webpage_url: &str) -> Song {
        Song {
            id: id.to_owned(),
            title: "Song Title".to_owned(),
            webpage_url: webpage_url.to_owned(),
            uploader: Some("Some Artist".to_owned()),
            duration: Some(201.5),
            origin: None,
        }
    }

    fn full_track() -> MprisTrack {
        MprisTrack {
            id: "abc".to_owned(),
            title: "Song Title".to_owned(),
            artist: Some("Some Artist".to_owned()),
            length_micros: 201_500_000,
            album: Some("Some Album".to_owned()),
            album_artist: Some("Album Artist".to_owned()),
            genre: Some("Rock".to_owned()),
            composer: Some("Composer".to_owned()),
            lyricist: Some("Lyricist".to_owned()),
            comment: Some("A comment".to_owned()),
            track_number: Some(3),
            disc_number: Some(1),
            bpm: Some(128),
            content_created: Some("2013-05-01T00:00:00".to_owned()),
            use_count: Some(42),
            last_used: Some("2023-11-14T22:13:20Z".to_owned()),
            url: Some("https://example.com/song".to_owned()),
            lyrics_text: Some("first line\nsecond line".to_owned()),
            art_url: Some("file:///tmp/cover.jpg".to_owned()),
        }
    }

    #[test]
    fn metadata_map_has_every_field_with_the_spec_type() {
        let map = metadata_map(&full_track());
        for key in [
            "mpris:trackid",
            "mpris:length",
            "mpris:artUrl",
            "xesam:title",
            "xesam:artist",
            "xesam:album",
            "xesam:albumArtist",
            "xesam:genre",
            "xesam:composer",
            "xesam:lyricist",
            "xesam:comment",
            "xesam:asText",
            "xesam:url",
            "xesam:trackNumber",
            "xesam:discNumber",
            "xesam:audioBPM",
            "xesam:contentCreated",
            "xesam:useCount",
            "xesam:lastUsed",
        ] {
            assert!(map.contains_key(key), "missing {key}");
        }
        let trackid = ObjectPath::try_from(map["mpris:trackid"].clone()).unwrap();
        assert_eq!(trackid, track_object_path("abc"));
        let length = i64::try_from(&map["mpris:length"]).unwrap();
        assert_eq!(length, 201_500_000);
        let artist = Vec::<String>::try_from(map["xesam:artist"].clone()).unwrap();
        assert_eq!(artist, vec!["Some Artist".to_owned()]);
        let title = String::try_from(map["xesam:title"].clone()).unwrap();
        assert_eq!(title, "Song Title");
        let art = String::try_from(map["mpris:artUrl"].clone()).unwrap();
        assert_eq!(art, "file:///tmp/cover.jpg");
        let bpm = i32::try_from(&map["xesam:audioBPM"]).unwrap();
        assert_eq!(bpm, 128);
        let track_number = i32::try_from(&map["xesam:trackNumber"]).unwrap();
        assert_eq!(track_number, 3);
        let use_count = i32::try_from(&map["xesam:useCount"]).unwrap();
        assert_eq!(use_count, 42);
    }

    #[test]
    fn metadata_map_omits_unknown_length_and_missing_fields() {
        let track = MprisTrack {
            id: "abc".to_owned(),
            title: "Song Title".to_owned(),
            ..MprisTrack::default()
        };
        let map = metadata_map(&track);
        assert!(map.contains_key("mpris:trackid"));
        assert!(!map.contains_key("mpris:length"));
        assert!(!map.contains_key("mpris:artUrl"));
        assert!(!map.contains_key("xesam:artist"));
        assert!(!map.contains_key("xesam:album"));
        assert!(!map.contains_key("xesam:genre"));
    }

    #[test]
    fn file_url_percent_encodes_path_bytes() {
        let url = file_url(Path::new("/home/you/My Music/#1 hit?.flac"));
        assert_eq!(url, "file:///home/you/My%20Music/%231%20hit%3F.flac");
        assert_eq!(
            file_url(Path::new("/home/you/plain-name_1.mp3")),
            "file:///home/you/plain-name_1.mp3"
        );
    }

    #[test]
    fn iso_from_unix_matches_known_timestamps() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_unix(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso_from_unix(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn local_meta_uses_db_row_and_drops_unknown_placeholders() {
        let local = LocalSong {
            path: "/music/song.flac".to_owned(),
            title: "Song Title".to_owned(),
            artist: "Some Artist".to_owned(),
            album: "Some Album".to_owned(),
            genre: "Unknown".to_owned(),
            year: Some(2013),
            duration: 201.5,
            mtime: 0,
            added_at: 0,
            play_count: 7,
            last_played: Some(1_700_000_000),
        };
        let s = song("/music/song.flac", "/music/song.flac");
        let meta = MprisLocalMeta::from_local(&s, Some(&local));
        assert_eq!(meta.album.as_deref(), Some("Some Album"));
        assert_eq!(meta.genre, None);
        assert_eq!(meta.content_created.as_deref(), Some("2013-01-01T00:00:00"));
        assert_eq!(meta.use_count, Some(7));
        assert_eq!(meta.last_used.as_deref(), Some("2023-11-14T22:13:20Z"));
    }

    #[test]
    fn track_from_song_builds_local_url_and_youtube_art_fallback() {
        let local_song = song(
            "/home/you/My Music/song.flac",
            "/home/you/My Music/song.flac",
        );
        let track = track_from_song(&local_song, &MprisLocalMeta::default(), None, None);
        assert_eq!(
            track.url.as_deref(),
            Some("file:///home/you/My%20Music/song.flac")
        );
        assert_eq!(track.length_micros, 201_500_000);

        let yt = song("dQw4w9WgXcQ", "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        let track = track_from_song(&yt, &MprisLocalMeta::default(), None, None);
        assert_eq!(
            track.art_url.as_deref(),
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")
        );
        assert_eq!(
            track.url.as_deref(),
            Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );

        let cached = track_from_song(
            &yt,
            &MprisLocalMeta::default(),
            Some("file:///tmp/covers/x.jpg".to_owned()),
            None,
        );
        assert_eq!(cached.art_url.as_deref(), Some("file:///tmp/covers/x.jpg"));
    }

    #[test]
    fn art_file_is_written_once_per_cover_key() {
        use image::ImageEncoder;
        let dir = tempfile::tempdir().unwrap();
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[200, 30, 90, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let url = art_url_in_dir(dir.path(), "track-1", &png).unwrap();
        assert!(url.starts_with("file://"), "{url}");
        assert!(url.ends_with(".png"), "{url}");
        let written = Path::new(url.strip_prefix("file://").unwrap());
        assert_eq!(std::fs::read(written).unwrap(), png);

        assert_eq!(art_url_in_dir(dir.path(), "track-1", &png).unwrap(), url);
        assert!(art_url_in_dir(dir.path(), "track-2", &[]).is_none());
    }
}
