use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use futures_util::TryStreamExt;
use marin_common::{GuildId, MarinError, UserId};
use marin_config::DatabaseConfig;
use mongodb::bson::{self, doc, DateTime as BsonDateTime};
use mongodb::options::{ClientOptions, IndexOptions, ReplaceOptions};
use mongodb::{Client, Collection, Database, IndexModel};

use crate::models::{
    GuildSettingsDoc, GuildStatsSummary, PlaybackHistoryDoc, SavedPlaylistDoc, SchemaMigrationDoc,
    TrackStatEntry, UserPreferencesDoc,
};
use crate::repo::DataStore;

const SCHEMA_VERSION_1: u32 = 1;
const MAX_CONNECT_ATTEMPTS: u32 = 3;

/// Production MongoDB 3.x implementation of [`DataStore`] with connection pooling,
/// indexed queries, TTL history retention, and versioned schema migrations.
#[derive(Debug, Clone)]
pub struct MongoStore {
    db: Database,
}

impl MongoStore {
    /// Connects to MongoDB with bounded retries, pings the server, and applies schema indexes.
    pub async fn connect_and_migrate(
        config: &DatabaseConfig,
        history_retention_days: u32,
    ) -> Result<Self, MarinError> {
        let mut last_err = None;
        for attempt in 1..=MAX_CONNECT_ATTEMPTS {
            match Self::try_connect(config).await {
                Ok(store) => {
                    store.apply_migrations(history_retention_days).await?;
                    tracing::info!(db = %config.database_name, "connected to MongoDB and verified indexes");
                    return Ok(store);
                }
                Err(err) if attempt < MAX_CONNECT_ATTEMPTS => {
                    let backoff = Duration::from_millis(500 * u64::from(attempt));
                    tracing::warn!(
                        attempt,
                        delay_ms = backoff.as_millis(),
                        "MongoDB connect failed; retrying"
                    );
                    last_err = Some(err);
                    tokio::time::sleep(backoff).await;
                }
                Err(err) => return Err(err),
            }
        }
        Err(last_err.unwrap_or_else(|| MarinError::Database("MongoDB connection failed".into())))
    }

    async fn try_connect(config: &DatabaseConfig) -> Result<Self, MarinError> {
        let mut options = ClientOptions::parse(config.uri.expose_secret())
            .await
            .map_err(|err| MarinError::Database(format!("invalid MongoDB URI: {err}")))?;
        options.min_pool_size = Some(2);
        options.max_pool_size = Some(20);
        options.connect_timeout = Some(Duration::from_secs(10));
        options.server_selection_timeout = Some(Duration::from_secs(10));

        let client = Client::with_options(options).map_err(|err| {
            MarinError::Database(format!("failed to create MongoDB client: {err}"))
        })?;
        let db = client.database(&config.database_name);
        db.run_command(doc! { "ping": 1 })
            .await
            .map_err(|err| MarinError::Database(format!("MongoDB ping failed: {err}")))?;
        Ok(Self { db })
    }

    async fn apply_migrations(&self, history_retention_days: u32) -> Result<(), MarinError> {
        let unique = IndexOptions::builder().unique(true).build();

        self.migrations()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "version": 1 })
                    .options(unique.clone())
                    .build(),
            )
            .await
            .map_err(map_db_err)?;

        self.guild_settings()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "guild_id": 1 })
                    .options(unique.clone())
                    .build(),
            )
            .await
            .map_err(map_db_err)?;

        self.user_preferences()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "user_id": 1 })
                    .options(unique.clone())
                    .build(),
            )
            .await
            .map_err(map_db_err)?;

        self.playlists()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "id": 1 })
                    .options(unique)
                    .build(),
            )
            .await
            .map_err(map_db_err)?;

        self.playlists()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "owner_id": 1, "guild_id": 1, "is_server_playlist": 1, "name_lower": 1 })
                    .build(),
            )
            .await
            .map_err(map_db_err)?;

        let ttl_secs = u64::from(history_retention_days.max(1)) * 86_400;
        let ttl_opts = IndexOptions::builder()
            .expire_after(Duration::from_secs(ttl_secs))
            .build();
        self.history()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "guild_id": 1, "played_at": -1 })
                    .build(),
            )
            .await
            .map_err(map_db_err)?;
        self.history()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "user_id": 1, "played_at": -1 })
                    .build(),
            )
            .await
            .map_err(map_db_err)?;
        self.history()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "played_at": 1 })
                    .options(ttl_opts)
                    .build(),
            )
            .await
            .map_err(map_db_err)?;

        let migration = SchemaMigrationDoc {
            version: SCHEMA_VERSION_1,
            name: "initial_indexes".to_owned(),
            applied_at: Utc::now(),
        };
        let opts = ReplaceOptions::builder().upsert(true).build();
        self.migrations()
            .replace_one(doc! { "version": i64::from(SCHEMA_VERSION_1) }, migration)
            .with_options(opts)
            .await
            .map_err(map_db_err)?;
        Ok(())
    }

    fn migrations(&self) -> Collection<SchemaMigrationDoc> {
        self.db.collection("schema_migrations")
    }

    fn guild_settings(&self) -> Collection<GuildSettingsDoc> {
        self.db.collection("guild_settings")
    }

    fn user_preferences(&self) -> Collection<UserPreferencesDoc> {
        self.db.collection("user_preferences")
    }

    fn playlists(&self) -> Collection<SavedPlaylistDoc> {
        self.db.collection("saved_playlists")
    }

    fn history(&self) -> Collection<PlaybackHistoryDoc> {
        self.db.collection("playback_history")
    }
}

#[allow(clippy::needless_pass_by_value)]
fn map_db_err(err: mongodb::error::Error) -> MarinError {
    MarinError::Database(err.to_string())
}

fn to_bson_i64(value: u64) -> Result<i64, MarinError> {
    bson::to_bson(&value)
        .map_err(|err| MarinError::Database(format!("bson conversion error: {err}")))?
        .as_i64()
        .ok_or_else(|| MarinError::Database("integer overflow converting id to BSON".into()))
}

#[async_trait]
impl DataStore for MongoStore {
    async fn ping(&self) -> Result<(), MarinError> {
        self.db
            .run_command(doc! { "ping": 1 })
            .await
            .map(|_| ())
            .map_err(map_db_err)
    }

    async fn get_guild_settings(
        &self,
        guild_id: GuildId,
    ) -> Result<Option<GuildSettingsDoc>, MarinError> {
        self.guild_settings()
            .find_one(doc! { "guild_id": to_bson_i64(guild_id.get())? })
            .await
            .map_err(map_db_err)
    }

    async fn upsert_guild_settings(&self, settings: &GuildSettingsDoc) -> Result<(), MarinError> {
        let opts = ReplaceOptions::builder().upsert(true).build();
        self.guild_settings()
            .replace_one(
                doc! { "guild_id": to_bson_i64(settings.guild_id)? },
                settings.clone(),
            )
            .with_options(opts)
            .await
            .map(|_| ())
            .map_err(map_db_err)
    }

    async fn get_user_preferences(
        &self,
        user_id: UserId,
    ) -> Result<Option<UserPreferencesDoc>, MarinError> {
        self.user_preferences()
            .find_one(doc! { "user_id": to_bson_i64(user_id.get())? })
            .await
            .map_err(map_db_err)
    }

    async fn upsert_user_preferences(&self, prefs: &UserPreferencesDoc) -> Result<(), MarinError> {
        let opts = ReplaceOptions::builder().upsert(true).build();
        self.user_preferences()
            .replace_one(
                doc! { "user_id": to_bson_i64(prefs.user_id)? },
                prefs.clone(),
            )
            .with_options(opts)
            .await
            .map(|_| ())
            .map_err(map_db_err)
    }

    async fn create_playlist(&self, playlist: &SavedPlaylistDoc) -> Result<(), MarinError> {
        let exists = self
            .get_playlist(
                &playlist.name,
                UserId::from(playlist.owner_id),
                playlist.guild_id.map(GuildId::from),
            )
            .await?;
        if let Some(doc) = exists {
            if doc.is_server_playlist == playlist.is_server_playlist
                && (doc.is_server_playlist || doc.owner_id == playlist.owner_id)
            {
                return Err(MarinError::InvalidInput(format!(
                    "a playlist named '{}' already exists in this scope",
                    playlist.name
                )));
            }
        }
        self.playlists()
            .insert_one(playlist.clone())
            .await
            .map(|_| ())
            .map_err(map_db_err)
    }

    async fn get_playlist(
        &self,
        name: &str,
        owner_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Option<SavedPlaylistDoc>, MarinError> {
        let needle = name.trim().to_ascii_lowercase();
        let personal = self
            .playlists()
            .find_one(doc! {
                "name_lower": &needle,
                "is_server_playlist": false,
                "owner_id": to_bson_i64(owner_id.get())?,
            })
            .await
            .map_err(map_db_err)?;
        if personal.is_some() {
            return Ok(personal);
        }

        if let Some(gid) = guild_id {
            let server = self
                .playlists()
                .find_one(doc! {
                    "name_lower": &needle,
                    "is_server_playlist": true,
                    "guild_id": to_bson_i64(gid.get())?,
                })
                .await
                .map_err(map_db_err)?;
            if server.is_some() {
                return Ok(server);
            }
        }

        self.playlists()
            .find_one(doc! {
                "name_lower": &needle,
                "is_server_playlist": false,
            })
            .await
            .map_err(map_db_err)
    }

    async fn list_playlists(
        &self,
        owner_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Vec<SavedPlaylistDoc>, MarinError> {
        let mut or_filters = vec![doc! {
            "is_server_playlist": false,
            "owner_id": to_bson_i64(owner_id.get())?,
        }];
        if let Some(gid) = guild_id {
            or_filters.push(doc! {
                "is_server_playlist": true,
                "guild_id": to_bson_i64(gid.get())?,
            });
        }
        let cursor = self
            .playlists()
            .find(doc! { "$or": or_filters })
            .sort(doc! { "name_lower": 1 })
            .await
            .map_err(map_db_err)?;
        cursor.try_collect().await.map_err(map_db_err)
    }

    async fn update_playlist(&self, playlist: &SavedPlaylistDoc) -> Result<(), MarinError> {
        let result = self
            .playlists()
            .replace_one(doc! { "id": &playlist.id }, playlist.clone())
            .await
            .map_err(map_db_err)?;
        if result.matched_count == 0 {
            return Err(MarinError::NotFound("playlist not found".into()));
        }
        Ok(())
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<bool, MarinError> {
        let result = self
            .playlists()
            .delete_one(doc! { "id": playlist_id })
            .await
            .map_err(map_db_err)?;
        Ok(result.deleted_count > 0)
    }

    async fn record_playback_history(&self, entry: &PlaybackHistoryDoc) -> Result<(), MarinError> {
        self.history()
            .insert_one(entry.clone())
            .await
            .map(|_| ())
            .map_err(map_db_err)
    }

    async fn recent_guild_history(
        &self,
        guild_id: GuildId,
        limit: usize,
    ) -> Result<Vec<PlaybackHistoryDoc>, MarinError> {
        let cursor = self
            .history()
            .find(doc! { "guild_id": to_bson_i64(guild_id.get())? })
            .sort(doc! { "played_at": -1 })
            .limit(i64::try_from(limit).unwrap_or(i64::MAX))
            .await
            .map_err(map_db_err)?;
        cursor.try_collect().await.map_err(map_db_err)
    }

    async fn recent_user_history(
        &self,
        user_id: UserId,
        limit: usize,
    ) -> Result<Vec<PlaybackHistoryDoc>, MarinError> {
        let cursor = self
            .history()
            .find(doc! { "user_id": to_bson_i64(user_id.get())? })
            .sort(doc! { "played_at": -1 })
            .limit(i64::try_from(limit).unwrap_or(i64::MAX))
            .await
            .map_err(map_db_err)?;
        cursor.try_collect().await.map_err(map_db_err)
    }

    async fn guild_stats(
        &self,
        guild_id: GuildId,
        top_limit: usize,
    ) -> Result<GuildStatsSummary, MarinError> {
        let cursor = self
            .history()
            .find(doc! { "guild_id": to_bson_i64(guild_id.get())? })
            .await
            .map_err(map_db_err)?;
        let entries: Vec<PlaybackHistoryDoc> = cursor.try_collect().await.map_err(map_db_err)?;
        let mut total_plays = 0u64;
        let mut counts: HashMap<String, TrackStatEntry> = HashMap::new();
        for entry in entries {
            total_plays += 1;
            counts
                .entry(entry.source_url.clone())
                .and_modify(|stat| stat.play_count += 1)
                .or_insert_with(|| TrackStatEntry {
                    source_url: entry.source_url,
                    title: entry.title,
                    artist: entry.artist,
                    play_count: 1,
                });
        }
        let mut top_tracks: Vec<TrackStatEntry> = counts.into_values().collect();
        top_tracks.sort_by(|a, b| b.play_count.cmp(&a.play_count).then(a.title.cmp(&b.title)));
        top_tracks.truncate(top_limit);
        Ok(GuildStatsSummary {
            guild_id: guild_id.get(),
            total_plays,
            top_tracks,
        })
    }

    async fn purge_expired_history(&self, retention_days: u32) -> Result<u64, MarinError> {
        let cutoff = Utc::now() - ChronoDuration::days(i64::from(retention_days));
        let bson_cutoff = BsonDateTime::from_millis(cutoff.timestamp_millis());
        let result = self
            .history()
            .delete_many(doc! { "played_at": { "$lt": bson_cutoff } })
            .await
            .map_err(map_db_err)?;
        Ok(result.deleted_count)
    }
}
