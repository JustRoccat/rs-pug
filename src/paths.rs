use std::path::PathBuf;

pub fn config_home() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && std::path::Path::new(trimmed).is_absolute() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = home.trim();
        if !home.is_empty() && std::path::Path::new(home).is_absolute() {
            return PathBuf::from(home).join(".config");
        }
    }
    PathBuf::from(".config")
}

pub fn rs_pug_dir() -> PathBuf {
    config_home().join("rs-pug")
}

pub fn cache_home() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CACHE_HOME") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && std::path::Path::new(trimmed).is_absolute() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = home.trim();
        if !home.is_empty() && std::path::Path::new(home).is_absolute() {
            return PathBuf::from(home).join(".cache");
        }
    }
    PathBuf::from(".cache")
}

pub fn covers_dir() -> PathBuf {
    cache_home().join("rs-pug").join("covers")
}
