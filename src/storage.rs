use crate::db::DbStorage;
use crate::model::{LocalSong, Playlist, Song};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};
#[derive(Clone)]
pub struct Storage {
    db: Arc<Mutex<DbStorage>>,
}
impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage").finish()
    }
}
impl Storage {
    fn lock_db(&self) -> std::sync::MutexGuard<'_, DbStorage> {
        self.db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    #[allow(dead_code)]
    pub fn open_at(path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut db = DbStorage::open(path).map_err(|e| e.to_string())?;
        Self::migrate_from_json(&mut db)?;
        Self::migrate_last_scanned_dirs(&mut db);
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
        })
    }
    pub fn init() -> Result<Self, String> {
        let dir = Self::config_dir().map_err(|e| e.to_string())?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let db_path = dir.join("pug.db");
        let mut db = DbStorage::open(db_path).map_err(|e| e.to_string())?;
        Self::migrate_from_json(&mut db)?;
        Self::migrate_last_scanned_dirs(&mut db);
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
        })
    }
    fn config_dir() -> Result<PathBuf, std::io::Error> {
        Ok(crate::paths::rs_pug_dir())
    }
    fn json_path(filename: &str) -> PathBuf {
        crate::paths::rs_pug_dir().join(filename)
    }
    fn migrate_from_json(db: &mut DbStorage) -> Result<(), String> {
        let local_path = Self::json_path("local_library.json");
        let playlist_path = Self::json_path("playlists.json");
        let recent_path = Self::json_path("recently_played.json");
        let mut local_library = Vec::new();
        let mut local_parsed = false;
        if local_path.is_file()
            && let Ok(raw) = fs::read_to_string(&local_path)
        {
            if let Ok(data) = serde_json::from_str::<Vec<LocalSong>>(&raw) {
                local_library = data;
                local_parsed = true;
            }
        }
        let mut playlists = Vec::new();
        let mut playlists_parsed = false;
        if playlist_path.is_file()
            && let Ok(raw) = fs::read_to_string(&playlist_path)
        {
            if let Ok(data) = serde_json::from_str::<Vec<Playlist>>(&raw) {
                playlists = data;
                playlists_parsed = true;
            }
        }
        let mut recently_played = Vec::new();
        let mut recent_parsed = false;
        if recent_path.is_file()
            && let Ok(raw) = fs::read_to_string(&recent_path)
        {
            if let Ok(data) = serde_json::from_str::<Vec<Song>>(&raw) {
                recently_played = data;
                recent_parsed = true;
            }
        }
        if !local_library.is_empty() || !playlists.is_empty() || !recently_played.is_empty() {
            db.migrate_from_json(local_library, playlists, recently_played)
                .map_err(|e| e.to_string())?;
            // only files that actually parsed may be deleted; a malformed one stays for repair
            if local_parsed {
                let _ = fs::remove_file(&local_path);
            }
            if playlists_parsed {
                let _ = fs::remove_file(&playlist_path);
            }
            if recent_parsed {
                let _ = fs::remove_file(&recent_path);
            }
        }
        Ok(())
    }
    pub fn update_local_song(&self, song: &LocalSong) -> Result<(), String> {
        self.lock_db()
            .update_local_song(song)
            .map_err(|e| e.to_string())
    }
    pub fn save_local_library(&self, songs: &[LocalSong]) -> Result<(), String> {
        self.lock_db()
            .save_local_songs_bulk(songs)
            .map_err(|e| e.to_string())
    }
    pub fn record_local_play(&self, path: &str) -> Result<(), String> {
        self.lock_db()
            .record_local_play(path)
            .map_err(|e| e.to_string())
    }
    pub fn upsert_playlist(&self, playlist: &Playlist) -> Result<(), String> {
        self.lock_db()
            .upsert_playlist(playlist)
            .map_err(|e| e.to_string())
    }
    pub fn generate_smart_playlist(&self) -> Result<Playlist, String> {
        const MOST_PLAYED_LIMIT: usize = 20;
        const RECENTLY_ADDED_LIMIT: usize = 15;
        const STALE_LIMIT: usize = 15;
        const STALE_AFTER_DAYS: i64 = 30;
        let (most_played, recently_added, stale) = {
            let db = self.lock_db();
            let most_played = db
                .top_played_local_songs(MOST_PLAYED_LIMIT)
                .map_err(|e| e.to_string())?;
            let recently_added = db
                .recently_added_local_songs(RECENTLY_ADDED_LIMIT)
                .map_err(|e| e.to_string())?;
            let stale_before = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64
                - STALE_AFTER_DAYS * 86_400;
            let stale = db
                .stale_local_songs(stale_before, STALE_LIMIT)
                .map_err(|e| e.to_string())?;
            (most_played, recently_added, stale)
        };
        let mut seen = std::collections::HashSet::new();
        let mut songs = Vec::new();
        for local in most_played.into_iter().chain(recently_added).chain(stale) {
            if seen.insert(local.path.clone()) {
                songs.push(Song::from(&local));
            }
        }
        Ok(Playlist {
            name: crate::model::SMART_PLAYLIST_NAME.to_owned(),
            songs,
        })
    }
    pub fn load_playlists(&self) -> Result<Vec<Playlist>, String> {
        self.lock_db().load_playlists().map_err(|e| e.to_string())
    }
    pub fn save_playlists(&self, playlists: &[Playlist]) -> Result<(), String> {
        self.lock_db()
            .save_playlists(playlists)
            .map_err(|e| e.to_string())
    }
    pub fn load_recently_played(&self) -> Result<Vec<Song>, String> {
        self.lock_db()
            .load_recently_played()
            .map_err(|e| e.to_string())
    }
    pub fn save_recently_played(&self, songs: &[Song]) -> Result<(), String> {
        self.lock_db()
            .save_recently_played(songs)
            .map_err(|e| e.to_string())
    }
    pub fn save_session(&self, session: &crate::model::SessionState) -> Result<(), String> {
        let raw = serde_json::to_string(session).map_err(|e| e.to_string())?;
        self.lock_db().save_session(&raw).map_err(|e| e.to_string())
    }
    pub fn load_session(&self) -> Result<Option<crate::model::SessionState>, String> {
        let raw = self.lock_db().load_session().map_err(|e| e.to_string())?;
        match raw {
            Some(text) => {
                let session: crate::model::SessionState =
                    serde_json::from_str(&text).map_err(|e| e.to_string())?;
                Ok(Some(session))
            }
            None => Ok(None),
        }
    }
    pub fn search_local_songs(
        &self,
        search: crate::db::LocalSearch<'_>,
    ) -> Result<(Vec<LocalSong>, usize), String> {
        self.lock_db()
            .search_local_songs(search)
            .map_err(|e| e.to_string())
    }
    pub fn load_songs_by_paths(&self, paths: &[String]) -> Result<Vec<LocalSong>, String> {
        self.lock_db()
            .load_songs_by_paths(paths)
            .map_err(|e| e.to_string())
    }
    fn migrate_last_scanned_dirs(db: &mut DbStorage) {
        let path = Self::json_path("last_scanned_dirs.json");
        if path.is_file()
            && let Ok(raw) = fs::read_to_string(&path)
        {
            if let Ok(data) = serde_json::from_str::<Vec<String>>(&raw) {
                let _ = db.save_last_scanned_dirs(&data);
                let _ = fs::remove_file(path);
            }
        }
    }
    pub fn save_last_scanned_dirs(&self, dirs: &[String]) {
        let _ = self.lock_db().save_last_scanned_dirs(dirs);
    }
    pub fn import_playlist_from_default(&self) -> Result<crate::model::Playlist, String> {
        let path = Self::json_path("import_playlist.json");
        if path.exists() && !path.is_file() {
            return Err("import_playlist.json is not a regular file".to_owned());
        }
        if !path.exists() {
            let template = crate::model::Playlist {
                name: "Imported".to_string(),
                songs: Vec::new(),
            };
            let raw = serde_json::to_string_pretty(&template).map_err(|e| e.to_string())?;
            fs::write(&path, raw).map_err(|e| e.to_string())?;
        }
        let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())
    }
    pub fn export_playlist_to_default(
        &self,
        playlist: &crate::model::Playlist,
    ) -> Result<std::path::PathBuf, String> {
        let config_dir = Self::config_dir().map_err(|e| e.to_string())?;
        let exports_dir = config_dir.join("exports");
        fs::create_dir_all(&exports_dir).map_err(|e| e.to_string())?;
        let sanitized_name = playlist.name.replace(|c: char| !c.is_alphanumeric(), "_");
        let filename = format!("{}.json", sanitized_name);
        let mut path = exports_dir.join(filename);
        if path.is_file() {
            // different playlists can sanitize to the same filename; keep both
            let clash = fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<crate::model::Playlist>(&raw).ok())
                .is_some_and(|old| old.name != playlist.name);
            if clash {
                let mut counter = 2;
                loop {
                    let candidate = exports_dir.join(format!("{sanitized_name}_{counter}.json"));
                    if !candidate.exists() {
                        path = candidate;
                        break;
                    }
                    counter += 1;
                }
            }
        }
        let raw = serde_json::to_string_pretty(playlist).map_err(|e| e.to_string())?;
        fs::write(&path, raw).map_err(|e| e.to_string())?;
        Ok(path)
    }
}
