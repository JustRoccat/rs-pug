#[derive(Debug, Default)]
pub struct SearchState {
    pub query: String,
    pub results: Vec<Song>,
    pub selected_result: usize,
}
#[derive(Debug, Default)]
pub struct AlbumState {
    pub search_query: String,
    pub results: Vec<Album>,
    pub selected_result: usize,
    pub selected_song: usize,
    pub expanded: Vec<bool>,
    pub expanding_index: Option<usize>,
    pub play_after_expand: bool,
}
#[derive(Debug, Default)]
pub struct PlaylistState {
    pub playlists: Vec<Playlist>,
    pub selected_playlist: usize,
    pub context_open: bool,
    pub context_index: usize,
    pub expanded: Vec<bool>,
    pub selected_song: usize,
    pub confirm_delete: bool,
    pub delete_name: String,
    pub adding_song: bool,
}
#[derive(Debug, Default)]
pub struct EqState {
    pub enabled: bool,
    pub bands: [f32; 10],
    pub focus_band: usize,
    pub preset_index: usize,
    pub custom_presets: Vec<crate::config::EqPreset>,
}
#[derive(Debug, Default)]
pub struct PluginUiState {
    pub panels: Vec<PluginPanel>,
    pub tabs: Vec<PluginTab>,
    pub active_tab: Option<String>,
    pub active_custom_tab: Option<String>,
    pub pending_plugin_tab: Option<String>,
    pub warnings: std::collections::VecDeque<String>,
    pub allow_lua_ui_changes: bool,
    pub custom_sections: Vec<PluginCustomSection>,
    pub hidden_sections: Vec<String>,
    pub section_items: std::collections::HashMap<String, Vec<PluginPanelItem>>,
    pub inject: PluginUiInject,
}
#[derive(Debug)]
pub struct LocalLibraryState {
    pub scanning: bool,
    pub window: Vec<LocalSong>,
    pub offset: usize,
    pub total: usize,
    pub view_mode: LocalViewMode,
    pub sort_mode: LocalSortMode,
    pub filter_genre: Option<String>,
    pub filter_artist: Option<String>,
    pub filter_album: Option<String>,
    pub tag_editor_open: bool,
    pub tag_editor_field: LocalTagField,
    pub tag_editor_song: Option<LocalSong>,
    pub tag_edit_buffer: String,
    pub selected_song: usize,
    pub nav_level: LocalNavLevel,
    pub nav_artist: Option<String>,
    pub nav_album: Option<String>,
    pub selected_nav_idx: usize,
}
impl Default for LocalLibraryState {
    fn default() -> Self {
        Self {
            scanning: false,
            window: Vec::new(),
            offset: 0,
            total: 0,
            view_mode: LocalViewMode::Flat,
            sort_mode: LocalSortMode::Title,
            filter_genre: None,
            filter_artist: None,
            filter_album: None,
            tag_editor_open: false,
            tag_editor_field: LocalTagField::Title,
            tag_editor_song: None,
            tag_edit_buffer: String::new(),
            selected_song: 0,
            nav_level: LocalNavLevel::Artists,
            nav_artist: None,
            nav_album: None,
            selected_nav_idx: 0,
        }
    }
}
use crate::config::{
    Config, GeneralConfig, KeybindsConfig, LuaConfig, MpvConfig, SearchConfig, Theme,
};
use crate::plugins::{
    PluginCustomSection, PluginPanel, PluginPanelItem, PluginTab, PluginUiInject,
    PluginUiLayoutState,
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub webpage_url: String,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub origin: Option<String>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Album {
    pub name: String,
    pub artist: String,
    pub songs: Vec<Song>,

    #[serde(default)]
    pub playlist_url: Option<String>,
}

impl Album {
    pub fn needs_expand(&self) -> bool {
        self.songs.is_empty() && self.playlist_url.is_some()
    }
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Playlist {
    pub name: String,
    pub songs: Vec<Song>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LocalSong {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub year: Option<u32>,
    pub duration: f64,
    pub mtime: u64,
    #[serde(default)]
    pub added_at: u64,
    #[serde(default)]
    pub play_count: u32,
    #[serde(default)]
    pub last_played: Option<i64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub enum LocalViewMode {
    Flat,
    Organized,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalSortMode {
    Title,
    Artist,
    Album,
    Year,
    DateAdded,
}
impl LocalSortMode {
    pub fn next(self) -> Self {
        match self {
            LocalSortMode::Title => LocalSortMode::Artist,
            LocalSortMode::Artist => LocalSortMode::Album,
            LocalSortMode::Album => LocalSortMode::Year,
            LocalSortMode::Year => LocalSortMode::DateAdded,
            LocalSortMode::DateAdded => LocalSortMode::Title,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            LocalSortMode::Title => "title",
            LocalSortMode::Artist => "artist",
            LocalSortMode::Album => "album",
            LocalSortMode::Year => "year",
            LocalSortMode::DateAdded => "date added",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTagField {
    Title,
    Artist,
    Album,
    Genre,
    Year,
}
impl LocalTagField {
    pub fn next(self) -> Self {
        match self {
            LocalTagField::Title => LocalTagField::Artist,
            LocalTagField::Artist => LocalTagField::Album,
            LocalTagField::Album => LocalTagField::Genre,
            LocalTagField::Genre => LocalTagField::Year,
            LocalTagField::Year => LocalTagField::Title,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            LocalTagField::Title => "title",
            LocalTagField::Artist => "artist",
            LocalTagField::Album => "album",
            LocalTagField::Genre => "genre",
            LocalTagField::Year => "year",
        }
    }
}
impl From<&LocalSong> for Song {
    fn from(ls: &LocalSong) -> Self {
        Self {
            id: ls.path.clone(),
            title: ls.title.clone(),
            webpage_url: ls.path.clone(),
            uploader: Some(ls.artist.clone()),
            duration: Some(ls.duration),
            origin: None,
        }
    }
}
impl Song {
    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }
    pub fn subtitle(&self) -> String {
        let artist = self
            .uploader
            .clone()
            .unwrap_or_else(|| "Unknown channel".to_owned());
        let duration = self
            .duration
            .map(format_duration)
            .unwrap_or_else(|| "--:--".to_owned());
        format!("{artist} • {duration}")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Searching,
    Playing,
    Paused,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum LocalNavLevel {
    Artists,
    Albums,
    Songs,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Search,
    Results,
    Queue,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Discover,
    Albums,
    Library,
    Local,
    Lyrics,
    Options,
}
#[derive(Debug, Clone)]
pub enum MainTabKind {
    Stock(Tab),
    Custom(String),
}
#[derive(Debug, Clone)]
pub struct MainTab {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub kind: MainTabKind,
}
#[derive(Debug, Clone)]
pub struct UiLayout {
    pub queue_width_percent: u16,
    pub visualizer_height: u16,
    pub show_progress_bar: bool,
    pub show_volume_bar: bool,
    pub show_statusbar: bool,
    pub show_keybind_hints: bool,
    pub show_search_bar: bool,
    pub show_tabs: bool,
    pub show_now_playing: bool,
    pub show_borders: bool,
    pub tab_bar_position: String,
    pub tabs_width: u16,
    pub queue_position: String,
    pub tabs_title: Option<String>,
    pub now_playing_title: Option<String>,
    pub progress_title: Option<String>,
    pub statusbar_title: Option<String>,
}
impl Default for UiLayout {
    fn default() -> Self {
        Self {
            queue_width_percent: 40,
            visualizer_height: 5,
            show_progress_bar: true,
            show_volume_bar: true,
            show_statusbar: true,
            show_keybind_hints: true,
            show_search_bar: true,
            show_tabs: true,
            show_now_playing: true,
            show_borders: true,
            tab_bar_position: "top".to_owned(),
            tabs_width: 22,
            queue_position: "right".to_owned(),
            tabs_title: None,
            now_playing_title: None,
            progress_title: None,
            statusbar_title: None,
        }
    }
}
pub fn default_main_tabs() -> Vec<MainTab> {
    vec![
        MainTab {
            id: "discover".to_owned(),
            title: "DISCOVER".to_owned(),
            icon: crate::icons::nf::MUSIC.to_owned(),
            kind: MainTabKind::Stock(Tab::Discover),
        },
        MainTab {
            id: "albums".to_owned(),
            title: "ALBUMS".to_owned(),
            icon: crate::icons::nf::GRID.to_owned(),
            kind: MainTabKind::Stock(Tab::Albums),
        },
        MainTab {
            id: "library".to_owned(),
            title: "LIBRARY".to_owned(),
            icon: crate::icons::nf::LIST.to_owned(),
            kind: MainTabKind::Stock(Tab::Library),
        },
        MainTab {
            id: "local".to_owned(),
            title: "LOCAL".to_owned(),
            icon: crate::icons::nf::FOLDER.to_owned(),
            kind: MainTabKind::Stock(Tab::Local),
        },
        MainTab {
            id: "lyrics".to_owned(),
            title: "LYRICS".to_owned(),
            icon: crate::icons::nf::LIST.to_owned(),
            kind: MainTabKind::Stock(Tab::Lyrics),
        },
        MainTab {
            id: "options".to_owned(),
            title: "OPTIONS".to_owned(),
            icon: crate::icons::nf::GEAR.to_owned(),
            kind: MainTabKind::Stock(Tab::Options),
        },
    ]
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum RepeatMode {
    Off,
    One,
    All,
}
// Newtype: no Debug
pub struct CoverProtocol(pub ratatui_image::protocol::Protocol);
impl std::fmt::Debug for CoverProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CoverProtocol(..)")
    }
}
impl std::ops::Deref for CoverProtocol {
    type Target = ratatui_image::protocol::Protocol;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
/// Just an autoupdating smart playlist that rebuilds itself on every startup with your top, new, and forgotten tracks lol
pub const SMART_PLAYLIST_NAME: &str = "Smart Playlist";
pub const EQ_PRESET_NAMES: [&str; 5] =
    ["Flat", "Bass Boost", "Vocal Boost", "Treble Boost", "Night"];
pub fn eq_preset_bands(app: &App, index: usize) -> [f32; 10] {
    let total = EQ_PRESET_NAMES.len() + app.eq.custom_presets.len();
    let idx = index % total;
    if idx < EQ_PRESET_NAMES.len() {
        match idx {
            0 => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            1 => [6.0, 5.0, 4.0, 2.0, 1.0, 0.0, -1.0, -2.0, -2.0, -2.0],
            2 => [-2.0, -1.0, 0.0, 2.0, 3.0, 4.0, 4.0, 3.0, 1.0, 0.0],
            3 => [-3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0, 5.0, 6.0, 6.0],
            _ => [3.0, 2.0, 1.0, 0.0, -1.0, -2.0, -2.0, -2.0, -3.0, -3.0],
        }
    } else {
        app.eq.custom_presets[idx - EQ_PRESET_NAMES.len()].bands
    }
}
pub fn eq_preset_name(app: &App, index: usize) -> String {
    let total = EQ_PRESET_NAMES.len() + app.eq.custom_presets.len();
    let idx = index % total;
    if idx < EQ_PRESET_NAMES.len() {
        EQ_PRESET_NAMES[idx].to_string()
    } else {
        app.eq.custom_presets[idx - EQ_PRESET_NAMES.len()]
            .name
            .clone()
    }
}
impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::One,
            RepeatMode::One => RepeatMode::All,
            RepeatMode::All => RepeatMode::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            RepeatMode::Off => "OFF",
            RepeatMode::One => "ONE",
            RepeatMode::All => "ALL",
        }
    }
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionState {
    pub queue: Vec<Song>,
    pub current: Option<Song>,
    pub position: f64,
    pub volume: u8,
    pub muted: bool,
    pub repeat: RepeatMode,
    pub speed: f32,
}
#[derive(Debug, Clone, Default)]
pub struct LyricsState {
    pub key: String,
    pub lines: Vec<(f64, String)>,
    pub text: Option<String>,
    pub source: String,
    pub loading: bool,
}
#[derive(Debug)]
pub struct App {
    pub fft_state: Option<std::sync::Arc<std::sync::Mutex<crate::fft::FftState>>>,
    pub show_fft: bool,
    pub visualizer_style: String,
    pub opt_ui_effects: bool,
    pub opt_minimal_visualizer: bool,
    pub fx: crate::fx::Fx,
    pub minimal: bool,
    pub cover_key: String,
    pub cover_bytes: Option<Vec<u8>>,
    pub cover_bitmap: Option<image::DynamicImage>,
    pub cover_protocol: Option<CoverProtocol>,
    pub cover_proto_key: (String, crate::cover::CoverBackend, u16, u16, u16, u16),
    pub cover_loading: bool,
    pub cover_palette: Option<[[u8; 3]; 3]>,
    pub opt_cover_backend: crate::cover::CoverBackend,
    pub opt_image_background: bool,
    pub opt_icons: bool,
    pub player_state: PlayerState,
    pub focus: Focus,
    pub search_mode: bool,
    pub queue: std::collections::VecDeque<Song>,
    pub selected_queue: usize,
    pub current_song: Option<Song>,
    pub current_queue_pos: Option<usize>,
    pub flash_message: String,
    pub flash_until: std::time::Instant,
    pub volume: u8,
    pub muted: bool,
    pub playback_pos: f64,
    pub playback_duration: f64,
    pub playback_speed: f32,
    pub repeat_failures: u32,
    pub multi_select: std::collections::HashSet<String>,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub help_open: bool,
    pub repeat_mode: RepeatMode,
    pub theme: Theme,
    pub active_tab: Tab,
    pub options_index: usize,
    pub opt_search_limit: u8,
    pub opt_source: crate::config::SearchSource,
    pub opt_custom_sources: std::sync::Arc<Vec<crate::config::CustomSource>>,
    pub opt_socket: String,
    pub opt_theme: Theme,
    pub opt_mpris_enabled: bool,
    pub opt_mpris_command: Option<String>,
    pub opt_plugins_enabled: bool,
    pub opt_plugins_dir: String,
    pub opt_music_dirs: Vec<String>,
    pub opt_download_format: String,
    pub opt_download_dir: Option<String>,
    pub opt_smart_playlists_enabled: bool,
    pub opt_audio_normalize: bool,
    pub opt_replaygain_mode: String,
    pub opt_gapless: bool,
    pub opt_fade_secs: u8,
    pub opt_lyrics_source: crate::config::LyricsSource,
    pub opt_discord_enabled: bool,
    pub opt_discord_client_id: String,
    pub opt_editing: bool,
    pub opt_edit_buffer: String,
    pub key_next: String,
    pub key_prev: String,
    pub key_mute: String,
    pub key_repeat: String,
    pub key_shuffle: String,
    pub key_seek_back: String,
    pub key_seek_forward: String,
    pub key_fft_toggle: String,
    pub key_minimal_toggle: String,
    pub key_sequence: String,
    pub key_sequence_started: Option<Instant>,
    pub anim_tick: u64,
    pub recently_played: std::collections::VecDeque<Song>,
    pub main_tabs: Vec<MainTab>,
    pub ui_layout: UiLayout,
    pub storage: crate::storage::Storage,
    pub search: SearchState,
    pub albums: AlbumState,
    pub playlists: PlaylistState,
    pub eq: EqState,
    pub plugin_ui: PluginUiState,
    pub local: LocalLibraryState,
    pub lyrics: LyricsState,
    pub resume_pending: Option<(String, f64)>,
    pub last_session_save: Instant,
}
impl App {
    pub fn new(storage: crate::storage::Storage) -> Self {
        let discord = crate::config::DiscordConfig::default();
        Self {
            fft_state: None,
            show_fft: false,
            visualizer_style: "bars".to_owned(),
            opt_ui_effects: true,
            opt_minimal_visualizer: true,
            fx: crate::fx::Fx::default(),
            minimal: false,
            cover_key: String::new(),
            cover_bytes: None,
            cover_bitmap: None,
            cover_protocol: None,
            cover_proto_key: (
                String::new(),
                crate::cover::CoverBackend::default(),
                0,
                0,
                0,
                0,
            ),
            cover_loading: false,
            cover_palette: None,
            opt_cover_backend: crate::cover::CoverBackend::default(),
            opt_image_background: true,
            opt_icons: true,
            player_state: PlayerState::Idle,
            focus: Focus::Results,
            search_mode: false,
            queue: std::collections::VecDeque::new(),
            selected_queue: 0,
            current_song: None,
            current_queue_pos: None,
            flash_message: "Press / to search YouTube".to_owned(),
            flash_until: std::time::Instant::now() + std::time::Duration::from_secs(4),
            volume: 70,
            muted: false,
            playback_pos: 0.0,
            playback_duration: 0.0,
            playback_speed: 1.0,
            repeat_failures: 0,
            multi_select: std::collections::HashSet::new(),
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            help_open: false,
            repeat_mode: RepeatMode::Off,
            theme: Theme::Dark,
            active_tab: Tab::Discover,
            options_index: 0,
            opt_search_limit: 20,
            opt_source: crate::config::SearchSource::YouTube,
            opt_custom_sources: std::sync::Arc::new(Vec::new()),
            opt_socket: crate::config::MpvConfig::default().socket,
            opt_theme: Theme::Dark,
            opt_mpris_enabled: true,
            opt_mpris_command: None,
            opt_plugins_enabled: true,
            opt_plugins_dir: crate::config::GeneralConfig::default().plugins_dir,
            opt_music_dirs: Vec::new(),
            opt_download_format: "mp3".to_owned(),
            opt_download_dir: None,
            opt_smart_playlists_enabled: true,
            opt_audio_normalize: false,
            opt_replaygain_mode: "off".to_owned(),
            opt_gapless: true,
            opt_fade_secs: 0,
            opt_lyrics_source: crate::config::LyricsSource::Lrc,
            opt_discord_enabled: discord.enabled,
            opt_discord_client_id: discord.client_id,
            opt_editing: false,
            opt_edit_buffer: String::new(),
            key_next: "n".to_string(),
            key_prev: "p".to_string(),
            key_mute: "m".to_string(),
            key_repeat: "r".to_string(),
            key_shuffle: "z".to_string(),
            key_seek_back: "[".to_string(),
            key_seek_forward: "]".to_string(),
            key_fft_toggle: "C-v".to_string(),
            key_minimal_toggle: "S-Z".to_string(),
            key_sequence: String::new(),
            key_sequence_started: None,
            anim_tick: 0,
            recently_played: std::collections::VecDeque::new(),
            main_tabs: default_main_tabs(),
            ui_layout: UiLayout::default(),
            storage,
            search: SearchState::default(),
            albums: AlbumState::default(),
            playlists: PlaylistState::default(),
            eq: EqState::default(),
            plugin_ui: PluginUiState::default(),
            local: LocalLibraryState::default(),
            lyrics: LyricsState::default(),
            resume_pending: None,
            last_session_save: Instant::now(),
        }
    }
    pub fn set_flash(&mut self, msg: impl Into<String>, seconds: u64) {
        self.flash_message = msg.into();
        // unclamped seconds from plugins can overflow Instant and abort the process
        self.flash_until = Instant::now() + Duration::from_secs(seconds.min(3600));
    }
    pub fn toggle_minimal(&mut self) {
        self.minimal = !self.minimal;
        if self.minimal {
            self.search_mode = false;
            self.palette_open = false;
            self.palette_query.clear();
            self.palette_selected = 0;
            self.help_open = false;
            self.playlists.context_open = false;
            self.playlists.confirm_delete = false;
            self.local.tag_editor_open = false;
            self.opt_editing = false;
            self.key_sequence.clear();
            self.key_sequence_started = None;
            self.set_flash("minimal on (Shift+Z exits)", 3);
        } else {
            self.key_sequence.clear();
            self.key_sequence_started = None;
            self.set_flash("minimal off", 2);
        }
    }
    pub fn toggle_visualizer_source(&mut self) {
        self.show_fft = !self.show_fft;
        if self.show_fft {
            let restart = match self.fft_state.as_ref() {
                None => true,
                Some(state) => state.lock().map(|s| s.stopped).unwrap_or(true),
            };
            if restart {
                self.fft_state = Some(crate::fft::start_fft_monitor());
            }
        } else if let Some(state) = self.fft_state.as_ref()
            && let Ok(mut guard) = state.lock()
        {
            guard.stopped = true;
        }
        self.set_flash(
            format!(
                "Visualizer source: {}",
                crate::visualizer::source_label(self.show_fft)
            ),
            2,
        );
    }
    pub fn cycle_visualizer_style(&mut self, delta: isize) {
        self.visualizer_style =
            crate::config::cycle_visualizer_style(&self.visualizer_style, delta);
        self.set_flash(format!("Visualizer: {}", self.visualizer_style), 2);
    }
    pub fn push_plugin_warning(&mut self, warning: String) {
        if self.plugin_ui.warnings.back() == Some(&warning) {
            return;
        }
        if self.plugin_ui.warnings.len() >= 20 {
            self.plugin_ui.warnings.pop_front();
        }
        self.plugin_ui.warnings.push_back(warning);
    }
    pub fn shown_message(&self) -> &str {
        if Instant::now() <= self.flash_until {
            &self.flash_message
        } else {
            ""
        }
    }
    pub fn current_selection(&self) -> Option<&Song> {
        self.search.results.get(self.search.selected_result)
    }
    pub fn queue_selection(&self) -> Option<&Song> {
        self.queue.get(self.selected_queue)
    }
    pub fn effective_download_dir(&self) -> Option<String> {
        self.opt_download_dir
            .clone()
            .filter(|d| !d.trim().is_empty())
            .or_else(|| self.opt_music_dirs.first().cloned())
    }
    pub fn selected_song_for_context(&self) -> Option<Song> {
        match self.active_tab {
            Tab::Discover => match self.focus {
                Focus::Results => self.current_selection().cloned(),
                Focus::Queue => self.queue_selection().cloned(),
                Focus::Search => None,
            },
            Tab::Albums => self
                .albums
                .results
                .get(self.albums.selected_result)
                .and_then(|a| a.songs.get(self.albums.selected_song).cloned()),
            Tab::Library => self
                .playlists
                .playlists
                .get(self.playlists.selected_playlist)
                .and_then(|p| p.songs.get(self.playlists.selected_song).cloned()),
            Tab::Local => match self.focus {
                Focus::Results => {
                    let relative_idx = self.local.selected_song.saturating_sub(self.local.offset);
                    self.local.window.get(relative_idx).map(Song::from)
                }
                Focus::Queue => self.queue_selection().cloned(),
                Focus::Search => None,
            },
            Tab::Lyrics => match self.focus {
                Focus::Queue => self.queue_selection().cloned(),
                _ => self.current_song.clone(),
            },
            Tab::Options => None,
        }
    }
    pub fn session_state(&self) -> SessionState {
        SessionState {
            queue: self.queue.iter().cloned().collect(),
            current: self.current_song.clone(),
            position: self.playback_pos,
            volume: self.volume,
            muted: self.muted,
            repeat: self.repeat_mode,
            speed: self.playback_speed,
        }
    }
    pub fn apply_config(&mut self, cfg: &Config) {
        self.opt_search_limit = cfg.search.limit.max(1);
        self.opt_source = cfg.search.source;
        self.opt_custom_sources = std::sync::Arc::new(cfg.search.custom_sources.clone());
        self.opt_socket = cfg.mpv.socket.clone();
        self.opt_theme = cfg.general.theme.clone();
        self.opt_mpris_enabled = cfg.general.mpris_enabled;
        self.opt_mpris_command = cfg.general.mpris_command.clone();
        self.opt_plugins_enabled = cfg.general.plugins_enabled;
        self.opt_plugins_dir = cfg.general.plugins_dir.clone();
        self.opt_music_dirs = cfg.general.music_directories.clone();
        self.opt_download_format =
            crate::config::normalize_download_format(&cfg.general.download_format);
        self.opt_download_dir = cfg.general.download_dir.clone();
        self.opt_smart_playlists_enabled = cfg.general.smart_playlists_enabled;
        self.opt_cover_backend = cfg.general.cover_backend;
        self.opt_image_background = cfg.general.image_background;
        self.opt_icons = cfg.general.icons;
        self.opt_audio_normalize = cfg.general.audio_normalize;
        self.opt_replaygain_mode =
            crate::config::normalize_replaygain(&cfg.general.replaygain_mode);
        self.opt_gapless = cfg.general.gapless;
        self.opt_fade_secs = cfg.general.fade_secs.min(10);
        self.opt_ui_effects = cfg.general.ui_effects;
        self.opt_minimal_visualizer = cfg.general.minimal_visualizer;
        self.visualizer_style =
            crate::config::normalize_visualizer_style(&cfg.general.visualizer_style);
        self.opt_lyrics_source = cfg.lyrics.source;
        self.opt_discord_enabled = cfg.discord.enabled;
        self.opt_discord_client_id = cfg.discord.client_id.clone();
        self.theme = cfg.general.theme.clone();
        self.plugin_ui.allow_lua_ui_changes = cfg.lua.allow_lua_ui_changes;
        self.apply_keybinds(&cfg.keybinds);
        self.sync_albums_tab();
    }
    pub fn albums_available(&self) -> bool {
        match self.opt_source {
            crate::config::SearchSource::Custom(i) => {
                self.opt_custom_sources.get(i as usize).is_some_and(|c| {
                    c.albums && matches!(c.kind, crate::config::CustomSourceKind::Ytdlp { .. })
                })
            }
            _ => true,
        }
    }
    pub fn sync_albums_tab(&mut self) {
        let has_albums = self
            .main_tabs
            .iter()
            .any(|tab| matches!(&tab.kind, MainTabKind::Stock(stock) if *stock == Tab::Albums));
        if self.albums_available() == has_albums {
            return;
        }
        if self.albums_available() {
            let pos = self
                .main_tabs
                .iter()
                .position(|tab| matches!(&tab.kind, MainTabKind::Stock(Tab::Discover)))
                .map(|i| i + 1)
                .unwrap_or(0)
                .min(self.main_tabs.len());
            self.main_tabs.insert(
                pos,
                MainTab {
                    id: "albums".to_owned(),
                    title: "ALBUMS".to_owned(),
                    icon: crate::icons::nf::GRID.to_owned(),
                    kind: MainTabKind::Stock(Tab::Albums),
                },
            );
        } else {
            self.main_tabs.retain(
                |tab| !matches!(&tab.kind, MainTabKind::Stock(stock) if *stock == Tab::Albums),
            );
            if self.active_tab == Tab::Albums && self.plugin_ui.active_custom_tab.is_none() {
                self.active_tab = Tab::Discover;
            }
        }
    }
    pub fn build_config(&self) -> Config {
        Config {
            general: GeneralConfig {
                mpris_enabled: self.opt_mpris_enabled,
                mpris_command: self.opt_mpris_command.clone(),
                theme: self.opt_theme.clone(),
                plugins_enabled: self.opt_plugins_enabled,
                plugins_dir: self.opt_plugins_dir.clone(),
                music_directories: self.opt_music_dirs.clone(),
                download_format: crate::config::normalize_download_format(
                    &self.opt_download_format,
                ),
                download_dir: self.opt_download_dir.clone(),
                smart_playlists_enabled: self.opt_smart_playlists_enabled,
                cover_backend: self.opt_cover_backend,
                image_background: self.opt_image_background,
                icons: self.opt_icons,
                audio_normalize: self.opt_audio_normalize,
                replaygain_mode: crate::config::normalize_replaygain(&self.opt_replaygain_mode),
                gapless: self.opt_gapless,
                fade_secs: self.opt_fade_secs.min(10),
                ui_effects: self.opt_ui_effects,
                minimal_visualizer: self.opt_minimal_visualizer,
                visualizer_style: crate::config::normalize_visualizer_style(&self.visualizer_style),
                fft_visualizer_default: self.show_fft,
            },
            search: SearchConfig {
                limit: self.opt_search_limit.max(1),
                source: self.opt_source,
                custom_sources: self.opt_custom_sources.as_ref().clone(),
            },
            mpv: MpvConfig {
                socket: self.opt_socket.clone(),
            },
            keybinds: KeybindsConfig {
                next: self.key_next.clone(),
                prev: self.key_prev.clone(),
                mute: self.key_mute.clone(),
                repeat: self.key_repeat.clone(),
                shuffle: self.key_shuffle.clone(),
                seek_back: self.key_seek_back.clone(),
                seek_forward: self.key_seek_forward.clone(),
                fft_toggle: self.key_fft_toggle.clone(),
                minimal_toggle: self.key_minimal_toggle.clone(),
            },
            lua: LuaConfig {
                allow_lua_ui_changes: self.plugin_ui.allow_lua_ui_changes,
            },
            lyrics: crate::config::LyricsConfig {
                source: self.opt_lyrics_source,
            },
            discord: crate::config::DiscordConfig {
                enabled: self.opt_discord_enabled,
                client_id: self.opt_discord_client_id.clone(),
            },
        }
    }
    pub fn current_layout_state(&self) -> PluginUiLayoutState {
        PluginUiLayoutState {
            queue_width_percent: self.ui_layout.queue_width_percent,
            visualizer_height: self.ui_layout.visualizer_height,
            tab_bar_position: self.ui_layout.tab_bar_position.clone(),
            tabs_width: self.ui_layout.tabs_width,
            queue_position: self.ui_layout.queue_position.clone(),
            show_search_bar: self.ui_layout.show_search_bar,
            show_tabs: self.ui_layout.show_tabs,
            show_now_playing: self.ui_layout.show_now_playing,
            show_borders: self.ui_layout.show_borders,
        }
    }
    pub fn visible_section_ids(&self) -> Vec<String> {
        self.plugin_ui
            .custom_sections
            .iter()
            .filter(|s| !self.plugin_ui.hidden_sections.iter().any(|id| id == &s.id))
            .map(|s| s.id.clone())
            .collect()
    }
    pub fn active_tab_index(&self) -> usize {
        self.main_tabs
            .iter()
            .position(|tab| match &tab.kind {
                MainTabKind::Stock(t) => {
                    self.plugin_ui.active_custom_tab.is_none() && *t == self.active_tab
                }
                MainTabKind::Custom(id) => self.plugin_ui.active_custom_tab.as_ref() == Some(id),
            })
            .map(|i| i + 1)
            .unwrap_or(1)
    }
    fn apply_keybinds(&mut self, keybinds: &KeybindsConfig) {
        self.key_next = keybinds.next.clone();
        self.key_prev = keybinds.prev.clone();
        self.key_mute = keybinds.mute.clone();
        self.key_repeat = keybinds.repeat.clone();
        self.key_shuffle = keybinds.shuffle.clone();
        self.key_seek_back = keybinds.seek_back.clone();
        self.key_seek_forward = keybinds.seek_forward.clone();
        self.key_fft_toggle = keybinds.fft_toggle.clone();
        self.key_minimal_toggle = keybinds.minimal_toggle.clone();
    }
}
fn format_duration(seconds: f64) -> String {
    let secs = seconds.round() as u64;
    let m = secs / 60;
    let s = secs % 60;
    format!("{m:02}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SearchSource;

    fn test_app() -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let storage = crate::storage::Storage::open_at(dir.path().join("pug.db")).unwrap();
        (App::new(storage), dir)
    }

    fn has_albums_tab(app: &App) -> bool {
        app.main_tabs.iter().any(|tab| tab.id == "albums")
    }

    #[test]
    fn song_origin_missing_stays_none() {
        let raw = r#"{"id":"1","title":"t","webpage_url":"u"}"#;
        let song: Song = serde_json::from_str(raw).unwrap();
        assert_eq!(song.origin, None);
        let tagged = song.with_origin("youtube");
        assert_eq!(tagged.origin.as_deref(), Some("youtube"));
    }

    #[test]
    fn custom_source_hides_albums_tab_and_restore_brings_it_back() {
        let (mut app, _dir) = test_app();
        assert!(has_albums_tab(&app));
        app.opt_source = SearchSource::Custom(0);
        app.active_tab = Tab::Albums;
        app.sync_albums_tab();
        assert!(!has_albums_tab(&app));
        assert_eq!(app.active_tab, Tab::Discover);
        app.opt_source = SearchSource::YouTube;
        app.sync_albums_tab();
        assert!(has_albums_tab(&app));
    }
    fn ytdlp_custom(name: &str, albums: bool) -> crate::config::CustomSource {
        crate::config::CustomSource {
            name: name.to_owned(),
            albums,
            kind: crate::config::CustomSourceKind::Ytdlp {
                prefix: "ytsearch".to_owned(),
            },
        }
    }
    #[test]
    fn ytdlp_custom_with_albums_keeps_albums_tab() {
        let (mut app, _dir) = test_app();
        app.opt_custom_sources = std::sync::Arc::new(vec![ytdlp_custom("PeerTube", true)]);
        app.opt_source = SearchSource::Custom(0);
        app.sync_albums_tab();
        assert!(has_albums_tab(&app));
        assert!(app.albums_available());
    }
    #[test]
    fn ytdlp_custom_without_albums_hides_tab() {
        let (mut app, _dir) = test_app();
        app.opt_custom_sources = std::sync::Arc::new(vec![ytdlp_custom("PeerTube", false)]);
        app.opt_source = SearchSource::Custom(0);
        app.active_tab = Tab::Albums;
        app.sync_albums_tab();
        assert!(!has_albums_tab(&app));
        assert_eq!(app.active_tab, Tab::Discover);
    }
    #[test]
    fn command_custom_with_albums_stays_hidden() {
        let (mut app, _dir) = test_app();
        app.opt_custom_sources = std::sync::Arc::new(vec![crate::config::CustomSource {
            name: "Script".to_owned(),
            albums: true,
            kind: crate::config::CustomSourceKind::Command {
                command: vec!["/bin/echo".to_owned()],
                timeout_secs: 15,
            },
        }]);
        app.opt_source = SearchSource::Custom(0);
        app.sync_albums_tab();
        assert!(!has_albums_tab(&app));
        assert!(!app.albums_available());
    }
    #[test]
    fn download_dir_defaults_to_music_dir_until_overridden() {
        let (mut app, _dir) = test_app();
        assert_eq!(app.effective_download_dir(), None);
        app.opt_music_dirs = vec!["/home/you/Music".to_owned()];
        assert_eq!(
            app.effective_download_dir(),
            Some("/home/you/Music".to_owned())
        );
        app.opt_download_dir = Some("  ".to_owned());
        assert_eq!(
            app.effective_download_dir(),
            Some("/home/you/Music".to_owned())
        );
        app.opt_download_dir = Some("/tmp/dls".to_owned());
        assert_eq!(app.effective_download_dir(), Some("/tmp/dls".to_owned()));
        app.opt_download_dir = None;
        app.opt_music_dirs = vec!["/home/you/Other".to_owned()];
        assert_eq!(
            app.effective_download_dir(),
            Some("/home/you/Other".to_owned())
        );
    }
}
