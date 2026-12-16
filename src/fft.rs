use rustfft::{FftPlanner, num_complex::Complex};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
#[derive(Debug)]
pub struct FftState {
    pub bands: Vec<f64>,
    pub running: bool,
    pub stopped: bool,
}
const NUM_BANDS: usize = 32;
const USABLE_BINS: usize = 512;
const MPV_CLIENT_NAME: &str = "rs-pug";
const STREAM_CHECK_INTERVAL: Duration = Duration::from_millis(250);

fn parse_sink_input_index(text: &str) -> Option<u32> {
    let mut current_index = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            current_index = rest.trim().parse().ok();
        } else if is_mpv_client_name(trimmed) && current_index.is_some() {
            return current_index;
        }
    }
    None
}

fn is_mpv_client_name(line: &str) -> bool {
    let Some(sep) = line.find(['=', ':']) else {
        return false;
    };
    let key = line[..sep].trim().to_ascii_lowercase();
    if key != "application.name" && key != "application name" {
        return false;
    }
    line[sep + 1..].trim().trim_matches('"') == MPV_CLIENT_NAME
}

async fn find_mpv_sink_input_index() -> Option<u32> {
    let output = Command::new("pactl")
        .args(["list", "sink-inputs"])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_sink_input_index(&String::from_utf8_lossy(&output.stdout))
}

fn is_stopped(state: &Arc<Mutex<FftState>>) -> bool {
    state.lock().map(|s| s.stopped).unwrap_or(true)
}

fn mark_stopped(state: &Arc<Mutex<FftState>>) {
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    s.stopped = true;
    s.running = false;
    s.bands.fill(0.0);
}

fn set_running(state: &Arc<Mutex<FftState>>, running: bool) {
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if !running {
        s.bands.fill(0.0);
    }
    s.running = running;
}

pub fn start_fft_monitor() -> Arc<Mutex<FftState>> {
    let state = Arc::new(Mutex::new(FftState {
        bands: vec![0.0; NUM_BANDS],
        running: false,
        stopped: false,
    }));
    let state_clone = Arc::clone(&state);
    tokio::spawn(async move {
        if Command::new("pactl")
            .arg("--version")
            .output()
            .await
            .map(|o| !o.status.success())
            .unwrap_or(true)
        {
            log::warn!("fft: pactl not available, mpv stream cannot be found");
            mark_stopped(&state_clone);
            return;
        }
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(1024);
        let mut spawn_warned = false;
        loop {
            if is_stopped(&state_clone) {
                return;
            }
            let idx = loop {
                if is_stopped(&state_clone) {
                    return;
                }
                if let Some(idx) = find_mpv_sink_input_index().await {
                    break idx;
                }
                set_running(&state_clone, false);
                tokio::time::sleep(STREAM_CHECK_INTERVAL).await;
            };
            let mut child = match Command::new("parec")
                .args([
                    "--format=s16le",
                    "--channels=1",
                    "--rate=44100",
                    "--latency-msec=50",
                    &format!("--monitor-stream={idx}"),
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    spawn_warned = false;
                    child
                }
                Err(err) => {
                    if !spawn_warned {
                        log::warn!("fft: cannot start parec exclusive capture: {err}");
                        spawn_warned = true;
                    }
                    tokio::time::sleep(STREAM_CHECK_INTERVAL).await;
                    continue;
                }
            };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill().await;
                tokio::time::sleep(STREAM_CHECK_INTERVAL).await;
                continue;
            };
            let mut band_peaks: [f32; NUM_BANDS] = [1e-3; NUM_BANDS];
            let mut smoothed = vec![0.0f64; NUM_BANDS];
            set_running(&state_clone, true);
            let mut buffer = [0u8; 2048];
            let mut filled = 0usize;
            let mut last_checked = Instant::now();
            loop {
                match tokio::time::timeout(
                    STREAM_CHECK_INTERVAL,
                    stdout.read(&mut buffer[filled..]),
                )
                .await
                {
                    Ok(Ok(0)) | Ok(Err(_)) => break,
                    Ok(Ok(n)) => filled += n,
                    Err(_) => {
                        // a dead link can stall reads instead of erroring, the check has to run anyway
                        last_checked = Instant::now();
                        if is_stopped(&state_clone)
                            || find_mpv_sink_input_index().await != Some(idx)
                        {
                            break;
                        }
                        continue;
                    }
                }
                if filled < buffer.len() {
                    continue;
                }
                filled = 0;
                // dead monitor streams fall back to the default source instead of closing parec
                if last_checked.elapsed() >= STREAM_CHECK_INTERVAL {
                    last_checked = Instant::now();
                    if is_stopped(&state_clone) || find_mpv_sink_input_index().await != Some(idx) {
                        break;
                    }
                }
                let mut input: Vec<Complex<f32>> = buffer
                    .chunks_exact(2)
                    .map(|chunk| {
                        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
                        Complex {
                            re: sample,
                            im: 0.0,
                        }
                    })
                    .collect();
                if input.len() == 1024 {
                    fft.process(&mut input);
                    let mut raw_bands = [0.0f32; NUM_BANDS];
                    let mut lower_bin = 1usize;
                    for (i, band) in raw_bands.iter_mut().enumerate() {
                        let frac = (i + 1) as f32 / NUM_BANDS as f32;
                        let target = (USABLE_BINS as f32).powf(frac).round() as usize;
                        let upper_bin = target.max(lower_bin + 1).min(USABLE_BINS);
                        let mut sum = 0.0f32;
                        let mut count = 0usize;
                        for bin in lower_bin..upper_bin {
                            if bin < input.len() {
                                sum += input[bin].norm();
                                count += 1;
                            }
                        }
                        *band = if count > 0 { sum / count as f32 } else { 0.0 };
                        lower_bin = upper_bin;
                    }
                    for i in 0..NUM_BANDS {
                        band_peaks[i] = (band_peaks[i] * 0.995).max(raw_bands[i]).max(1e-3);
                        let ratio = (raw_bands[i] / band_peaks[i]).clamp(0.0, 1.0);
                        let normalized = (ratio.powf(1.5) * 0.9) as f64;
                        if normalized > smoothed[i] {
                            smoothed[i] = smoothed[i] * 0.45 + normalized * 0.55;
                        } else {
                            smoothed[i] = smoothed[i] * 0.85 + normalized * 0.15;
                        }
                    }
                    {
                        let mut s = state_clone.lock().unwrap_or_else(|e| e.into_inner());
                        s.bands = smoothed.clone();
                    }
                }
            }
            set_running(&state_clone, false);
            let _ = child.kill().await;
            tokio::time::sleep(STREAM_CHECK_INTERVAL).await;
        }
    });
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_finds_rspug_stream() {
        let sample = "Sink Input #7\n\tDriver: protocol-native.c\n\tApplication Name: rs-pug\n\tProperties:\n\t\tapplication.name = \"rs-pug\"\n\t\tapplication.process.binary = \"mpv\"\nSink Input #9\n\tApplication Name: Firefox\n";
        assert_eq!(parse_sink_input_index(sample), Some(7));
    }

    #[test]
    fn parse_ignores_other_apps() {
        let sample =
            "Sink Input #3\n\tApplication Name: Firefox\n\t\tapplication.name = \"Firefox\"\n";
        assert_eq!(parse_sink_input_index(sample), None);
    }

    #[test]
    fn parse_ignores_lookalike_app_names() {
        let sample = "Sink Input #3\n\tapplication.name = \"rs-pug-clone\"\nSink Input #7\n\tapplication.name = \"rs-pug\"\n";
        assert_eq!(parse_sink_input_index(sample), Some(7));
    }

    #[test]
    fn parse_finds_unquoted_application_name() {
        let sample = "Sink Input #5\n\tApplication Name: rs-pug\n";
        assert_eq!(parse_sink_input_index(sample), Some(5));
    }

    #[test]
    fn parse_empty_output_returns_none() {
        assert_eq!(parse_sink_input_index(""), None);
        assert_eq!(parse_sink_input_index("no sink inputs\n"), None);
    }

    #[test]
    fn parse_ignores_app_line_before_first_sink_input() {
        let sample =
            "application.name = \"rs-pug\"\nSink Input #7\n\tapplication.name = \"Firefox\"\n";
        assert_eq!(parse_sink_input_index(sample), None);
    }

    #[test]
    fn parse_finds_rs_pug_after_other_apps() {
        let sample = "Sink Input #3\n\tapplication.name = \"Firefox\"\nSink Input #7\n\tapplication.name = \"rs-pug\"\n";
        assert_eq!(parse_sink_input_index(sample), Some(7));
    }

    #[test]
    fn parse_ignores_similar_property_names() {
        let sample = "Sink Input #3\n\tapplication.namex = \"rs-pug\"\n\tapplication.icon_name = \"rs-pug\"\n";
        assert_eq!(parse_sink_input_index(sample), None);
    }

    #[test]
    fn parse_ignores_prefixed_and_suffixed_app_names() {
        let sample = "Sink Input #3\n\tapplication.name = \"xrs-pug\"\nSink Input #4\n\tapplication.name = \"rs-pug2\"\n";
        assert_eq!(parse_sink_input_index(sample), None);
    }

    #[test]
    fn parse_property_name_is_case_insensitive() {
        let sample = "Sink Input #5\n\tAPPLICATION.NAME = \"rs-pug\"\n";
        assert_eq!(parse_sink_input_index(sample), Some(5));
    }
}
