//! Saved personal and server playlist management with ownership and privacy enforcement.

use std::sync::Arc;

use chrono::Utc;
use marin_common::{sanitize_display_text, GuildId, MarinError, Track, UserId};
use marin_database::{DataStore, SavedPlaylistDoc, SavedTrackDoc};
use uuid::Uuid;

pub const MAX_PLAYLIST_NAME_LEN: usize = 64;
pub const MAX_PLAYLIST_DESC_LEN: usize = 200;
pub const MAX_SAVED_PLAYLIST_TRACKS: usize = 500;

/// Paginated view of a saved playlist's tracks.
#[derive(Debug, Clone)]
pub struct PlaylistPage {
    pub playlist_name: String,
    pub description: Option<String>,
    pub is_server_playlist: bool,
    pub is_private: bool,
    pub page: usize,
    pub total_pages: usize,
    pub total_tracks: usize,
    pub items: Vec<(usize, SavedTrackDoc)>,
}

/// Service orchestrating persistent personal and server-shared playlists.
#[derive(Debug)]
pub struct PlaylistService<S: DataStore> {
    store: Arc<S>,
}

impl<S: DataStore> Clone for PlaylistService<S> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
        }
    }
}

impl<S: DataStore> PlaylistService<S> {
    pub fn new(store: Arc<S>) -> Self {
        Self { store }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create(
        &self,
        owner_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        description: Option<&str>,
        is_server_playlist: bool,
        is_private: bool,
        is_dj_or_admin: bool,
    ) -> Result<SavedPlaylistDoc, MarinError> {
        if is_server_playlist && !is_dj_or_admin {
            return Err(MarinError::Forbidden(
                "DJ or administrator permission required for server playlists".into(),
            ));
        }
        let name = validate_playlist_name(raw_name)?;
        let desc = description
            .map(|d| sanitize_display_text(d, MAX_PLAYLIST_DESC_LEN))
            .filter(|d| !d.is_empty());
        let now = Utc::now();
        let doc = SavedPlaylistDoc {
            id: Uuid::new_v4().to_string(),
            name_lower: name.to_ascii_lowercase(),
            name,
            description: desc,
            owner_id: owner_id.get(),
            guild_id: guild_id.map(GuildId::get),
            is_server_playlist,
            is_private: !is_server_playlist && is_private,
            tracks: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        self.store.create_playlist(&doc).await?;
        Ok(doc)
    }

    pub async fn save_tracks(
        &self,
        owner_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        tracks: &[Track],
        is_server_playlist: bool,
        is_dj_or_admin: bool,
    ) -> Result<SavedPlaylistDoc, MarinError> {
        let mut doc = self
            .create(
                owner_id,
                guild_id,
                raw_name,
                None,
                is_server_playlist,
                !is_server_playlist,
                is_dj_or_admin,
            )
            .await?;
        doc.tracks = tracks
            .iter()
            .take(MAX_SAVED_PLAYLIST_TRACKS)
            .map(SavedTrackDoc::from)
            .collect();
        doc.updated_at = Utc::now();
        self.store.update_playlist(&doc).await?;
        Ok(doc)
    }

    pub async fn delete(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        is_dj_or_admin: bool,
    ) -> Result<(), MarinError> {
        let doc = self
            .fetch_for_write(requester_id, guild_id, raw_name, is_dj_or_admin)
            .await?;
        let _ = self.store.delete_playlist(&doc.id).await?;
        Ok(())
    }

    pub async fn rename(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_old_name: &str,
        raw_new_name: &str,
        is_dj_or_admin: bool,
    ) -> Result<SavedPlaylistDoc, MarinError> {
        let mut doc = self
            .fetch_for_write(requester_id, guild_id, raw_old_name, is_dj_or_admin)
            .await?;
        let new_name = validate_playlist_name(raw_new_name)?;
        doc.name_lower = new_name.to_ascii_lowercase();
        doc.name = new_name;
        doc.updated_at = Utc::now();
        self.store.update_playlist(&doc).await?;
        Ok(doc)
    }

    pub async fn add_track(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        track: &Track,
        is_dj_or_admin: bool,
    ) -> Result<usize, MarinError> {
        let mut doc = self
            .fetch_for_write(requester_id, guild_id, raw_name, is_dj_or_admin)
            .await?;
        if doc.tracks.len() >= MAX_SAVED_PLAYLIST_TRACKS {
            return Err(MarinError::QueueFull {
                max_size: MAX_SAVED_PLAYLIST_TRACKS,
            });
        }
        doc.tracks.push(SavedTrackDoc::from(track));
        doc.updated_at = Utc::now();
        let len = doc.tracks.len();
        self.store.update_playlist(&doc).await?;
        Ok(len)
    }

    pub async fn remove_track(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        position_1_based: usize,
        is_dj_or_admin: bool,
    ) -> Result<SavedTrackDoc, MarinError> {
        let mut doc = self
            .fetch_for_write(requester_id, guild_id, raw_name, is_dj_or_admin)
            .await?;
        if position_1_based == 0 || position_1_based > doc.tracks.len() {
            return Err(MarinError::InvalidInput(format!(
                "position {position_1_based} is out of range (1..={})",
                doc.tracks.len()
            )));
        }
        let removed = doc.tracks.remove(position_1_based - 1);
        doc.updated_at = Utc::now();
        self.store.update_playlist(&doc).await?;
        Ok(removed)
    }

    pub async fn view_page(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        page_1_based: usize,
        page_size: usize,
    ) -> Result<PlaylistPage, MarinError> {
        let doc = self
            .fetch_for_read(requester_id, guild_id, raw_name)
            .await?;
        let size = page_size.max(1);
        let total_tracks = doc.tracks.len();
        let total_pages = total_tracks.div_ceil(size).max(1);
        let page = page_1_based.clamp(1, total_pages);
        let start = (page - 1) * size;
        let items = doc
            .tracks
            .iter()
            .skip(start)
            .take(size)
            .enumerate()
            .map(|(offset, track)| (start + offset + 1, track.clone()))
            .collect();

        Ok(PlaylistPage {
            playlist_name: doc.name,
            description: doc.description,
            is_server_playlist: doc.is_server_playlist,
            is_private: doc.is_private,
            page,
            total_pages,
            total_tracks,
            items,
        })
    }

    pub async fn load_tracks(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
    ) -> Result<(String, Vec<Track>), MarinError> {
        let doc = self
            .fetch_for_read(requester_id, guild_id, raw_name)
            .await?;
        let tracks = doc
            .tracks
            .iter()
            .map(|t| t.to_track(requester_id))
            .collect();
        Ok((doc.name, tracks))
    }

    pub async fn list(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
    ) -> Result<Vec<SavedPlaylistDoc>, MarinError> {
        self.store.list_playlists(requester_id, guild_id).await
    }

    async fn fetch_for_read(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
    ) -> Result<SavedPlaylistDoc, MarinError> {
        let doc = self
            .store
            .get_playlist(raw_name, requester_id, guild_id)
            .await?
            .ok_or_else(|| MarinError::NotFound(format!("playlist '{raw_name}' not found")))?;
        if doc.is_private && !doc.is_server_playlist && doc.owner_id != requester_id.get() {
            return Err(MarinError::Forbidden(
                "this playlist is private to another user".into(),
            ));
        }
        Ok(doc)
    }

    async fn fetch_for_write(
        &self,
        requester_id: UserId,
        guild_id: Option<GuildId>,
        raw_name: &str,
        is_dj_or_admin: bool,
    ) -> Result<SavedPlaylistDoc, MarinError> {
        let doc = self
            .fetch_for_read(requester_id, guild_id, raw_name)
            .await?;
        let allowed = if doc.is_server_playlist {
            is_dj_or_admin
        } else {
            doc.owner_id == requester_id.get()
        };
        if !allowed {
            return Err(MarinError::Forbidden(
                "you do not have permission to modify this playlist".into(),
            ));
        }
        Ok(doc)
    }
}

fn validate_playlist_name(raw: &str) -> Result<String, MarinError> {
    let cleaned = sanitize_display_text(raw, MAX_PLAYLIST_NAME_LEN);
    if cleaned.is_empty() {
        return Err(MarinError::InvalidInput(
            "playlist name cannot be empty".into(),
        ));
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use marin_common::{TrackId, TrackSourceKind};
    use marin_database::InMemoryStore;

    use super::*;

    fn sample_track(title: &str) -> Track {
        Track {
            id: TrackId::new(),
            title: title.to_owned(),
            artist: "Artist".to_owned(),
            duration_ms: Some(180_000),
            thumbnail_url: None,
            source_url: format!("https://example.com/{title}.mp3"),
            stream_url: Some(format!("https://example.com/{title}.mp3")),
            source_kind: TrackSourceKind::DirectUrl,
            playable: true,
            unavailability_reason: None,
            requested_by: UserId::from(1),
            added_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn enforces_privacy_and_ownership_for_personal_and_server_playlists() {
        let service = PlaylistService::new(Arc::new(InMemoryStore::new()));
        let alice = UserId::from(1);
        let bob = UserId::from(2);
        let guild = Some(GuildId::from(500));

        service
            .create(
                alice,
                guild,
                "Favorites",
                Some("Alice mix"),
                false,
                true,
                false,
            )
            .await
            .expect("alice create");
        service
            .add_track(alice, guild, "Favorites", &sample_track("t1"), false)
            .await
            .expect("add t1");
        service
            .add_track(alice, guild, "Favorites", &sample_track("t2"), false)
            .await
            .expect("add t2");

        // Bob cannot read, add, rename, or delete Alice's private playlist
        assert!(matches!(
            service.view_page(bob, guild, "Favorites", 1, 10).await,
            Err(MarinError::Forbidden(_))
        ));
        assert!(matches!(
            service
                .add_track(bob, guild, "Favorites", &sample_track("t3"), true)
                .await,
            Err(MarinError::Forbidden(_))
        ));
        assert!(matches!(
            service.delete(bob, guild, "Favorites", true).await,
            Err(MarinError::Forbidden(_))
        ));

        // Alice can rename, remove, view, and delete
        service
            .rename(alice, guild, "Favorites", "Top Picks", false)
            .await
            .expect("rename");
        let removed = service
            .remove_track(alice, guild, "Top Picks", 1, false)
            .await
            .expect("remove");
        assert_eq!(removed.title, "t1");
        let page = service
            .view_page(alice, guild, "Top Picks", 1, 10)
            .await
            .expect("page");
        assert_eq!(page.total_tracks, 1);
        assert_eq!(page.items[0].1.title, "t2");

        // Server playlists require DJ or Admin
        assert!(matches!(
            service
                .create(bob, guild, "Lobby", None, true, false, false)
                .await,
            Err(MarinError::Forbidden(_))
        ));
        service
            .create(alice, guild, "Lobby", None, true, false, true)
            .await
            .expect("dj creates server playlist");
        assert_eq!(service.list(bob, guild).await.expect("list").len(), 1);
        service
            .delete(alice, guild, "Top Picks", false)
            .await
            .expect("delete");
    }
}
