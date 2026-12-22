//! Modular metadata and authorized audio providers for MARIN BOT.
//!
//! Strictly separates metadata-only providers (such as YouTube Data API v3) from
//! authorized playable audio sources (direct public audio URLs, permitted local files,
//! Audius, and Jamendo).

pub mod audius;
pub mod direct;
pub mod jamendo;
pub mod local;
pub mod resolver;
pub mod spotify;
pub mod traits;
pub mod url_parser;
pub mod youtube;

pub use audius::{AudiusProvider, ResolvedAudiusUrl};
pub use direct::DirectAudioProvider;
pub use jamendo::JamendoProvider;
pub use local::LocalAudioProvider;
pub use resolver::{ProviderHub, ResolvedQuery};
pub use spotify::SpotifyMetadataProvider;
pub use traits::{
    AudioSourceProvider, ImportProgress, MetadataProvider, PlaylistImportResult, UnavailableTrack,
};
pub use url_parser::{parse_user_query, ParsedQuery};
pub use youtube::{parse_iso8601_duration_ms, YouTubeMetadataProvider};
