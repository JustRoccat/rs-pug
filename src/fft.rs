use rustfft::{FftPlanner, num_complex::Complex};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::process::Command;
#[derive(Debug)]
pub struct FftState {
    pub bands: Vec<f64>,
    pub running: bool,
}
const NUM_BANDS: usize = 32;
const USABLE_BINS: usize = 512;
const MPV_CLIENT_NAME: &str = "rs-pug";

fn parse_sink_input_index(text: &str) -> Option<u32> {
    let mut current_index = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            current_index = rest.trim().parse().ok();
        } else if (trimmed.to_lowercase().starts_with("application.name")
            || trimmed.to_lowercase().starts_with("application name:"))
            && trimmed.contains(MPV_CLIENT_NAME)
        {
            if let Some(idx) = current_index {
                return Some(idx);
            }
        }
    }
    None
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
            return;
        }
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(1024);
        loop {
            let idx = loop {
                if let Some(idx) = find_mpv_sink_input_index().await {
                    break idx;
                }
                set_running(&state_clone, false);
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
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
                Ok(child) => child,
                Err(err) => {
                    log::warn!("fft: cannot start parec exclusive capture: {err}");
                    return;
                }
            };
            let mut band_peaks: [f32; NUM_BANDS] = [1e-3; NUM_BANDS];
            let mut smoothed = vec![0.0f64; NUM_BANDS];
            set_running(&state_clone, true);
            let mut stdout = match child.stdout.take() {
                Some(s) => BufReader::new(s),
                None => continue,
            };
            let mut buffer = [0u8; 2048];
            while stdout.read_exact(&mut buffer).await.is_ok() {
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
}
