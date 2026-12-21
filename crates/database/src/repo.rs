use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use dashmap::DashMap;
use marin_common::{GuildId, MarinError, UserId};
use tokio::sync::RwLock;

use crate::models::{
    GuildSettingsDoc, GuildStatsSummary, PlaybackHistoryDoc, SavedPlaylistDoc, TrackStatEntry,
    UserPreferencesDoc,
};

/// Repository abstraction allowing MongoDB production persistence and deterministic
/// in-memory testing without external database dependencies.
#[async_trait]
pub trait DataStore: Send + Sync {
    async fn ping(&self) -> Result<(), MarinError>;

    async fn get_guild_settings(
        &self,
        guild_id: GuildId,
    ) -> Result<Option<GuildSettingsDoc>, MarinError>;

    async fn upsert_guild_settings(&self, settings: &GuildSettingsDoc) -> Result<(), MarinError>;

    async fn get_user_preferences(
        &self,
        user_id: UserId,
    ) -> Result<Option<UserPreferencesDoc>, MarinError>;

    async fn upsert_user_preferences(&self, prefs: &UserPreferencesDoc) -> Result<(), MarinError>;

    async fn create_playlist(&self, playlist: &SavedPlaylistDoc) -> Result<(), MarinError>;

    async fn get_playlist(
        &self,
        name: &str,
        owner_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Option<SavedPlaylistDoc>, MarinError>;

    async fn list_playlists(
        &self,
        owner_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Vec<SavedPlaylistDoc>, MarinError>;

    async fn update_playlist(&self, playlist: &SavedPlaylistDoc) -> Result<(), MarinError>;

    async fn delete_playlist(&self, playlist_id: &str) -> Result<bool, MarinError>;

    async fn record_playback_history(&self, entry: &PlaybackHistoryDoc) -> Result<(), MarinError>;

    async fn recent_guild_history(
        &self,
        guild_id: GuildId,
        limit: usize,
    ) -> Result<Vec<PlaybackHistoryDoc>, MarinError>;

    async fn recent_user_history(
        &self,
        user_id: UserId,
        limit: usize,
    ) -> Result<Vec<PlaybackHistoryDoc>, MarinError>;

    async fn guild_stats(
        &self,
        guild_id: GuildId,
        top_limit: usize,
    ) -> Result<GuildStatsSummary, MarinError>;

    async fn purge_expired_history(&self, retention_days: u32) -> Result<u64, MarinError>;
}

/// Thread-safe in-memory implementation of [`DataStore`] for fast tests and offline demos.
#[derive(Debug, Default, Clone)]
pub struct InMemoryStore {
    guild_settings: Arc<DashMap<u64, GuildSettingsDoc>>,
    user_preferences: Arc<DashMap<u64, UserPreferencesDoc>>,
    playlists: Arc<DashMap<String, SavedPlaylistDoc>>,
    history: Arc<RwLock<Vec<PlaybackHistoryDoc>>>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

fn playlist_matches_scope(
    doc: &SavedPlaylistDoc,
    owner_id: UserId,
    guild_id: Option<GuildId>,
) -> bool {
    if doc.is_server_playlist {
        guild_id.is_some_and(|g| doc.guild_id == Some(g.get()))
    } else {
        doc.owner_id == owner_id.get()
    }
}

#[async_trait]
impl DataStore for InMemoryStore {
    async fn ping(&self) -> Result<(), MarinError> {
        Ok(())
    }

    async fn get_guild_settings(
        &self,
        guild_id: GuildId,
    ) -> Result<Option<GuildSettingsDoc>, MarinError> {
        Ok(self
            .guild_settings
            .get(&guild_id.get())
            .map(|entry| entry.clone()))
    }

    async fn upsert_guild_settings(&self, settings: &GuildSettingsDoc) -> Result<(), MarinError> {
        self.guild_settings
            .insert(settings.guild_id, settings.clone());
        Ok(())
    }

    async fn get_user_preferences(
        &self,
        user_id: UserId,
    ) -> Result<Option<UserPreferencesDoc>, MarinError> {
        Ok(self
            .user_preferences
            .get(&user_id.get())
            .map(|entry| entry.clone()))
    }

    async fn upsert_user_preferences(&self, prefs: &UserPreferencesDoc) -> Result<(), MarinError> {
        self.user_preferences.insert(prefs.user_id, prefs.clone());
        Ok(())
    }

    async fn create_playlist(&self, playlist: &SavedPlaylistDoc) -> Result<(), MarinError> {
        let duplicate = self.playlists.iter().any(|entry| {
            let existing = entry.value();
            existing.name_lower == playlist.name_lower
                && existing.is_server_playlist == playlist.is_server_playlist
                && if playlist.is_server_playlist {
                    existing.guild_id == playlist.guild_id
                } else {
                    existing.owner_id == playlist.owner_id
                }
        });
        if duplicate {
            return Err(MarinError::InvalidInput(format!(
                "a playlist named '{}' already exists in this scope",
                playlist.name
            )));
        }
        self.playlists.insert(playlist.id.clone(), playlist.clone());
        Ok(())
    }

    async fn get_playlist(
        &self,
        name: &str,
        owner_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Option<SavedPlaylistDoc>, MarinError> {
        let needle = name.trim().to_ascii_lowercase();
        let personal = self
            .playlists
            .iter()
            .find(|entry| {
                let doc = entry.value();
                !doc.is_server_playlist
                    && doc.owner_id == owner_id.get()
                    && doc.name_lower == needle
            })
            .map(|entry| entry.value().clone());
        if personal.is_some() {
            return Ok(personal);
        }

        // Fall back to server playlist in guild_id, or another user's public playlist if matching.
        let server = self
            .playlists
            .iter()
            .find(|entry| {
                let doc = entry.value();
                doc.is_server_playlist
                    && guild_id.is_some_and(|g| doc.guild_id == Some(g.get()))
                    && doc.name_lower == needle
            })
            .map(|entry| entry.value().clone());
        if server.is_some() {
            return Ok(server);
        }

        let any_matching = self
            .playlists
            .iter()
            .find(|entry| {
                let doc = entry.value();
                doc.name_lower == needle
                    && (!doc.is_server_playlist
                        || guild_id.is_some_and(|g| doc.guild_id == Some(g.get())))
            })
            .map(|entry| entry.value().clone());
        Ok(any_matching)
    }

    async fn list_playlists(
        &self,
        owner_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Vec<SavedPlaylistDoc>, MarinError> {
        let mut results: Vec<SavedPlaylistDoc> = self
            .playlists
            .iter()
            .filter(|entry| playlist_matches_scope(entry.value(), owner_id, guild_id))
            .map(|entry| entry.value().clone())
            .collect();
        results.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
        Ok(results)
    }

    async fn update_playlist(&self, playlist: &SavedPlaylistDoc) -> Result<(), MarinError> {
        if !self.playlists.contains_key(&playlist.id) {
            return Err(MarinError::NotFound("playlist not found".into()));
        }
        self.playlists.insert(playlist.id.clone(), playlist.clone());
        Ok(())
    }

    async fn delete_playlist(&self, playlist_id: &str) -> Result<bool, MarinError> {
        Ok(self.playlists.remove(playlist_id).is_some())
    }

    async fn record_playback_history(&self, entry: &PlaybackHistoryDoc) -> Result<(), MarinError> {
        self.history.write().await.push(entry.clone());
        Ok(())
    }

    async fn recent_guild_history(
        &self,
        guild_id: GuildId,
        limit: usize,
    ) -> Result<Vec<PlaybackHistoryDoc>, MarinError> {
        let guard = self.history.read().await;
        let mut items: Vec<PlaybackHistoryDoc> = guard
            .iter()
            .filter(|e| e.guild_id == guild_id.get())
            .cloned()
            .collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.played_at));
        items.truncate(limit);
        Ok(items)
    }

    async fn recent_user_history(
        &self,
        user_id: UserId,
        limit: usize,
    ) -> Result<Vec<PlaybackHistoryDoc>, MarinError> {
        let guard = self.history.read().await;
        let mut items: Vec<PlaybackHistoryDoc> = guard
            .iter()
            .filter(|e| e.user_id == user_id.get())
            .cloned()
            .collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.played_at));
        items.truncate(limit);
        Ok(items)
    }

    async fn guild_stats(
        &self,
        guild_id: GuildId,
        top_limit: usize,
    ) -> Result<GuildStatsSummary, MarinError> {
        let guard = self.history.read().await;
        let mut total_plays = 0u64;
        let mut counts: HashMap<String, TrackStatEntry> = HashMap::new();

        for entry in guard.iter().filter(|e| e.guild_id == guild_id.get()) {
            total_plays += 1;
            counts
                .entry(entry.source_url.clone())
                .and_modify(|stat| stat.play_count += 1)
                .or_insert_with(|| TrackStatEntry {
                    source_url: entry.source_url.clone(),
                    title: entry.title.clone(),
                    artist: entry.artist.clone(),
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
        let mut guard = self.history.write().await;
        let before = guard.len();
        guard.retain(|entry| entry.played_at >= cutoff);
        let removed = before.saturating_sub(guard.len());
        Ok(u64::try_from(removed).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use marin_common::Locale;
    use uuid::Uuid;

    use super::*;

    #[tokio::test]
    async fn guild_settings_and_user_preferences_roundtrip() {
        let store = InMemoryStore::new();
        let g = GuildId::from(10);
        let u = UserId::from(20);
        assert!(store.get_guild_settings(g).await.expect("get").is_none());

        let mut settings = GuildSettingsDoc::defaults(g.get(), 75, Locale::En);
        settings.dj_role_id = Some(999);
        store
            .upsert_guild_settings(&settings)
            .await
            .expect("upsert");
        assert_eq!(
            store
                .get_guild_settings(g)
                .await
                .expect("get")
                .expect("some")
                .dj_role_id,
            Some(999)
        );
        assert!(store
            .get_guild_settings(GuildId::from(11))
            .await
            .expect("other")
            .is_none());

        let mut prefs = UserPreferencesDoc::defaults(u.get(), Locale::Bn);
        prefs.history_opt_out = true;
        store.upsert_user_preferences(&prefs).await.expect("prefs");
        assert!(
            store
                .get_user_preferences(u)
                .await
                .expect("get")
                .expect("some")
                .history_opt_out
        );
    }

    #[tokio::test]
    async fn playlist_uniqueness_history_stats_and_retention() {
        let store = InMemoryStore::new();
        let now = Utc::now();
        let pl = SavedPlaylistDoc {
            id: Uuid::new_v4().to_string(),
            name: "Chill".into(),
            name_lower: "chill".into(),
            description: Some("Late night".into()),
            owner_id: 1,
            guild_id: Some(100),
            is_server_playlist: false,
            is_private: true,
            tracks: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        store.create_playlist(&pl).await.expect("create");
        assert!(store.create_playlist(&pl).await.is_err());

        for i in 0..3 {
            store
                .record_playback_history(&PlaybackHistoryDoc {
                    guild_id: 100,
                    user_id: 1,
                    title: if i < 2 { "Hit".into() } else { "Other".into() },
                    artist: "Artist".into(),
                    source_url: if i < 2 {
                        "https://example.com/hit.mp3".into()
                    } else {
                        "https://example.com/other.mp3".into()
                    },
                    duration_ms: Some(180_000),
                    played_at: now,
                })
                .await
                .expect("history");
        }
        // Old entry beyond retention window
        store
            .record_playback_history(&PlaybackHistoryDoc {
                guild_id: 100,
                user_id: 1,
                title: "Expired".into(),
                artist: "Artist".into(),
                source_url: "https://example.com/old.mp3".into(),
                duration_ms: Some(120_000),
                played_at: now - ChronoDuration::days(60),
            })
            .await
            .expect("old history");

        let stats = store
            .guild_stats(GuildId::from(100), 5)
            .await
            .expect("stats");
        assert_eq!(stats.total_plays, 4);
        assert_eq!(stats.top_tracks[0].title, "Hit");
        assert_eq!(stats.top_tracks[0].play_count, 2);

        let purged = store.purge_expired_history(30).await.expect("purge");
        assert_eq!(purged, 1);
        assert_eq!(
            store
                .recent_guild_history(GuildId::from(100), 10)
                .await
                .expect("recent")
                .len(),
            3
        );
    }
}
