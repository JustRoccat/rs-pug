use crate::model::Song;
use lofty::file::TaggedFileExt;
use std::io::Read as _;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static PROBED_CELL: OnceLock<(u16, u16)> = OnceLock::new();
static KITTY_ID: AtomicU32 = AtomicU32::new(0x1000);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoverBackend {
    Halfblocks,
    Gradient,
    Kitty,
    Sixel,
    #[default]
    Auto,
}

impl CoverBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Halfblocks => "halfblocks",
            Self::Gradient => "gradient",
            Self::Kitty => "kitty",
            Self::Sixel => "sixel",
            Self::Auto => "auto",
        }
    }

    pub fn label(self) -> &'static str {
        self.as_str()
    }

    pub fn uses_gradient(self) -> bool {
        !matches!(self, Self::Halfblocks)
    }

    pub fn cycle(self, delta: isize) -> Self {
        const ORDER: [CoverBackend; 5] = [
            CoverBackend::Halfblocks,
            CoverBackend::Gradient,
            CoverBackend::Kitty,
            CoverBackend::Sixel,
            CoverBackend::Auto,
        ];
        let pos = ORDER.iter().position(|b| *b == self).unwrap_or(0) as isize;
        let next = (pos + delta).rem_euclid(ORDER.len() as isize) as usize;
        ORDER[next]
    }
}

impl FromStr for CoverBackend {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_lowercase().as_str() {
            "halfblocks" | "halfblock" | "blocks" => Ok(Self::Halfblocks),
            "gradient" | "cava" | "shaded" => Ok(Self::Gradient),
            "kitty" => Ok(Self::Kitty),
            "sixel" => Ok(Self::Sixel),
            "auto" | "" => Ok(Self::Auto),
            _ => Err(format!("unknown cover backend '{raw}'")),
        }
    }
}

impl serde::Serialize for CoverBackend {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for CoverBackend {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        raw.parse().map_err(serde::de::Error::custom)
    }
}

pub fn is_tmux() -> bool {
    std::env::var("TERM").is_ok_and(|t| t.starts_with("tmux"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|p| p == "tmux")
}

fn kitty_hint() -> bool {
    std::env::var("KITTY_WINDOW_ID").is_ok_and(|v| !v.trim().is_empty())
        || std::env::var("TERM").is_ok_and(|t| t.to_lowercase().contains("kitty"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|p| {
            let p = p.to_lowercase();
            p.contains("kitty") || p.contains("ghostty")
        })
}

fn sixel_hint() -> bool {
    std::env::var("TERM").is_ok_and(|t| {
        let t = t.to_lowercase();
        t.contains("sixel") || t.contains("mlterm") || t.contains("foot") || t.contains("contour")
    })
}

pub fn resolve_backend(backend: CoverBackend) -> CoverBackend {
    match backend {
        CoverBackend::Auto => {
            if kitty_hint() {
                CoverBackend::Kitty
            } else if sixel_hint() {
                CoverBackend::Sixel
            } else {
                CoverBackend::Gradient
            }
        }
        other => other,
    }
}

pub fn encode_cover(
    img: image::DynamicImage,
    cols: u16,
    rows: u16,
    font_w: u16,
    font_h: u16,
    backend: CoverBackend,
) -> Option<ratatui_image::protocol::Protocol> {
    if cols == 0 || rows == 0 {
        return None;
    }
    let area = ratatui::layout::Size::new(cols, rows);
    match resolve_backend(backend) {
        CoverBackend::Kitty => {
            let px_w = (cols as u32 * font_w.max(1) as u32).max(1);
            let px_h = (rows as u32 * font_h.max(1) as u32).max(1);
            let resized = img.resize_exact(px_w, px_h, image::imageops::FilterType::Triangle);
            let id = KITTY_ID
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1)
                .max(1);
            ratatui_image::protocol::kitty::Kitty::new(resized, area, id, is_tmux(), false)
                .ok()
                .map(ratatui_image::protocol::Protocol::Kitty)
        }
        CoverBackend::Sixel => {
            let px_w = (cols as u32 * font_w.max(1) as u32).max(1);
            let px_h = (rows as u32 * font_h.max(1) as u32).max(1);
            let resized = img.resize_exact(px_w, px_h, image::imageops::FilterType::Triangle);
            ratatui_image::protocol::sixel::Sixel::new(resized, area, is_tmux())
                .ok()
                .map(ratatui_image::protocol::Protocol::Sixel)
        }
        _ => {
            let filled = upscale_to_fill(img, cols, rows, font_w, font_h);
            ratatui_image::protocol::halfblocks::Halfblocks::new(filled, area)
                .ok()
                .map(ratatui_image::protocol::Protocol::Halfblocks)
        }
    }
}

pub struct CoverResult {
    pub key: String,
    pub bytes: Option<Vec<u8>>,
    pub bitmap: Option<image::DynamicImage>,
    pub palette: Option<[[u8; 3]; 3]>,
}

// Cover key per song
pub fn song_key(song: &Song) -> String {
    format!(
        "{}|{}|{}",
        song.id,
        song.title,
        song.uploader.clone().unwrap_or_default()
    )
}

// Local path or none
pub fn local_path_for(song: &Song) -> Option<PathBuf> {
    for cand in [&song.webpage_url, &song.id] {
        let s = cand.trim();
        if s.is_empty() {
            continue;
        }
        let s = s.strip_prefix("file://").unwrap_or(s);
        let expanded = if let Some(rest) = s.strip_prefix('~') {
            match std::env::var("HOME") {
                Ok(home) => format!("{home}{rest}"),
                Err(_) => s.to_owned(),
            }
        } else {
            s.to_owned()
        };
        let path = PathBuf::from(&expanded);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

// Embedded art
pub fn embedded_for_song(song: &Song) -> Option<Vec<u8>> {
    let path = local_path_for(song)?;
    embedded_bytes(&path)
}

fn embedded_bytes(path: &PathBuf) -> Option<Vec<u8>> {
    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag()?;
    let pic = tag.pictures().first()?;
    let data = pic.data();
    if data.is_empty() {
        return None;
    }
    if data.len() > 24 * 1024 * 1024 {
        return None;
    }
    Some(data.to_vec())
}

// Cover file sitting next to a local audio file
fn sidecar_bytes(song: &Song) -> Option<Vec<u8>> {
    let path = local_path_for(song)?;
    let dir = path.parent()?;
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let candidate = entry.path();
        let Some(stem) = candidate.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(ext) = candidate.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        let stem = stem.to_lowercase();
        let ext = ext.to_lowercase();
        if ["cover", "folder", "front", "album", "artwork"].contains(&stem.as_str())
            && ["jpg", "jpeg", "png", "webp", "gif", "bmp"].contains(&ext.as_str())
        {
            candidates.push(candidate);
        }
    }
    candidates.sort();
    for candidate in candidates {
        let Ok(bytes) = std::fs::read(&candidate) else {
            continue;
        };
        if !bytes.is_empty()
            && bytes.len() <= 12 * 1024 * 1024
            && image::guess_format(&bytes).is_ok()
        {
            return Some(bytes);
        }
    }
    None
}

// Load cover bytes
pub fn load_blocking(song: &Song) -> Option<Vec<u8>> {
    if let Some(bytes) = embedded_for_song(song) {
        return Some(bytes);
    }
    if let Some(bytes) = sidecar_bytes(song) {
        return Some(bytes);
    }
    if let Some(bytes) = sonum_art_bytes(song) {
        return Some(bytes);
    }
    remote_bytes(song)
}

// Fetch Sonum cover
fn sonum_art_bytes(song: &Song) -> Option<Vec<u8>> {
    let server = crate::sonum::sonum_config_for_url(&song.webpage_url)?;
    let base = server.base_url();
    let id = song.id.trim();
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return None;
    }
    let url = format!("{base}/tracks/{id}/art?size=thumbnail&placeholder=false");
    let mut request = ureq::get(&url)
        .config()
        .timeout_global(Some(Duration::from_secs(15)))
        .build();
    if let Some(token) = &server.api_token {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    let mut response = request.call().ok()?;
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(12 * 1024 * 1024 + 1)
        .read_to_end(&mut body)
        .ok()?;
    if body.is_empty() || body.len() > 12 * 1024 * 1024 {
        return None;
    }
    if image::guess_format(&body).is_err() {
        return None;
    }
    Some(body)
}

// Decode cover bytes
pub fn decode_cover(bytes: &[u8]) -> Option<image::DynamicImage> {
    // a tiny compressed image can still decode to hundreds of megabytes
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    Some(crop_landscape_to_square(img))
}

// Top 3 cover colors
pub fn palette3(img: &image::DynamicImage) -> [[u8; 3]; 3] {
    let small = img.resize_exact(24, 24, image::imageops::FilterType::Nearest);
    let small = small.to_rgba8();
    let mut count = [0u32; 4096];
    let mut sum = [[0u64; 3]; 4096];
    let mut total = [0u64; 3];
    let mut n = 0u64;
    for px in small.pixels() {
        let p = px.0;
        if p[3] < 128 {
            continue;
        }
        let (r, g, b) = (p[0] as u64, p[1] as u64, p[2] as u64);
        let idx = (((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4)) as usize;
        count[idx] += 1;
        sum[idx][0] += r;
        sum[idx][1] += g;
        sum[idx][2] += b;
        total[0] += r;
        total[1] += g;
        total[2] += b;
        n += 1;
    }
    if n == 0 {
        return [normalize_accent([128, 128, 128]); 3];
    }
    let mut scored: Vec<(f64, [u8; 3])> = Vec::new();
    for (i, &c) in count.iter().enumerate() {
        if c == 0 {
            continue;
        }
        let avg = [
            (sum[i][0] as f64 / c as f64) as u8,
            (sum[i][1] as f64 / c as f64) as u8,
            (sum[i][2] as f64 / c as f64) as u8,
        ];
        let mx = avg[0].max(avg[1]).max(avg[2]) as f64;
        let mn = avg[0].min(avg[1]).min(avg[2]) as f64;
        let saturation = if mx <= 0.0 { 0.0 } else { (mx - mn) / mx };
        scored.push((c as f64 * (0.15 + saturation), avg));
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let average = [
        (total[0] / n) as u8,
        (total[1] / n) as u8,
        (total[2] / n) as u8,
    ];
    let average = normalize_accent(average);
    let mut stops = [average, average, average];
    for (k, (_, color)) in scored.into_iter().take(3).enumerate() {
        stops[k] = normalize_accent(color);
    }
    stops
}

// Boost dark colors
fn normalize_accent([r, g, b]: [u8; 3]) -> [u8; 3] {
    let m = r.max(g).max(b);
    if m == 0 {
        return [85, 85, 85];
    }
    let s = (140.0 / m as f32).min(6.0);
    [
        (r as f32 * s).min(255.0) as u8,
        (g as f32 * s).min(255.0) as u8,
        (b as f32 * s).min(255.0) as u8,
    ]
}

// Grow small covers
pub fn upscale_to_fill(
    img: image::DynamicImage,
    cols: u16,
    rows: u16,
    font_w: u16,
    font_h: u16,
) -> image::DynamicImage {
    let (iw, ih) = (img.width().max(1) as f64, img.height().max(1) as f64);
    let target_w = cols.max(1) as f64 * font_w.max(1) as f64;
    let target_h = rows.max(1) as f64 * font_h.max(1) as f64;
    let scale = (target_w / iw).max(target_h / ih);
    if scale <= 1.0 {
        return img;
    }
    let (nw, nh) = (((iw * scale) as u32).max(1), ((ih * scale) as u32).max(1));
    if (nw as u64) * (nh as u64) > 16_000_000 {
        return img;
    }
    img.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
}

pub fn init_terminal_cell_size() {
    if PROBED_CELL.get().is_some() {
        return;
    }
    if let Some(cell) = probed_cell_size() {
        let _ = PROBED_CELL.set(cell);
    }
}

pub fn terminal_cell_size() -> (u16, u16) {
    if let Some(cell) = ioctl_cell_size() {
        return cell;
    }
    if let Some(cell) = PROBED_CELL.get().copied() {
        return cell;
    }
    (10, 20)
}

fn probed_cell_size() -> Option<(u16, u16)> {
    if let Some(cell) = ioctl_cell_size() {
        return Some(cell);
    }
    query_cell_size()
}

fn ioctl_cell_size() -> Option<(u16, u16)> {
    let ws = crossterm::terminal::window_size().ok()?;
    if ws.columns == 0 || ws.rows == 0 || ws.width == 0 || ws.height == 0 {
        return None;
    }
    let fw = ws.width / ws.columns;
    let fh = ws.height / ws.rows;
    if !(4..=64).contains(&fw) || !(4..=128).contains(&fh) {
        return None;
    }
    Some((fw, fh))
}

fn query_cell_size() -> Option<(u16, u16)> {
    let opts = ratatui_image::picker::cap_parser::QueryStdioOptions {
        timeout: Duration::from_millis(350),
        ..Default::default()
    };
    let picker = ratatui_image::picker::Picker::from_query_stdio_with_options(opts).ok()?;
    let fs = picker.font_size();
    if !(4..=64).contains(&fs.width) || !(4..=128).contains(&fs.height) {
        return None;
    }
    Some((fs.width, fs.height))
}

pub fn square_cover_cells(
    avail_cols: u16,
    avail_rows: u16,
    cell_w: u16,
    cell_h: u16,
) -> (u16, u16) {
    if avail_cols == 0 || avail_rows == 0 {
        return (0, 0);
    }
    let cw = cell_w.max(1) as u64;
    let ch = cell_h.max(1) as u64;
    let side = (avail_cols as u64 * cw).min(avail_rows as u64 * ch);
    if side == 0 {
        return (0, 0);
    }
    let gcd = {
        let (mut a, mut b) = (cw, ch);
        while b != 0 {
            let t = a % b;
            a = b;
            b = t;
        }
        a.max(1)
    };
    let lcm = cw / gcd * ch;
    let exact = side / lcm * lcm;
    if exact == 0 {
        let cols = (side / cw).max(1).min(avail_cols as u64) as u16;
        let rows = (side / ch).max(1).min(avail_rows as u64) as u16;
        return (cols, rows);
    }
    let cols = (exact / cw).min(avail_cols as u64) as u16;
    let rows = (exact / ch).min(avail_rows as u64) as u16;
    if cols == 0 || rows == 0 {
        return (0, 0);
    }
    (cols, rows)
}

// Centercrop any art to square
pub fn crop_to_square(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w == h {
        return img;
    }
    if w > h {
        let x = (w - h) / 2;
        img.crop_imm(x, 0, h, h)
    } else {
        let y = (h - w) / 2;
        img.crop_imm(0, y, w, w)
    }
}

// Crop wide thumbs
pub fn crop_landscape_to_square(img: image::DynamicImage) -> image::DynamicImage {
    crop_to_square(img)
}

fn remote_bytes(song: &Song) -> Option<Vec<u8>> {
    let url = song.webpage_url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let thumb = thumbnail_url(url)?;
    if thumb.len() > 2048 {
        return None;
    }
    fetch_bytes(&thumb)
}

fn thumbnail_url(page_url: &str) -> Option<String> {
    let mut child = std::process::Command::new("yt-dlp")
        .arg("--no-playlist")
        .arg("--skip-download")
        .arg("--print")
        .arg("thumbnail")
        .arg(page_url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(64 * 1024).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }
    let out = rx.recv_timeout(Duration::from_secs(2)).ok()?;
    let first = String::from_utf8_lossy(&out)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && l != &"NA")?
        .to_owned();
    if first.starts_with("http://") || first.starts_with("https://") {
        Some(first)
    } else {
        None
    }
}

fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
    let mut resp = ureq::get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .call()
        .ok()?;
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(12 * 1024 * 1024 + 1)
        .read_to_end(&mut body)
        .ok()?;
    if body.is_empty() || body.len() > 12 * 1024 * 1024 {
        return None;
    }
    if image::guess_format(&body).is_err() {
        return None;
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(webpage_url: &str, id: &str) -> Song {
        Song {
            id: id.to_owned(),
            title: "T".to_owned(),
            webpage_url: webpage_url.to_owned(),
            uploader: Some("A".to_owned()),
            duration: None,
            origin: None,
        }
    }

    #[test]
    fn song_key_is_stable_and_unique() {
        let a = song("u", "1");
        let b = song("u", "1");
        let c = song("u", "2");
        assert_eq!(song_key(&a), song_key(&b));
        assert_ne!(song_key(&a), song_key(&c));
    }

    #[test]
    fn local_path_missing_returns_none() {
        let s = song("/definitely/not/here.mp3", "/also/not/here.mp3");
        assert!(local_path_for(&s).is_none());
        assert!(embedded_for_song(&s).is_none());
    }

    #[test]
    fn local_path_finds_existing_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_string_lossy().to_string();
        let s = song(&path, &path);
        assert_eq!(
            local_path_for(&s).map(|p| p.to_string_lossy().to_string()),
            Some(path)
        );
        assert!(embedded_for_song(&s).is_none());
    }

    #[test]
    fn sidecar_cover_next_to_local_file_is_found() {
        use image::ImageEncoder;
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("song.mp3");
        std::fs::write(&audio, b"not really audio").unwrap();
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[200, 30, 90, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(dir.path().join("Cover.JPG"), &png).unwrap();
        let s = song(&audio.to_string_lossy(), &audio.to_string_lossy());
        assert_eq!(sidecar_bytes(&s), Some(png.clone()));
        assert_eq!(load_blocking(&s), Some(png));
    }

    #[test]
    fn remote_rejected_for_non_http() {
        let s = song("/local/file.mp3", "/local/file.mp3");
        assert!(remote_bytes(&s).is_none());
    }

    #[test]
    fn sonum_art_rejected_for_non_sonum_songs() {
        let s = song("https://www.youtube.com/watch?v=abc", "abc");
        assert!(sonum_art_bytes(&s).is_none());
    }

    #[test]
    fn sonum_art_rejects_path_traversal_ids() {
        let base = crate::sonum::load_sonum_config().primary().base_url();
        for evil in ["../etc/passwd", "a/b", "a\\b", "", "  "] {
            let s = song(&format!("{base}/tracks/x/stream"), evil);
            assert!(sonum_art_bytes(&s).is_none(), "id {evil:?} rejected");
        }
    }

    #[test]
    fn fetch_rejects_non_image_bytes() {
        assert!(fetch_bytes("http://invalid.invalid/cover.jpg").is_none());
    }

    #[test]
    fn landscape_thumbs_crop_to_centered_square() {
        let mut img = image::RgbaImage::new(160, 90);
        for (x, _, px) in img.enumerate_pixels_mut() {
            *px = if x < 35 {
                image::Rgba([120, 80, 20, 255])
            } else if x < 125 {
                image::Rgba([200, 10, 10, 255])
            } else {
                image::Rgba([120, 80, 20, 255])
            };
        }
        let cropped = crop_landscape_to_square(image::DynamicImage::ImageRgba8(img));
        assert_eq!((cropped.width(), cropped.height()), (90, 90));
        let rgba = cropped.to_rgba8();
        assert_eq!(rgba.get_pixel(45, 45).0, [200, 10, 10, 255]);
        assert_eq!(rgba.get_pixel(0, 0).0, [200, 10, 10, 255]);

        let sq = image::DynamicImage::ImageRgba8(image::RgbaImage::new(90, 90));
        let sq = crop_landscape_to_square(sq);
        assert_eq!((sq.width(), sq.height()), (90, 90));
        let tall = image::DynamicImage::ImageRgba8(image::RgbaImage::new(90, 160));
        let tall = crop_landscape_to_square(tall);
        assert_eq!((tall.width(), tall.height()), (90, 90));
        let wide = image::DynamicImage::ImageRgba8(image::RgbaImage::new(100, 90));
        let wide = crop_to_square(wide);
        assert_eq!((wide.width(), wide.height()), (90, 90));
    }

    #[test]
    fn square_cells_stay_pixel_exact_on_any_font() {
        for (cw, ch) in [(8, 16), (10, 20), (9, 18), (9, 17), (12, 24)] {
            for (acols, arows) in [(60, 20), (100, 30), (40, 40), (80, 25)] {
                let (cols, rows) = square_cover_cells(acols, arows, cw, ch);
                assert!(cols <= acols && rows <= arows, "fits {cw}x{ch}");
                assert!(cols > 0 && rows > 0, "non-empty {cw}x{ch}");
                assert_eq!(
                    cols as u64 * cw as u64,
                    rows as u64 * ch as u64,
                    "square pixels for cell {cw}x{ch} in {acols}x{arows}"
                );
            }
        }
        assert_eq!((square_cover_cells(0, 20, 8, 16)), (0, 0));
        assert_eq!((square_cover_cells(20, 0, 8, 16)), (0, 0));
    }

    #[test]
    fn terminal_cell_falls_back_to_two_to_one() {
        let (w, h) = terminal_cell_size();
        assert!(w >= 4 && h >= 4, "sane {w}x{h}");
    }

    #[test]
    fn upscale_to_fill_grows_small_sonum_thumbs() {
        let small = image::DynamicImage::ImageRgba8(image::RgbaImage::new(120, 120));
        let grown = upscale_to_fill(small, 60, 20, 8, 16);
        assert!(grown.width() >= 480 && grown.height() >= 320);
        assert_eq!(
            (grown.width(), grown.height()),
            (480, 480),
            "square stays square"
        );
        let big = image::DynamicImage::ImageRgba8(image::RgbaImage::new(1280, 720));
        let kept = upscale_to_fill(big, 60, 20, 8, 16);
        assert_eq!((kept.width(), kept.height()), (1280, 720));
    }

    #[test]
    fn palette3_collects_three_vivid_hues() {
        let mut img = image::RgbaImage::new(90, 90);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = if y < 30 {
                image::Rgba([220, 20, 20, 255])
            } else if y < 60 {
                image::Rgba([20, 220, 20, 255])
            } else if x < 45 {
                image::Rgba([20, 20, 220, 255])
            } else {
                image::Rgba([15, 15, 15, 255])
            };
        }
        let stops = palette3(&image::DynamicImage::ImageRgba8(img));
        let has_hue = |want: usize| {
            stops
                .iter()
                .any(|c| c[want] > 100 && c[(want + 1) % 3] < 90 && c[(want + 2) % 3] < 90)
        };
        assert!(has_hue(0), "red present: {stops:?}");
        assert!(has_hue(1), "green present: {stops:?}");
        assert!(has_hue(2), "blue present: {stops:?}");
    }

    #[test]
    fn palette3_normalizes_dark_covers() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            40,
            40,
            image::Rgba([12, 8, 30, 255]),
        ));
        let stops = palette3(&img);
        let m = stops[0].iter().max().unwrap();
        assert!(*m >= 100, "boosted visible: {stops:?}");
    }

    #[test]
    fn palette3_handles_flat_gray() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            40,
            40,
            image::Rgba([120, 120, 120, 255]),
        ));
        let stops = palette3(&img);
        for c in &stops {
            assert!(
                (c[0] as i16 - c[1] as i16).abs() < 25 && (c[1] as i16 - c[2] as i16).abs() < 25,
                "near gray: {stops:?}"
            );
        }
    }

    #[test]
    fn decode_cover_roundtrips_png() {
        use image::ImageEncoder;
        let mut img = image::RgbaImage::new(64, 48);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgba([(x * 4) as u8, (y * 5) as u8, 128, 255]);
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(img.as_raw(), 64, 48, image::ExtendedColorType::Rgba8)
            .unwrap();
        let decoded = decode_cover(&png).expect("decodable");
        assert_eq!((decoded.width(), decoded.height()), (48, 48));
        assert!(decode_cover(b"definitely not an image").is_none());
    }

    #[test]
    fn cover_backend_cycles_through_all_modes() {
        use super::CoverBackend;
        let start = CoverBackend::Halfblocks;
        assert_eq!(start.cycle(1), CoverBackend::Gradient);
        assert_eq!(start.cycle(-1), CoverBackend::Auto);
        assert_eq!(CoverBackend::Auto.cycle(1), CoverBackend::Halfblocks);
        assert_eq!(CoverBackend::Kitty.cycle(1), CoverBackend::Sixel);
        assert_eq!(CoverBackend::Sixel.cycle(-1), CoverBackend::Kitty);
    }

    #[test]
    fn cover_backend_parses_known_names() {
        use super::CoverBackend;
        assert_eq!(
            "kitty".parse::<CoverBackend>().unwrap(),
            CoverBackend::Kitty
        );
        assert_eq!(
            "SIXEL".parse::<CoverBackend>().unwrap(),
            CoverBackend::Sixel
        );
        assert_eq!(
            "gradient".parse::<CoverBackend>().unwrap(),
            CoverBackend::Gradient
        );
        assert_eq!(
            "halfblocks".parse::<CoverBackend>().unwrap(),
            CoverBackend::Halfblocks
        );
        assert!("nope".parse::<CoverBackend>().is_err());
    }

    #[test]
    fn cover_backend_gradient_flag_marks_only_legacy_solid() {
        use super::CoverBackend;
        assert!(!CoverBackend::Halfblocks.uses_gradient());
        for backend in [
            CoverBackend::Gradient,
            CoverBackend::Kitty,
            CoverBackend::Sixel,
            CoverBackend::Auto,
        ] {
            assert!(backend.uses_gradient(), "{backend:?} shades");
        }
    }

    #[test]
    fn encode_cover_builds_every_backend() {
        use super::{CoverBackend, encode_cover};
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([200, 30, 90, 255]),
        ));
        for backend in [
            CoverBackend::Halfblocks,
            CoverBackend::Gradient,
            CoverBackend::Kitty,
            CoverBackend::Sixel,
            CoverBackend::Auto,
        ] {
            let proto = encode_cover(img.clone(), 20, 10, 8, 16, backend);
            assert!(proto.is_some(), "{backend:?} encodes");
            let size = proto.unwrap().size();
            assert_eq!((size.width, size.height), (20, 10), "{backend:?} fits");
        }
        assert!(encode_cover(img, 0, 10, 8, 16, CoverBackend::Auto).is_none());
    }
}
