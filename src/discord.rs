use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

const MAX_FRAME_BYTES: usize = 1024 * 1024;
const RETRY_SECS: u64 = 5;
const REFRESH_SECS: u64 = 15;
const TITLE_LIMIT: usize = 128;
const REPO_URL: &str = "https://github.com/JustRoccat/rs-pug";

// sandboxed clients expose the socket under their own directory
const SUBDIRS: [&str; 9] = [
    "",
    "app/com.discordapp.Discord",
    "app/com.discordapp.DiscordCanary",
    "app/com.discordapp.DiscordPTB",
    "app/dev.vencord.Vesktop",
    ".flatpak/com.discordapp.Discord/xdg-run",
    ".flatpak/dev.vencord.Vesktop/xdg-run",
    "snap.discord",
    "snap.discord-canary",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub url: String,
    pub position: f64,
    pub duration: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Presence {
    pub track: Option<Track>,
    pub paused: bool,
}

enum Msg {
    Sync(Presence),
    Art {
        track_id: String,
        art: Option<String>,
    },
    Config {
        enabled: bool,
        client_id: String,
    },
}

pub struct DiscordClient {
    tx: mpsc::UnboundedSender<Msg>,
}

impl DiscordClient {
    pub fn start(enabled: bool, client_id: String) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run_loop(enabled, client_id, rx, tx.clone()));
        Self { tx }
    }

    pub fn sync(&self, presence: Presence) {
        let _ = self.tx.send(Msg::Sync(presence));
    }

    pub fn set_config(&self, enabled: bool, client_id: String) {
        let _ = self.tx.send(Msg::Config { enabled, client_id });
    }
}

struct Worker {
    enabled: bool,
    client_id: String,
    presence: Presence,
    sent: Option<String>,
    sock: Option<UnixStream>,
    nonce: u64,
    last_attempt: std::time::Instant,
    art_cache: HashMap<String, Option<String>>,
}

impl Worker {
    async fn transmit(&mut self, force: bool) {
        let key = transmit_key(self.enabled, &self.client_id, &self.presence);
        if !force && self.sent.as_ref() == Some(&key) {
            return;
        }
        if !self.enabled || self.client_id.trim().is_empty() {
            self.clear().await;
            self.sent = Some(key);
            return;
        }
        if !self.ensure_connected().await {
            return;
        }
        let activity = match self.presence.track.clone() {
            Some(track) if !track.title.trim().is_empty() => {
                let art = self.cached_art(&track.id);
                activity(&track, self.presence.paused, art.as_deref())
            }
            _ => idle_activity(),
        };
        let Some(sock) = self.sock.as_mut() else {
            return;
        };
        self.nonce = self.nonce.wrapping_add(1);
        let payload = set_activity_payload(activity, self.nonce);
        if write_frame(sock, 1, &payload).await.is_err() {
            log::debug!("discord presence update failed");
            self.sock = None;
            return;
        }
        match tokio::time::timeout(Duration::from_secs(5), read_frame(sock)).await {
            Ok(Ok((1, reply)))
                if reply.get("cmd").and_then(|c| c.as_str()) == Some("SET_ACTIVITY") =>
            {
                log::debug!("discord reply: {reply}");
                self.sent = Some(key);
            }
            _ => {
                log::debug!("discord presence update failed");
                self.sock = None;
            }
        }
    }

    async fn ensure_connected(&mut self) -> bool {
        if self.sock.is_some() {
            return true;
        }
        if self.last_attempt.elapsed() < Duration::from_secs(RETRY_SECS) {
            return false;
        }
        self.last_attempt = std::time::Instant::now();
        match connect(&self.client_id).await {
            Ok(sock) => {
                self.sock = Some(sock);
                true
            }
            Err(err) => {
                log::debug!("discord ipc unavailable: {err}");
                false
            }
        }
    }

    async fn clear(&mut self) {
        if let Some(mut sock) = self.sock.take() {
            self.nonce = self.nonce.wrapping_add(1);
            let payload = serde_json::json!({
                "cmd": "SET_ACTIVITY",
                "args": {"pid": std::process::id(), "activity": serde_json::Value::Null},
                "nonce": self.nonce.to_string(),
            });
            let _ = write_frame(&mut sock, 1, &payload).await;
        }
    }

    fn cached_art(&self, track_id: &str) -> Option<String> {
        self.art_cache.get(track_id).cloned().flatten()
    }

    fn store_art(&mut self, track_id: String, art: Option<String>) {
        if self.art_cache.len() > 128 {
            self.art_cache.clear();
        }
        self.art_cache.insert(track_id, art);
    }
}

async fn resolve_artwork(track: &Track) -> Option<String> {
    if let Some(art) = youtube_artwork(&track.url) {
        log::debug!("discord cover: youtube {art}");
        return Some(art);
    }
    if crate::sonum::sonum_config_for_url(&track.url).is_some() {
        if let Some(art) = sonum_artwork(&track.id, &track.url) {
            log::debug!("discord cover: sonum {art}");
            return Some(art);
        }
    } else if let Some(art) = remote_thumbnail(&track.url).await {
        log::debug!("discord cover: ytdlp {art}");
        return Some(art);
    }
    let art = metadata_artwork(&track.artist, &track.title, track.duration).await;
    log::debug!(
        "discord cover: metadata {}",
        art.as_deref().unwrap_or("none")
    );
    art
}

async fn metadata_artwork(artist: &str, title: &str, duration: f64) -> Option<String> {
    let query = format!("{} {}", artist.trim(), title.trim());
    if query.trim().is_empty() {
        return None;
    }
    let url = format!(
        "https://itunes.apple.com/search?term={}&media=music&limit=5",
        crate::core::percent_encode_query(&query)
    );
    tokio::task::spawn_blocking(move || itunes_artwork(&url, duration))
        .await
        .ok()
        .flatten()
}

fn itunes_artwork(url: &str, duration: f64) -> Option<String> {
    let mut response = ureq::get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .call()
        .ok()?;
    let json: serde_json::Value = response.body_mut().read_json().ok()?;
    itunes_pick(json.get("results")?.as_array()?, duration)
}

fn itunes_pick(results: &[serde_json::Value], duration: f64) -> Option<String> {
    let pick = if duration > 0.0 {
        results
            .iter()
            .find(|result| {
                result
                    .get("trackTimeMillis")
                    .and_then(|ms| ms.as_u64())
                    .is_some_and(|ms| (ms as f64 / 1000.0 - duration).abs() <= 8.0)
            })
            .or_else(|| results.first())?
    } else {
        results.first()?
    };
    let art = pick.get("artworkUrl100")?.as_str()?;
    Some(art.replace("100x100bb", "600x600bb"))
}

fn sonum_artwork(track_id: &str, page_url: &str) -> Option<String> {
    let server = crate::sonum::sonum_config_for_url(page_url)?;
    sonum_direct_artwork(&server, track_id)
}

fn sonum_direct_artwork(server: &crate::sonum::SonumServer, track_id: &str) -> Option<String> {
    let id = track_id.trim();
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return None;
    }
    if server
        .api_token
        .as_ref()
        .is_some_and(|token| !token.trim().is_empty())
    {
        return None;
    }
    if host_unreachable_for_proxy(&server.host) {
        return None;
    }
    Some(format!(
        "{}/tracks/{id}/art?size=thumbnail&placeholder=false",
        server.base_url()
    ))
}

fn host_unreachable_for_proxy(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_lowercase();
    if host.is_empty() || host == "localhost" || host == "ip6-localhost" {
        return true;
    }
    if host.contains(':') {
        let bare = host.trim_matches(|c| c == '[' || c == ']').to_owned();
        return bare == "::1" || bare.starts_with("fc") || bare.starts_with("fd");
    }
    if !host.contains('.') {
        return true;
    }
    if host.ends_with(".local")
        || host.ends_with(".lan")
        || host.ends_with(".home")
        || host.ends_with(".internal")
        || host.ends_with(".localdomain")
    {
        return true;
    }
    let quads: Option<Vec<u8>> = host.split('.').map(|part| part.parse().ok()).collect();
    let Some(quads) = quads.filter(|quads| quads.len() == 4) else {
        return false;
    };
    let (a, b) = (quads[0], quads[1]);
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || a == 127
        || (a == 169 && b == 254)
}

async fn remote_thumbnail(page_url: &str) -> Option<String> {
    let url = page_url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new("yt-dlp")
            .arg("--no-playlist")
            .arg("--skip-download")
            .arg("--print")
            .arg("thumbnail")
            .arg("--")
            .arg(url)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let first = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "NA")?
        .to_owned();
    if first.len() > 2048 {
        return None;
    }
    (first.starts_with("http://") || first.starts_with("https://")).then_some(first)
}

async fn run_loop(
    enabled: bool,
    client_id: String,
    mut rx: mpsc::UnboundedReceiver<Msg>,
    tx: mpsc::UnboundedSender<Msg>,
) {
    let mut worker = Worker {
        enabled,
        client_id,
        presence: Presence::default(),
        sent: None,
        sock: None,
        nonce: 0,
        last_attempt: std::time::Instant::now()
            .checked_sub(Duration::from_secs(RETRY_SECS))
            .unwrap_or_else(std::time::Instant::now),
        art_cache: HashMap::new(),
    };
    let mut refresh = tokio::time::interval(Duration::from_secs(REFRESH_SECS));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let Some(msg) = msg else {
                    worker.clear().await;
                    break;
                };
                match msg {
                    Msg::Sync(presence) => {
                        let fresh = presence.track.as_ref().map(|track| track.id.clone())
                            != worker
                                .presence
                                .track
                                .as_ref()
                                .map(|track| track.id.clone());
                        worker.presence = presence;
                        if fresh {
                            if let Some(track) = worker.presence.track.clone() {
                                if !worker.art_cache.contains_key(&track.id) {
                                    let tx = tx.clone();
                                    tokio::spawn(async move {
                                        let art = resolve_artwork(&track).await;
                                        let _ = tx.send(Msg::Art {
                                            track_id: track.id,
                                            art,
                                        });
                                    });
                                }
                            }
                        }
                    }
                    Msg::Art { track_id, art } => {
                        worker.store_art(track_id.clone(), art);
                        if worker
                            .presence
                            .track
                            .as_ref()
                            .is_some_and(|track| track.id == track_id)
                        {
                            worker.transmit(true).await;
                            continue;
                        }
                    }
                    Msg::Config { enabled, client_id } => {
                        if worker.client_id != client_id {
                            worker.clear().await;
                        }
                        worker.enabled = enabled;
                        worker.client_id = client_id;
                        worker.sent = None;
                    }
                }
                worker.transmit(false).await;
            }
            _ = refresh.tick() => {
                if worker.presence.track.is_some() {
                    worker.transmit(true).await;
                }
            }
        }
    }
}

fn transmit_key(enabled: bool, client_id: &str, presence: &Presence) -> String {
    match &presence.track {
        None => format!("{enabled}|{client_id}|idle"),
        Some(track) => format!(
            "{enabled}|{client_id}|{}|{}|{}|{}",
            presence.paused, track.id, track.title, track.artist
        ),
    }
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub(crate) fn youtube_artwork(page: &str) -> Option<String> {
    youtube_id(page).map(|id| format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))
}

fn youtube_id(page: &str) -> Option<String> {
    let rest = page
        .strip_prefix("https://")
        .or_else(|| page.strip_prefix("http://"))?;
    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, format!("/{path}")),
        None => (rest, String::new()),
    };
    let host = host.to_lowercase();
    let host = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .or_else(|| host.strip_prefix("music."))
        .unwrap_or(&host);
    if host == "youtu.be" {
        return segment(&path);
    }
    if host == "youtube.com" || host == "youtube-nocookie.com" {
        if path.starts_with("/watch") {
            let query = path.split_once('?')?.1;
            for pair in query.split('&') {
                if let Some(id) = pair.strip_prefix("v=") {
                    return segment(id);
                }
            }
            return None;
        }
        for prefix in ["/shorts/", "/live/", "/embed/", "/v/"] {
            if let Some(id) = path.strip_prefix(prefix) {
                return segment(id);
            }
        }
    }
    None
}

fn segment(path: &str) -> Option<String> {
    let id = path
        .trim_start_matches('/')
        .split(['/', '?', '#', '&'])
        .next()?;
    (!id.is_empty()).then(|| id.to_owned())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn activity(track: &Track, paused: bool, art: Option<&str>) -> serde_json::Value {
    let mut activity = serde_json::json!({
        "type": 2,
        "status_display_type": 2,
        "details": truncate(track.title.trim(), TITLE_LIMIT),
        "details_url": REPO_URL,
        "instance": false,
    });
    let artist = track.artist.trim();
    if paused {
        activity["state"] =
            serde_json::Value::String(truncate(&format!("Paused - {artist}"), TITLE_LIMIT));
    } else if !artist.is_empty() {
        activity["state"] = serde_json::Value::String(truncate(artist, TITLE_LIMIT));
    }
    if !paused {
        let now = now_secs();
        let start = now.saturating_sub(track.position.max(0.0) as u64);
        activity["timestamps"] = serde_json::json!({"start": start});
        if track.duration > 0.0 {
            activity["timestamps"]["end"] =
                serde_json::Value::from(start.saturating_add(track.duration as u64));
        }
    }
    if let Some(art) = art {
        activity["assets"] = serde_json::json!({
            "large_image": art,
            "large_text": "rs-pug",
            "large_url": REPO_URL,
        });
    }
    activity
}

fn idle_activity() -> serde_json::Value {
    serde_json::json!({
        "type": 2,
        "status_display_type": 2,
        "details": "Idling...",
        "instance": false,
    })
}

fn set_activity_payload(activity: serde_json::Value, nonce: u64) -> serde_json::Value {
    serde_json::json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": std::process::id(),
            "activity": activity,
        },
        "nonce": nonce.to_string(),
    })
}

fn socket_paths() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(dir) = std::env::var(key) {
            if !dir.trim().is_empty() {
                bases.push(dir);
            }
        }
    }
    // UID comes from login shells, avoids a libc dependency for /run/user lookup
    if let Ok(uid) = std::env::var("UID") {
        if !uid.trim().is_empty() {
            bases.push(format!("/run/user/{uid}"));
        }
    }
    if !bases.iter().any(|base| base == "/tmp") {
        bases.push("/tmp".to_owned());
    }
    let mut out = Vec::new();
    for base in bases {
        for sub in SUBDIRS {
            for slot in 0..10 {
                let path = if sub.is_empty() {
                    PathBuf::from(format!("{base}/discord-ipc-{slot}"))
                } else {
                    PathBuf::from(format!("{base}/{sub}/discord-ipc-{slot}"))
                };
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out
}

async fn read_frame(
    sock: &mut (impl tokio::io::AsyncRead + Unpin),
) -> std::io::Result<(u32, serde_json::Value)> {
    let mut header = [0u8; 8];
    sock.read_exact(&mut header).await?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "discord frame too large",
        ));
    }
    let mut body = vec![0u8; len];
    sock.read_exact(&mut body).await?;
    let value = serde_json::from_slice(&body)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    Ok((opcode, value))
}

async fn write_frame(
    sock: &mut (impl tokio::io::AsyncWrite + Unpin),
    opcode: u32,
    payload: &serde_json::Value,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(payload)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    sock.write_all(&frame).await
}

async fn connect(client_id: &str) -> std::io::Result<UnixStream> {
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "discord socket not found");
    for path in socket_paths() {
        match UnixStream::connect(&path).await {
            Ok(mut sock) => {
                let hello = serde_json::json!({"v": 1, "client_id": client_id});
                if write_frame(&mut sock, 0, &hello).await.is_ok()
                    && matches!(
                        tokio::time::timeout(Duration::from_secs(5), read_frame(&mut sock)).await,
                        Ok(Ok((0, _)))
                    )
                {
                    log::info!("discord rich presence connected ({})", path.display());
                    return Ok(sock);
                }
            }
            Err(err) => last = err,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Track {
        Track {
            id: "abc".to_owned(),
            title: "Song Title".to_owned(),
            artist: "Some Artist".to_owned(),
            url: "https://www.youtube.com/watch?v=abc".to_owned(),
            position: 12.0,
            duration: 200.0,
        }
    }

    #[test]
    fn truncate_keeps_short_text_and_cuts_graphemes() {
        assert_eq!(truncate("abc", TITLE_LIMIT), "abc");
        assert_eq!(
            truncate(&"🎵".repeat(200), TITLE_LIMIT).chars().count(),
            128
        );
    }

    #[test]
    fn playing_activity_has_timestamps() {
        let activity = activity(&track(), false, None);
        assert_eq!(activity["type"], 2);
        assert_eq!(activity["status_display_type"], 2);
        assert_eq!(activity["details"], "Song Title");
        assert_eq!(activity["state"], "Some Artist");
        assert!(activity["timestamps"]["start"].is_number());
        assert!(activity["timestamps"]["end"].is_number());
        assert_eq!(activity["details_url"], REPO_URL);
        assert!(activity.get("assets").is_none());
    }

    #[test]
    fn paused_activity_has_no_timer_or_button() {
        let activity = activity(&track(), true, None);
        assert_eq!(activity["state"], "Paused - Some Artist");
        assert!(activity.get("timestamps").is_none());
        assert!(activity.get("buttons").is_none());
    }

    #[test]
    fn local_file_has_no_button() {
        let mut track = track();
        track.url = "/home/you/music/song.flac".to_owned();
        let activity = activity(&track, false, None);
        assert!(activity.get("buttons").is_none());
        assert!(activity.get("assets").is_none());
    }

    #[test]
    fn youtube_id_supports_watch_short_and_share_links() {
        let art = |page: &str| youtube_artwork(page).unwrap();
        assert_eq!(
            art("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
        );
        assert_eq!(
            art("https://youtu.be/dQw4w9WgXcQ?t=42"),
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
        );
        assert_eq!(
            art("https://www.youtube.com/shorts/dQw4w9WgXcQ"),
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
        );
        assert_eq!(
            art("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=abc"),
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
        );
        assert_eq!(youtube_artwork("https://soundcloud.com/artist/track"), None);
        assert_eq!(youtube_artwork("/home/you/music/song.flac"), None);
        assert_eq!(
            youtube_artwork("https://www.youtube.com/watch?list=abc"),
            None
        );
    }

    #[test]
    fn playing_youtube_track_has_cover_art() {
        let art = youtube_artwork(&track().url);
        let activity = activity(&track(), false, art.as_deref());
        assert_eq!(
            activity["assets"]["large_image"],
            "https://i.ytimg.com/vi/abc/hqdefault.jpg"
        );
        assert_eq!(activity["assets"]["large_url"], REPO_URL);
    }

    #[test]
    fn host_unreachable_for_proxy_marks_lan_and_allows_public() {
        for host in [
            "192.168.1.50",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "127.0.0.1",
            "localhost",
            "nas",
            "printer.local",
            "music.lan",
            "::1",
        ] {
            assert!(host_unreachable_for_proxy(host), "{host}");
        }
        assert!(!host_unreachable_for_proxy("172.15.0.1"));
        assert!(!host_unreachable_for_proxy("172.32.0.1"));
        assert!(!host_unreachable_for_proxy("8.8.8.8"));
        assert!(!host_unreachable_for_proxy("music.example.com"));
    }

    #[test]
    fn itunes_pick_prefers_duration_match_then_first() {
        let results = serde_json::json!([
            {"artworkUrl100": "https://x/100x100bb.jpg", "trackTimeMillis": 300000},
            {"artworkUrl100": "https://y/100x100bb.jpg", "trackTimeMillis": 200000},
        ]);
        let results = results.as_array().unwrap();
        assert_eq!(
            itunes_pick(results, 200.0),
            Some("https://y/600x600bb.jpg".to_owned())
        );
        assert_eq!(
            itunes_pick(results, 0.0),
            Some("https://x/600x600bb.jpg".to_owned())
        );
        assert_eq!(itunes_pick(&[], 200.0), None);
        let missing = serde_json::json!([{"trackTimeMillis": 200000}]);
        assert_eq!(itunes_pick(missing.as_array().unwrap(), 200.0), None);
    }

    #[tokio::test]
    async fn metadata_artwork_rejects_empty_query_without_network() {
        assert_eq!(metadata_artwork("", "", 0.0).await, None);
        assert_eq!(metadata_artwork("  ", "  ", 180.0).await, None);
    }

    #[test]
    fn sonum_artwork_rejects_bad_ids_without_config() {
        assert_eq!(
            sonum_artwork("", "https://www.youtube.com/watch?v=abc"),
            None
        );
        assert_eq!(
            sonum_artwork("../evil", "https://www.youtube.com/watch?v=abc"),
            None
        );
        assert_eq!(
            sonum_artwork("abc", "https://www.youtube.com/watch?v=abc"),
            None
        );
    }

    #[test]
    fn idle_activity_shows_idling_without_track_fields() {
        let idle = idle_activity();
        assert_eq!(idle["details"], "Idling...");
        assert_eq!(idle["type"], 2);
        assert!(idle.get("state").is_none());
        assert!(idle.get("timestamps").is_none());
        assert!(idle.get("buttons").is_none());
        assert!(idle.get("assets").is_none());
        assert_eq!(
            transmit_key(true, "id", &Presence::default()),
            "true|id|idle"
        );
    }

    #[tokio::test]
    async fn remote_thumbnail_rejects_non_http_without_subprocess() {
        assert_eq!(remote_thumbnail("/home/you/music/song.flac").await, None);
        assert_eq!(remote_thumbnail("").await, None);
    }

    #[test]
    fn transmit_key_ignores_playback_position() {
        let mut first = Presence {
            track: Some(track()),
            paused: false,
        };
        let mut second = first.clone();
        second.track.as_mut().unwrap().position = 150.0;
        assert_eq!(
            transmit_key(true, "id", &first),
            transmit_key(true, "id", &second)
        );
        first.paused = true;
        assert_ne!(
            transmit_key(true, "id", &first),
            transmit_key(true, "id", &second)
        );
    }

    #[test]
    fn socket_paths_cover_all_slots_without_duplicates() {
        let paths = socket_paths();
        assert!(!paths.is_empty());
        for slot in 0..10 {
            assert!(
                paths
                    .iter()
                    .any(|p| p.ends_with(format!("discord-ipc-{slot}")))
            );
        }
        assert!(
            paths
                .iter()
                .any(|p| p.to_string_lossy().contains("app/com.discordapp.Discord"))
        );
        let mut unique = paths.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), paths.len());
    }

    #[tokio::test]
    async fn frame_roundtrip_over_duplex() {
        let (mut first, mut second) = tokio::io::duplex(1024);
        let payload = serde_json::json!({"v": 1, "client_id": "abc"});
        write_frame(&mut first, 0, &payload).await.unwrap();
        let (opcode, value) = read_frame(&mut second).await.unwrap();
        assert_eq!(opcode, 0);
        assert_eq!(value, payload);
    }
}
