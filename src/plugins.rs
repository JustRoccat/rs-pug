use mlua::{Function, HookTriggers, Lua, LuaSerdeExt, Table, Value, VmState};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::{
    collections::VecDeque,
    fs,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
const PLUGIN_EXEC_TIMEOUT: Duration = Duration::from_millis(250);
pub(crate) const PLUGIN_TASK_TIMEOUT: Duration = Duration::from_secs(2);
const PLUGIN_HOOK_INSTRUCTION_INTERVAL: u32 = 10_000;
fn with_exec_timeout<T>(lua: &Lua, f: impl FnOnce() -> mlua::Result<T>) -> mlua::Result<T> {
    let start = Instant::now();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(PLUGIN_HOOK_INSTRUCTION_INTERVAL),
        move |_lua, _debug| {
            if start.elapsed() > PLUGIN_EXEC_TIMEOUT {
                Err(mlua::Error::RuntimeError(
                    "plugin exceeded execution time limit".to_string(),
                ))
            } else {
                Ok(VmState::Continue)
            }
        },
    )?;
    let result = f();
    lua.remove_hook();
    result
}
use crate::model::{App, MainTabKind, Song, Tab};
struct LuaPlugin {
    name: String,
    lua: Lua,
    meta: LuaPluginMeta,
}
#[derive(Debug, Clone, Default)]
pub struct LuaPluginMeta {
    pub name: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub requires: Option<Vec<PluginDependency>>,
    pub requires_invalid: Option<String>,
}
#[derive(Debug, Clone)]
pub struct PluginDependency {
    pub name: String,
    pub req: Option<VersionReq>,
}
#[derive(Debug, Clone)]
pub struct VersionReq {
    pub op: VersionOp,
    pub version: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionOp {
    GreaterOrEqual,
    LessOrEqual,
    Greater,
    Less,
    Equal,
}
impl VersionOp {
    fn label(self) -> &'static str {
        match self {
            VersionOp::GreaterOrEqual => ">=",
            VersionOp::LessOrEqual => "<=",
            VersionOp::Greater => ">",
            VersionOp::Less => "<",
            VersionOp::Equal => "=",
        }
    }
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            ">=" => Some(VersionOp::GreaterOrEqual),
            "<=" => Some(VersionOp::LessOrEqual),
            ">" => Some(VersionOp::Greater),
            "<" => Some(VersionOp::Less),
            "=" | "==" => Some(VersionOp::Equal),
            _ => None,
        }
    }
}
fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        match (left_parts.next(), right_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(r)) => {
                let order = cmp_part("0", r);
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(l), None) => {
                let order = cmp_part(l, "0");
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(l), Some(r)) => {
                let order = cmp_part(l, r);
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}
fn cmp_part(left: &str, right: &str) -> std::cmp::Ordering {
    match (left.parse::<u64>(), right.parse::<u64>()) {
        (Ok(l), Ok(r)) => l.cmp(&r),
        _ => left.cmp(right),
    }
}
fn satisfies(op: VersionOp, loaded: &str, wanted: &str) -> bool {
    use std::cmp::Ordering;
    match (op, compare_versions(loaded, wanted)) {
        (VersionOp::GreaterOrEqual, Ordering::Less) => false,
        (VersionOp::GreaterOrEqual, _) => true,
        (VersionOp::LessOrEqual, Ordering::Greater) => false,
        (VersionOp::LessOrEqual, _) => true,
        (VersionOp::Greater, Ordering::Greater) => true,
        (VersionOp::Greater, _) => false,
        (VersionOp::Less, Ordering::Less) => true,
        (VersionOp::Less, _) => false,
        (VersionOp::Equal, Ordering::Equal) => true,
        (VersionOp::Equal, _) => false,
    }
}
fn parse_dependency(raw: &str) -> Option<PluginDependency> {
    let mut parts = raw.split_whitespace();
    let name = parts.next()?;
    if name.eq_ignore_ascii_case("none") {
        return None;
    }
    let dependency = match (parts.next(), parts.next(), parts.next()) {
        (None, None, None) => PluginDependency {
            name: name.to_owned(),
            req: None,
        },
        (Some(version), None, None) => PluginDependency {
            name: name.to_owned(),
            req: Some(VersionReq {
                op: VersionOp::Equal,
                version: version.to_owned(),
            }),
        },
        (Some(op), Some(version), None) => PluginDependency {
            name: name.to_owned(),
            req: Some(VersionReq {
                op: VersionOp::parse(op)?,
                version: version.to_owned(),
            }),
        },
        _ => return None,
    };
    if dependency.name.is_empty() {
        return None;
    }
    if dependency
        .req
        .as_ref()
        .is_some_and(|req| req.version.is_empty())
    {
        return None;
    }
    Some(dependency)
}
fn parse_plugin_header(src: &str) -> LuaPluginMeta {
    let mut meta = LuaPluginMeta::default();
    for line in src.lines() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() || trimmed.starts_with("#!") {
            continue;
        }
        if !trimmed.starts_with("--") {
            break;
        }
        let body = trimmed.trim_start_matches('-').trim();
        let Some((key, value)) = body.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "name" => {
                let name = value.trim();
                if !name.is_empty() {
                    meta.name = Some(name.to_owned());
                }
            }
            "author" => {
                let author = value.trim();
                if !author.is_empty() {
                    meta.author = Some(author.to_owned());
                }
            }
            "version" => {
                let version = value.trim();
                if !version.is_empty() {
                    meta.version = Some(version.to_owned());
                }
            }
            "requires" => {
                let raw = value.trim();
                if raw.is_empty() {
                    continue;
                }
                if raw.eq_ignore_ascii_case("none") {
                    meta.requires = Some(Vec::new());
                    continue;
                }
                let mut deps = Vec::new();
                for entry in raw.split(',') {
                    let entry = entry.trim();
                    if entry.is_empty() || entry.eq_ignore_ascii_case("none") {
                        continue;
                    }
                    match parse_dependency(entry) {
                        Some(dep) => deps.push(dep),
                        None => {
                            meta.requires_invalid = Some(entry.to_owned());
                            break;
                        }
                    }
                }
                if meta.requires_invalid.is_none() {
                    meta.requires = Some(deps);
                }
            }
            _ => {}
        }
    }
    meta
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginWarningLevel {
    Warning,
    Error,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginWarning {
    pub level: PluginWarningLevel,
    pub plugin: Option<String>,
    pub hook: Option<String>,
    pub message: String,
}
impl PluginWarning {
    pub fn label(&self) -> String {
        let level = match self.level {
            PluginWarningLevel::Warning => "WARN",
            PluginWarningLevel::Error => "ERROR",
        };
        match (&self.plugin, &self.hook) {
            (Some(plugin), Some(hook)) => {
                format!("Lua {level} [{plugin}.{hook}]: {}", self.message)
            }
            (Some(plugin), None) => format!("Lua {level} [{plugin}]: {}", self.message),
            (None, Some(hook)) => format!("Lua {level} [{hook}]: {}", self.message),
            (None, None) => format!("Lua {level}: {}", self.message),
        }
    }
}
pub struct PluginManager {
    plugins: Vec<LuaPlugin>,
    enabled: bool,
    configured_dir: String,
    allow_lua_ui_changes: bool,
    warnings: Mutex<VecDeque<PluginWarning>>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum PluginCoreAction {
    Search { query: String },
    SearchAlbums { query: String },
    Seek { seconds: i32 },
    SeekTo { position: f64 },
    TogglePause,
    Pause,
    Resume,
    Stop,
    ToggleMute,
    SetMuted { muted: bool },
    VolumeUp,
    VolumeDown,
    Next,
    Prev,
    SetVolume { value: u8 },
    SetSpeed { speed: f32 },
    SpeedUp,
    SpeedDown,
    SpeedReset,
    CycleRepeat,
    SetRepeat { mode: String },
    ShuffleQueue,
    ClearQueue,
    RemoveQueue { index: usize },
    PlayQueueIndex { index: usize },
    Enqueue { song: Song },
    EnqueueNext { song: Song },
    PlayUrl { url: String, title: Option<String> },
    RawMpv { command: JsonValue },
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginUiLayoutPatch {
    #[serde(default)]
    pub queue_width_percent: Option<u16>,
    #[serde(default)]
    pub visualizer_height: Option<u16>,
    #[serde(default)]
    pub tab_bar_position: Option<String>,
    #[serde(default)]
    pub tabs_width: Option<u16>,
    #[serde(default)]
    pub queue_position: Option<String>,
    #[serde(default)]
    pub show_search_bar: Option<bool>,
    #[serde(default)]
    pub show_tabs: Option<bool>,
    #[serde(default)]
    pub show_now_playing: Option<bool>,
    #[serde(default)]
    pub show_borders: Option<bool>,
    #[serde(default)]
    pub visualizer_style: Option<String>,
    #[serde(default)]
    pub hide_sections: Vec<String>,
    #[serde(default)]
    pub show_sections: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginUiPatch {
    #[serde(default)]
    pub set_tab: Option<String>,
    #[serde(default)]
    pub set_search_query: Option<String>,
    #[serde(default)]
    pub set_album_search_query: Option<String>,
    #[serde(default)]
    pub set_focus: Option<String>,
    #[serde(default)]
    pub set_search_mode: Option<bool>,
    #[serde(default)]
    pub set_selected_result: Option<usize>,
    #[serde(default)]
    pub set_selected_album_result: Option<usize>,
    #[serde(default)]
    pub set_selected_queue: Option<usize>,
    #[serde(default)]
    pub set_volume: Option<u8>,
    #[serde(default)]
    pub set_muted: Option<bool>,
    #[serde(default)]
    pub set_repeat_mode: Option<String>,
    #[serde(default)]
    pub set_speed: Option<f32>,
    #[serde(default)]
    pub set_position: Option<f64>,
    #[serde(default)]
    pub clear_queue: Option<bool>,
    #[serde(default)]
    pub shuffle_queue: Option<bool>,
    #[serde(default)]
    pub play_queue_index: Option<usize>,
    #[serde(default)]
    pub remove_queue_index: Option<usize>,
    #[serde(default)]
    pub layout: PluginUiLayoutPatch,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginDispatch {
    #[serde(default)]
    pub consume: bool,
    #[serde(default)]
    pub flash: Option<String>,
    #[serde(default)]
    pub flash_seconds: Option<u64>,
    #[serde(default)]
    pub core_actions: Vec<PluginCoreAction>,
    #[serde(default)]
    pub ui: PluginUiPatch,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginEvent {
    pub kind: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub song: Option<Song>,
    #[serde(default)]
    pub position: Option<f64>,
    #[serde(default)]
    pub duration: Option<f64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum PluginPanelItem {
    Text {
        text: String,
    },
    Info {
        text: String,
    },
    Option {
        key: String,
        value: String,
    },
    Stat {
        label: String,
        value: String,
    },
    Separator,
    Header {
        text: String,
    },
    Keybind {
        key: String,
        action: String,
    },
    Progress {
        label: Option<String>,
        percent: f64,
    },
    Warn {
        text: String,
    },
    Error {
        text: String,
    },
    Success {
        text: String,
    },
    Muted {
        text: String,
    },
    Styled {
        text: String,
        #[serde(default)]
        fg: Option<String>,
        #[serde(default)]
        bg: Option<String>,
        #[serde(default)]
        bold: Option<bool>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PluginPanelTarget {
    Main,
    Results,
    Queue,
    Overlay,
    Header,
    Footer,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginPanel {
    pub title: String,
    #[serde(default)]
    pub target: Option<PluginPanelTarget>,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub position: Option<String>,
    #[serde(default)]
    pub width: Option<u16>,
    #[serde(default)]
    pub height: Option<u16>,
    #[serde(default)]
    pub border: Option<String>,
    #[serde(default)]
    pub no_border: Option<bool>,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub items: Vec<PluginPanelItem>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginTab {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PluginUiLayoutState {
    pub queue_width_percent: u16,
    pub visualizer_height: u16,
    pub tab_bar_position: String,
    pub tabs_width: u16,
    pub queue_position: String,
    pub show_search_bar: bool,
    pub show_tabs: bool,
    pub show_now_playing: bool,
    pub show_borders: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginUiConfig {
    #[serde(default)]
    pub tabs: PluginTabsConfig,
    #[serde(default)]
    pub layout: PluginLayoutConfig,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginTabsConfig {
    #[serde(default)]
    pub remove: Vec<String>,
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub rename: std::collections::HashMap<String, PluginTabRename>,
    #[serde(default)]
    pub custom: Vec<PluginCustomTab>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginTabRename {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginCustomTab {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub position: Option<usize>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginLayoutConfig {
    #[serde(default)]
    pub queue_width_percent: Option<u16>,
    #[serde(default)]
    pub visualizer_height: Option<u16>,
    #[serde(default)]
    pub show_progress_bar: Option<bool>,
    #[serde(default)]
    pub show_volume_bar: Option<bool>,
    #[serde(default)]
    pub show_statusbar: Option<bool>,
    #[serde(default)]
    pub show_keybind_hints: Option<bool>,
    #[serde(default)]
    pub show_search_bar: Option<bool>,
    #[serde(default)]
    pub show_tabs: Option<bool>,
    #[serde(default)]
    pub show_now_playing: Option<bool>,
    #[serde(default)]
    pub show_borders: Option<bool>,
    #[serde(default)]
    pub tab_bar_position: Option<String>,
    #[serde(default)]
    pub tabs_width: Option<u16>,
    #[serde(default)]
    pub queue_position: Option<String>,
    #[serde(default)]
    pub tabs_title: Option<String>,
    #[serde(default)]
    pub now_playing_title: Option<String>,
    #[serde(default)]
    pub progress_title: Option<String>,
    #[serde(default)]
    pub statusbar_title: Option<String>,
    #[serde(default)]
    pub visualizer_style: Option<String>,
    #[serde(default)]
    pub hide: Vec<String>,
    #[serde(default)]
    pub custom_sections: Vec<PluginCustomSection>,
    #[serde(default)]
    pub hide_sections: Vec<String>,
    #[serde(default)]
    pub show_sections: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginCustomSection {
    pub id: String,
    #[serde(default = "default_section_position")]
    pub position: String,
    #[serde(default)]
    pub width: Option<u16>,
    #[serde(default)]
    pub height: Option<u16>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub border: Option<String>,
    #[serde(default)]
    pub no_border: Option<bool>,
    #[serde(default)]
    pub content: Option<String>,
}
fn default_section_position() -> String {
    "below_player".to_owned()
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginUiInject {
    #[serde(default)]
    pub results_top: Vec<PluginPanelItem>,
    #[serde(default)]
    pub results_bottom: Vec<PluginPanelItem>,
    #[serde(default)]
    pub queue_top: Vec<PluginPanelItem>,
    #[serde(default)]
    pub queue_bottom: Vec<PluginPanelItem>,
    #[serde(default)]
    pub statusbar_extra: Vec<PluginPanelItem>,
    #[serde(default)]
    pub player_top: Vec<PluginPanelItem>,
    #[serde(default)]
    pub player_bottom: Vec<PluginPanelItem>,
    #[serde(default)]
    pub header_top: Vec<PluginPanelItem>,
    #[serde(default)]
    pub footer_bottom: Vec<PluginPanelItem>,
}
pub type PluginUiSections = std::collections::HashMap<String, Vec<PluginPanelItem>>;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginUiState {
    pub active_tab: String,
    pub active_plugin_tab: Option<String>,
    pub active_custom_tab: Option<String>,
    pub active_tab_index: usize,
    pub current_layout: PluginUiLayoutState,
    pub visible_sections: Vec<String>,
    pub player_state: String,
    pub volume: u8,
    pub muted: bool,
    pub repeat_mode: String,
    pub search_query: String,
    pub album_search_query: String,
    pub queue_len: usize,
    #[serde(default)]
    pub current_song: Option<Song>,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub speed: f32,
    #[serde(default)]
    pub focus: String,
    #[serde(default)]
    pub search_mode: bool,
    #[serde(default)]
    pub selected_result: usize,
    #[serde(default)]
    pub selected_album_result: usize,
    #[serde(default)]
    pub selected_queue: usize,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub visualizer_style: String,
    #[serde(default)]
    pub minimal: bool,
}
impl PluginUiState {
    fn tab_id(tab: Tab) -> &'static str {
        match tab {
            Tab::Discover => "discover",
            Tab::Albums => "albums",
            Tab::Library => "library",
            Tab::Local => "local",
            Tab::Lyrics => "lyrics",
            Tab::Options => "options",
        }
    }
    #[cfg(test)]
    pub fn from_runtime(tab: Tab) -> Self {
        Self {
            active_tab: Self::tab_id(tab).to_owned(),
            active_plugin_tab: None,
            active_custom_tab: None,
            active_tab_index: match tab {
                Tab::Discover => 1,
                Tab::Albums => 2,
                Tab::Library => 3,
                Tab::Local => 4,
                Tab::Lyrics => 5,
                Tab::Options => 6,
            },
            current_layout: PluginUiLayoutState {
                queue_width_percent: 40,
                visualizer_height: 5,
                tab_bar_position: "top".to_owned(),
                tabs_width: 22,
                queue_position: "right".to_owned(),
                show_search_bar: true,
                show_tabs: true,
                show_now_playing: true,
                show_borders: true,
            },
            visible_sections: Vec::new(),
            player_state: "idle".to_owned(),
            volume: 70,
            muted: false,
            repeat_mode: "off".to_owned(),
            search_query: String::new(),
            album_search_query: String::new(),
            queue_len: 0,
            current_song: None,
            position: 0.0,
            duration: 0.0,
            speed: 1.0,
            focus: "results".to_owned(),
            search_mode: false,
            selected_result: 0,
            selected_album_result: 0,
            selected_queue: 0,
            theme: "dark".to_owned(),
            visualizer_style: "bars".to_owned(),
            minimal: false,
        }
    }
    pub fn from_app(app: &App) -> Self {
        let active_tab_index = app.active_tab_index();
        let active_tab = if let Some(custom) = &app.plugin_ui.active_custom_tab {
            custom.clone()
        } else if let Some(tab) = app.main_tabs.get(active_tab_index.saturating_sub(1)) {
            match &tab.kind {
                MainTabKind::Stock(_) => tab.id.clone(),
                MainTabKind::Custom(id) => id.clone(),
            }
        } else {
            Self::tab_id(app.active_tab).to_owned()
        };
        Self {
            active_tab,
            active_plugin_tab: app.plugin_ui.active_tab.clone(),
            active_custom_tab: app.plugin_ui.active_custom_tab.clone(),
            active_tab_index,
            current_layout: app.current_layout_state(),
            visible_sections: app.visible_section_ids(),
            player_state: crate::ui_helpers::player_state_label(app.player_state).to_owned(),
            volume: app.volume,
            muted: app.muted,
            repeat_mode: app.repeat_mode.label().to_lowercase(),
            search_query: app.search.query.clone(),
            album_search_query: app.albums.search_query.clone(),
            queue_len: app.queue.len(),
            current_song: app.current_song.clone(),
            position: app.playback_pos,
            duration: app.playback_duration,
            speed: app.playback_speed,
            focus: match app.focus {
                crate::model::Focus::Search => "search".to_owned(),
                crate::model::Focus::Results => "results".to_owned(),
                crate::model::Focus::Queue => "queue".to_owned(),
            },
            search_mode: app.search_mode,
            selected_result: app.search.selected_result,
            selected_album_result: app.albums.selected_result,
            selected_queue: app.selected_queue,
            theme: crate::config::theme_to_str(&app.opt_theme),
            visualizer_style: app.visualizer_style.clone(),
            minimal: app.minimal,
        }
    }
}
impl PluginManager {
    pub fn load(enabled: bool, configured_dir: &str, allow_lua_ui_changes: bool) -> Self {
        if !enabled {
            return Self {
                plugins: Vec::new(),
                enabled,
                configured_dir: configured_dir.to_owned(),
                allow_lua_ui_changes,
                warnings: Mutex::new(VecDeque::new()),
            };
        }
        let mut plugins = Vec::new();
        let mut warnings = VecDeque::new();
        let path = Path::new(configured_dir);
        let Ok(entries) = fs::read_dir(path) else {
            warnings.push_back(PluginWarning {
                level: PluginWarningLevel::Warning,
                plugin: None,
                hook: None,
                message: format!("cannot read plugin directory {}", path.display()),
            });
            return Self {
                plugins,
                enabled,
                configured_dir: configured_dir.to_owned(),
                allow_lua_ui_changes,
                warnings: Mutex::new(warnings),
            };
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("lua") {
                continue;
            }
            let plugin_file = p.to_string_lossy().into_owned();
            let Ok(src) = fs::read_to_string(&p) else {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(plugin_file),
                    hook: None,
                    message: "cannot read plugin file".to_owned(),
                });
                continue;
            };
            let lua = Lua::new();
            let plugin_name = p.to_string_lossy().into_owned();
            let meta = parse_plugin_header(&src);
            let short_name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("plugin")
                .to_owned();
            if meta.author.is_none() {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(short_name.clone()),
                    hook: None,
                    message:
                        "missing plugin header: 'author' (top of file, e.g. '-- author: Name')"
                            .to_owned(),
                });
                continue;
            }
            if meta.version.is_none() {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(short_name.clone()),
                    hook: None,
                    message:
                        "missing plugin header: 'version' (top of file, e.g. '-- version: 1.0.0')"
                            .to_owned(),
                });
                continue;
            }
            if meta.name.is_none() {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(short_name.clone()),
                    hook: None,
                    message: "missing plugin header: 'name' (top of file, e.g. '-- name: ticker')"
                        .to_owned(),
                });
                continue;
            }
            if let Some(bad) = meta.requires_invalid.as_deref() {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(short_name.clone()),
                    hook: None,
                    message: format!(
                        "invalid plugin header entry in 'requires': '{bad}' (e.g. '-- requires: ticker >= 1.2.0, clock')"
                    ),
                });
                continue;
            }
            if meta.requires.is_none() {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(short_name.clone()),
                    hook: None,
                    message:
                        "missing plugin header: 'requires' (top of file, e.g. '-- requires: none')"
                            .to_owned(),
                });
                continue;
            }
            let chunk = lua.load(&src).set_name(plugin_name.as_str());
            let value = match with_exec_timeout(&lua, || chunk.eval::<Value>()) {
                Ok(value) => value,
                Err(err) => {
                    warnings.push_back(PluginWarning {
                        level: PluginWarningLevel::Error,
                        plugin: Some(plugin_name.clone()),
                        hook: None,
                        message: format!("load failed: {err}"),
                    });
                    continue;
                }
            };
            let plugin_table = match value {
                Value::Table(table) => table,
                _ => match lua.globals().get::<Table>("plugin") {
                    Ok(table) => table,
                    Err(err) => {
                        warnings.push_back(PluginWarning {
                            level: PluginWarningLevel::Error,
                            plugin: Some(plugin_name.clone()),
                            hook: None,
                            message: format!("missing plugin table: {err}"),
                        });
                        continue;
                    }
                },
            };
            if let Err(err) = lua
                .globals()
                .set("ALLOW_LUA_UI_CHANGES", allow_lua_ui_changes)
            {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Warning,
                    plugin: Some(plugin_name.clone()),
                    hook: None,
                    message: format!("cannot expose ALLOW_LUA_UI_CHANGES: {err}"),
                });
            }
            if let Err(err) = lua.globals().set("plugin", plugin_table) {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(plugin_name.clone()),
                    hook: None,
                    message: format!("cannot expose plugin table: {err}"),
                });
                continue;
            }
            plugins.push(LuaPlugin {
                name: meta.name.clone().unwrap_or(short_name),
                lua,
                meta,
            });
        }
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for plugin in &plugins {
            *counts.entry(plugin.name.as_str()).or_default() += 1;
        }
        let mut rejected: Vec<String> = Vec::new();
        for plugin in &plugins {
            if counts[plugin.name.as_str()] > 1 && !rejected.contains(&plugin.name) {
                warnings.push_back(PluginWarning {
                    level: PluginWarningLevel::Error,
                    plugin: Some(plugin.name.clone()),
                    hook: None,
                    message: format!("duplicate plugin name: '{}'", plugin.name),
                });
                rejected.push(plugin.name.clone());
            }
        }
        let mut loaded: std::collections::HashMap<&str, &str> = plugins
            .iter()
            .filter(|plugin| !rejected.contains(&plugin.name))
            .map(|plugin| {
                (
                    plugin.name.as_str(),
                    plugin.meta.version.as_deref().unwrap_or("0"),
                )
            })
            .collect();
        // fixpoint: rejecting a plugin can invalidate plugins that required it
        let mut changed = true;
        while changed {
            changed = false;
            for plugin in &plugins {
                if rejected.contains(&plugin.name) {
                    continue;
                }
                if let Some(deps) = plugin.meta.requires.as_ref() {
                    for dep in deps {
                        let bad = match loaded.get(dep.name.as_str()) {
                            None => {
                                warnings.push_back(PluginWarning {
                                    level: PluginWarningLevel::Error,
                                    plugin: Some(plugin.name.clone()),
                                    hook: None,
                                    message: format!("requires unknown plugin: '{}'", dep.name),
                                });
                                true
                            }
                            Some(loaded_version) => {
                                if let Some(req) = dep.req.as_ref()
                                    && !satisfies(req.op, loaded_version, &req.version)
                                {
                                    warnings.push_back(PluginWarning {
                                        level: PluginWarningLevel::Error,
                                        plugin: Some(plugin.name.clone()),
                                        hook: None,
                                        message: format!(
                                            "requires {} {} {} but loaded {}",
                                            dep.name,
                                            req.op.label(),
                                            req.version,
                                            loaded_version
                                        ),
                                    });
                                    true
                                } else {
                                    false
                                }
                            }
                        };
                        if bad {
                            rejected.push(plugin.name.clone());
                            loaded.remove(plugin.name.as_str());
                            changed = true;
                            break;
                        }
                    }
                }
            }
        }
        if !rejected.is_empty() {
            plugins.retain(|plugin| !rejected.contains(&plugin.name));
        }
        log::debug!(
            "plugin load: {} loaded, {} warnings from {configured_dir}",
            plugins.len(),
            warnings.len()
        );
        Self {
            plugins,
            enabled,
            configured_dir: configured_dir.to_owned(),
            allow_lua_ui_changes,
            warnings: Mutex::new(warnings),
        }
    }
    pub fn swap_from(&mut self, next: Self) {
        if let Ok(mut warnings) = self.warnings.lock() {
            warnings.push_back(PluginWarning {
                level: PluginWarningLevel::Warning,
                plugin: None,
                hook: None,
                message: "plugins hot-reloaded".to_owned(),
            });
            warnings.extend(next.drain_warnings());
        }
        self.plugins = next.plugins;
        self.enabled = next.enabled;
        self.configured_dir = next.configured_dir;
        self.allow_lua_ui_changes = next.allow_lua_ui_changes;
    }
    #[allow(dead_code)]
    pub fn plugin_count(&self) -> usize {
        self.plugins.len()
    }
    #[cfg(test)]
    pub fn plugin_metas(&self) -> Vec<(String, LuaPluginMeta)> {
        self.plugins
            .iter()
            .map(|plugin| (plugin.name.clone(), plugin.meta.clone()))
            .collect()
    }
    pub fn drain_warnings(&self) -> Vec<PluginWarning> {
        let Ok(mut warnings) = self.warnings.lock() else {
            return Vec::new();
        };
        warnings.drain(..).collect()
    }
    fn warn(
        &self,
        level: PluginWarningLevel,
        plugin: Option<&LuaPlugin>,
        hook: Option<&str>,
        message: impl Into<String>,
    ) {
        if let Ok(mut warnings) = self.warnings.lock() {
            if warnings.len() >= 100 {
                warnings.pop_front();
            }
            warnings.push_back(PluginWarning {
                level,
                plugin: plugin.map(|plugin| plugin.name.clone()),
                hook: hook.map(str::to_owned),
                message: message.into(),
            });
        }
    }
    pub fn transform_search_query(&self, query: String) -> String {
        self.run_fold(query, "on_search_query")
    }
    pub fn transform_search_results(&self, songs: Vec<Song>) -> Vec<Song> {
        self.run_fold(songs, "on_search_results")
    }
    pub fn transform_song_start(&self, song: Song) -> Song {
        self.run_fold(song, "on_song_start")
    }
    pub fn dispatch_key(&self, key: &str, state: &PluginUiState) -> PluginDispatch {
        let mut merged = PluginDispatch::default();
        for plugin in &self.plugins {
            let hook = "on_key";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let (key_lua, state_lua) = match (plugin.lua.to_value(key), plugin.lua.to_value(state))
            {
                (Ok(key_lua), Ok(state_lua)) => (key_lua, state_lua),
                (Err(err), _) | (_, Err(err)) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output =
                match with_exec_timeout(&plugin.lua, || func.call::<Value>((key_lua, state_lua))) {
                    Ok(value) => value,
                    Err(err) => {
                        self.warn(
                            PluginWarningLevel::Error,
                            Some(plugin),
                            Some(hook),
                            format!("hook call failed: {err}"),
                        );
                        continue;
                    }
                };
            self.merge_dispatch(&mut merged, plugin, hook, output);
        }
        merged
    }
    pub fn dispatch_event(&self, event: &PluginEvent, state: &PluginUiState) -> PluginDispatch {
        let mut merged = PluginDispatch::default();
        for plugin in &self.plugins {
            let hook = "on_event";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let (event_lua, state_lua) =
                match (plugin.lua.to_value(event), plugin.lua.to_value(state)) {
                    (Ok(event_lua), Ok(state_lua)) => (event_lua, state_lua),
                    (Err(err), _) | (_, Err(err)) => {
                        self.warn(
                            PluginWarningLevel::Error,
                            Some(plugin),
                            Some(hook),
                            format!("state serialization failed: {err}"),
                        );
                        continue;
                    }
                };
            let output =
                match with_exec_timeout(&plugin.lua, || func.call::<Value>((event_lua, state_lua)))
                {
                    Ok(value) => value,
                    Err(err) => {
                        self.warn(
                            PluginWarningLevel::Error,
                            Some(plugin),
                            Some(hook),
                            format!("hook call failed: {err}"),
                        );
                        continue;
                    }
                };
            self.merge_dispatch(&mut merged, plugin, hook, output);
        }
        merged
    }
    pub fn collect_tabs(&self, state: &PluginUiState) -> Vec<PluginTab> {
        let mut tabs: Vec<PluginTab> = Vec::new();
        for plugin in &self.plugins {
            let hook = "on_tabs";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let state_lua = match plugin.lua.to_value(state) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(state_lua)) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match plugin.lua.from_value::<Vec<PluginTab>>(output) {
                Ok(plugin_tabs) => {
                    for tab in plugin_tabs {
                        if !tabs.iter().any(|existing| existing.id == tab.id) {
                            tabs.push(tab);
                        }
                    }
                }
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("invalid return shape: {err}"),
                    );
                }
            }
        }
        tabs.truncate(64);
        tabs
    }
    pub fn collect_ui_config(&self, state: &PluginUiState) -> PluginUiConfig {
        if !self.allow_lua_ui_changes {
            return PluginUiConfig::default();
        }
        let mut config = PluginUiConfig::default();
        for plugin in &self.plugins {
            let hook = "on_ui_config";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let state_lua = match plugin.lua.to_value(state) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(state_lua)) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match plugin.lua.from_value::<PluginUiConfig>(output) {
                Ok(next) => merge_ui_config(&mut config, next),
                Err(err) => self.warn(
                    PluginWarningLevel::Error,
                    Some(plugin),
                    Some(hook),
                    format!("invalid return shape: {err}"),
                ),
            }
        }
        config
    }
    pub fn collect_ui_sections(&self, state: &PluginUiState) -> PluginUiSections {
        if !self.allow_lua_ui_changes {
            return PluginUiSections::default();
        }
        let mut sections = PluginUiSections::default();
        for plugin in &self.plugins {
            let hook = "on_ui_sections";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let state_lua = match plugin.lua.to_value(state) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(state_lua)) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match plugin.lua.from_value::<PluginUiSections>(output) {
                Ok(plugin_sections) => sections.extend(plugin_sections),
                Err(err) => self.warn(
                    PluginWarningLevel::Error,
                    Some(plugin),
                    Some(hook),
                    format!("invalid return shape: {err}"),
                ),
            }
        }
        let overflow: Vec<String> = sections.keys().skip(64).cloned().collect();
        for key in overflow {
            sections.remove(&key);
        }
        for items in sections.values_mut() {
            items.truncate(64);
        }
        sections
    }
    pub fn collect_ui_inject(&self, state: &PluginUiState) -> PluginUiInject {
        if !self.allow_lua_ui_changes {
            return PluginUiInject::default();
        }
        let mut inject = PluginUiInject::default();
        for plugin in &self.plugins {
            let hook = "on_ui_inject";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let state_lua = match plugin.lua.to_value(state) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(state_lua)) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match plugin.lua.from_value::<PluginUiInject>(output) {
                Ok(plugin_inject) => {
                    inject.results_top.extend(plugin_inject.results_top);
                    inject.results_bottom.extend(plugin_inject.results_bottom);
                    inject.queue_top.extend(plugin_inject.queue_top);
                    inject.queue_bottom.extend(plugin_inject.queue_bottom);
                    inject.statusbar_extra.extend(plugin_inject.statusbar_extra);
                    inject.player_top.extend(plugin_inject.player_top);
                    inject.player_bottom.extend(plugin_inject.player_bottom);
                    inject.header_top.extend(plugin_inject.header_top);
                    inject.footer_bottom.extend(plugin_inject.footer_bottom);
                }
                Err(err) => self.warn(
                    PluginWarningLevel::Error,
                    Some(plugin),
                    Some(hook),
                    format!("invalid return shape: {err}"),
                ),
            }
        }
        inject.results_top.truncate(64);
        inject.results_bottom.truncate(64);
        inject.queue_top.truncate(64);
        inject.queue_bottom.truncate(64);
        inject.statusbar_extra.truncate(64);
        inject.player_top.truncate(64);
        inject.player_bottom.truncate(64);
        inject.header_top.truncate(64);
        inject.footer_bottom.truncate(64);
        inject
    }
    pub fn collect_ui_update(&self, state: &PluginUiState) -> PluginLayoutConfig {
        if !self.allow_lua_ui_changes {
            return PluginLayoutConfig::default();
        }
        let mut layout = PluginLayoutConfig::default();
        for plugin in &self.plugins {
            let hook = "on_ui_update";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let state_lua = match plugin.lua.to_value(state) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(state_lua)) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match self.layout_config_from_value(plugin, hook, output) {
                Some(config) => merge_layout_config(&mut layout, config),
                None => continue,
            }
        }
        layout
    }
    fn layout_config_from_value(
        &self,
        plugin: &LuaPlugin,
        hook: &str,
        output: Value,
    ) -> Option<PluginLayoutConfig> {
        let prefer_ui_config = match &output {
            Value::Table(table) => {
                lua_table_has_key(table, "layout") || lua_table_has_key(table, "tabs")
            }
            _ => true,
        };
        let ui_result = plugin.lua.from_value::<PluginUiConfig>(output.clone());
        let layout_result = plugin.lua.from_value::<PluginLayoutConfig>(output);
        if prefer_ui_config {
            match ui_result {
                Ok(config) => Some(config.layout),
                Err(ui_err) => match layout_result {
                    Ok(config) => Some(config),
                    Err(layout_err) => {
                        self.warn_invalid_layout_shape(plugin, hook, ui_err, layout_err);
                        None
                    }
                },
            }
        } else {
            match layout_result {
                Ok(config) => Some(config),
                Err(layout_err) => match ui_result {
                    Ok(config) => Some(config.layout),
                    Err(ui_err) => {
                        self.warn_invalid_layout_shape(plugin, hook, ui_err, layout_err);
                        None
                    }
                },
            }
        }
    }
    fn warn_invalid_layout_shape(
        &self,
        plugin: &LuaPlugin,
        hook: &str,
        ui_err: mlua::Error,
        layout_err: mlua::Error,
    ) {
        self.warn(
            PluginWarningLevel::Error,
            Some(plugin),
            Some(hook),
            format!(
                "invalid return shape: expected PluginUiConfig ({ui_err}) or PluginLayoutConfig ({layout_err})"
            ),
        );
    }
    pub fn collect_ui_panels(&self, state: &PluginUiState) -> Vec<PluginPanel> {
        let mut panels = Vec::new();
        for plugin in &self.plugins {
            let hook = "on_ui_panels";
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let state_lua = match plugin.lua.to_value(state) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(state_lua)) {
                Ok(value) => value,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match plugin.lua.from_value::<Vec<PluginPanel>>(output) {
                Ok(mut plugin_panels) => {
                    for panel in &mut plugin_panels {
                        if panel.items.is_empty() && !panel.lines.is_empty() {
                            panel.items = panel
                                .lines
                                .iter()
                                .cloned()
                                .map(|text| PluginPanelItem::Text { text })
                                .collect();
                        }
                    }
                    panels.append(&mut plugin_panels);
                }
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("invalid return shape: {err}"),
                    );
                }
            }
        }
        panels.truncate(64);
        panels
    }
    fn merge_dispatch(
        &self,
        merged: &mut PluginDispatch,
        plugin: &LuaPlugin,
        hook: &str,
        output: Value,
    ) {
        if output.is_nil() {
            return;
        }
        let dispatch = match plugin.lua.from_value::<PluginDispatch>(output) {
            Ok(dispatch) => dispatch,
            Err(err) => {
                self.warn(
                    PluginWarningLevel::Error,
                    Some(plugin),
                    Some(hook),
                    format!("invalid dispatch return: {err}"),
                );
                return;
            }
        };
        merged.consume |= dispatch.consume;
        merged.flash = merged.flash.take().or(dispatch.flash);
        merged.flash_seconds = merged.flash_seconds.or(dispatch.flash_seconds);
        merged.core_actions.extend(dispatch.core_actions);
        merged.ui.set_tab = merged.ui.set_tab.take().or(dispatch.ui.set_tab);
        merged.ui.set_search_query = merged
            .ui
            .set_search_query
            .take()
            .or(dispatch.ui.set_search_query);
        merged.ui.set_album_search_query = merged
            .ui
            .set_album_search_query
            .take()
            .or(dispatch.ui.set_album_search_query);
        merged.ui.set_focus = merged.ui.set_focus.take().or(dispatch.ui.set_focus);
        merged.ui.set_search_mode = merged.ui.set_search_mode.or(dispatch.ui.set_search_mode);
        merged.ui.set_selected_result = merged
            .ui
            .set_selected_result
            .or(dispatch.ui.set_selected_result);
        merged.ui.set_selected_album_result = merged
            .ui
            .set_selected_album_result
            .or(dispatch.ui.set_selected_album_result);
        merged.ui.set_selected_queue = merged
            .ui
            .set_selected_queue
            .or(dispatch.ui.set_selected_queue);
        merged.ui.set_volume = merged.ui.set_volume.or(dispatch.ui.set_volume);
        merged.ui.set_muted = merged.ui.set_muted.or(dispatch.ui.set_muted);
        merged.ui.set_repeat_mode = merged
            .ui
            .set_repeat_mode
            .take()
            .or(dispatch.ui.set_repeat_mode);
        merged.ui.set_speed = merged.ui.set_speed.or(dispatch.ui.set_speed);
        merged.ui.set_position = merged.ui.set_position.or(dispatch.ui.set_position);
        merged.ui.clear_queue = merged.ui.clear_queue.or(dispatch.ui.clear_queue);
        merged.ui.shuffle_queue = merged.ui.shuffle_queue.or(dispatch.ui.shuffle_queue);
        merged.ui.play_queue_index = merged.ui.play_queue_index.or(dispatch.ui.play_queue_index);
        merged.ui.remove_queue_index = merged
            .ui
            .remove_queue_index
            .or(dispatch.ui.remove_queue_index);
        if self.allow_lua_ui_changes {
            merge_ui_layout_patch(&mut merged.ui.layout, dispatch.ui.layout);
        }
    }
    fn read_hook(&self, plugin: &LuaPlugin, hook: &str) -> Option<Function> {
        let root = match plugin.lua.globals().get::<Table>("plugin") {
            Ok(root) => root,
            Err(err) => {
                self.warn(
                    PluginWarningLevel::Error,
                    Some(plugin),
                    Some(hook),
                    format!("plugin table unavailable: {err}"),
                );
                return None;
            }
        };
        match root.get::<Value>(hook) {
            Ok(Value::Function(func)) => Some(func),
            Ok(Value::Nil) => None,
            Ok(_) => {
                self.warn(
                    PluginWarningLevel::Warning,
                    Some(plugin),
                    Some(hook),
                    "hook is not a function",
                );
                None
            }
            Err(err) => {
                self.warn(
                    PluginWarningLevel::Error,
                    Some(plugin),
                    Some(hook),
                    format!("hook lookup failed: {err}"),
                );
                None
            }
        }
    }
    fn run_fold<T>(&self, mut value: T, hook: &str) -> T
    where
        T: Clone + serde::Serialize + serde::de::DeserializeOwned,
    {
        for plugin in &self.plugins {
            let Some(func) = self.read_hook(plugin, hook) else {
                continue;
            };
            let input = match plugin.lua.to_value(&value) {
                Ok(input) => input,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("state serialization failed: {err}"),
                    );
                    continue;
                }
            };
            let output = match with_exec_timeout(&plugin.lua, || func.call::<Value>(input)) {
                Ok(output) => output,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("hook call failed: {err}"),
                    );
                    continue;
                }
            };
            if output.is_nil() {
                continue;
            }
            match plugin.lua.from_value::<T>(output) {
                Ok(next) => value = next,
                Err(err) => {
                    self.warn(
                        PluginWarningLevel::Error,
                        Some(plugin),
                        Some(hook),
                        format!("invalid return shape: {err}"),
                    );
                }
            }
        }
        value
    }
}
fn lua_table_has_key(table: &Table, key: &str) -> bool {
    matches!(table.get::< Value > (key), Ok(value) if ! value.is_nil())
}
fn merge_ui_config(target: &mut PluginUiConfig, source: PluginUiConfig) {
    target.tabs.remove.extend(source.tabs.remove);
    if !source.tabs.order.is_empty() {
        target.tabs.order = source.tabs.order;
    }
    target.tabs.rename.extend(source.tabs.rename);
    target.tabs.custom.extend(source.tabs.custom);
    merge_layout_config(&mut target.layout, source.layout);
}
fn merge_layout_config(target: &mut PluginLayoutConfig, source: PluginLayoutConfig) {
    if source.queue_width_percent.is_some() {
        target.queue_width_percent = source.queue_width_percent;
    }
    if source.visualizer_height.is_some() {
        target.visualizer_height = source.visualizer_height;
    }
    if source.show_progress_bar.is_some() {
        target.show_progress_bar = source.show_progress_bar;
    }
    if source.show_volume_bar.is_some() {
        target.show_volume_bar = source.show_volume_bar;
    }
    if source.show_statusbar.is_some() {
        target.show_statusbar = source.show_statusbar;
    }
    if source.show_keybind_hints.is_some() {
        target.show_keybind_hints = source.show_keybind_hints;
    }
    if source.show_search_bar.is_some() {
        target.show_search_bar = source.show_search_bar;
    }
    if source.show_tabs.is_some() {
        target.show_tabs = source.show_tabs;
    }
    if source.show_now_playing.is_some() {
        target.show_now_playing = source.show_now_playing;
    }
    if source.show_borders.is_some() {
        target.show_borders = source.show_borders;
    }
    if source.tab_bar_position.is_some() {
        target.tab_bar_position = source.tab_bar_position;
    }
    if source.tabs_width.is_some() {
        target.tabs_width = source.tabs_width;
    }
    if source.queue_position.is_some() {
        target.queue_position = source.queue_position;
    }
    if source.tabs_title.is_some() {
        target.tabs_title = source.tabs_title;
    }
    if source.now_playing_title.is_some() {
        target.now_playing_title = source.now_playing_title;
    }
    if source.progress_title.is_some() {
        target.progress_title = source.progress_title;
    }
    if source.statusbar_title.is_some() {
        target.statusbar_title = source.statusbar_title;
    }
    if source.visualizer_style.is_some() {
        target.visualizer_style = source.visualizer_style;
    }
    target.hide.extend(source.hide);
    target.custom_sections.extend(source.custom_sections);
    target.hide_sections.extend(source.hide_sections);
    target.show_sections.extend(source.show_sections);
}
fn merge_ui_layout_patch(target: &mut PluginUiLayoutPatch, source: PluginUiLayoutPatch) {
    if source.queue_width_percent.is_some() {
        target.queue_width_percent = source.queue_width_percent;
    }
    if source.visualizer_height.is_some() {
        target.visualizer_height = source.visualizer_height;
    }
    if source.tab_bar_position.is_some() {
        target.tab_bar_position = source.tab_bar_position;
    }
    if source.tabs_width.is_some() {
        target.tabs_width = source.tabs_width;
    }
    if source.queue_position.is_some() {
        target.queue_position = source.queue_position;
    }
    if source.show_search_bar.is_some() {
        target.show_search_bar = source.show_search_bar;
    }
    if source.show_tabs.is_some() {
        target.show_tabs = source.show_tabs;
    }
    if source.show_now_playing.is_some() {
        target.show_now_playing = source.show_now_playing;
    }
    if source.show_borders.is_some() {
        target.show_borders = source.show_borders;
    }
    if source.visualizer_style.is_some() {
        target.visualizer_style = source.visualizer_style;
    }
    target.hide_sections.extend(source.hide_sections);
    target.show_sections.extend(source.show_sections);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn test_header(name: &str) -> String {
        format!("-- author: tests\n-- version: 1.0.0\n-- name: {name}\n-- requires: none\n")
    }
    #[test]
    fn collects_ui_panels_from_lua_hook() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin_path = dir.path().join("panel.lua");
        fs::write(
            &plugin_path,
            test_header("panel")
                + r#"
plugin = {}
function plugin.on_ui_panels(state)
  return {
    {
      title = "Stats",
      items = {
        { type = "text", text = "tab:" .. state.active_tab },
        { type = "option", key = "source", value = "youtube" },
        { type = "stat", label = "vol", value = tostring(state.volume) }
      }
    }
  }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let state = PluginUiState::from_runtime(Tab::Discover);
        let panels = manager.collect_ui_panels(&state);
        assert_eq!(panels.len(), 1);
        assert_eq!(panels[0].title, "Stats");
        assert!(matches!(panels[0].items[0], PluginPanelItem::Text { .. }));
        assert!(matches!(panels[0].items[1], PluginPanelItem::Option { .. }));
        assert!(matches!(panels[0].items[2], PluginPanelItem::Stat { .. }));
    }
    #[test]
    fn ignores_new_ui_hooks_when_flag_is_false() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin_path = dir.path().join("ui.lua");
        fs::write(
            &plugin_path,
            test_header("ui")
                + r#"
plugin = {}
function plugin.on_ui_config(state)
  return { layout = { queue_width_percent = 25 } }
end
function plugin.on_ui_sections(state)
  return { hello = { { type = "header", text = "Hello" } } }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let state = PluginUiState::from_runtime(Tab::Discover);
        assert!(
            manager
                .collect_ui_config(&state)
                .layout
                .queue_width_percent
                .is_none()
        );
        assert!(manager.collect_ui_sections(&state).is_empty());
    }
    #[test]
    fn key_dispatch_deserializes_ui_layout_patch() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("layout_key.lua"),
            test_header("layout_key")
                + r#"
plugin = {}
function plugin.on_key(key, state)
  if key == "char:Z" then
    return {
      consume = true,
      flash = "layout patch",
      ui = {
        layout = {
          queue_width_percent = 65,
          queue_position = "left",
          visualizer_height = 4,
          tab_bar_position = "top"
        }
      }
    }
  end
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let state = PluginUiState::from_runtime(Tab::Discover);
        let dispatch = manager.dispatch_key("char:Z", &state);
        assert!(dispatch.consume);
        assert_eq!(dispatch.flash.as_deref(), Some("layout patch"));
        assert_eq!(dispatch.ui.layout.queue_width_percent, Some(65));
        assert_eq!(dispatch.ui.layout.queue_position.as_deref(), Some("left"));
        assert_eq!(dispatch.ui.layout.visualizer_height, Some(4));
        assert_eq!(dispatch.ui.layout.tab_bar_position.as_deref(), Some("top"));
    }
    #[test]
    fn ui_update_accepts_layout_and_full_config_shapes() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("layout.lua"),
            test_header("layout")
                + r#"
plugin = {}
function plugin.on_ui_update(state)
  if state.active_tab == "discover" then
    return { queue_width_percent = 33 }
  end
  return { layout = { visualizer_height = 7 } }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let mut state = PluginUiState::from_runtime(Tab::Discover);
        let layout = manager.collect_ui_update(&state);
        assert_eq!(layout.queue_width_percent, Some(33));
        state.active_tab = "library".to_owned();
        let layout = manager.collect_ui_update(&state);
        assert_eq!(layout.visualizer_height, Some(7));
    }
    #[test]
    fn collects_new_ui_hooks_when_flag_is_true() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin_path = dir.path().join("ui.lua");
        fs::write(
            &plugin_path,
            test_header("ui")
                + r#"
plugin = {}
function plugin.on_ui_config(state)
  return {
    tabs = { custom = { { id = "dash", title = "Dash", icon = "D", position = 2 } } },
    layout = {
      queue_width_percent = 25,
      tab_bar_position = "right",
      tabs_width = 24,
      queue_position = "left",
      custom_sections = { { id = "hello", position = "below_player", height = 3, content = "lua" } }
    }
  }
end
function plugin.on_ui_sections(state)
  return { hello = { { type = "header", text = "Hello" }, { type = "progress", percent = 50 } } }
end
function plugin.on_ui_inject(state)
  return { statusbar_extra = { { type = "keybind", key = "x", action = "action" } } }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let state = PluginUiState::from_runtime(Tab::Discover);
        let config = manager.collect_ui_config(&state);
        assert_eq!(config.layout.queue_width_percent, Some(25));
        assert_eq!(config.layout.tab_bar_position.as_deref(), Some("right"));
        assert_eq!(config.layout.tabs_width, Some(24));
        assert_eq!(config.layout.queue_position.as_deref(), Some("left"));
        assert_eq!(config.tabs.custom[0].id, "dash");
        let sections = manager.collect_ui_sections(&state);
        assert_eq!(sections["hello"].len(), 2);
        assert_eq!(manager.collect_ui_inject(&state).statusbar_extra.len(), 1);
    }
    #[test]
    fn records_lua_load_and_hook_warnings() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("broken.lua"),
            test_header("broken") + "plugin = { }\nfunction nope",
        )
        .expect("write plugin");
        fs::write(
            dir.path().join("bad_hook.lua"),
            test_header("bad_hook")
                + r#"
plugin = {}
function plugin.on_ui_config(state)
  error("bad config")
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let initial = manager.drain_warnings();
        assert!(
            initial
                .iter()
                .any(|warning| warning.message.contains("load failed"))
        );
        let state = PluginUiState::from_runtime(Tab::Discover);
        let _ = manager.collect_ui_config(&state);
        let hook_warnings = manager.drain_warnings();
        assert!(hook_warnings.iter().any(|warning| {
            warning.hook.as_deref() == Some("on_ui_config")
                && warning.message.contains("hook call failed")
        }));
    }
    #[test]
    fn collects_legacy_lines_as_text_items() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plugin_path = dir.path().join("panel.lua");
        fs::write(
            &plugin_path,
            test_header("panel")
                + r#"
plugin = {}
function plugin.on_ui_panels(state)
  return {
    { title = "Legacy", lines = {"a", "b"} }
  }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let state = PluginUiState::from_runtime(Tab::Discover);
        let panels = manager.collect_ui_panels(&state);
        assert_eq!(panels[0].items.len(), 2);
        assert!(matches!(panels[0].items[0], PluginPanelItem::Text { .. }));
    }
    #[test]
    fn reload_swap_moves_plugins_and_records_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("panel.lua"),
            test_header("panel") + "plugin = {}\nreturn plugin\n",
        )
        .expect("write plugin");
        let next = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(next.plugin_count(), 1);
        let other = tempfile::tempdir().expect("tempdir");
        let mut target = PluginManager::load(true, other.path().to_str().expect("utf8"), false);
        assert_eq!(target.plugin_count(), 0);
        target.swap_from(next);
        assert_eq!(target.plugin_count(), 1);
        assert!(
            target
                .drain_warnings()
                .iter()
                .any(|warning| warning.message.contains("hot-reloaded"))
        );
    }
    #[test]
    fn key_dispatch_deserializes_player_actions() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("player.lua"),
            test_header("player") + r#"
plugin = {}
function plugin.on_key(key, state)
  if key == "char:P" then
    return {
      consume = true,
      core_actions = {
        { type = "pause" },
        { type = "seek_to", position = 42.5 },
        { type = "set_speed", speed = 1.5 },
        { type = "set_repeat", mode = "one" },
        { type = "enqueue", song = { id = "x", title = "X", webpage_url = "https://example.com/x" } },
        { type = "play_queue_index", index = 0 },
      },
      ui = {
        set_volume = 33,
        set_muted = true,
        set_repeat_mode = "all",
        set_speed = 1.25,
        set_position = 10.0,
        clear_queue = false,
        shuffle_queue = true,
        play_queue_index = 1,
      },
    }
  end
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let state = PluginUiState::from_runtime(Tab::Discover);
        let dispatch = manager.dispatch_key("char:P", &state);
        assert!(dispatch.consume);
        assert_eq!(dispatch.core_actions.len(), 6);
        assert!(matches!(dispatch.core_actions[0], PluginCoreAction::Pause));
        assert!(matches!(
            dispatch.core_actions[1],
            PluginCoreAction::SeekTo { .. }
        ));
        assert_eq!(dispatch.ui.set_volume, Some(33));
        assert_eq!(dispatch.ui.set_muted, Some(true));
        assert_eq!(dispatch.ui.set_repeat_mode.as_deref(), Some("all"));
        assert_eq!(dispatch.ui.set_speed, Some(1.25));
        assert_eq!(dispatch.ui.set_position, Some(10.0));
        assert_eq!(dispatch.ui.shuffle_queue, Some(true));
        assert_eq!(dispatch.ui.play_queue_index, Some(1));
    }
    #[test]
    fn ui_state_exposes_player_position() {
        let state = PluginUiState::from_runtime(Tab::Discover);
        assert_eq!(state.speed, 1.0);
        assert_eq!(state.focus, "results");
        assert!(!state.search_mode);
    }
    #[test]
    fn ui_customization_deserializes_new_items_and_layout() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("ui_custom.lua"),
            test_header("ui_custom")
                + r#"
plugin = {}
function plugin.on_ui_config(state)
  return {
    layout = {
      show_search_bar = false,
      show_tabs = false,
      show_now_playing = true,
      show_borders = false,
      tabs_title = "MUSIC",
      now_playing_title = "NP",
      progress_title = "PROG",
      statusbar_title = "STAT",
      visualizer_style = "wave",
      hide = { "search_bar", "borders" },
      custom_sections = {
        { id = "topbar", position = "top", height = 2, title = "Top", border = "info" },
        { id = "bottombar", position = "bottom", height = 1, no_border = true },
      },
    },
  }
end
function plugin.on_ui_panels(state)
  return {
    {
      title = "Custom",
      target = "header",
      subtitle = "sub",
      position = "top_left",
      width = 30,
      height = 5,
      border = "warn",
      items = {
        { type = "warn", text = "careful" },
        { type = "error", text = "boom" },
        { type = "success", text = "ok" },
        { type = "muted", text = "quiet" },
        { type = "styled", text = "fancy", fg = "accent2", bg = "dim", bold = true },
      },
    },
    { title = "Foot", target = "footer", items = { { type = "text", text = "end" } } },
  }
end
function plugin.on_ui_inject(state)
  return {
    player_top = { { type = "styled", text = "hi", fg = "ok" } },
    player_bottom = { { type = "muted", text = "bye" } },
    header_top = { { type = "text", text = "header" } },
    footer_bottom = { { type = "text", text = "footer" } },
  }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let state = PluginUiState::from_runtime(Tab::Discover);
        let config = manager.collect_ui_config(&state);
        assert_eq!(config.layout.show_search_bar, Some(false));
        assert_eq!(config.layout.show_tabs, Some(false));
        assert_eq!(config.layout.show_borders, Some(false));
        assert_eq!(config.layout.tabs_title.as_deref(), Some("MUSIC"));
        assert_eq!(config.layout.visualizer_style.as_deref(), Some("wave"));
        assert_eq!(config.layout.custom_sections.len(), 2);
        assert_eq!(config.layout.custom_sections[0].position, "top");
        assert_eq!(
            config.layout.custom_sections[0].title.as_deref(),
            Some("Top")
        );
        let panels = manager.collect_ui_panels(&state);
        assert_eq!(panels.len(), 2);
        assert!(matches!(panels[0].target, Some(PluginPanelTarget::Header)));
        assert_eq!(panels[0].subtitle.as_deref(), Some("sub"));
        assert_eq!(panels[0].width, Some(30));
        assert!(matches!(panels[0].items[0], PluginPanelItem::Warn { .. }));
        assert!(matches!(panels[0].items[4], PluginPanelItem::Styled { .. }));
        let inject = manager.collect_ui_inject(&state);
        assert_eq!(inject.player_top.len(), 1);
        assert_eq!(inject.footer_bottom.len(), 1);
    }
    #[test]
    fn player_core_actions_deserialize_with_payloads() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("actions.lua"),
            test_header("actions") + r#"
plugin = {}
function plugin.on_key(key, state)
  return {
    core_actions = {
      { type = "seek_to", position = 12.5 },
      { type = "pause" },
      { type = "resume" },
      { type = "stop" },
      { type = "set_muted", muted = true },
      { type = "set_speed", speed = 1.75 },
      { type = "speed_up" },
      { type = "speed_down" },
      { type = "speed_reset" },
      { type = "cycle_repeat" },
      { type = "set_repeat", mode = "One" },
      { type = "shuffle_queue" },
      { type = "clear_queue" },
      { type = "remove_queue", index = 2 },
      { type = "play_queue_index", index = 0 },
      { type = "enqueue", song = { id = "a", title = "A", webpage_url = "https://example.com/a" } },
      { type = "enqueue_next", song = { id = "b", title = "B", webpage_url = "https://example.com/b" } },
    },
  }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let dispatch = manager.dispatch_key("char:x", &PluginUiState::from_runtime(Tab::Discover));
        assert_eq!(dispatch.core_actions.len(), 17);
        assert!(matches!(
            dispatch.core_actions[0],
            PluginCoreAction::SeekTo { .. }
        ));
        if let PluginCoreAction::SeekTo { position } = dispatch.core_actions[0] {
            assert!((position - 12.5).abs() < f64::EPSILON);
        }
        assert!(matches!(dispatch.core_actions[1], PluginCoreAction::Pause));
        assert!(matches!(dispatch.core_actions[2], PluginCoreAction::Resume));
        assert!(matches!(dispatch.core_actions[3], PluginCoreAction::Stop));
        assert!(matches!(
            dispatch.core_actions[4],
            PluginCoreAction::SetMuted { muted: true }
        ));
        if let PluginCoreAction::SetSpeed { speed } = dispatch.core_actions[5] {
            assert!((speed - 1.75).abs() < f32::EPSILON);
        } else {
            panic!("expected SetSpeed");
        }
        assert!(matches!(
            dispatch.core_actions[6],
            PluginCoreAction::SpeedUp
        ));
        assert!(matches!(
            dispatch.core_actions[7],
            PluginCoreAction::SpeedDown
        ));
        assert!(matches!(
            dispatch.core_actions[8],
            PluginCoreAction::SpeedReset
        ));
        assert!(matches!(
            dispatch.core_actions[9],
            PluginCoreAction::CycleRepeat
        ));
        if let PluginCoreAction::SetRepeat { mode } = &dispatch.core_actions[10] {
            assert_eq!(mode, "One");
        } else {
            panic!("expected SetRepeat");
        }
        assert!(matches!(
            dispatch.core_actions[11],
            PluginCoreAction::ShuffleQueue
        ));
        assert!(matches!(
            dispatch.core_actions[12],
            PluginCoreAction::ClearQueue
        ));
        assert!(matches!(
            dispatch.core_actions[13],
            PluginCoreAction::RemoveQueue { index: 2 }
        ));
        assert!(matches!(
            dispatch.core_actions[14],
            PluginCoreAction::PlayQueueIndex { index: 0 }
        ));
        if let PluginCoreAction::Enqueue { song } = &dispatch.core_actions[15] {
            assert_eq!(song.id, "a");
        } else {
            panic!("expected Enqueue");
        }
        if let PluginCoreAction::EnqueueNext { song } = &dispatch.core_actions[16] {
            assert_eq!(song.id, "b");
        } else {
            panic!("expected EnqueueNext");
        }
    }
    #[test]
    fn invalid_core_action_shape_is_rejected_without_panic() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("bad.lua"),
            test_header("bad")
                + r#"
plugin = {}
function plugin.on_key(key, state)
  return { core_actions = { { type = "seek_to" } } }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let dispatch = manager.dispatch_key("char:x", &PluginUiState::from_runtime(Tab::Discover));
        assert!(dispatch.core_actions.is_empty());
        assert!(
            manager
                .drain_warnings()
                .iter()
                .any(|w| w.message.contains("invalid dispatch return"))
        );
    }
    #[test]
    fn layout_patch_new_flags_deserialize_and_merge() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("patch.lua"),
            test_header("patch")
                + r#"
plugin = {}
function plugin.on_key(key, state)
  return { ui = { layout = { show_tabs = false, visualizer_style = "wave" } } }
end
return plugin
"#,
        )
        .expect("write patch");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let dispatch = manager.dispatch_key("char:x", &PluginUiState::from_runtime(Tab::Discover));
        assert_eq!(dispatch.ui.layout.show_tabs, Some(false));
        assert_eq!(dispatch.ui.layout.visualizer_style.as_deref(), Some("wave"));
        let mut target = PluginUiLayoutPatch {
            show_tabs: Some(false),
            visualizer_style: Some("bars".to_owned()),
            ..Default::default()
        };
        merge_ui_layout_patch(
            &mut target,
            PluginUiLayoutPatch {
                show_tabs: Some(true),
                visualizer_style: Some("wave".to_owned()),
                ..Default::default()
            },
        );
        assert_eq!(target.show_tabs, Some(true));
        assert_eq!(target.visualizer_style.as_deref(), Some("wave"));
    }
    #[test]
    fn inject_new_lists_concatenate_across_plugins() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("a.lua"),
            test_header("a")
                + r#"
plugin = {}
function plugin.on_ui_inject(state)
  return {
    player_top = { { type = "text", text = "a-top" } },
    header_top = { { type = "text", text = "a-header" } },
  }
end
return plugin
"#,
        )
        .expect("write a");
        fs::write(
            dir.path().join("b.lua"),
            test_header("b")
                + r#"
plugin = {}
function plugin.on_ui_inject(state)
  return {
    player_top = { { type = "text", text = "b-top" } },
    player_bottom = { { type = "text", text = "b-bottom" } },
    header_top = { { type = "text", text = "b-header" } },
    footer_bottom = { { type = "text", text = "b-footer" } },
  }
end
return plugin
"#,
        )
        .expect("write b");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), true);
        let inject = manager.collect_ui_inject(&PluginUiState::from_runtime(Tab::Discover));
        assert_eq!(inject.player_top.len(), 2);
        assert_eq!(inject.player_bottom.len(), 1);
        assert_eq!(inject.header_top.len(), 2);
        assert_eq!(inject.footer_bottom.len(), 1);
    }
    #[test]
    fn panel_targets_and_styled_defaults_deserialize() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("panels.lua"),
            test_header("panels")
                + r#"
plugin = {}
function plugin.on_ui_panels(state)
  return {
    { title = "H", target = "header", items = {} },
    { title = "F", target = "footer", items = {} },
    { title = "Legacy", items = { { type = "styled", text = "x" } } },
  }
end
return plugin
"#,
        )
        .expect("write plugin");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        let panels = manager.collect_ui_panels(&PluginUiState::from_runtime(Tab::Discover));
        assert_eq!(panels.len(), 3);
        assert!(matches!(panels[0].target, Some(PluginPanelTarget::Header)));
        assert!(matches!(panels[1].target, Some(PluginPanelTarget::Footer)));
        assert!(panels[2].target.is_none());
        if let PluginPanelItem::Styled { fg, bg, bold, .. } = &panels[2].items[0] {
            assert!(fg.is_none());
            assert!(bg.is_none());
            assert!(bold.is_none());
        } else {
            panic!("expected Styled with defaults");
        }
    }
    #[test]
    fn ui_state_from_app_reflects_player_and_theme() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = crate::storage::Storage::open_at(dir.path().join("pug.db")).unwrap();
        let mut app = crate::model::App::new(storage);
        app.current_song = Some(crate::model::Song {
            id: "s1".to_owned(),
            title: "Song".to_owned(),
            webpage_url: "https://example.com/s1".to_owned(),
            uploader: None,
            duration: Some(99.0),
            origin: None,
        });
        app.playback_pos = 11.0;
        app.playback_duration = 99.0;
        app.playback_speed = 1.5;
        app.focus = crate::model::Focus::Queue;
        app.search_mode = true;
        app.minimal = true;
        app.visualizer_style = "wave".to_owned();
        app.ui_layout.show_tabs = false;
        let state = PluginUiState::from_app(&app);
        assert_eq!(state.current_song.as_ref().unwrap().id, "s1");
        assert!((state.position - 11.0).abs() < f64::EPSILON);
        assert!((state.duration - 99.0).abs() < f64::EPSILON);
        assert!((state.speed - 1.5).abs() < f32::EPSILON);
        assert_eq!(state.focus, "queue");
        assert!(state.search_mode);
        assert!(state.minimal);
        assert_eq!(state.visualizer_style, "wave");
        assert_eq!(state.theme, "dark");
        assert!(!state.current_layout.show_tabs);
    }
    #[test]
    fn plugin_header_parses_author_version_and_deps() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("main.lua"),
            "-- author: Jane\n-- version: 2.3.4\n-- name: main\n-- requires: helper, other\nplugin = {}\nreturn plugin\n",
        )
        .expect("write main");
        for name in ["helper", "other"] {
            fs::write(
                dir.path().join(format!("{name}.lua")),
                test_header(name) + "plugin = {}\nreturn plugin\n",
            )
            .expect("write dep");
        }
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 3);
        assert!(
            manager.drain_warnings().is_empty(),
            "valid headers and satisfied deps warn nothing"
        );
        let metas = manager.plugin_metas();
        let (_, main) = metas.iter().find(|(name, _)| name == "main").unwrap();
        assert_eq!(main.author.as_deref(), Some("Jane"));
        assert_eq!(main.version.as_deref(), Some("2.3.4"));
        let deps: Vec<&str> = main
            .requires
            .as_ref()
            .unwrap()
            .iter()
            .map(|dep| dep.name.as_str())
            .collect();
        assert_eq!(deps, vec!["helper", "other"]);
    }
    #[test]
    fn plugin_header_requires_none_means_standalone() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("solo.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: solo\n-- requires: NONE\nplugin = {}\nreturn plugin\n",
        )
        .expect("write solo");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 1);
        let (_, meta) = &manager.plugin_metas()[0];
        assert!(meta.requires.as_ref().unwrap().is_empty());
        assert!(manager.drain_warnings().is_empty());
    }
    #[test]
    fn plugin_header_unknown_keys_are_ignored() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("keys.lua"),
            "-- author: Jan\n-- version: 0.1\n-- name: keys\n-- requires: none\n-- license: MIT\nplugin = {}\nreturn plugin\n",
        )
        .expect("write keys");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 1);
        let (_, meta) = &manager.plugin_metas()[0];
        assert_eq!(meta.name.as_deref(), Some("keys"));
        assert!(manager.drain_warnings().is_empty());
    }
    #[test]
    fn plugin_header_missing_fields_reject() {
        for (name, src) in [
            (
                "no_author.lua",
                "-- version: 1.0.0\n-- name: no_author\n-- requires: none\nplugin = {}\nreturn plugin\n",
            ),
            (
                "no_version.lua",
                "-- author: Jane\n-- name: no_version\n-- requires: none\nplugin = {}\nreturn plugin\n",
            ),
            (
                "no_name.lua",
                "-- author: Jane\n-- version: 1.0.0\n-- requires: none\nplugin = {}\nreturn plugin\n",
            ),
            (
                "no_requires.lua",
                "-- author: Jane\n-- version: 1.0.0\n-- name: no_requires\nplugin = {}\nreturn plugin\n",
            ),
            ("empty.lua", "plugin = {}\nreturn plugin\n"),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            fs::write(dir.path().join(name), src).expect("write plugin");
            let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
            assert_eq!(manager.plugin_count(), 0, "{name} loads without its header");
            let warnings = manager.drain_warnings();
            assert!(
                warnings
                    .iter()
                    .any(|w| w.message.contains("missing plugin header")),
                "{name} warns about the header"
            );
        }
    }
    #[test]
    fn plugin_header_unknown_dependency_rejects() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("app.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: app\n-- requires: ghost\nplugin = {}\nreturn plugin\n",
        )
        .expect("write app");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 0);
        assert!(
            manager
                .drain_warnings()
                .iter()
                .any(|w| w.message.contains("requires unknown plugin: 'ghost'"))
        );
    }
    #[test]
    fn plugin_header_below_code_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("late.lua"),
            "plugin = {}\n-- author: Jane\n-- version: 1.0.0\n-- name: late\n-- requires: none\nreturn plugin\n",
        )
        .expect("write late");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(
            manager.plugin_count(),
            0,
            "header must sit at the top of the file"
        );
        assert!(
            manager
                .drain_warnings()
                .iter()
                .any(|w| w.message.contains("missing plugin header"))
        );
    }
    #[test]
    fn plugin_name_is_identity_not_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("weird_filename.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: ticker\n-- requires: none\nplugin = {}\nreturn plugin\n",
        )
        .expect("write ticker");
        fs::write(
            dir.path().join("consumer.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: consumer\n-- requires: ticker\nplugin = {}\nreturn plugin\n",
        )
        .expect("write consumer");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 2);
        assert!(manager.drain_warnings().is_empty());
        let names: Vec<String> = manager
            .plugin_metas()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert!(names.contains(&"ticker".to_owned()));
        assert!(names.contains(&"consumer".to_owned()));
    }
    #[test]
    fn plugin_requires_filename_when_name_differs_rejects() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("weird_filename.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: ticker\n-- requires: none\nplugin = {}\nreturn plugin\n",
        )
        .expect("write ticker");
        fs::write(
            dir.path().join("consumer.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: consumer\n-- requires: weird_filename\nplugin = {}\nreturn plugin\n",
        )
        .expect("write consumer");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 1);
        assert!(manager.drain_warnings().iter().any(|w| {
            w.message
                .contains("requires unknown plugin: 'weird_filename'")
        }));
    }
    #[test]
    fn plugin_requires_version_must_satisfy() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("lib.lua"),
            "-- author: Jane\n-- version: 1.5.0\n-- name: lib\n-- requires: none\nplugin = {}\nreturn plugin\n",
        )
        .expect("write lib");
        fs::write(
            dir.path().join("ok.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: ok\n-- requires: lib >= 1.2.0\nplugin = {}\nreturn plugin\n",
        )
        .expect("write ok");
        fs::write(
            dir.path().join("old.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: old\n-- requires: lib >= 2.0.0\nplugin = {}\nreturn plugin\n",
        )
        .expect("write old");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 2);
        assert!(
            manager
                .drain_warnings()
                .iter()
                .any(|w| w.message.contains("requires lib >= 2.0.0 but loaded 1.5.0"))
        );
    }
    #[test]
    fn plugin_duplicate_names_reject_all() {
        let dir = tempfile::tempdir().expect("tempdir");
        for file in ["one.lua", "two.lua"] {
            fs::write(
                dir.path().join(file),
                "-- author: Jane\n-- version: 1.0.0\n-- name: same\n-- requires: none\nplugin = {}\nreturn plugin\n",
            )
            .expect("write dup");
        }
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 0);
        assert!(
            manager
                .drain_warnings()
                .iter()
                .any(|w| w.message.contains("duplicate plugin name: 'same'"))
        );
    }
    #[test]
    fn plugin_requires_invalid_entry_rejects() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("bad.lua"),
            "-- author: Jane\n-- version: 1.0.0\n-- name: bad\n-- requires: ticker ~> 1.0\nplugin = {}\nreturn plugin\n",
        )
        .expect("write bad");
        let manager = PluginManager::load(true, dir.path().to_str().expect("utf8"), false);
        assert_eq!(manager.plugin_count(), 0);
        assert!(
            manager
                .drain_warnings()
                .iter()
                .any(|w| w.message.contains("invalid plugin header entry"))
        );
    }
    #[test]
    fn version_compare_orders_dotted_numbers() {
        use std::cmp::Ordering;
        assert_eq!(compare_versions("1.2.0", "1.2.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.2", "1.2.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.10.0", "1.2.0"), Ordering::Greater);
        assert_eq!(compare_versions("2.0", "10.0"), Ordering::Less);
        assert!(satisfies(VersionOp::GreaterOrEqual, "1.5.0", "1.2.0"));
        assert!(!satisfies(VersionOp::GreaterOrEqual, "1.1.0", "1.2.0"));
        assert!(satisfies(VersionOp::Equal, "1.0", "1.0.0"));
        assert!(!satisfies(VersionOp::Less, "1.2.0", "1.2.0"));
    }
}
