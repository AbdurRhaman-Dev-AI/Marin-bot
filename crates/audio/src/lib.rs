//! Audio pipeline, optional FFmpeg filters, Symphonia probing, local WAV test fixtures,
//! and Songbird/mock voice backends for MARIN BOT.

pub mod filters;
pub mod fixture;
pub mod source;
pub mod voice;

pub use filters::{apply_ffmpeg_filter_to_pcm, AudioFilterConfig, EqualizerBands};
pub use fixture::generate_test_wav_bytes;
pub use source::{
    build_api_http_client, build_streaming_http_client, clamp_volume_gain, probe_audio_duration_ms,
    AudioPipeline, PlayableSource,
};
pub use voice::{MockVoiceBackend, ReconnectPolicy, SongbirdVoiceBackend, VoiceBackend};
