//! MongoDB persistence layer, schema migrations, and in-memory test repository for MARIN BOT.

pub mod models;
pub mod mongo;
pub mod repo;

pub use models::{
    GuildSettingsDoc, GuildStatsSummary, PlaybackHistoryDoc, SavedPlaylistDoc, SavedTrackDoc,
    SchemaMigrationDoc, TrackStatEntry, UserPreferencesDoc,
};
pub use mongo::MongoStore;
pub use repo::{DataStore, InMemoryStore};
