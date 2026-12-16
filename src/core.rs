use crate::{
    config::Config,
    model::{LocalSong, Song},
    mpv::{Mpv, MpvEvent},
    plugins::PluginManager,
};
use anyhow::{Context, Result};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey, Tag};
use serde::Deserialize;
use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;
use std::{
    collections::{HashSet, VecDeque},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::UnixStream,
    process::{Child, Command},
    sync::mpsc,
    time,
};

#[derive(Debug)]
pub enum CoreCmd {
    Search(String),
    SearchAlbums(String),
    Play(Song),
    SmartQueue(Song),
    TogglePause,
    SetPaused(bool),
    Stop,
    VolumeUp,
    VolumeDown,
    SetVolume(u8),
    SeekBy(i32),
    SeekTo(f64),
    SetSpeed(f32),
    PlayUrl {
        url: String,
        title: Option<String>,
    },
    RawMpv(Value),
    ToggleMute,
    SetMuted(bool),
    Next,
    Prev,
    UpdateSearchSource(
        crate::config::SearchSource,
        std::sync::Arc<Vec<crate::config::CustomSource>>,
    ),
    DownloadSong {
        song: Song,
        path: String,
        format: String,
    },
    Quit,
    HandleSearchDone {
        seq: u64,
        songs: Vec<Song>,
    },
    HandleSearchFailed {
        seq: u64,
        msg: String,
    },
    HandlePlayReady {
        seq: u64,
        song: Song,
    },
    HandleAlbumSearchDone {
        seq: u64,
        albums: Vec<crate::model::Album>,
    },
    HandleAlbumSearchFailed {
        seq: u64,
        msg: String,
    },
    SmartQueueDone {
        for_id: String,
        song: Song,
    },
    ExpandAlbum {
        index: usize,
        url: String,
        artist: String,
    },
    HandleAlbumExpanded {
        index: usize,
        songs: Vec<Song>,
    },
    FallbackDone {
        old_id: String,
        fb: Option<Song>,
    },
}

#[derive(Debug)]
pub enum CoreEvent {
    SearchDone(Vec<Song>),
    AlbumSearchDone(Vec<crate::model::Album>),
    SearchFailed(String),
    AlbumSearchFailed(String),
    AlbumExpanded {
        index: usize,
        songs: Vec<Song>,
    },
    AlbumExpandFailed(String),
    Started(Song),
    Paused,
    Resumed,
    Stopped,
    TrackFinished,
    MpvRestarted,
    YtFallback {
        old_id: String,
        song: Song,
        label: String,
    },
    Progress {
        position: f64,
        duration: f64,
    },
    VolumeChanged(u8),
    MuteChanged(bool),
    Error(String),
    LibraryRefreshDone,
    DownloadFinished(Result<String, String>),
}

pub struct Core {
    config: Config,
    custom_sources: std::sync::Arc<Vec<crate::config::CustomSource>>,
    mpv_child: Child,
    mpv: Mpv,
    mpv_events: Option<mpsc::UnboundedReceiver<MpvEvent>>,
    history: VecDeque<Song>,
    volume: u8,
    muted: bool,
    paused: bool,
    was_playing: bool,
    playing_since: Option<std::time::Instant>,
    failed_over: Option<String>,
    fallback_pending: Option<String>,
    last_nav: Option<std::time::Instant>,
    last_pos: Option<f64>,
    play_gen: u64,
    search_gen: u64,
    album_gen: u64,
    plugins: Arc<Mutex<PluginManager>>,
}

impl Core {
    pub async fn new(config: Config, plugins: Arc<Mutex<PluginManager>>) -> Result<Self> {
        let mpv_child = spawn_mpv(&config)?;
        wait_for_mpv_socket(config.mpv.socket.as_str()).await?;
        restrict_socket_permissions(config.mpv.socket.as_str());
        let custom_sources = std::sync::Arc::new(config.search.custom_sources.clone());
        let (mpv_event_tx, mpv_event_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(config.mpv.socket.as_str(), mpv_event_tx);
        let core = Self {
            plugins,
            config,
            custom_sources,
            mpv_child,
            mpv,
            mpv_events: Some(mpv_event_rx),
            history: VecDeque::new(),
            volume: 70,
            muted: false,
            paused: false,
            was_playing: false,
            playing_since: None,
            failed_over: None,
            fallback_pending: None,
            last_nav: None,
            last_pos: None,
            play_gen: 0,
            search_gen: 0,
            album_gen: 0,
        };
        Ok(core)
    }

    pub async fn run(
        mut self,
        mut rx: mpsc::UnboundedReceiver<CoreCmd>,
        tx: mpsc::UnboundedSender<CoreEvent>,
        cmd_tx: mpsc::UnboundedSender<CoreCmd>,
    ) {
        let mut tick = time::interval(Duration::from_millis(700));
        let mut mpv_events = self.mpv_events.take().expect("mpv events");
        let play_tx = spawn_play_pipeline(Arc::clone(&self.plugins), cmd_tx.clone());
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if matches!(self.mpv_child.try_wait(), Ok(Some(_)))
                        && let Err(err) =
                            self.respawn_mpv(&mut mpv_events, &tx).await
                    {
                        log::warn!("mpv respawn failed: {err}");
                    }
                    if let Err(err) = self.poll_playback_finished(&tx, &cmd_tx).await {
                        let msg = err.to_string();
                        if !msg.contains("mpv connection lost")
                            && !msg.contains("mpv response timeout")
                        {
                            let _ = tx.send(CoreEvent::Error(format!("{err:#}")));
                        }
                    }
                }
                msg = mpv_events.recv() => {
                    if let Some(MpvEvent::EndFile { reason }) = msg
                        && reason == "error"
                    {
                        // take the same state the poll path takes, or it emits a second TrackFinished
                        self.was_playing = false;
                        let started = self.playing_since.take();
                        if !self.maybe_failover(started, &cmd_tx) {
                            let _ = tx.send(CoreEvent::TrackFinished);
                        }
                    }
                }
                maybe_cmd = rx.recv() => {
                    let Some(cmd) = maybe_cmd else { break };
                    let res = match cmd {
                        CoreCmd::Search(query) => {
                            let limit = self.config.search.limit.max(1);
                            let source = self.config.search.source;
                            let customs = std::sync::Arc::clone(&self.custom_sources);
                            let plugins = std::sync::Arc::clone(&self.plugins);
                            let cmd_tx = cmd_tx.clone();
                            self.search_gen = self.search_gen.wrapping_add(1);
                            let seq = self.search_gen;
                            tokio::spawn(async move {
                                let query = plugin_search_query(plugins, query).await;
                                match search_songs(limit, query, source, &customs).await {
                                    Ok(songs) => { let _ = cmd_tx.send(CoreCmd::HandleSearchDone { seq, songs }); }
                                    Err(err) => { let _ = cmd_tx.send(CoreCmd::HandleSearchFailed { seq, msg: format!("{err:#}") }); }
                                }
                            });
                            Ok(())
                        }
                        CoreCmd::SearchAlbums(query) => {
                            let limit = self.config.search.limit.max(1);
                            let source = self.config.search.source;
                            let customs = std::sync::Arc::clone(&self.custom_sources);
                            let plugins = std::sync::Arc::clone(&self.plugins);
                            let cmd_tx = cmd_tx.clone();
                            self.album_gen = self.album_gen.wrapping_add(1);
                            let seq = self.album_gen;
                            tokio::spawn(async move {
                                let query = plugin_search_query(plugins, query).await;
                                match search_albums(limit, query, source, &customs).await {
                                    Ok(albums) => { let _ = cmd_tx.send(CoreCmd::HandleAlbumSearchDone { seq, albums }); }
                                    Err(err) => { let _ = cmd_tx.send(CoreCmd::HandleAlbumSearchFailed { seq, msg: format!("{err:#}") }); }
                                }
                            });
                            Ok(())
                        }
                        CoreCmd::ExpandAlbum { index, url, artist } => {
                            let cmd_tx = cmd_tx.clone();
                            let tx = tx.clone();
                            tokio::spawn(async move {
                                match expand_playlist(&url, &artist).await {
                                    Ok(songs) => { let _ = cmd_tx.send(CoreCmd::HandleAlbumExpanded { index, songs }); }
                                    Err(err) => { let _ = tx.send(CoreEvent::AlbumExpandFailed(format!("{err:#}"))); }
                                }
                            });
                            Ok(())
                        }
                        CoreCmd::Play(song) => {
                            self.play_gen = self.play_gen.wrapping_add(1);
                            let _ = play_tx.send((self.play_gen, song));
                            Ok(())
                        },
                        CoreCmd::SmartQueue(song) => {
                            let source = self.config.search.source;
                            let customs = std::sync::Arc::clone(&self.custom_sources);
                            let tx = tx.clone();
                            let cmd_tx = cmd_tx.clone();
                            tokio::spawn(async move {
                                if let Err(err) = perform_smart_queue(song, source, &customs, cmd_tx).await {
                                    let _ = tx.send(CoreEvent::Error(format!("{err:#}")));
                                }
                            });
                            Ok(())
                        }
                        CoreCmd::SmartQueueDone { for_id, song } => {
                            if self.history.front().is_some_and(|s| s.id == for_id) {
                                self.play_gen = self.play_gen.wrapping_add(1);
                                let _ = play_tx.send((self.play_gen, song));
                            }
                            Ok(())
                        }
                        CoreCmd::TogglePause => self.toggle_pause(&tx).await,
                        CoreCmd::SetPaused(paused) => self.set_paused(paused, &tx).await,
                        CoreCmd::Stop => {
                            self.play_gen = self.play_gen.wrapping_add(1);
                            self.stop(&tx).await
                        }
                        CoreCmd::VolumeUp => self.change_volume(5, &tx).await,
                        CoreCmd::VolumeDown => self.change_volume(-5, &tx).await,
                        CoreCmd::SetVolume(value) => self.set_volume(value, &tx).await,
                        CoreCmd::SeekBy(seconds) => self.seek_by(seconds, &tx).await,
                        CoreCmd::SeekTo(position) => self.seek_to(position, &tx).await,
                        CoreCmd::SetSpeed(speed) => self.set_speed(speed, &tx).await,
                        CoreCmd::PlayUrl { url, title } => {
                            let song = Song {
                                id: url.clone(),
                                title: title.unwrap_or_else(|| url.clone()),
                                webpage_url: url,
                                uploader: None,
                                duration: None,
                                origin: None,
                            };
                            self.play_gen = self.play_gen.wrapping_add(1);
                            let _ = play_tx.send((self.play_gen, song));
                            Ok(())
                        }
                        CoreCmd::RawMpv(command) => self.mpv.cmd(command).await,
                        CoreCmd::ToggleMute => self.toggle_mute(&tx).await,
                        CoreCmd::SetMuted(muted) => self.set_muted(muted, &tx).await,
                        CoreCmd::Next => self.next(&tx).await,
                        CoreCmd::Prev => self.prev(&tx).await,
                        CoreCmd::DownloadSong { song, path, format } => {
                            let format =
                                crate::config::normalize_download_format(&format);
                            let tx = tx.clone();
                            tokio::spawn(async move {
                                let res = download_song(song.clone(), path, &format).await;
                                let _ = tx.send(CoreEvent::DownloadFinished(res));
                            });
                            Ok(())
                        }
                        CoreCmd::UpdateSearchSource(source, customs) => {
                            self.config.search.source = source;
                            self.custom_sources = customs;
                            Ok(())
                        }
                        CoreCmd::HandleSearchDone { seq, songs } => {
                            if seq != self.search_gen {
                                Ok(())
                            } else {
                                let plugins = std::sync::Arc::clone(&self.plugins);
                                let tx = tx.clone();
                                tokio::spawn(async move {
                                    let songs = plugin_search_results(plugins, songs).await;
                                    let _ = tx.send(CoreEvent::SearchDone(songs));
                                });
                                Ok(())
                            }
                        }
                        CoreCmd::HandleSearchFailed { seq, msg } => {
                            if seq == self.search_gen {
                                let _ = tx.send(CoreEvent::SearchFailed(msg));
                            }
                            Ok(())
                        }
                        CoreCmd::HandleAlbumSearchDone { seq, albums } => {
                            if seq == self.album_gen {
                                let _ = tx.send(CoreEvent::AlbumSearchDone(albums));
                            }
                            Ok(())
                        }
                        CoreCmd::HandleAlbumSearchFailed { seq, msg } => {
                            if seq == self.album_gen {
                                let _ = tx.send(CoreEvent::AlbumSearchFailed(msg));
                            }
                            Ok(())
                        }
                        CoreCmd::HandleAlbumExpanded { index, songs } => {
                            let _ = tx.send(CoreEvent::AlbumExpanded { index, songs });
                            Ok(())
                        }
                        CoreCmd::HandlePlayReady { seq, song } => {
                            if seq != self.play_gen {
                                Ok(())
                            } else {
                                self.failed_over = None;
                                self.play(song, &tx).await
                            }
                        }
                        CoreCmd::FallbackDone { old_id, fb } => {
                            if self.fallback_pending.as_deref() != Some(old_id.as_str()) {
                                Ok(())
                            } else {
                                self.fallback_pending = None;
                                match fb {
                                    Some(song) => {
                                        let label = origin_label(song.origin.as_deref());
                                        self.failed_over = Some(old_id.clone());
                                        let play = self.play(song.clone(), &tx).await;
                                        if play.is_ok() {
                                            let _ = tx.send(CoreEvent::YtFallback {
                                                old_id,
                                                song,
                                                label,
                                            });
                                        }
                                        play
                                    }
                                    None => {
                                        let _ = tx.send(CoreEvent::TrackFinished);
                                        Ok(())
                                    }
                                }
                            }
                        }
                        CoreCmd::Quit => break,
                    };
                    if let Err(err) = res {
                        let _ = tx.send(CoreEvent::Error(format!("{err:#}")));
                    }
                }
            }
        }
        let _ = self.mpv_child.kill().await;
    }
    async fn play(&mut self, song: Song, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv
            .cmd(json!(["loadfile", song.webpage_url, "replace"]))
            .await?;
        self.mpv
            .cmd(json!(["set_property", "pause", false]))
            .await?;
        self.paused = false;
        self.history.push_front(song.clone());
        if self.history.len() > 128 {
            self.history.pop_back();
        }
        self.was_playing = true;
        self.playing_since = Some(std::time::Instant::now());
        self.fallback_pending = None;
        self.last_pos = None;
        let _ = tx.send(CoreEvent::Started(song));
        Ok(())
    }
    async fn toggle_pause(&mut self, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        let paused = !self.paused;
        self.mpv
            .cmd(json!(["set_property", "pause", paused]))
            .await?;
        self.paused = paused;
        let _ = tx.send(if paused {
            CoreEvent::Paused
        } else {
            CoreEvent::Resumed
        });
        Ok(())
    }
    async fn set_paused(
        &mut self,
        paused: bool,
        tx: &mpsc::UnboundedSender<CoreEvent>,
    ) -> Result<()> {
        self.mpv
            .cmd(json!(["set_property", "pause", paused]))
            .await?;
        self.paused = paused;
        let _ = tx.send(if paused {
            CoreEvent::Paused
        } else {
            CoreEvent::Resumed
        });
        Ok(())
    }
    async fn stop(&mut self, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv.cmd(json!(["stop"])).await?;
        self.was_playing = false;
        self.playing_since = None;
        self.fallback_pending = None;
        self.last_pos = None;
        self.paused = false;
        let _ = tx.send(CoreEvent::Stopped);
        Ok(())
    }
    async fn next(&mut self, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv.cmd(json!(["playlist-next", "force"])).await?;
        self.last_nav = Some(std::time::Instant::now());
        let cancelled = self.fallback_pending.take().is_some();
        let _ = tx.send(if cancelled {
            CoreEvent::TrackFinished
        } else if self.paused {
            CoreEvent::Paused
        } else {
            CoreEvent::Resumed
        });
        Ok(())
    }
    async fn prev(&mut self, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv.cmd(json!(["playlist-prev", "force"])).await?;
        self.last_nav = Some(std::time::Instant::now());
        let cancelled = self.fallback_pending.take().is_some();
        let _ = tx.send(if cancelled {
            CoreEvent::TrackFinished
        } else if self.paused {
            CoreEvent::Paused
        } else {
            CoreEvent::Resumed
        });
        Ok(())
    }
    async fn change_volume(
        &mut self,
        delta: i8,
        tx: &mpsc::UnboundedSender<CoreEvent>,
    ) -> Result<()> {
        let next = (self.volume as i16 + delta as i16).clamp(0, 130) as u8;
        self.mpv
            .cmd(json!(["set_property", "volume", next]))
            .await?;
        self.volume = next;
        let _ = tx.send(CoreEvent::VolumeChanged(next));
        Ok(())
    }
    async fn set_volume(&mut self, value: u8, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        let next = value.min(130);
        self.mpv
            .cmd(json!(["set_property", "volume", next]))
            .await?;
        self.volume = next;
        let _ = tx.send(CoreEvent::VolumeChanged(next));
        Ok(())
    }
    async fn seek_by(&self, seconds: i32, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv.cmd(json!(["seek", seconds, "relative"])).await?;
        if !self.paused {
            let _ = tx.send(CoreEvent::Resumed);
        }
        Ok(())
    }
    async fn seek_to(&self, position: f64, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv
            .cmd(json!(["seek", position.max(0.0), "absolute"]))
            .await?;
        if !self.paused {
            let _ = tx.send(CoreEvent::Resumed);
        }
        Ok(())
    }
    async fn set_speed(&self, speed: f32, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        let clamped = speed.clamp(0.25, 2.0);
        self.mpv
            .cmd(json!(["set_property", "speed", clamped]))
            .await?;
        if !self.paused {
            let _ = tx.send(CoreEvent::Resumed);
        }
        Ok(())
    }
    async fn toggle_mute(&mut self, tx: &mpsc::UnboundedSender<CoreEvent>) -> Result<()> {
        self.mpv.cmd(json!(["cycle", "mute"])).await?;
        self.muted = !self.muted;
        let _ = tx.send(CoreEvent::MuteChanged(self.muted));
        Ok(())
    }
    async fn set_muted(
        &mut self,
        muted: bool,
        tx: &mpsc::UnboundedSender<CoreEvent>,
    ) -> Result<()> {
        self.mpv.cmd(json!(["set_property", "mute", muted])).await?;
        self.muted = muted;
        let _ = tx.send(CoreEvent::MuteChanged(self.muted));
        Ok(())
    }
    fn maybe_failover(
        &mut self,
        started: Option<std::time::Instant>,
        cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
    ) -> bool {
        let early = started.is_some_and(|t| t.elapsed() < Duration::from_secs(5))
            || self.last_pos.is_none_or(|pos| pos < 5.0);
        let naved = match (started, self.last_nav) {
            (Some(s), Some(n)) => n > s,
            _ => false,
        };
        let Some(song) = self.history.front().cloned() else {
            return false;
        };
        if !want_fallback(
            &song,
            early,
            self.last_pos,
            naved,
            self.fallback_pending.is_some(),
            self.failed_over.as_deref(),
        ) {
            return false;
        }
        self.fallback_pending = Some(song.id.clone());
        let customs = std::sync::Arc::clone(&self.custom_sources);
        let cmd_tx = cmd_tx.clone();
        tokio::spawn(async move {
            let fb = find_fallback(&song, &customs).await;
            let _ = cmd_tx.send(CoreCmd::FallbackDone {
                old_id: song.id.clone(),
                fb,
            });
        });
        true
    }
    async fn respawn_mpv(
        &mut self,
        events_rx: &mut mpsc::UnboundedReceiver<MpvEvent>,
        tx: &mpsc::UnboundedSender<CoreEvent>,
    ) -> Result<()> {
        let child = spawn_mpv(&self.config)?;
        wait_for_mpv_socket(self.config.mpv.socket.as_str()).await?;
        restrict_socket_permissions(self.config.mpv.socket.as_str());
        let (evt_tx, evt_rx) = mpsc::unbounded_channel();
        self.mpv = Mpv::connect(self.config.mpv.socket.as_str(), evt_tx);
        self.mpv_child = child;
        *events_rx = evt_rx;
        self.paused = false;
        let _ = self
            .mpv
            .cmd(json!(["set_property", "volume", self.volume]))
            .await;
        let _ = tx.send(CoreEvent::MpvRestarted);
        Ok(())
    }
    async fn poll_playback_finished(
        &mut self,
        tx: &mpsc::UnboundedSender<CoreEvent>,
        cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
    ) -> Result<()> {
        let is_playing = !crate::mpv::parse_bool(&self.mpv.get("idle-active").await?)?;
        if self.was_playing && !is_playing {
            self.was_playing = false;
            let started = self.playing_since.take();
            if !self.maybe_failover(started, cmd_tx) {
                let _ = tx.send(CoreEvent::TrackFinished);
            }
        }
        if is_playing {
            if let Some(paused) = crate::mpv::parse_bool_opt(&self.mpv.get("pause").await?)
                && paused != self.paused
            {
                self.paused = paused;
                let _ = tx.send(if paused {
                    CoreEvent::Paused
                } else {
                    CoreEvent::Resumed
                });
            }
            let position = crate::mpv::parse_number_opt(&self.mpv.get("time-pos").await?);
            let duration =
                crate::mpv::parse_number_opt(&self.mpv.get("duration").await?).unwrap_or(0.0);
            if let Some(position) = position {
                self.last_pos = Some(position);
                let _ = tx.send(CoreEvent::Progress { position, duration });
            }
        }
        self.was_playing = is_playing;
        Ok(())
    }
}
async fn plugin_search_query(plugins: Arc<Mutex<PluginManager>>, query: String) -> String {
    let fallback = query.clone();
    let job = tokio::task::spawn_blocking(move || {
        plugins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .transform_search_query(query)
    });
    match tokio::time::timeout(crate::plugins::PLUGIN_TASK_TIMEOUT, job).await {
        Ok(Ok(query)) => query,
        _ => fallback,
    }
}
async fn plugin_search_results(plugins: Arc<Mutex<PluginManager>>, songs: Vec<Song>) -> Vec<Song> {
    let fallback = songs.clone();
    let job = tokio::task::spawn_blocking(move || {
        plugins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .transform_search_results(songs)
    });
    match tokio::time::timeout(crate::plugins::PLUGIN_TASK_TIMEOUT, job).await {
        Ok(Ok(songs)) => songs,
        _ => fallback,
    }
}
async fn plugin_song_start(plugins: Arc<Mutex<PluginManager>>, song: Song) -> Song {
    let fallback = song.clone();
    let job = tokio::task::spawn_blocking(move || {
        plugins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .transform_song_start(song)
    });
    match tokio::time::timeout(crate::plugins::PLUGIN_TASK_TIMEOUT, job).await {
        Ok(Ok(song)) => song,
        _ => fallback,
    }
}
fn spawn_play_pipeline(
    plugins: Arc<Mutex<PluginManager>>,
    cmd_tx: mpsc::UnboundedSender<CoreCmd>,
) -> mpsc::UnboundedSender<(u64, Song)> {
    let (play_tx, mut play_rx) = mpsc::unbounded_channel::<(u64, Song)>();
    tokio::spawn(async move {
        while let Some((seq, song)) = play_rx.recv().await {
            let song = plugin_song_start(Arc::clone(&plugins), song).await;
            if cmd_tx.send(CoreCmd::HandlePlayReady { seq, song }).is_err() {
                break;
            }
        }
    });
    play_tx
}
#[derive(Debug, Deserialize)]
struct FlatSearch {
    #[serde(default)]
    entries: Vec<FlatEntry>,
}
#[derive(Debug, Deserialize)]
struct FlatEntry {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    url: Option<String>,
    webpage_url: Option<String>,
    #[serde(default)]
    uploader: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    ie_key: Option<String>,
}
fn spawn_mpv(config: &Config) -> Result<Child> {
    crate::config::ensure_socket_parent(&config.mpv.socket);
    let sonum_servers = crate::sonum::load_sonum_config().all_servers();
    for server in sonum_servers.iter().filter(|s| s.token_over_plaintext()) {
        log::warn!(
            "Sonum api_token for '{}' is set with non-loopback host over plain http ({}); consider scheme = \"https\"",
            server.display_name(),
            server.base_url()
        );
    }
    let mut mpv = Command::new("mpv");
    mpv.arg("--idle")
        .arg("--no-video")
        .arg("--profile=high-quality")
        .arg("--audio-display=no")
        .arg("--volume=70")
        .arg("--audio-client-name=rs-pug")
        .arg(format!(
            "--replaygain={}",
            crate::config::mpv_replaygain(&config.general.replaygain_mode)
        ))
        .arg(format!(
            "--gapless-audio={}",
            if config.general.gapless { "yes" } else { "no" }
        ))
        .arg(format!("--input-ipc-server={}", config.mpv.socket));
    let sonum_tokens: Vec<&str> = sonum_servers
        .iter()
        .filter_map(|s| s.api_token.as_deref())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    if sonum_tokens.len() > 1 {
        log::warn!("multiple Sonum servers define api_token; mpv streaming uses the first one");
    }
    if let Some(token) = sonum_tokens.first() {
        mpv.arg(format!(
            "--http-header-fields=Authorization: Bearer {token}"
        ));
    }
    mpv.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| anyhow::anyhow!("failed to start mpv (is `mpv` installed?): {err}"))
}

fn restrict_socket_permissions(_path: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o600));
    }
}

async fn wait_for_mpv_socket(socket: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        match UnixStream::connect(socket).await {
            Ok(_) => return Ok(()),
            Err(err) if tokio::time::Instant::now() < deadline => {
                let _ = err;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(err) => {
                return Err(anyhow::anyhow!(
                    "mpv ipc socket did not become ready at {socket}: {err}"
                ));
            }
        }
    }
}
const COMMAND_STDOUT_CAP: usize = 8 * 1024 * 1024;
fn truncate_stderr(output: &[u8]) -> String {
    String::from_utf8_lossy(output)
        .trim()
        .chars()
        .take(240)
        .collect()
}
async fn run_ytdlp_flat(needle: &str) -> Result<FlatSearch> {
    let output = Command::new("yt-dlp")
        .arg("--flat-playlist")
        .arg("--dump-single-json")
        .arg("--")
        .arg(needle)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|err| anyhow::anyhow!("failed to run yt-dlp (is `yt-dlp` installed?): {err}"))?;
    if !output.status.success() {
        anyhow::bail!(
            "yt-dlp returned non-zero status: {}",
            truncate_stderr(&output.stderr)
        );
    }
    let mut parsed: FlatSearch =
        serde_json::from_slice(&output.stdout).context("failed parsing yt-dlp flat json output")?;
    // one partial entry must not sink the whole result list
    parsed
        .entries
        .retain(|e| e.id.is_some() && e.title.is_some() && e.url.is_some());
    Ok(parsed)
}
fn youtube_watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}
fn ytdlp_download_args(format: &str, path: &str) -> Vec<String> {
    let mut args = vec!["--no-playlist".to_owned(), "-x".to_owned()];
    if format != "best" {
        args.push("--audio-format".to_owned());
        args.push(format.to_owned());
        args.push("--audio-quality".to_owned());
        args.push("0".to_owned());
    } else {
        args.push("--audio-format".to_owned());
        args.push("best".to_owned());
    }
    if format != "best" {
        args.push("--embed-metadata".to_owned());
        args.push("--embed-thumbnail".to_owned());
        args.push("--convert-thumbnails".to_owned());
        args.push("jpg".to_owned());
    }
    args.push("--parse-metadata".to_owned());
    args.push("uploader:%(artist)s".to_owned());
    args.push("--parse-metadata".to_owned());
    args.push("channel:%(artist)s".to_owned());
    args.push("--parse-metadata".to_owned());
    args.push("title:%(title)s".to_owned());
    args.push("-P".to_owned());
    args.push(path.to_owned());
    args.push("-o".to_owned());
    args.push("%(title)s.%(ext)s".to_owned());
    args
}
fn needs_transcode(requested: &str, source_ext: &str) -> bool {
    requested != "best" && requested != source_ext
}
fn ffmpeg_codec(format: &str) -> Option<&'static str> {
    match format {
        "mp3" => Some("libmp3lame"),
        "m4a" => Some("aac"),
        "opus" => Some("libopus"),
        "flac" => Some("flac"),
        _ => None,
    }
}
async fn transcode_audio(
    tmp: &std::path::Path,
    dest: &std::path::Path,
    format: &str,
) -> Result<(), String> {
    let Some(codec) = ffmpeg_codec(format) else {
        return Err(format!("unsupported download format: {format}"));
    };
    let output = Command::new("ffmpeg")
        .arg("-y")
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(tmp)
        .arg("-vn")
        .arg("-map_metadata")
        .arg("0")
        .arg("-c:a")
        .arg(codec)
        .arg(dest)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|err| format!("failed to run ffmpeg (is `ffmpeg` installed?): {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "ffmpeg failed: {}",
            truncate_stderr(&output.stderr)
        ))
    }
}
async fn download_song(song: Song, path: String, format: &str) -> Result<String, String> {
    let path = crate::utils::expand_tilde(&path);
    if crate::sonum::sonum_config_for_url(&song.webpage_url).is_some() {
        let url = song.webpage_url.clone();
        let title = song.title.clone();
        let bytes = tokio::task::spawn_blocking(move || crate::sonum::fetch_sonum_bytes(&url))
            .await
            .map_err(|err| format!("Sonum download failed: {err}"))?
            .map_err(|err| format!("{err:#}"))?;
        let ext = crate::sonum::stream_extension(&song.webpage_url);
        let name = crate::sonum::sanitize_download_filename(&song.title);
        if needs_transcode(format, &ext) {
            let tmp = std::path::Path::new(&path).join(format!("{name}.tmp.{ext}"));
            let dest = std::path::Path::new(&path).join(format!("{name}.{format}"));
            if let Some(parent) = tmp.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
            }
            tokio::fs::write(&tmp, &bytes)
                .await
                .map_err(|err| format!("failed to write {}: {err}", tmp.display()))?;
            match transcode_audio(&tmp, &dest, format).await {
                Ok(()) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Ok(format!("Downloaded: {title} to {}", dest.display()));
                }
                Err(err) => {
                    let orig = std::path::Path::new(&path).join(format!("{name}.{ext}"));
                    if tokio::fs::rename(&tmp, &orig).await.is_ok() {
                        return Ok(format!(
                            "Downloaded original {ext} ({err}): {title} to {}",
                            orig.display()
                        ));
                    }
                    return Err(format!(
                        "transcode failed ({err}); original kept at {}",
                        tmp.display()
                    ));
                }
            }
        }
        let dest = std::path::Path::new(&path).join(format!("{name}.{ext}"));
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
        tokio::fs::write(&dest, &bytes)
            .await
            .map_err(|err| format!("failed to write {}: {err}", dest.display()))?;
        return Ok(format!("Downloaded: {title} to {}", dest.display()));
    }
    let args = ytdlp_download_args(format, &path);
    let result = Command::new("yt-dlp")
        .args(&args)
        .arg("--")
        .arg(&song.webpage_url)
        .kill_on_drop(true)
        .output()
        .await;
    match result {
        Ok(output) if output.status.success() => Ok(format!("Downloaded: {}", song.title)),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("yt-dlp failed: {}", stderr.trim()))
        }
        Err(err) => Err(format!("failed to run yt-dlp: {err}")),
    }
}
fn flat_entry_url(entry: &FlatEntry) -> String {
    entry.webpage_url.clone().unwrap_or_else(|| {
        entry
            .url
            .clone()
            .unwrap_or_else(|| entry.id.clone().unwrap_or_default())
    })
}
fn substitute_arg(arg: &str, query: &str, limit: u8) -> String {
    arg.replace("{query}", query)
        .replace("{limit}", &limit.to_string())
}
fn filter_command_songs(songs: Vec<Song>, limit: u8) -> Vec<Song> {
    let mut kept = Vec::new();
    let mut skipped = 0;
    for song in songs {
        if song.id.trim().is_empty()
            || song.title.trim().is_empty()
            || song.webpage_url.trim().is_empty()
        {
            skipped += 1;
            continue;
        }
        kept.push(song);
        if kept.len() >= limit.max(1) as usize {
            break;
        }
    }
    if skipped > 0 {
        log::warn!("command source skipped {skipped} entries with empty id/title/url");
    }
    kept
}
async fn run_command_source(
    name: &str,
    command: &[String],
    timeout_secs: u64,
    limit: u8,
    query: &str,
) -> Result<Vec<Song>> {
    let substituted = command
        .iter()
        .map(|arg| substitute_arg(arg, query, limit))
        .collect::<Vec<_>>();
    let Some((program, args)) = substituted.split_first() else {
        anyhow::bail!("source '{name}': empty command");
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| anyhow::anyhow!("source '{name}': failed to run command: {err}"))?;
    let timeout = Duration::from_secs(timeout_secs.max(1));
    use tokio::io::AsyncReadExt as _;
    let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill().await;
        anyhow::bail!("source '{name}': command output pipes unavailable");
    };
    // drain stderr past the kept head, otherwise a chatty command blocks on a full pipe
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < 8192 {
                        let keep = (8192 - buf.len()).min(n);
                        buf.extend_from_slice(&chunk[..keep]);
                    }
                }
            }
        }
        buf
    });
    let mut out = Vec::new();
    let read = tokio::time::timeout(timeout, async {
        stdout
            .take((COMMAND_STDOUT_CAP + 1) as u64)
            .read_to_end(&mut out)
            .await
    })
    .await;
    match read {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => {
            let _ = child.kill().await;
            anyhow::bail!("source '{name}': failed reading command output: {err}");
        }
        Err(_) => {
            let _ = child.kill().await;
            anyhow::bail!("source '{name}': command timed out after {timeout_secs}s");
        }
    }
    if out.len() > COMMAND_STDOUT_CAP {
        let _ = child.kill().await;
        anyhow::bail!("source '{name}': command output exceeded 8 MiB");
    }
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => anyhow::bail!("source '{name}': failed waiting for command: {err}"),
        Err(_) => {
            let _ = child.kill().await;
            anyhow::bail!("source '{name}': command timed out after {timeout_secs}s");
        }
    };
    let err_bytes = err_task.await.unwrap_or_default();
    if !status.success() {
        anyhow::bail!(
            "source '{name}': command returned non-zero status: {}",
            truncate_stderr(&err_bytes)
        );
    }
    let songs: Vec<Song> = serde_json::from_slice(&out)
        .with_context(|| format!("source '{name}': invalid JSON from command"))?;
    Ok(filter_command_songs(songs, limit))
}
async fn perform_smart_queue(
    current: Song,
    source: crate::config::SearchSource,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
    cmd_tx: mpsc::UnboundedSender<CoreCmd>,
) -> Result<()> {
    let query = current
        .uploader
        .as_ref()
        .map(|u| format!("{u} {}", current.title))
        .unwrap_or_else(|| current.title.clone());
    let candidates = search_songs(8, query, source, customs).await?;
    let maybe_next = candidates
        .into_iter()
        .find(|song| song.id != current.id && song.title != current.title);
    if let Some(next_song) = maybe_next {
        let _ = cmd_tx.send(CoreCmd::SmartQueueDone {
            for_id: current.id.clone(),
            song: next_song,
        });
        Ok(())
    } else {
        anyhow::bail!("smart queue: no similar song found")
    }
}
async fn search_songs(
    limit: u8,
    query: String,
    source: crate::config::SearchSource,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Result<Vec<Song>> {
    if matches!(source, crate::config::SearchSource::Unified) {
        return search_unified(limit, query, customs).await;
    }
    search_single(limit, query, source, customs).await
}

async fn search_single(
    limit: u8,
    query: String,
    source: crate::config::SearchSource,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Result<Vec<Song>> {
    use crate::config::{CustomSourceKind, SearchSource};
    match source {
        SearchSource::Unified => anyhow::bail!("unified search cannot nest"),
        SearchSource::Sonum => crate::sonum::search_songs(limit, query).await,
        SearchSource::YouTube => {
            let parsed = run_ytdlp_flat(&format!("ytsearch{limit}:{query}")).await?;
            Ok(parsed
                .entries
                .into_iter()
                .map(|e| {
                    Song {
                        id: e.id.clone().unwrap_or_default(),
                        title: e.title.clone().unwrap_or_default(),
                        webpage_url: youtube_watch_url(e.id.as_deref().unwrap_or_default()),
                        uploader: e.uploader,
                        duration: None,
                        origin: None,
                    }
                    .with_origin("youtube")
                })
                .collect())
        }
        SearchSource::SoundCloud => {
            let parsed = run_ytdlp_flat(&format!("scsearch{limit}:{query}")).await?;
            Ok(parsed
                .entries
                .into_iter()
                .map(|e| {
                    let webpage_url = flat_entry_url(&e);
                    Song {
                        id: e.id.clone().unwrap_or_default(),
                        title: e.title.clone().unwrap_or_default(),
                        webpage_url,
                        uploader: e.uploader,
                        duration: None,
                        origin: None,
                    }
                    .with_origin("soundcloud")
                })
                .collect())
        }
        SearchSource::Custom(i) => {
            let Some(custom) = customs.get(i as usize) else {
                anyhow::bail!("unknown custom source");
            };
            match &custom.kind {
                CustomSourceKind::Ytdlp { prefix } => {
                    let parsed = run_ytdlp_flat(&format!("{prefix}{limit}:{query}"))
                        .await
                        .with_context(|| format!("source '{}'", custom.name))?;
                    let name = custom.name.clone();
                    Ok(parsed
                        .entries
                        .into_iter()
                        .map(|e| {
                            let webpage_url = flat_entry_url(&e);
                            Song {
                                id: e.id.clone().unwrap_or_default(),
                                title: e.title.clone().unwrap_or_default(),
                                webpage_url,
                                uploader: e.uploader,
                                duration: None,
                                origin: None,
                            }
                            .with_origin(name.clone())
                        })
                        .collect())
                }
                CustomSourceKind::Command {
                    command,
                    timeout_secs,
                } => run_command_source(&custom.name, command, *timeout_secs, limit, &query).await,
            }
        }
    }
}
async fn search_albums(
    limit: u8,
    query: String,
    source: crate::config::SearchSource,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Result<Vec<crate::model::Album>> {
    if matches!(source, crate::config::SearchSource::Unified) {
        return search_unified_albums(limit, query, customs).await;
    }
    search_single_album(limit, query, source, customs).await
}

async fn search_single_album(
    limit: u8,
    query: String,
    source: crate::config::SearchSource,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Result<Vec<crate::model::Album>> {
    use crate::config::{CustomSourceKind, SearchSource};
    match source {
        SearchSource::Unified => anyhow::bail!("unified search cannot nest"),
        SearchSource::Sonum => crate::sonum::search_albums(limit, query).await,
        SearchSource::YouTube => search_youtube_playlist_albums(limit, &query).await,
        // scsearch yields tracks only cause soundcloud exposes no playlist search to ytdlp, ytdlp stupid
        SearchSource::SoundCloud => search_video_albums("scsearch", limit, &query, false).await,
        SearchSource::Custom(i) => {
            let Some(custom) = customs.get(i as usize) else {
                anyhow::bail!("unknown custom source");
            };
            match &custom.kind {
                CustomSourceKind::Ytdlp { prefix } => {
                    search_video_albums(prefix, limit, &query, false)
                        .await
                        .with_context(|| format!("source '{}'", custom.name))
                }
                CustomSourceKind::Command { .. } => {
                    anyhow::bail!("album search is not supported for source '{}'", custom.name);
                }
            }
        }
    }
}

const UNIFIED_TIMEOUT_SECS: u64 = 8;

fn per_src(limit: u8, n: usize) -> usize {
    (limit.max(1) as usize / n.max(1)).max(3)
}

fn strip_brackets(s: &str) -> String {
    let mut flat = String::with_capacity(s.len());
    let mut paren = 0u32;
    let mut bracket = 0u32;
    for c in s.chars() {
        match c {
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            _ => {
                if paren == 0 && bracket == 0 {
                    flat.push(c);
                }
            }
        }
    }
    flat
}

fn drop_phrases(s: &str) -> String {
    s.replace("- topic", " ").replace("official video", " ")
}

fn tune_toks(title: &str, uploader: Option<&str>) -> Vec<String> {
    let raw = format!("{} {}", title, uploader.unwrap_or("")).to_lowercase();
    let flat = drop_phrases(&strip_brackets(&raw));
    let mut toks: Vec<String> = flat
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    toks.sort_unstable();
    toks.dedup();
    toks
}

fn norm_key(title: &str, uploader: Option<&str>) -> String {
    tune_toks(title, uploader).join(" ")
}

fn clean_q(title: &str, uploader: Option<&str>) -> String {
    let raw = format!("{} {}", title, uploader.unwrap_or("")).to_lowercase();
    drop_phrases(&strip_brackets(&raw))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn titles_match(qt: &str, qu: Option<&str>, ct: &str, cu: Option<&str>, strict: bool) -> bool {
    let a = tune_toks(qt, qu);
    let b = tune_toks(ct, cu);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if strict {
        return a == b;
    }
    a == b || a.iter().all(|t| b.contains(t)) || b.iter().all(|t| a.contains(t))
}

fn dur_ok(orig: Option<f64>, cand: Option<f64>) -> bool {
    match (orig, cand) {
        (Some(a), Some(b)) => (a - b).abs() <= (a * 0.05).max(10.0),
        _ => false,
    }
}

fn song_match(orig: &Song, cand: &Song) -> bool {
    let strict = orig.duration.is_none() || cand.duration.is_none();
    if !titles_match(
        &orig.title,
        orig.uploader.as_deref(),
        &cand.title,
        cand.uploader.as_deref(),
        strict,
    ) {
        return false;
    }
    strict || dur_ok(orig.duration, cand.duration)
}

fn is_yt(song: &Song) -> bool {
    match song.origin.as_deref() {
        Some(o) => o.eq_ignore_ascii_case("youtube"),
        None => {
            let u = song.webpage_url.to_lowercase();
            u.contains("youtube") || u.contains("youtu.be")
        }
    }
}

fn want_fallback(
    song: &Song,
    early: bool,
    pos: Option<f64>,
    naved: bool,
    pending: bool,
    done: Option<&str>,
) -> bool {
    let played = pos.is_some_and(|p| p >= 5.0);
    early && !played && !naved && !pending && done != Some(song.id.as_str()) && is_yt(song)
}

fn origin_label(origin: Option<&str>) -> String {
    match origin.map(str::to_lowercase).as_deref() {
        Some("soundcloud") => "SoundCloud".to_owned(),
        Some("sonum") => "Sonum".to_owned(),
        Some("youtube") => "YouTube".to_owned(),
        Some(o) => o.to_owned(),
        None => "fallback".to_owned(),
    }
}

fn interleave<T>(lists: Vec<Vec<T>>, limit: usize) -> Vec<T> {
    let mut iters: Vec<_> = lists.into_iter().map(|l| l.into_iter()).collect();
    let mut out = Vec::new();
    while out.len() < limit {
        let mut moved = false;
        for it in iters.iter_mut() {
            if out.len() >= limit {
                break;
            }
            if let Some(v) = it.next() {
                out.push(v);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    out
}

fn merge_songs(lists: Vec<Vec<Song>>, limit: usize) -> Vec<Song> {
    let total: usize = lists.iter().map(|l| l.len()).sum();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for s in interleave(lists, total) {
        if seen.insert(norm_key(&s.title, s.uploader.as_deref())) {
            out.push(s);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

async fn run_jobs<T, Fut>(jobs: Vec<(usize, Fut)>) -> Vec<(usize, Vec<T>)>
where
    T: Send + 'static,
    Fut: std::future::Future<Output = Result<Vec<T>>> + Send + 'static,
{
    let mut set = tokio::task::JoinSet::new();
    for (idx, fut) in jobs {
        set.spawn(async move {
            let hit =
                match tokio::time::timeout(Duration::from_secs(UNIFIED_TIMEOUT_SECS), fut).await {
                    Ok(Ok(v)) => Some(v),
                    _ => None,
                };
            (idx, hit)
        });
    }
    let mut hit: Vec<(usize, Vec<T>)> = Vec::new();
    while let Some(done) = set.join_next().await {
        if let Ok((idx, Some(v))) = done {
            hit.push((idx, v));
        }
    }
    hit.sort_by_key(|(idx, _)| *idx);
    hit
}

async fn search_unified(
    limit: u8,
    query: String,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Result<Vec<Song>> {
    use crate::config::SearchSource;
    let mut srcs = vec![
        SearchSource::YouTube,
        SearchSource::SoundCloud,
        SearchSource::Sonum,
    ];
    srcs.extend((0..customs.len()).map(|i| SearchSource::Custom(i as u8)));
    let per = per_src(limit, srcs.len()).min(u8::MAX as usize) as u8;
    let mut jobs = Vec::new();
    for (idx, src) in srcs.iter().enumerate() {
        let src = *src;
        let q = query.clone();
        let c = std::sync::Arc::clone(customs);
        jobs.push((idx, async move { search_single(per, q, src, &c).await }));
    }
    let mut hit = run_jobs(jobs).await;
    if hit.is_empty() {
        anyhow::bail!("unified search: all sources failed");
    }
    for (idx, songs) in hit.iter_mut() {
        let name = crate::config::source_persist_name(srcs[*idx], customs);
        for s in songs.iter_mut() {
            if s.origin.is_none() {
                s.origin = Some(name.clone());
            }
        }
    }
    Ok(merge_songs(
        hit.into_iter().map(|(_, v)| v).collect(),
        limit.max(1) as usize,
    ))
}

async fn search_unified_albums(
    limit: u8,
    query: String,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Result<Vec<crate::model::Album>> {
    use crate::config::{CustomSourceKind, SearchSource};
    let mut srcs = vec![
        SearchSource::YouTube,
        SearchSource::SoundCloud,
        SearchSource::Sonum,
    ];
    for (i, c) in customs.iter().enumerate() {
        if matches!(c.kind, CustomSourceKind::Ytdlp { .. }) {
            srcs.push(SearchSource::Custom(i as u8));
        }
    }
    let per = per_src(limit, srcs.len()).min(u8::MAX as usize) as u8;
    let mut jobs = Vec::new();
    for (idx, src) in srcs.iter().enumerate() {
        let src = *src;
        let q = query.clone();
        let c = std::sync::Arc::clone(customs);
        jobs.push((
            idx,
            async move { search_single_album(per, q, src, &c).await },
        ));
    }
    let hit = run_jobs(jobs).await;
    if hit.is_empty() {
        anyhow::bail!("unified search: all sources failed");
    }
    Ok(interleave(
        hit.into_iter().map(|(_, v)| v).collect(),
        limit.max(1) as usize,
    ))
}

const FALLBACK_LIMIT: u8 = 5;

fn fallback_srcs(customs: &[crate::config::CustomSource]) -> Vec<crate::config::SearchSource> {
    use crate::config::SearchSource;
    let mut srcs = vec![SearchSource::SoundCloud, SearchSource::Sonum];
    srcs.extend((0..customs.len()).map(|i| SearchSource::Custom(i as u8)));
    srcs
}

async fn find_fallback(
    song: &Song,
    customs: &std::sync::Arc<Vec<crate::config::CustomSource>>,
) -> Option<Song> {
    let q = clean_q(&song.title, song.uploader.as_deref());
    if q.is_empty() {
        return None;
    }
    let srcs = fallback_srcs(customs);
    let mut jobs = Vec::new();
    for (idx, src) in srcs.iter().enumerate() {
        let src = *src;
        let q = q.clone();
        let c = std::sync::Arc::clone(customs);
        jobs.push((idx, async move {
            search_single(FALLBACK_LIMIT, q, src, &c).await
        }));
    }
    for (idx, songs) in run_jobs(jobs).await {
        let name = crate::config::source_persist_name(srcs[idx], customs);
        for cand in &songs {
            if song_match(song, cand) {
                let mut fb = cand.clone();
                if fb.origin.is_none() {
                    fb.origin = Some(name.clone());
                }
                return Some(fb);
            }
        }
    }
    None
}

async fn search_video_albums(
    prefix: &str,
    limit: u8,
    query: &str,
    youtube_style: bool,
) -> Result<Vec<crate::model::Album>> {
    let parsed = run_ytdlp_flat(&format!("{prefix}{limit}:{query} full album")).await?;
    let mut albums = Vec::new();
    for entry in parsed.entries {
        if !is_full_album_title(entry.title.as_deref().unwrap_or_default()) {
            continue;
        }
        let artist = entry
            .uploader
            .clone()
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let name = entry.title.clone().unwrap_or_default();
        albums.push(crate::model::Album {
            name,
            artist: artist.clone(),
            songs: vec![flat_entry_to_song(entry, youtube_style, &artist)],
            playlist_url: None,
        });
    }
    Ok(albums)
}

const PLAYLIST_EXPAND_TIMEOUT_SECS: u64 = 30;

async fn search_youtube_playlist_albums(
    limit: u8,
    query: &str,
) -> Result<Vec<crate::model::Album>> {
    // super secret mysterious link, why? without it only single vidoes come back, why? secret...
    let needle = format!(
        "https://www.youtube.com/results?search_query={}+full+album&sp=EgIQAw%3D%3D",
        percent_encode_query(query)
    );
    let searched = run_ytdlp_flat(&needle).await?;
    let mut albums = Vec::new();
    for entry in searched.entries.into_iter().take(limit.max(1) as usize) {
        let artist = entry
            .uploader
            .clone()
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let name = entry.title.clone().unwrap_or_default();
        if !is_playlist_entry(&entry) {
            if !is_full_album_title(&name) {
                continue;
            }
            albums.push(crate::model::Album {
                name,
                artist: artist.clone(),
                songs: vec![flat_entry_to_song(entry, true, &artist)],
                playlist_url: None,
            });
            continue;
        }
        albums.push(crate::model::Album {
            name,
            artist,
            songs: Vec::new(),
            playlist_url: Some(absolute_youtube_url(
                entry.url.as_deref().unwrap_or_default(),
            )),
        });
    }
    Ok(albums)
}

async fn expand_playlist(url: &str, artist: &str) -> Result<Vec<Song>> {
    let list = tokio::time::timeout(
        Duration::from_secs(PLAYLIST_EXPAND_TIMEOUT_SECS),
        run_ytdlp_flat(url),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!("playlist expand timed out after {PLAYLIST_EXPAND_TIMEOUT_SECS}s")
    })?
    .with_context(|| format!("playlist expand failed for {url}"))?;
    if list.entries.is_empty() {
        anyhow::bail!("playlist at {url} returned no tracks");
    }
    Ok(list
        .entries
        .into_iter()
        .map(|sub| flat_entry_to_song(sub, true, artist))
        .collect())
}

fn is_full_album_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.contains("full album") || lower.contains("complete album")
}

fn is_playlist_entry(entry: &FlatEntry) -> bool {
    entry.ie_key.as_deref() == Some("YoutubeTab")
        || entry
            .url
            .as_deref()
            .is_some_and(|url| url.contains("playlist?list="))
}

fn absolute_youtube_url(url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_owned()
    } else {
        format!("https://www.youtube.com/{}", url.trim_start_matches('/'))
    }
}

pub(crate) fn percent_encode_query(query: &str) -> String {
    let mut out = String::new();
    for byte in query.bytes() {
        match byte {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn flat_entry_to_song(entry: FlatEntry, youtube_style: bool, fallback_artist: &str) -> Song {
    let artist = entry
        .uploader
        .clone()
        .unwrap_or_else(|| fallback_artist.to_string());
    let webpage_url = if youtube_style {
        youtube_watch_url(entry.id.as_deref().unwrap_or_default())
    } else {
        flat_entry_url(&entry)
    };
    Song {
        id: entry.id.unwrap_or_default(),
        title: entry.title.unwrap_or_default(),
        webpage_url,
        uploader: Some(artist),
        duration: entry.duration,
        origin: None,
    }
}
pub fn scan_local_library(config: &Config) -> Vec<LocalSong> {
    let mut songs = Vec::new();
    let mut seen_files = HashSet::new();
    let extensions = crate::utils::AUDIO_EXTENSIONS;
    for dir in &config.general.music_directories {
        let path_str = crate::utils::expand_tilde(dir);
        let path = std::path::Path::new(&path_str);
        if !path.exists() {
            continue;
        }
        for entry in walkdir::WalkDir::new(path)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                let p = entry.path();
                if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                    if extensions.contains(&ext.to_lowercase().as_str()) {
                        if let Ok(meta) = entry.metadata() {
                            let dev_ino = (meta.dev(), meta.ino());
                            if !seen_files.insert(dev_ino) {
                                continue;
                            }
                        }
                        let song = extract_metadata(p);
                        songs.push(song);
                    }
                }
            }
        }
    }
    songs
}
fn extract_metadata(path: &std::path::Path) -> LocalSong {
    let path_str = path.to_string_lossy().to_string();
    let filename = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string();
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        })
        .unwrap_or(0);
    if let Ok(tagged_file) = lofty::read_from_path(path) {
        let properties = tagged_file.properties();
        let tag = tagged_file.primary_tag();
        let title = tag
            .and_then(|t| t.title())
            .map(|s| s.to_string())
            .unwrap_or_else(|| filename.clone());
        let artist = tag
            .and_then(|t| t.artist())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "Unknown".to_string());
        let album = tag
            .and_then(|t| t.album())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "Unknown".to_string());
        let genre = tag
            .and_then(|t| t.genre())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "Unknown".to_string());
        let year = tag
            .and_then(|t| t.get_string(ItemKey::Year))
            .and_then(|s| s.get(..4).unwrap_or(s).parse::<u32>().ok());
        let duration = properties.duration().as_secs() as f64;
        LocalSong {
            path: path_str,
            title,
            artist,
            album,
            genre,
            year,
            duration,
            mtime,
            added_at: mtime,
            play_count: 0,
            last_played: None,
        }
    } else {
        LocalSong {
            path: path_str,
            title: filename,
            artist: "Unknown".to_string(),
            album: "Unknown".to_string(),
            genre: "Unknown".to_string(),
            year: None,
            duration: 0.0,
            mtime,
            added_at: mtime,
            play_count: 0,
            last_played: None,
        }
    }
}
pub fn refresh_library(config: &Config, storage: &crate::storage::Storage) -> Vec<LocalSong> {
    let songs = scan_local_library(config);
    let _ = storage.save_local_library(&songs);
    songs
}
pub fn check_and_refresh_library(
    config: &Config,
    storage: &crate::storage::Storage,
) -> Option<Vec<LocalSong>> {
    let songs = refresh_library(config, storage);
    storage.save_last_scanned_dirs(&config.general.music_directories);
    Some(songs)
}

pub fn write_local_tags(song: &LocalSong) -> Result<()> {
    let path = std::path::Path::new(&song.path);
    let mut tagged_file = lofty::read_from_path(path)
        .with_context(|| format!("failed to read tags from {}", song.path))?;
    let tag_type = tagged_file.primary_tag_type();
    if tagged_file.primary_tag_mut().is_none() {
        tagged_file.insert_tag(Tag::new(tag_type));
    }
    let tag = tagged_file
        .primary_tag_mut()
        .ok_or_else(|| anyhow::anyhow!("failed to create tag for {}", song.path))?;
    tag.set_title(song.title.clone());
    tag.set_artist(song.artist.clone());
    tag.set_album(song.album.clone());
    tag.set_genre(song.genre.clone());
    if let Some(year) = song.year {
        tag.insert_text(ItemKey::Year, year.to_string());
    } else {
        tag.remove_key(ItemKey::Year);
    }
    tagged_file
        .save_to_path(path, WriteOptions::default())
        .with_context(|| format!("failed to write tags to {}", song.path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::fs;
    use std::os::unix::fs::symlink;
    #[test]
    fn test_scan_local_library_follows_symlinks() {
        let tmp_dir = std::env::temp_dir().join("rs_pug_test_symlinks");
        if tmp_dir.exists() {
            let _ = fs::remove_dir_all(&tmp_dir);
        }
        fs::create_dir_all(&tmp_dir).unwrap();
        let source_dir = tmp_dir.join("source");
        fs::create_dir_all(&source_dir).unwrap();
        let song_path = source_dir.join("test.mp3");
        fs::write(&song_path, "dummy content").unwrap();
        let scan_dir = tmp_dir.join("scan");
        fs::create_dir_all(&scan_dir).unwrap();
        let link_path = scan_dir.join("music_link");
        symlink(&source_dir, &link_path).unwrap();
        let mut config = Config::default();
        config.general.music_directories = vec![scan_dir.to_str().unwrap().to_string()];
        let songs = scan_local_library(&config);
        let result = !songs.is_empty();
        let _ = fs::remove_dir_all(&tmp_dir);
        assert!(
            result,
            "Should have found songs in symlinked directory. Found: {}",
            songs.len()
        );
    }
    #[tokio::test]
    async fn play_pipeline_preserves_order() {
        let dir = std::env::temp_dir().join("rs_pug_test_play_order");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let plugins = Arc::new(Mutex::new(PluginManager::load(
            true,
            dir.to_str().unwrap(),
            false,
        )));
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let play_tx = spawn_play_pipeline(Arc::clone(&plugins), cmd_tx);
        let song = |id: &str| Song {
            id: id.to_owned(),
            title: id.to_owned(),
            webpage_url: id.to_owned(),
            uploader: None,
            duration: None,
            origin: None,
        };
        play_tx.send((1, song("a"))).unwrap();
        play_tx.send((2, song("b"))).unwrap();
        let mut ids = Vec::new();
        for _ in 0..2 {
            let cmd = tokio::time::timeout(Duration::from_secs(5), cmd_rx.recv())
                .await
                .expect("pipeline replies")
                .expect("channel open");
            match cmd {
                CoreCmd::HandlePlayReady { seq, song } => {
                    assert!(seq == 1 || seq == 2);
                    ids.push(song.id);
                }
                _ => panic!("pipeline sends only play-ready commands"),
            }
        }
        assert_eq!(ids, vec!["a".to_owned(), "b".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn substitute_arg_replaces_query_and_limit() {
        assert_eq!(substitute_arg("{query}", "hello world", 20), "hello world");
        assert_eq!(substitute_arg("n={limit}", "x", 8), "n=8");
        assert_eq!(substitute_arg("{query}-{query}-{limit}", "a", 3), "a-a-3");
        assert_eq!(substitute_arg("plain", "a", 3), "plain");
    }
    #[tokio::test]
    async fn command_source_rejects_output_over_cap() {
        let command = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "head -c 9000000 /dev/zero | tr '\\0' x".to_owned(),
        ];
        let err = run_command_source("big", &command, 10, 5, "q")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("exceeded 8 MiB"), "{err}");
    }

    #[test]
    fn filter_command_songs_skips_empty_and_truncates() {
        let songs = vec![
            Song {
                id: "".to_owned(),
                title: "t".to_owned(),
                webpage_url: "u".to_owned(),
                uploader: None,
                duration: None,
                origin: None,
            },
            Song {
                id: "1".to_owned(),
                title: "  ".to_owned(),
                webpage_url: "u".to_owned(),
                uploader: None,
                duration: None,
                origin: None,
            },
            Song {
                id: "1".to_owned(),
                title: "a".to_owned(),
                webpage_url: "http://x".to_owned(),
                uploader: Some("u".to_owned()),
                duration: Some(12.0),
                origin: None,
            },
            Song {
                id: "2".to_owned(),
                title: "b".to_owned(),
                webpage_url: "http://y".to_owned(),
                uploader: None,
                duration: None,
                origin: None,
            },
        ];
        let kept = filter_command_songs(songs, 1);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "1");
    }
    #[test]
    fn percent_encode_query_keeps_search_readable() {
        assert_eq!(percent_encode_query("rust in peace"), "rust+in+peace");
        assert_eq!(percent_encode_query("megadeth"), "megadeth");
        assert_eq!(percent_encode_query("a&b=c"), "a%26b%3Dc");
    }
    #[test]
    fn playlist_entries_detected_by_extractor_or_url() {
        let playlist = FlatEntry {
            id: Some("PL123".to_owned()),
            title: Some("Rust In Peace".to_owned()),
            url: Some("https://www.youtube.com/playlist?list=PL123".to_owned()),
            webpage_url: None,
            uploader: None,
            duration: None,
            ie_key: Some("YoutubeTab".to_owned()),
        };
        assert!(is_playlist_entry(&playlist));
        let video = FlatEntry {
            id: Some("FiFIGN5084Y".to_owned()),
            title: Some("Holy Wars".to_owned()),
            url: Some("FiFIGN5084Y".to_owned()),
            webpage_url: None,
            uploader: None,
            duration: Some(397.0),
            ie_key: Some("Youtube".to_owned()),
        };
        assert!(!is_playlist_entry(&video));
    }
    #[test]
    fn flat_search_tolerates_partial_entries() {
        let raw = br#"{"entries":[{"id":"1","title":"a","url":"u"},{"id":null,"title":"b","url":"u"},{"title":"c"}]}"#;
        let parsed: FlatSearch = serde_json::from_slice(raw).unwrap();
        assert_eq!(parsed.entries.len(), 3);
        assert!(parsed.entries[1].id.is_none());
        assert!(parsed.entries[2].url.is_none());
    }
    #[test]
    fn full_album_title_matches_case_insensitive() {
        assert!(is_full_album_title("Rust In Peace (Full Album)"));
        assert!(is_full_album_title("COMPLETE ALBUM 1990"));
        assert!(!is_full_album_title("Rust In Peace"));
    }
    #[test]
    fn absolute_youtube_url_prefixes_relative_paths() {
        assert_eq!(
            absolute_youtube_url("https://www.youtube.com/playlist?list=PL1"),
            "https://www.youtube.com/playlist?list=PL1"
        );
        assert_eq!(
            absolute_youtube_url("/playlist?list=PL1"),
            "https://www.youtube.com/playlist?list=PL1"
        );
    }
    #[test]
    fn command_stdout_parses_as_songs() {
        let raw = br#"[{"id":"1","title":"a","webpage_url":"http://x","uploader":"u","duration":11.5},{"id":"2","title":"b","webpage_url":"http://y"}]"#;
        let songs: Vec<Song> = serde_json::from_slice(raw).unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].uploader.as_deref(), Some("u"));
        assert_eq!(songs[1].duration, None);
        let bad = br#"[{"title":"missing id"}]"#;
        assert!(serde_json::from_slice::<Vec<Song>>(bad).is_err());
    }
    #[test]
    fn test_scan_local_library_deduplicates_symlinks() {
        let tmp_dir = std::env::temp_dir().join("rs_pug_test_dedup");
        if tmp_dir.exists() {
            let _ = fs::remove_dir_all(&tmp_dir);
        }
        fs::create_dir_all(&tmp_dir).unwrap();
        let source_dir = tmp_dir.join("source");
        fs::create_dir_all(&source_dir).unwrap();
        let song_path = source_dir.join("test.mp3");
        fs::write(&song_path, "dummy content").unwrap();
        let scan_dir = tmp_dir.join("scan");
        fs::create_dir_all(&scan_dir).unwrap();
        let link1 = scan_dir.join("link1.mp3");
        let link2 = scan_dir.join("link2.mp3");
        symlink(&song_path, &link1).unwrap();
        symlink(&song_path, &link2).unwrap();
        let mut config = Config::default();
        config.general.music_directories = vec![scan_dir.to_str().unwrap().to_string()];
        let songs = scan_local_library(&config);
        let _ = fs::remove_dir_all(&tmp_dir);
        assert_eq!(
            songs.len(),
            1,
            "Should have deduplicated symlinks to the same file. Found: {}",
            songs.len()
        );
    }
    #[test]
    fn download_args_use_search_path_and_plain_template() {
        let args = ytdlp_download_args("mp3", "/music/100%");
        let joined = args.join(" ");
        assert!(args.contains(&"-P".to_owned()));
        assert!(args.contains(&"/music/100%".to_owned()));
        assert!(args.contains(&"%(title)s.%(ext)s".to_owned()));
        assert!(!joined.contains("/%(title)s"));
        assert!(args.contains(&"mp3".to_owned()));
    }
    #[test]
    fn download_args_best_keeps_original_codec() {
        let args = ytdlp_download_args("best", "/music");
        assert!(args.contains(&"best".to_owned()));
        assert!(!args.contains(&"--embed-thumbnail".to_owned()));
        assert!(!args.contains(&"--audio-quality".to_owned()));
    }
    #[test]
    fn transcode_decision_skips_best_and_matching() {
        assert!(!needs_transcode("best", "mp3"));
        assert!(!needs_transcode("mp3", "mp3"));
        assert!(needs_transcode("flac", "mp3"));
        assert!(needs_transcode("mp3", "flac"));
    }
    #[test]
    fn ffmpeg_codecs_cover_download_formats() {
        assert_eq!(ffmpeg_codec("mp3"), Some("libmp3lame"));
        assert_eq!(ffmpeg_codec("m4a"), Some("aac"));
        assert_eq!(ffmpeg_codec("opus"), Some("libopus"));
        assert_eq!(ffmpeg_codec("flac"), Some("flac"));
        assert_eq!(ffmpeg_codec("best"), None);
    }
    #[test]
    fn per_src_floors_at_three() {
        assert_eq!(per_src(20, 4), 5);
        assert_eq!(per_src(8, 5), 3);
        assert_eq!(per_src(1, 1), 3);
    }
    #[test]
    fn norm_key_ignores_order_and_noise() {
        let a = norm_key("Artist - Title (Official Video)", None);
        let b = norm_key("title", Some("artist"));
        assert_eq!(a, b);
        let c = norm_key("Title [Remastered]", Some("Artist - Topic"));
        assert_eq!(a, c);
        assert_ne!(a, norm_key("Other Song", Some("artist")));
    }
    fn ts(title: &str, uploader: Option<&str>) -> Song {
        Song {
            id: title.to_owned(),
            title: title.to_owned(),
            webpage_url: "u".to_owned(),
            uploader: uploader.map(str::to_owned),
            duration: None,
            origin: None,
        }
    }
    #[test]
    fn merge_songs_round_robins_and_dedups() {
        let lists = vec![
            vec![ts("Alpha", Some("X")), ts("Beta", None)],
            vec![ts("alpha (Official Video)", Some("x")), ts("Gamma", None)],
        ];
        let merged = merge_songs(lists, 3);
        let titles: Vec<_> = merged.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, vec!["Alpha", "Beta", "Gamma"]);
        let merged = merge_songs(vec![vec![ts("A", None)], vec![ts("B", None)]], 1);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "A");
    }
    async fn mock_songs(hit: bool, titles: Vec<String>) -> Result<Vec<Song>> {
        if hit {
            Ok(titles.into_iter().map(|t| ts(&t, None)).collect())
        } else {
            anyhow::bail!("mock down")
        }
    }
    #[tokio::test]
    async fn run_jobs_keeps_rest_when_one_fails() {
        let jobs = vec![
            (0, mock_songs(true, vec!["a".to_owned()])),
            (1, mock_songs(false, vec![])),
            (2, mock_songs(true, vec!["c".to_owned()])),
        ];
        let hit = run_jobs(jobs).await;
        assert_eq!(hit.len(), 2);
        assert_eq!(hit[0].0, 0);
        assert_eq!(hit[0].1[0].title, "a");
        assert_eq!(hit[1].0, 2);
        assert_eq!(hit[1].1[0].title, "c");
    }
    #[tokio::test]
    async fn run_jobs_empty_when_all_fail() {
        let jobs = vec![
            (0, mock_songs(false, vec![])),
            (1, mock_songs(false, vec![])),
        ];
        assert!(run_jobs(jobs).await.is_empty());
    }
    #[test]
    fn dur_ok_matches_spec_tolerance() {
        assert!(dur_ok(Some(180.0), Some(185.0)));
        assert!(!dur_ok(Some(180.0), Some(240.0)));
        assert!(!dur_ok(None, Some(185.0)));
        assert!(!dur_ok(Some(180.0), None));
    }
    #[test]
    fn titles_match_strict_needs_same_set() {
        assert!(titles_match(
            "Wish",
            Some("Floyd"),
            "Floyd - Wish",
            None,
            true
        ));
        assert!(titles_match(
            "Wish",
            Some("Floyd"),
            "Floyd - Wish (Live)",
            None,
            true
        ));
        assert!(!titles_match(
            "Wish",
            Some("Floyd"),
            "Floyd - Wish live",
            None,
            true
        ));
        assert!(titles_match(
            "Wish",
            Some("Floyd"),
            "Floyd - Wish live",
            None,
            false
        ));
    }
    fn yt_song(id: &str) -> Song {
        Song {
            id: id.to_owned(),
            title: id.to_owned(),
            webpage_url: "https://www.youtube.com/watch?v=x".to_owned(),
            uploader: None,
            duration: Some(180.0),
            origin: Some("youtube".to_owned()),
        }
    }
    #[test]
    fn song_match_needs_time_and_title() {
        let orig = yt_song("a");
        let mut close = ts("a", None);
        close.duration = Some(185.0);
        assert!(song_match(&orig, &close));
        let mut far = ts("a", None);
        far.duration = Some(240.0);
        assert!(!song_match(&orig, &far));
        let mut other = ts("b", None);
        other.duration = Some(181.0);
        assert!(!song_match(&orig, &other));
    }
    #[test]
    fn is_yt_covers_unset_origin() {
        assert!(is_yt(&yt_song("a")));
        let mut sc = yt_song("a");
        sc.origin = Some("soundcloud".to_owned());
        assert!(!is_yt(&sc));
        let mut bare = yt_song("a");
        bare.origin = None;
        assert!(is_yt(&bare));
        bare.webpage_url = "https://example.com/x".to_owned();
        assert!(!is_yt(&bare));
    }
    #[test]
    fn want_fallback_guards_double_and_naved() {
        let song = yt_song("a");
        assert!(want_fallback(&song, true, None, false, false, None));
        assert!(!want_fallback(&song, false, None, false, false, None));
        assert!(!want_fallback(&song, true, Some(30.0), false, false, None));
        assert!(!want_fallback(&song, true, None, true, false, None));
        assert!(!want_fallback(&song, true, None, false, true, None));
        assert!(!want_fallback(&song, true, None, false, false, Some("a")));
        let mut sc = song.clone();
        sc.origin = Some("soundcloud".to_owned());
        assert!(!want_fallback(&sc, true, None, false, false, None));
    }
    #[test]
    fn fallback_srcs_skip_youtube_and_unified() {
        use crate::config::{CustomSource, CustomSourceKind, SearchSource};
        let customs = vec![CustomSource {
            name: "Script".to_owned(),
            albums: false,
            kind: CustomSourceKind::Command {
                command: vec!["/bin/echo".to_owned()],
                timeout_secs: 15,
            },
        }];
        let srcs = fallback_srcs(&customs);
        assert!(!srcs.contains(&SearchSource::YouTube));
        assert!(!srcs.contains(&SearchSource::Unified));
        assert!(srcs.contains(&SearchSource::SoundCloud));
        assert!(srcs.contains(&SearchSource::Sonum));
        assert!(srcs.contains(&SearchSource::Custom(0)));
    }
}
