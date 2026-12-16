use crate::core::CoreCmd;
use crate::model::{App, Focus, Playlist, SMART_PLAYLIST_NAME, Song, Tab};
use tokio::sync::mpsc;
// Rebuild smart list
pub fn refresh_smart_playlist(app: &mut App) {
    let smart = match app.storage.generate_smart_playlist() {
        Ok(smart) => smart,
        Err(err) => {
            app.set_flash(format!("Failed to build smart playlist: {err}"), 5);
            return;
        }
    };
    if smart.songs.is_empty() {
        return;
    }
    if let Err(err) = app.storage.upsert_playlist(&smart) {
        app.set_flash(format!("Failed to save smart playlist: {err}"), 5);
        return;
    }
    if let Some(existing) = app
        .playlists
        .playlists
        .iter_mut()
        .find(|p| p.name == SMART_PLAYLIST_NAME)
    {
        *existing = smart;
    } else {
        app.playlists.playlists.insert(0, smart);
    }
    ensure_playlist_state(app);
}
pub fn save_playlists(app: &mut App) {
    if let Err(err) = app.storage.save_playlists(&app.playlists.playlists) {
        app.set_flash(format!("Failed to save playlists: {err}"), 5);
    }
}
pub fn fresh_playlist_name(app: &App) -> String {
    let mut n = app.playlists.playlists.len() + 1;
    loop {
        let name = format!("Playlist {n}");
        if !app.playlists.playlists.iter().any(|p| p.name == name) {
            return name;
        }
        n += 1;
    }
}
pub fn create_empty_playlist(app: &mut App, name: &str) {
    app.playlists.playlists.push(Playlist {
        name: name.to_owned(),
        songs: Vec::new(),
    });
    app.playlists.expanded.push(true);
    app.playlists.selected_playlist = app.playlists.playlists.len().saturating_sub(1);
}
pub fn add_to_named_playlist(app: &mut App, song: Song, name: &str) {
    if let Some(p) = app.playlists.playlists.iter_mut().find(|p| p.name == name) {
        if p.songs.iter().any(|s| s.id == song.id) {
            app.set_flash(format!("Song already in playlist {name}"), 3);
            return;
        }
        p.songs.push(song);
    } else {
        app.playlists.playlists.push(Playlist {
            name: name.to_owned(),
            songs: vec![song],
        });
        app.playlists.expanded.push(true);
        app.playlists.selected_playlist = app.playlists.playlists.len().saturating_sub(1);
    }
    app.set_flash(format!("Added to playlist: {name}"), 3);
}
pub fn import_playlist_action(app: &mut App) {
    match app.storage.import_playlist_from_default() {
        Ok(mut imported) => {
            if imported.name.trim().is_empty() {
                imported.name = "Imported".to_owned();
            }
            if let Some(existing) = app
                .playlists
                .playlists
                .iter_mut()
                .find(|p| p.name == imported.name)
            {
                let before = existing.songs.len();
                for song in imported.songs {
                    if !existing.songs.iter().any(|s| s.id == song.id) {
                        existing.songs.push(song);
                    }
                }
                let merged_name = existing.name.clone();
                let added = existing.songs.len().saturating_sub(before);
                app.set_flash(
                    format!("Imported into {} (+{} tracks)", merged_name, added),
                    4,
                );
            } else {
                let name = imported.name.clone();
                app.playlists.playlists.push(imported);
                app.playlists.expanded.push(true);
                app.playlists.selected_playlist = app.playlists.playlists.len().saturating_sub(1);
                app.set_flash(format!("Imported playlist {}", name), 4);
            }
            save_playlists(app);
        }
        Err(err) => app.set_flash(err, 5),
    }
}
pub fn export_selected_playlist_action(app: &mut App) {
    if let Some(playlist) = app.playlists.playlists.get(app.playlists.selected_playlist) {
        match app.storage.export_playlist_to_default(playlist) {
            Ok(path) => app.set_flash(format!("Exported to {}", path.display()), 5),
            Err(err) => app.set_flash(err, 5),
        }
    } else {
        app.set_flash("No playlist selected", 3);
    }
}
pub fn execute_context_action(
    app: &mut App,
    index: usize,
    cmd_tx: &mpsc::UnboundedSender<CoreCmd>,
) {
    if app.active_tab == Tab::Library && app.focus == Focus::Results {
        match index {
            0 => import_playlist_action(app),
            1 => export_selected_playlist_action(app),
            _ => {}
        }
        return;
    }
    if let Some(song) = app.selected_song_for_context() {
        if app.active_tab == Tab::Local {
            match index {
                0 => add_to_selected_playlist(app, song),
                1 => {
                    let name = fresh_playlist_name(app);
                    add_to_named_playlist(app, song, &name);
                }
                2 => remove_selected_queue_song(app),
                _ => {}
            }
        } else {
            match index {
                0 => add_to_selected_playlist(app, song),
                1 => {
                    let name = fresh_playlist_name(app);
                    add_to_named_playlist(app, song, &name);
                }
                2 => {
                    if let Some(dir) = app.effective_download_dir() {
                        let _ = cmd_tx.send(CoreCmd::DownloadSong {
                            song: song.clone(),
                            path: dir.clone(),
                            format: crate::config::normalize_download_format(
                                &app.opt_download_format,
                            ),
                        });
                        app.set_flash(format!("Downloading {}...", song.title), 3);
                    } else {
                        app.set_flash("Please set a music directory in settings!", 3);
                    }
                }
                3 => remove_selected_queue_song(app),
                4 => remove_selected_playlist_song(app),
                _ => {}
            }
        }
        save_playlists(app);
    }
}
pub fn add_to_selected_playlist(app: &mut App, song: Song) {
    if app.playlists.playlists.is_empty() {
        add_to_named_playlist(app, song, "Favorites");
        return;
    }
    if let Some(pl) = app
        .playlists
        .playlists
        .get_mut(app.playlists.selected_playlist)
    {
        if pl.songs.iter().any(|s| s.id == song.id) {
            let name = pl.name.clone();
            app.set_flash(format!("Song already in {}", name), 3);
            return;
        }
        pl.songs.push(song);
        let name = pl.name.clone();
        app.set_flash(format!("Added to {}", name), 3);
    }
}
pub fn remove_selected_queue_song(app: &mut App) {
    if app.selected_queue < app.queue.len() {
        let removed = app.queue.remove(app.selected_queue);
        app.selected_queue = app.selected_queue.min(app.queue.len().saturating_sub(1));
        if let Some(song) = removed {
            app.set_flash(format!("Removed from queue: {}", song.title), 3);
        }
    }
}
pub fn remove_selected_playlist_song(app: &mut App) {
    if let Some(playlist) = app
        .playlists
        .playlists
        .get_mut(app.playlists.selected_playlist)
    {
        if app.playlists.selected_song < playlist.songs.len() {
            let removed = playlist.songs.remove(app.playlists.selected_song);
            let playlist_name = playlist.name.clone();
            app.playlists.selected_song = app
                .playlists
                .selected_song
                .min(playlist.songs.len().saturating_sub(1));
            app.set_flash(
                format!("Removed from {}: {}", playlist_name, removed.title),
                3,
            );
        }
    }
}
pub fn ensure_album_state(app: &mut App) {
    if app.albums.expanded.len() < app.albums.results.len() {
        app.albums.expanded.extend(std::iter::repeat_n(
            false,
            app.albums.results.len() - app.albums.expanded.len(),
        ));
    } else if app.albums.expanded.len() > app.albums.results.len() {
        app.albums.expanded.truncate(app.albums.results.len());
    }
    if let Some(a) = app.albums.results.get(app.albums.selected_result) {
        app.albums.selected_song = app
            .albums
            .selected_song
            .min(a.songs.len().saturating_sub(1));
    } else {
        app.albums.selected_song = 0;
    }
}
pub fn ensure_playlist_state(app: &mut App) {
    if app.playlists.expanded.len() < app.playlists.playlists.len() {
        app.playlists.expanded.extend(std::iter::repeat_n(
            false,
            app.playlists.playlists.len() - app.playlists.expanded.len(),
        ));
    } else if app.playlists.expanded.len() > app.playlists.playlists.len() {
        app.playlists
            .expanded
            .truncate(app.playlists.playlists.len());
    }
    if let Some(p) = app.playlists.playlists.get(app.playlists.selected_playlist) {
        app.playlists.selected_song = app
            .playlists
            .selected_song
            .min(p.songs.len().saturating_sub(1));
    } else {
        app.playlists.selected_song = 0;
    }
}
