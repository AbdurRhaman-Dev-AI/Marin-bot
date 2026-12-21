use std::f32::consts::TAU;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const BITS_PER_SAMPLE: u16 = 16;

/// Generates a valid 48 kHz stereo 16-bit PCM WAV sine-wave fixture in memory.
///
/// Used by automated tests to verify real Symphonia decoding and real FFmpeg
/// filter processing without committing binary audio files to the repository.
pub fn generate_test_wav_bytes(freq_hz: f32, duration_ms: u32) -> Vec<u8> {
    let total_frames = (u64::from(SAMPLE_RATE) * u64::from(duration_ms)) / 1_000;
    let bytes_per_sample = u64::from(BITS_PER_SAMPLE / 8);
    let data_bytes = total_frames * u64::from(CHANNELS) * bytes_per_sample;
    let data_len = u32::try_from(data_bytes).unwrap_or(u32::MAX);
    let byte_rate = SAMPLE_RATE * u32::from(CHANNELS) * u32::from(BITS_PER_SAMPLE / 8);
    let block_align = CHANNELS * (BITS_PER_SAMPLE / 8);

    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1_u16.to_le_bytes()); // IEEE PCM format = 1
    out.extend_from_slice(&CHANNELS.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());

    for frame in 0..total_frames {
        #[allow(clippy::cast_precision_loss)]
        let t = frame as f32 / SAMPLE_RATE as f32;
        let sample_f = (TAU * freq_hz * t).sin() * 0.25;
        #[allow(clippy::cast_possible_truncation)]
        let sample_i16 = (sample_f * f32::from(i16::MAX)) as i16;
        let bytes = sample_i16.to_le_bytes();
        // Left & right channels
        out.extend_from_slice(&bytes);
        out.extend_from_slice(&bytes);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_wav_header_and_length() {
        let wav = generate_test_wav_bytes(440.0, 500);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        // 500ms at 48kHz stereo 16-bit = 24000 frames * 4 bytes = 96000 bytes + 44 header
        assert_eq!(wav.len(), 44 + 96_000);
    }
}
