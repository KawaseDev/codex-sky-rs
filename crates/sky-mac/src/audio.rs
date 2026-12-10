//! 24 kHz, 2-channel stereo, 16-bit signed LE PCM WAV encoder and recording session manager.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::ipc::{MacIpcError, MacServerErrorCode};

/// Exact sample rate (`24 kHz`).
pub const AUDIO_SAMPLE_RATE: u32 = 24_000;
/// Exact channel count (`2` = stereo).
pub const AUDIO_CHANNELS: u16 = 2;
/// Exact bits per sample (`16`-bit signed LE PCM).
pub const AUDIO_BITS_PER_SAMPLE: u16 = 16;
/// Block align (`channels * bytes_per_sample = 4`).
pub const AUDIO_BLOCK_ALIGN: u16 = AUDIO_CHANNELS * (AUDIO_BITS_PER_SAMPLE / 8);
/// Average bytes per second (`nAvgBytesPerSec = 24_000 * 2 * 2 = 96_000`).
pub const AUDIO_BYTE_RATE: u32 = AUDIO_SAMPLE_RATE * (AUDIO_BLOCK_ALIGN as u32);
/// Standard PCM RIFF/WAVE header length in bytes.
pub const WAV_HEADER_BYTES: usize = 44;

/// Minimum allowed recording duration in milliseconds (`100 ms`).
pub const MIN_RECORDING_DURATION_MS: u64 = 100;
/// Maximum allowed recording duration in milliseconds (`300_000 ms` = 5 min).
pub const MAX_RECORDING_DURATION_MS: u64 = 300_000;
/// Default recording duration in milliseconds (`60_000 ms` = 1 min).
pub const DEFAULT_RECORDING_DURATION_MS: u64 = 60_000;

/// Validate `max_duration_ms` against `100..=300_000` (default `60_000`).
pub fn validate_recording_duration_ms(max_duration_ms: Option<u64>) -> Result<u64, MacIpcError> {
    let ms = max_duration_ms.unwrap_or(DEFAULT_RECORDING_DURATION_MS);
    if !(MIN_RECORDING_DURATION_MS..=MAX_RECORDING_DURATION_MS).contains(&ms) {
        return Err(MacIpcError::new(
            MacServerErrorCode::InvalidAudioRecordingDuration,
            format!(
                "maxDurationMs must be between {MIN_RECORDING_DURATION_MS} and {MAX_RECORDING_DURATION_MS}, got {ms}"
            ),
        ));
    }
    Ok(ms)
}

/// Encode interleaved stereo `i16` samples at 24 kHz into a 44-byte RIFF/WAVE PCM buffer.
pub fn encode_wav_24khz_stereo_i16(samples: &[i16]) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    encode_wav_from_pcm_bytes(&pcm)
}

/// Wrap raw 16-bit signed LE stereo 24 kHz PCM bytes with a standard 44-byte RIFF/WAVE header.
pub fn encode_wav_from_pcm_bytes(pcm_bytes: &[u8]) -> Vec<u8> {
    let data_len = u32::try_from(pcm_bytes.len()).unwrap_or(u32::MAX - 36);
    let riff_size = data_len.saturating_add(36);

    let mut out = Vec::with_capacity(WAV_HEADER_BYTES + pcm_bytes.len());
    // RIFF header (12 bytes)
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    // fmt  subchunk (24 bytes)
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // Subchunk1Size = 16 for PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = 1 (PCM)
    out.extend_from_slice(&AUDIO_CHANNELS.to_le_bytes()); // NumChannels = 2
    out.extend_from_slice(&AUDIO_SAMPLE_RATE.to_le_bytes()); // SampleRate = 24000
    out.extend_from_slice(&AUDIO_BYTE_RATE.to_le_bytes()); // ByteRate = 96000
    out.extend_from_slice(&AUDIO_BLOCK_ALIGN.to_le_bytes()); // BlockAlign = 4
    out.extend_from_slice(&AUDIO_BITS_PER_SAMPLE.to_le_bytes()); // BitsPerSample = 16
    // data subchunk header (8 bytes)
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    // PCM payload
    out.extend_from_slice(&pcm_bytes[..data_len as usize]);
    out
}

/// Ownership metadata (`sessionID`, `turnID`, `senderPID`) for an active audio recording.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRecordingOwner {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_pid: Option<u32>,
}

impl AudioRecordingOwner {
    /// Returns true if `caller` is authorized to stop a recording owned by `self`.
    pub fn matches(&self, caller: &Self) -> bool {
        if let (Some(a), Some(b)) = (&self.session_id, &caller.session_id) {
            if a != b {
                return false;
            }
        } else if self.session_id.is_some() != caller.session_id.is_some()
            && caller.session_id.is_some()
        {
            return false;
        }

        if let (Some(a), Some(b)) = (&self.turn_id, &caller.turn_id) {
            if a != b {
                return false;
            }
        }

        if let (Some(a), Some(b)) = (self.sender_pid, caller.sender_pid) {
            if a != b {
                return false;
            }
        }

        true
    }
}

/// Metadata returned when starting an audio recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRecordingStarted {
    pub recording_id: String,
    pub max_duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
}

/// Metadata returned when stopping an audio recording and writing the WAV file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRecordingResult {
    pub url: String,
    pub filepath: String,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone)]
struct ActiveAudioRecording {
    recording_id: String,
    owner: AudioRecordingOwner,
    max_duration_ms: u64,
    started_at: Instant,
}

/// Tracks active audio recording ownership, duration limits, and WAV file creation.
#[derive(Debug)]
pub struct AudioRecorderManager {
    output_dir: PathBuf,
    active: Option<ActiveAudioRecording>,
}

impl AudioRecorderManager {
    pub fn new(output_dir: PathBuf) -> Self {
        Self {
            output_dir,
            active: None,
        }
    }

    pub fn output_dir(&self) -> &Path {
        &self.output_dir
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_owner(&self) -> Option<&AudioRecordingOwner> {
        self.active.as_ref().map(|a| &a.owner)
    }

    pub fn start_recording(
        &mut self,
        owner: AudioRecordingOwner,
        max_duration_ms: Option<u64>,
    ) -> Result<AudioRecordingStarted, MacIpcError> {
        let validated_ms = validate_recording_duration_ms(max_duration_ms)?;
        if self.active.is_some() {
            return Err(MacIpcError::new(
                MacServerErrorCode::AudioRecordingAlreadyActive,
                "An audio recording is already in progress",
            ));
        }

        let recording_id = Uuid::new_v4().to_string();
        self.active = Some(ActiveAudioRecording {
            recording_id: recording_id.clone(),
            owner,
            max_duration_ms: validated_ms,
            started_at: Instant::now(),
        });

        Ok(AudioRecordingStarted {
            recording_id,
            max_duration_ms: validated_ms,
            sample_rate: AUDIO_SAMPLE_RATE,
            channels: AUDIO_CHANNELS,
        })
    }

    /// Stop the active recording, validate ownership, encode 24 kHz stereo 16-bit WAV,
    /// write `sky-computer-audio-<UUID>.wav`, and return its `file://` URL.
    pub fn stop_recording(
        &mut self,
        caller: &AudioRecordingOwner,
        samples: &[i16],
    ) -> Result<AudioRecordingResult, MacIpcError> {
        let Some(active) = self.active.as_ref() else {
            return Err(MacIpcError::new(
                MacServerErrorCode::NoActiveAudioRecording,
                "No active audio recording to stop",
            ));
        };

        if !active.owner.matches(caller) {
            return Err(MacIpcError::new(
                MacServerErrorCode::AudioRecordingOwnerMismatch,
                "Audio recording belongs to a different session, turn, or sender PID",
            ));
        }

        let active = self.active.take().expect("checked active");
        let elapsed_ms = active
            .started_at
            .elapsed()
            .as_millis()
            .min(active.max_duration_ms as u128) as u64;

        std::fs::create_dir_all(&self.output_dir).map_err(|err| {
            MacIpcError::new(
                MacServerErrorCode::AudioCaptureFailed,
                format!(
                    "Failed to create audio output dir '{}': {err}",
                    self.output_dir.display()
                ),
            )
        })?;

        let filename = format!("sky-computer-audio-{}.wav", active.recording_id);
        let filepath = self.output_dir.join(filename);
        let wav_bytes = encode_wav_24khz_stereo_i16(samples);

        std::fs::write(&filepath, &wav_bytes).map_err(|err| {
            MacIpcError::new(
                MacServerErrorCode::AudioCaptureFailed,
                format!("Failed to write WAV file '{}': {err}", filepath.display()),
            )
        })?;

        let canonical = std::fs::canonicalize(&filepath).unwrap_or_else(|_| filepath.clone());
        let file_url = Url::from_file_path(&canonical).map_err(|()| {
            MacIpcError::new(
                MacServerErrorCode::AudioCaptureFailed,
                format!("Failed to convert '{}' to file:// URL", canonical.display()),
            )
        })?;

        let sample_frames = (samples.len() / AUDIO_CHANNELS as usize) as u64;
        let sample_duration_ms = sample_frames * 1000 / AUDIO_SAMPLE_RATE as u64;
        let duration_ms = sample_duration_ms.max(elapsed_ms);

        Ok(AudioRecordingResult {
            url: file_url.to_string(),
            filepath: canonical.to_string_lossy().into_owned(),
            duration_ms,
            sample_rate: AUDIO_SAMPLE_RATE,
            channels: AUDIO_CHANNELS,
        })
    }

    /// Abort any active recording associated with an ending turn.
    pub fn abort_for_turn(&mut self, session_id: Option<&str>, turn_id: Option<&str>) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        let session_match = match (session_id, active.owner.session_id.as_deref()) {
            (Some(a), Some(b)) => a == b,
            (None, _) => true,
            _ => false,
        };
        let turn_match = match (turn_id, active.owner.turn_id.as_deref()) {
            (Some(a), Some(b)) => a == b,
            (None, _) => true,
            _ => false,
        };
        if session_match && turn_match {
            self.active = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_exact_24khz_stereo_16bit_wav_header() {
        // 4 stereo frames = 8 i16 samples = 16 PCM bytes
        let samples: [i16; 8] = [0, 1000, -1000, 32767, -32768, 42, -42, 0];
        let wav = encode_wav_24khz_stereo_i16(&samples);

        assert_eq!(wav.len(), 44 + 16);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 16);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 2); // stereo
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 96_000); // nAvgBytesPerSec
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 4); // block align
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16); // bits per sample
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 16);
        assert_eq!(i16::from_le_bytes(wav[46..48].try_into().unwrap()), 1000);
    }

    #[test]
    fn validates_duration_and_enforces_owner_matching() {
        assert_eq!(validate_recording_duration_ms(None).unwrap(), 60_000);
        assert_eq!(validate_recording_duration_ms(Some(100)).unwrap(), 100);
        assert_eq!(
            validate_recording_duration_ms(Some(300_000)).unwrap(),
            300_000
        );
        assert_eq!(
            validate_recording_duration_ms(Some(99)).unwrap_err().code,
            MacServerErrorCode::InvalidAudioRecordingDuration
        );
        assert_eq!(
            validate_recording_duration_ms(Some(300_001))
                .unwrap_err()
                .code,
            MacServerErrorCode::InvalidAudioRecordingDuration
        );

        let dir = tempfile::tempdir().unwrap();
        let mut mgr = AudioRecorderManager::new(dir.path().to_path_buf());

        let owner_a = AudioRecordingOwner {
            session_id: Some("sess-1".to_string()),
            turn_id: Some("turn-1".to_string()),
            sender_pid: Some(4242),
        };
        let owner_b = AudioRecordingOwner {
            session_id: Some("sess-2".to_string()),
            turn_id: Some("turn-1".to_string()),
            sender_pid: Some(4242),
        };

        let started = mgr.start_recording(owner_a.clone(), Some(5_000)).unwrap();
        assert_eq!(started.max_duration_ms, 5_000);

        let wrong_owner = mgr.stop_recording(&owner_b, &[0i16; 4]).unwrap_err();
        assert_eq!(
            wrong_owner.code,
            MacServerErrorCode::AudioRecordingOwnerMismatch
        );

        let stopped = mgr.stop_recording(&owner_a, &[100i16, -100, 200, -200]).unwrap();
        assert!(stopped.url.starts_with("file://"));
        assert!(stopped.filepath.contains("sky-computer-audio-"));
        assert!(stopped.filepath.ends_with(".wav"));
        let disk_bytes = std::fs::read(&stopped.filepath).unwrap();
        assert_eq!(&disk_bytes[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(disk_bytes[28..32].try_into().unwrap()), 96_000);
    }
}
