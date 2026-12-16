use std::time::Duration;

use serde::Deserialize;

use crate::lyrics::{Lyrics, parse_lrc};
use crate::model::Song;

const USER_AGENT: &str = "rs-pug/1.2.0 (+https://github.com/JustRoccat/rs-pug)";
const BODY_CAP: usize = 512 << 10;
const DURATION_SLACK_SECS: i64 = 8;

#[derive(Clone)]
struct Query {
    title: String,
    artist: String,
    duration: f64,
}

impl Query {
    fn seconds(&self) -> i64 {
        if self.duration.is_finite() && self.duration > 0.0 {
            (self.duration + 0.5).floor() as i64
        } else {
            0
        }
    }
}

fn request_for(song: &Song) -> Option<Query> {
    let title = song.title.trim().to_owned();
    if title.is_empty() {
        return None;
    }
    let artist = song
        .uploader
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(Query {
        title,
        artist,
        duration: song.duration.unwrap_or(0.0),
    })
}

pub fn fetch_online_lyrics(song: &Song) -> Option<Lyrics> {
    let query = request_for(song)?;
    let fetchers: [fn(&Query) -> Option<Lyrics>; 7] = [
        lrcred_fetch,
        betterlyrics_fetch,
        unison_fetch,
        lyricsplus_fetch,
        netease_fetch,
        deezer_fetch,
        lrclib_fetch,
    ];
    let total = fetchers.len();
    let (tx, rx) = std::sync::mpsc::channel::<(usize, Option<Lyrics>)>();
    for (index, fetch) in fetchers.into_iter().enumerate() {
        let thread_tx = tx.clone();
        let fallback_tx = tx.clone();
        let query = query.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            let _ = thread_tx.send((index, fetch(&query)));
        });
        if spawned.is_err() {
            let _ = fallback_tx.send((index, None));
        }
    }
    drop(tx);
    // a slow provider must not hold lyrics hostage once another one answered
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut results: Vec<Option<Lyrics>> = vec![None; total];
    let mut received = 0usize;
    while received < total {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(remaining) {
            Ok((index, found)) => {
                results[index] = found;
                received += 1;
            }
            Err(_) => break,
        }
    }
    if let Some(found) = pick_best(&results) {
        return Some(found);
    }
    results
        .into_iter()
        .flatten()
        .find(|found| found.text.as_deref().is_some_and(|t| !t.trim().is_empty()))
}

fn pick_best(results: &[Option<Lyrics>]) -> Option<Lyrics> {
    results
        .iter()
        .flatten()
        .find(|found| !found.lines.is_empty())
        .cloned()
}

fn searchable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find(['(', '[', '（', '【']) {
        let after = open + rest[open..].chars().next().map_or(0, |c| c.len_utf8());
        let close = rest[after..]
            .find([')', ']', '）', '】'])
            .map(|i| after + i);
        match close {
            Some(end) => {
                let close_len = rest[end..].chars().next().map_or(0, |c| c.len_utf8());
                out.push(' ');
                out.push_str(&rest[..open]);
                out.push(' ');
                rest = &rest[end + close_len..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_words(text: &str, words: &str) -> bool {
    format!(" {text} ").contains(&format!(" {words} "))
}

fn matches_track(query: &Query, title: &str, artists: &[&str]) -> bool {
    let name = searchable(title);
    if name.is_empty() || !contains_words(&searchable(&query.title), &name) {
        return false;
    }
    let known = searchable(&format!("{} {}", query.artist, query.title));
    artists.iter().any(|artist| {
        let artist = searchable(artist);
        !artist.is_empty() && contains_words(&known, &artist)
    })
}

fn matches_duration(want: f64, got: i64) -> bool {
    if !want.is_finite() || want <= 0.0 || got <= 0 {
        return true;
    }
    ((want + 0.5).floor() as i64)
        .saturating_sub(got)
        .saturating_abs()
        <= DURATION_SLACK_SECS
}

fn get_json<T: for<'de> Deserialize<'de>>(
    url: &str,
    params: &[(&str, String)],
    timeout: Duration,
) -> Option<T> {
    let mut req = ureq::get(url);
    for (key, value) in params {
        req = req.query(key, value);
    }
    let mut resp = req
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("User-Agent", USER_AGENT)
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    resp.body_mut().read_json().ok()
}

fn get_bytes(url: &str, params: &[(&str, String)], timeout: Duration) -> Option<Vec<u8>> {
    let mut req = ureq::get(url);
    for (key, value) in params {
        req = req.query(key, value);
    }
    let mut resp = req
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("User-Agent", USER_AGENT)
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    use std::io::Read as _;
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(BODY_CAP as u64 + 1)
        .read_to_end(&mut body)
        .ok()?;
    if body.is_empty() || body.len() > BODY_CAP {
        return None;
    }
    Some(body)
}

fn instrumental(source: &str) -> Lyrics {
    Lyrics {
        lines: Vec::new(),
        text: Some("Instrumental".to_owned()),
        source: source.to_owned(),
    }
}

#[derive(Debug, Default, Deserialize)]
struct LrclibRecord {
    #[serde(default)]
    track_name: Option<String>,
    #[serde(default)]
    artist_name: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: Option<bool>,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

fn lrclib_decode(record: &LrclibRecord) -> Option<Lyrics> {
    if record.instrumental.unwrap_or(false) {
        return Some(instrumental("lrclib"));
    }
    if let Some(synced) = record.synced_lyrics.as_deref().filter(|s| !s.is_empty()) {
        if let Some(mut parsed) = parse_lrc(synced) {
            if !parsed.lines.is_empty() {
                parsed.source = "lrclib".to_owned();
                return Some(parsed);
            }
        }
    }
    let plain = record.plain_lyrics.clone().unwrap_or_default();
    if plain.trim().is_empty() {
        return None;
    }
    Some(Lyrics {
        lines: Vec::new(),
        text: Some(plain),
        source: "lrclib".to_owned(),
    })
}

fn lrclib_fetch(query: &Query) -> Option<Lyrics> {
    let timeout = Duration::from_secs(8);
    let seconds = query.seconds();
    let mut params = vec![
        ("track_name", query.title.clone()),
        ("artist_name", query.artist.clone()),
    ];
    if seconds > 0 {
        params.push(("duration", seconds.to_string()));
    }
    if let Some(record) = get_json::<LrclibRecord>("https://lrclib.net/api/get", &params, timeout)
        && (record.instrumental.unwrap_or(false)
            || record
                .synced_lyrics
                .as_deref()
                .is_some_and(|s| !s.is_empty())
            || record
                .plain_lyrics
                .as_deref()
                .is_some_and(|s| !s.is_empty()))
    {
        if let Some(found) = lrclib_decode(&record) {
            return Some(found);
        }
    }
    let records = get_json::<Vec<LrclibRecord>>(
        "https://lrclib.net/api/search",
        &[("track_name", query.title.clone())],
        timeout,
    )
    .unwrap_or_default();
    let mut best: Option<(&LrclibRecord, i64, u8)> = None;
    for record in &records {
        let artists: Vec<&str> = record
            .artist_name
            .as_deref()
            .unwrap_or_default()
            .split([',', ';', '/', '&'])
            .map(str::trim)
            .collect();
        let secs = record.duration.unwrap_or(0.0).round() as i64;
        if !matches_duration(query.duration, secs)
            || !matches_track(
                query,
                record.track_name.as_deref().unwrap_or_default(),
                &artists,
            )
        {
            continue;
        }
        let tier = u8::from(
            record
                .synced_lyrics
                .as_deref()
                .is_some_and(|s| !s.is_empty()),
        );
        let gap = if query.seconds() == 0 {
            0
        } else {
            query.seconds().saturating_sub(secs).saturating_abs()
        };
        if best.is_none_or(|(_, best_gap, best_tier)| (tier, -gap) > (best_tier, -best_gap)) {
            best = Some((record, gap, tier));
        }
    }
    best.and_then(|(record, _, _)| lrclib_decode(record))
}

#[derive(Debug, Default, Deserialize)]
struct DeezerPayload {
    #[serde(default)]
    track: Option<DeezerTrack>,
    #[serde(default)]
    meta: Option<DeezerMeta>,
    #[serde(default)]
    lines: Option<Vec<DeezerLine>>,
}

#[derive(Debug, Default, Deserialize)]
struct DeezerTrack {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct DeezerMeta {
    #[serde(default)]
    instrumental: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct DeezerLine {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    start: Option<i64>,
}

fn deezer_fetch(query: &Query) -> Option<Lyrics> {
    let mut params = vec![
        ("title", query.title.clone()),
        ("artist", query.artist.clone()),
        ("sources", "deezer".to_owned()),
        ("format", "json".to_owned()),
    ];
    if query.seconds() > 0 {
        params.push(("duration", query.seconds().to_string()));
    }
    let payload = get_json::<DeezerPayload>(
        "https://api.lrcmux.dev/get",
        &params,
        Duration::from_secs(10),
    )?;
    let track = payload.track.unwrap_or_default();
    let artists: Vec<&str> = track
        .artist
        .as_deref()
        .unwrap_or_default()
        .split([',', '&'])
        .map(str::trim)
        .collect();
    if !matches_duration(query.duration, track.duration.unwrap_or(0.0).round() as i64)
        || !matches_track(query, track.title.as_deref().unwrap_or_default(), &artists)
    {
        return None;
    }
    if payload.meta.and_then(|m| m.instrumental).unwrap_or(false) {
        return Some(instrumental("deezer"));
    }
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    for line in payload.lines.unwrap_or_default() {
        let text = line.text.unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            continue;
        }
        plain.push(text.clone());
        if let Some(start) = line.start.filter(|s| *s >= 0) {
            lines.push((start as f64 / 1000.0, text));
        }
    }
    if lines.is_empty() && plain.is_empty() {
        return None;
    }
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Some(Lyrics {
        text: if lines.is_empty() {
            Some(plain.join("\n"))
        } else {
            None
        },
        lines,
        source: "deezer".to_owned(),
    })
}

#[derive(Debug, Default, Deserialize)]
struct LyricsPlusPayload {
    #[serde(default)]
    lyrics: Option<Vec<LyricsPlusLine>>,
}

#[derive(Debug, Default, Deserialize)]
struct LyricsPlusLine {
    #[serde(default)]
    time: Option<i64>,
    #[serde(default)]
    text: Option<String>,
}

fn lyricsplus_fetch(query: &Query) -> Option<Lyrics> {
    let mut params = vec![
        ("title", query.title.clone()),
        ("artist", query.artist.clone()),
    ];
    if query.seconds() > 0 {
        params.push(("duration", query.seconds().to_string()));
    }
    let payload = get_json::<LyricsPlusPayload>(
        "https://lyricsplus.binimum.org/v2/lyrics/get",
        &params,
        Duration::from_secs(4),
    )?;
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    for line in payload.lyrics.unwrap_or_default() {
        let text = line.text.unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            continue;
        }
        plain.push(text.clone());
        if let Some(start) = line.time.filter(|t| *t >= 0) {
            lines.push((start as f64 / 1000.0, text));
        }
    }
    if lines.is_empty() && plain.is_empty() {
        return None;
    }
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Some(Lyrics {
        text: if lines.is_empty() {
            Some(plain.join("\n"))
        } else {
            None
        },
        lines,
        source: "lyricsplus".to_owned(),
    })
}

#[derive(Debug, Default, Deserialize)]
struct NetEaseSearch {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    result: Option<NetEaseResult>,
}

#[derive(Debug, Default, Deserialize)]
struct NetEaseResult {
    #[serde(default)]
    songs: Option<Vec<NetEaseSong>>,
}

#[derive(Debug, Default, Deserialize)]
struct NetEaseSong {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    ar: Option<Vec<NetEaseArtist>>,
    #[serde(default)]
    dt: i64,
}

#[derive(Debug, Default, Deserialize)]
struct NetEaseArtist {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct NetEaseLyric {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    yrc: Option<NetEaseText>,
    #[serde(default)]
    lrc: Option<NetEaseText>,
}

#[derive(Debug, Default, Deserialize)]
struct NetEaseText {
    #[serde(default)]
    lyric: Option<String>,
}

fn netease_fetch(query: &Query) -> Option<Lyrics> {
    let timeout = Duration::from_secs(6);
    let search = get_json::<NetEaseSearch>(
        "https://music.163.com/api/cloudsearch/pc",
        &[
            ("s", format!("{} {}", query.title, query.artist)),
            ("type", "1".to_owned()),
            ("offset", "0".to_owned()),
            ("limit", "10".to_owned()),
        ],
        timeout,
    )?;
    if search.code != 200 {
        return None;
    }
    let mut best: Option<(i64, i64)> = None;
    for song in search.result.and_then(|r| r.songs).unwrap_or_default() {
        if song.id <= 0 {
            continue;
        }
        let secs = (song.dt as f64 / 1000.0).round() as i64;
        let artists: Vec<&str> = song
            .ar
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter_map(|a| a.name.as_deref())
            .collect();
        if !matches_duration(query.duration, secs)
            || !matches_track(query, song.name.as_deref().unwrap_or_default(), &artists)
        {
            continue;
        }
        let gap = if query.seconds() == 0 {
            0
        } else {
            query.seconds().saturating_sub(secs).saturating_abs()
        };
        if best.is_none_or(|(_, best_gap)| gap < best_gap) {
            best = Some((song.id, gap));
        }
    }
    let id = best?.0.to_string();
    let payload = get_json::<NetEaseLyric>(
        "https://music.163.com/api/song/lyric/v1",
        &[("id", id), ("lv", "-1".to_owned()), ("yv", "-1".to_owned())],
        timeout,
    )?;
    if payload.code != 200 {
        return None;
    }
    if let Some(yrc) = payload.yrc.and_then(|t| t.lyric).filter(|t| !t.is_empty()) {
        let lines = parse_yrc_lines(&yrc);
        if !lines.is_empty() {
            return Some(Lyrics {
                lines,
                text: None,
                source: "netease".to_owned(),
            });
        }
    }
    let lrc = payload.lrc.and_then(|t| t.lyric).unwrap_or_default();
    let cleaned = lrc
        .lines()
        .filter(|line| !line.trim_start().starts_with('{'))
        .collect::<Vec<_>>()
        .join("\n");
    parse_lrc(&cleaned).map(|mut parsed| {
        parsed.source = "netease".to_owned();
        parsed
    })
}

fn parse_yrc_lines(raw: &str) -> Vec<(f64, String)> {
    let mut lines = Vec::new();
    for row in raw.lines() {
        let row = row.trim_end();
        let Some(open) = row.find(']') else {
            continue;
        };
        let Some(header) = row.get(1..open) else {
            continue;
        };
        let (start_ms, _) = header.split_once(',').unwrap_or((header, ""));
        let Ok(start_ms) = start_ms.trim().parse::<i64>() else {
            continue;
        };
        if start_ms < 0 {
            continue;
        }
        let mut text = String::new();
        let mut rest = &row[open + 1..];
        while let Some(paren) = rest.find('(') {
            text.push_str(&rest[..paren]);
            let Some(end) = rest[paren..].find(')') else {
                break;
            };
            rest = &rest[paren + end + 1..];
        }
        text.push_str(rest);
        let text = text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        lines.push((start_ms as f64 / 1000.0, text));
        if lines.len() >= 2000 {
            break;
        }
    }
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    lines
}

#[derive(Debug, Default, Deserialize)]
struct UnisonPayload {
    #[serde(default)]
    data: UnisonData,
}

#[derive(Debug, Default, Deserialize)]
struct UnisonData {
    #[serde(default)]
    song: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    lyrics: Option<String>,
    #[serde(default)]
    format: Option<String>,
}

fn unison_fetch(query: &Query) -> Option<Lyrics> {
    let mut params = vec![
        ("song", query.title.clone()),
        ("artist", query.artist.clone()),
    ];
    if query.seconds() > 0 {
        params.push(("duration", query.seconds().to_string()));
    }
    let payload = get_json::<UnisonPayload>(
        "https://unison.betterlyrics.org/lyrics",
        &params,
        Duration::from_secs(8),
    )?;
    if let Some(song) = payload.data.song.as_deref() {
        let artists: Vec<&str> = payload
            .data
            .artist
            .as_deref()
            .unwrap_or_default()
            .split([',', '&'])
            .map(str::trim)
            .collect();
        if !matches_track(query, song, &artists) {
            return None;
        }
    }
    let text = payload.data.lyrics.unwrap_or_default();
    if text.is_empty() {
        return None;
    }
    if payload.data.format.as_deref() == Some("ttml") {
        ttml_to_lyrics(text.as_bytes(), "unison")
    } else {
        parse_lrc(&text).map(|mut parsed| {
            parsed.source = "unison".to_owned();
            parsed
        })
    }
}

#[derive(Debug, Default, Deserialize)]
struct LrcredSearch {
    #[serde(default)]
    hits: Option<Vec<LrcredHit>>,
}

#[derive(Debug, Default, Deserialize)]
struct LrcredHit {
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

fn lrcred_fetch(query: &Query) -> Option<Lyrics> {
    let timeout = Duration::from_secs(6);
    let attempt = |q: String| {
        get_json::<LrcredSearch>("https://lrc.red/search.json", &[("q", q)], timeout)
            .unwrap_or_default()
            .hits
            .unwrap_or_default()
    };
    for q in [
        format!("{} {}", query.title, query.artist),
        query.title.clone(),
    ] {
        let mut best: Option<(String, i64)> = None;
        for hit in attempt(q) {
            let Some(isrc) = hit.isrc.clone() else {
                continue;
            };
            if isrc.len() != 12 || !isrc.bytes().all(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            let secs = hit.duration.unwrap_or(0.0).round() as i64;
            let artists: Vec<&str> = hit
                .artist
                .as_deref()
                .unwrap_or_default()
                .split([',', '&'])
                .map(str::trim)
                .collect();
            if !matches_duration(query.duration, secs)
                || !matches_track(query, hit.title.as_deref().unwrap_or_default(), &artists)
            {
                continue;
            }
            let gap = if query.seconds() == 0 {
                0
            } else {
                query.seconds().saturating_sub(secs).saturating_abs()
            };
            if best.as_ref().is_none_or(|(_, best_gap)| gap < *best_gap) {
                best = Some((isrc, gap));
            }
        }
        if let Some((isrc, _)) = best {
            let doc = get_bytes(&format!("https://lrc.red/s/{isrc}.ttml"), &[], timeout)?;
            if doc.len() > 4096
                || !String::from_utf8_lossy(&doc[..doc.len().min(4096)])
                    .contains("byModel=\"true\"")
            {
                if let Some(found) = ttml_to_lyrics(&doc, "lrcred") {
                    return Some(found);
                }
            }
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct BetterLyricsPayload {
    #[serde(default)]
    ttml: Option<String>,
}

fn betterlyrics_fetch(query: &Query) -> Option<Lyrics> {
    let mut params = vec![("s", query.title.clone()), ("a", query.artist.clone())];
    if query.seconds() > 0 {
        params.push(("d", query.seconds().to_string()));
    }
    let payload = get_json::<BetterLyricsPayload>(
        "https://lyrics-api.boidu.dev/getLyrics",
        &params,
        Duration::from_secs(4),
    )?;
    let doc = payload.ttml.filter(|t| !t.is_empty())?;
    ttml_to_lyrics(doc.as_bytes(), "betterlyrics")
}

fn ttml_to_lyrics(doc: &[u8], source: &str) -> Option<Lyrics> {
    let (lines, plain) = parse_ttml_lines(doc)?;
    if lines.is_empty() && plain.trim().is_empty() {
        return None;
    }
    Some(Lyrics {
        text: if lines.is_empty() { Some(plain) } else { None },
        lines,
        source: source.to_owned(),
    })
}

fn parse_ttml_lines(doc: &[u8]) -> Option<(Vec<(f64, String)>, String)> {
    if doc.len() > BODY_CAP {
        return None;
    }
    let text = std::str::from_utf8(doc.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(doc)).ok()?;
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<p") {
        let Some(open_end) = rest[start..].find('>').map(|i| i + start) else {
            break;
        };
        let open = &rest[start..=open_end];
        if open.contains("x-translation") || open.contains("x-transliteration") {
            let Some(close) = rest[open_end..].find("</p>").map(|i| i + open_end) else {
                break;
            };
            rest = &rest[close + 4..];
            continue;
        }
        let Some(close) = rest[open_end..].find("</p>").map(|i| i + open_end) else {
            break;
        };
        let body = &rest[open_end + 1..close];
        let line = strip_tags(body);
        let line = decode_entities(&line);
        let line = collapse_spaces(&line);
        if !line.is_empty() {
            plain.push(line.clone());
            if let Some(at) = attr_time(open, "begin") {
                lines.push((at, line));
            }
            if lines.len() >= 2000 || plain.len() >= 2000 {
                break;
            }
        }
        rest = &rest[close + 4..];
    }
    if lines.is_empty() && plain.is_empty() {
        return None;
    }
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Some((lines, plain.join("\n")))
}

fn attr_time(open: &str, name: &str) -> Option<f64> {
    let needle = format!("{name}=\"");
    let start = open.find(&needle)? + needle.len();
    let end = open[start..].find('"')? + start;
    ttml_time(&open[start..end])
}

fn ttml_time(raw: &str) -> Option<f64> {
    let mut value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let mut scale = 1.0;
    if let Some(ms) = value.strip_suffix("ms") {
        value = ms;
        scale = 0.001;
    } else if let Some(s) = value.strip_suffix('s') {
        value = s;
        scale = 1.0;
    } else if let Some(m) = value.strip_suffix('m') {
        value = m;
        scale = 60.0;
    } else if let Some(h) = value.strip_suffix('h') {
        value = h;
        scale = 3600.0;
    }
    let mut total = 0.0;
    let mut parts = 0;
    for part in value.split(':') {
        let num: f64 = part.trim().parse().ok()?;
        if !num.is_finite() || num < 0.0 {
            return None;
        }
        total = total * 60.0 + num;
        parts += 1;
        if parts > 3 {
            return None;
        }
    }
    let total = total * scale;
    total.is_finite().then_some(total)
}

fn strip_tags(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        match rest[open..].find('>') {
            Some(end) => rest = &rest[open + end + 1..],
            None => break,
        }
    }
    out.push_str(rest);
    out
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(semi) = rest.find(';') {
        let Some(amp) = rest[..semi].rfind('&') else {
            break;
        };
        out.push_str(&rest[..amp]);
        match &rest[amp + 1..semi] {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            digits => {
                let code = digits.strip_prefix('#').and_then(|d| {
                    if let Some(hex) = d.strip_prefix('x') {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        d.parse().ok()
                    }
                });
                match code.and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => {
                        out.push_str(&rest[amp..=semi]);
                    }
                }
            }
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    out
}

fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> Query {
        Query {
            title: "Get Lucky".to_owned(),
            artist: "Daft Punk".to_owned(),
            duration: 248.0,
        }
    }

    #[test]
    fn searchable_drops_brackets_and_punctuation() {
        assert_eq!(searchable("Get Lucky (Radio Edit)"), "get lucky");
        assert_eq!(searchable("Don't Stop"), "don t stop");
    }

    #[test]
    fn searchable_drops_fullwidth_brackets() {
        assert_eq!(searchable("Song （Live）"), "song");
        assert_eq!(searchable("Song 【Live】"), "song");
        assert_eq!(searchable("A（B）C【D】E"), "a c e");
    }

    #[test]
    fn track_match_needs_title_and_artist() {
        let q = query();
        assert!(matches_track(&q, "Get Lucky", &["Daft Punk"]));
        assert!(!matches_track(&q, "Lucky", &["Someone"]));
        assert!(!matches_track(&q, "Get Lucky", &["Someone Else"]));
    }

    #[test]
    fn duration_matches_within_slack() {
        assert!(matches_duration(248.0, 248));
        assert!(matches_duration(248.0, 255));
        assert!(!matches_duration(248.0, 300));
        assert!(matches_duration(0.0, 300));
    }

    #[test]
    fn ttml_time_parses_clock_and_offsets() {
        assert!((ttml_time("1.5").unwrap() - 1.5).abs() < 1e-9);
        assert!((ttml_time("01:04.5").unwrap() - 64.5).abs() < 1e-9);
        assert!((ttml_time("250ms").unwrap() - 0.25).abs() < 1e-9);
        assert!(ttml_time("").is_none());
    }

    #[test]
    fn ttml_unclosed_trailing_paragraph_keeps_parsed_lines() {
        let doc = r#"<tt><body><div><p begin="1.0">Hello</p><p begin="5.0"/></div></body></tt>"#;
        let (lines, plain) = parse_ttml_lines(doc.as_bytes()).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(plain, "Hello");
        let truncated = r#"<tt><p begin="1.0">Hello</p><p begin="5.0"#;
        let (lines, _) = parse_ttml_lines(truncated.as_bytes()).unwrap();
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn matches_duration_survives_extreme_values() {
        // non-positive got means unknown duration and matches by design
        assert!(matches_duration(248.0, i64::MIN));
        assert!(!matches_duration(248.0, i64::MAX));
    }

    #[test]
    fn ttml_paragraphs_become_lines() {
        let doc = r#"<tt><body><div><p begin="1.0">Hello</p><p begin="5.0"><span>Wo</span>rld</p></div></body></tt>"#;
        let (lines, _) = parse_ttml_lines(doc.as_bytes()).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].1, "World");
    }

    #[test]
    fn yrc_lines_strip_word_stamps() {
        let yrc = "[6190,4440](6190,2190,0)One (8920,360,0)three\n[11770,1000](11770,500,0)four\n";
        let lines = parse_yrc_lines(yrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].1, "One three");
    }

    #[test]
    fn yrc_lines_skip_malformed_headers() {
        let yrc = "ł]123,456]skip\n]broken\n[1000,500](1000,400,0)real\n";
        let lines = parse_yrc_lines(yrc);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].1, "real");
    }

    #[test]
    fn best_prefers_synced_lines() {
        let synced = Some(Lyrics {
            lines: vec![(1.0, "a".to_owned())],
            text: None,
            source: "a".to_owned(),
        });
        let plain = Some(Lyrics {
            lines: Vec::new(),
            text: Some("b".to_owned()),
            source: "b".to_owned(),
        });
        assert_eq!(pick_best(&[plain, synced]).unwrap().source, "a");
    }
}
