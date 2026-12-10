use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Exact Win32 overlay window extended & base style constants extracted from `codex-computer-use.exe`.
pub const EX_STYLE_LAYERED_OVERLAY: u32 = 0x0808_00A8;
pub const EX_STYLE_DCOMP_OVERLAY: u32 = 0x0820_00A8;
pub const EX_STYLE_WINDOW_CURSOR: u32 = 0x0820_00A0;
pub const STYLE_POPUP: u32 = 0x8000_0000;
pub const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;

/// Embedded 373,904-byte 44.1 kHz 24-bit stereo WAV (`RCDATA/APPSHOT_WAVE/1033`) from `codex-computer-use-swift.exe`.
pub const APPSHOT_WAVE_WAV: &[u8] = include_bytes!("../assets/appshot_wave.wav");

/// Audio capture output format constants (24 kHz, 2-channel stereo, 16-bit signed LE PCM WAV).
pub const AUDIO_SAMPLE_RATE: u32 = 24_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_BITS_PER_SAMPLE: u16 = 16;
pub const AUDIO_BLOCK_ALIGN: u16 = 4;
pub const AUDIO_AVG_BYTES_PER_SEC: u32 = 96_000;
pub const AUDIO_MIN_DURATION_MS: u64 = 100;
pub const AUDIO_MAX_DURATION_MS: u64 = 300_000;

/// Direct2D path segment used to render the virtual cursor overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CursorPathSegment {
    BeginFigure(f32, f32),
    LineTo(f32, f32),
    CubicBezier {
        c1: (f32, f32),
        c2: (f32, f32),
        end: (f32, f32),
    },
    Close,
}

/// Exact normalized Direct2D virtual cursor path extracted from `codex-computer-use.exe`.
pub const VIRTUAL_CURSOR_PATH: &[CursorPathSegment] = &[
    CursorPathSegment::BeginFigure(0.00599, 0.15864),
    CursorPathSegment::CubicBezier {
        c1: (-0.02364, 0.06456),
        c2: (0.06169, -0.02474),
        end: (0.15158, 0.00627),
    },
    CursorPathSegment::LineTo(0.87634, 0.25652),
    CursorPathSegment::CubicBezier {
        c1: (0.97594, 0.29096),
        c2: (0.98340, 0.43547),
        end: (0.88794, 0.48095),
    },
    CursorPathSegment::LineTo(0.59343, 0.62108),
    CursorPathSegment::LineTo(0.45955, 0.92925),
    CursorPathSegment::CubicBezier {
        c1: (0.41611, 1.02925),
        c2: (0.27801, 1.02146),
        end: (0.24510, 0.91717),
    },
    CursorPathSegment::LineTo(0.00599, 0.15864),
    CursorPathSegment::Close,
];

/// Scale the normalized Direct2D cursor geometry to a target cursor size in pixels.
pub fn scaled_virtual_cursor_path(size_px: f32) -> Vec<CursorPathSegment> {
    VIRTUAL_CURSOR_PATH
        .iter()
        .map(|seg| match *seg {
            CursorPathSegment::BeginFigure(x, y) => {
                CursorPathSegment::BeginFigure(x * size_px, y * size_px)
            }
            CursorPathSegment::LineTo(x, y) => CursorPathSegment::LineTo(x * size_px, y * size_px),
            CursorPathSegment::CubicBezier { c1, c2, end } => CursorPathSegment::CubicBezier {
                c1: (c1.0 * size_px, c1.1 * size_px),
                c2: (c2.0 * size_px, c2.1 * size_px),
                end: (end.0 * size_px, end.1 * size_px),
            },
            CursorPathSegment::Close => CursorPathSegment::Close,
        })
        .collect()
}

/// Overlay configuration loaded from `<CODEX_HOME>/computer-use/config.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(default)]
    pub strings: HashMap<String, String>,
}

impl OverlayConfig {
    /// Resolve default `CODEX_HOME` (`CODEX_HOME` env var, or `$HOME/.codex`, or `%USERPROFILE%\.codex`).
    pub fn default_codex_home() -> PathBuf {
        if let Ok(home) = std::env::var("CODEX_HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(".codex");
        }
        std::env::temp_dir().join(".codex")
    }

    pub fn config_path(codex_home: &Path) -> PathBuf {
        codex_home.join("computer-use").join("config.json")
    }

    /// Load `<codex_home>/computer-use/config.json`, returning `Default` if the file does not exist.
    pub fn load_from_codex_home(codex_home: &Path) -> Result<Self, anyhow::Error> {
        let path = Self::config_path(codex_home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&path)?;
        let parsed: Self = serde_json::from_str(&raw)?;
        Ok(parsed)
    }

    pub fn localized_string<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.strings.get(key).map(String::as_str).unwrap_or(fallback)
    }
}

/// Validate audio recording duration in milliseconds (`100..=300_000` ms).
pub fn validate_audio_duration_ms(duration_ms: u64) -> Result<u64, String> {
    if !(AUDIO_MIN_DURATION_MS..=AUDIO_MAX_DURATION_MS).contains(&duration_ms) {
        return Err(format!(
            "Audio recording duration must be between {AUDIO_MIN_DURATION_MS} and {AUDIO_MAX_DURATION_MS} ms, got {duration_ms}"
        ));
    }
    Ok(duration_ms)
}

/// Encode interleaved stereo 16-bit signed LE PCM samples into a 24 kHz stereo WAV byte buffer.
///
/// Header parameters:
/// - `wFormatTag = 1` (PCM)
/// - `nChannels = 2`
/// - `nSamplesPerSec = 24000`
/// - `nAvgBytesPerSec = 96000`
/// - `nBlockAlign = 4`
/// - `wBitsPerSample = 16`
pub fn encode_pcm_wav_24khz_stereo_i16(interleaved_samples: &[i16]) -> Result<Vec<u8>, String> {
    if interleaved_samples.len() % usize::from(AUDIO_CHANNELS) != 0 {
        return Err("Interleaved stereo PCM sample count must be even".to_string());
    }

    let data_bytes_len = interleaved_samples
        .len()
        .checked_mul(2)
        .ok_or_else(|| "Audio sample buffer overflow".to_string())?;
    let data_size = u32::try_from(data_bytes_len)
        .map_err(|_| "Audio data exceeds 4 GiB RIFF WAV limit".to_string())?;
    let riff_chunk_size = 36u32
        .checked_add(data_size)
        .ok_or_else(|| "WAV RIFF chunk size overflow".to_string())?;

    let mut out = Vec::with_capacity(44 + data_bytes_len);
    // RIFF header
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_chunk_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    // fmt  chunk
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // Subchunk1Size (PCM = 16)
    out.extend_from_slice(&1u16.to_le_bytes()); // wFormatTag = WAVE_FORMAT_PCM
    out.extend_from_slice(&AUDIO_CHANNELS.to_le_bytes()); // nChannels = 2
    out.extend_from_slice(&AUDIO_SAMPLE_RATE.to_le_bytes()); // nSamplesPerSec = 24000
    out.extend_from_slice(&AUDIO_AVG_BYTES_PER_SEC.to_le_bytes()); // nAvgBytesPerSec = 96000
    out.extend_from_slice(&AUDIO_BLOCK_ALIGN.to_le_bytes()); // nBlockAlign = 4
    out.extend_from_slice(&AUDIO_BITS_PER_SAMPLE.to_le_bytes()); // wBitsPerSample = 16
    // data chunk
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());

    for &sample in interleaved_samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }

    Ok(out)
}
