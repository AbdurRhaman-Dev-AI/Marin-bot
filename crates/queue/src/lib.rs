//! Bounded, race-safe guild playback queue with history, shuffle, repeat modes,
//! duplicate protection, and pagination for MARIN BOT.

use std::collections::{HashSet, VecDeque};

use marin_common::{MarinError, RepeatMode, Track};
use rand::Rng;
use serde::{Deserialize, Serialize};

/// Maximum number of recently played tracks retained per guild for `/previous`.
pub const MAX_HISTORY_SIZE: usize = 50;

/// Paginated snapshot of a guild's upcoming queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuePage {
    pub page: usize,
    pub total_pages: usize,
    pub total_tracks: usize,
    pub total_duration_ms: Option<u64>,
    /// `(1_based_position, track)` entries for the requested page.
    pub items: Vec<(usize, Track)>,
}

/// Bounded queue and playback history container owned by a single guild session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuildQueue {
    max_size: usize,
    tracks: VecDeque<Track>,
    history: VecDeque<Track>,
}

impl GuildQueue {
    /// Creates a new bounded queue holding at most `max_size` upcoming tracks.
    pub fn new(max_size: usize) -> Self {
        Self {
            max_size: max_size.max(1),
            tracks: VecDeque::new(),
            history: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub const fn max_size(&self) -> usize {
        self.max_size
    }

    pub fn tracks(&self) -> &VecDeque<Track> {
        &self.tracks
    }

    pub fn history(&self) -> &VecDeque<Track> {
        &self.history
    }

    pub fn has_previous(&self) -> bool {
        !self.history.is_empty()
    }

    /// Appends a track to the end of the queue and returns its 1-based position.
    pub fn push_back(&mut self, track: Track) -> Result<usize, MarinError> {
        if self.tracks.len() >= self.max_size {
            return Err(MarinError::QueueFull {
                max_size: self.max_size,
            });
        }
        self.tracks.push_back(track);
        Ok(self.tracks.len())
    }

    /// Inserts a track at position 1 so it plays immediately after the current track.
    pub fn push_next(&mut self, track: Track) -> Result<usize, MarinError> {
        if self.tracks.len() >= self.max_size {
            return Err(MarinError::QueueFull {
                max_size: self.max_size,
            });
        }
        self.tracks.push_front(track);
        Ok(1)
    }

    /// Appends multiple tracks preserving order without exceeding `max_size`.
    /// Returns `(added, skipped_due_to_limit)`.
    pub fn push_many<I>(&mut self, tracks: I) -> (usize, usize)
    where
        I: IntoIterator<Item = Track>,
    {
        let mut added = 0usize;
        let mut skipped = 0usize;
        for track in tracks {
            if self.tracks.len() < self.max_size {
                self.tracks.push_back(track);
                added += 1;
            } else {
                skipped += 1;
            }
        }
        (added, skipped)
    }

    /// Advances playback respecting `repeat_mode` and records history appropriately.
    pub fn pop_next(&mut self, current: Option<Track>, repeat_mode: RepeatMode) -> Option<Track> {
        match repeat_mode {
            RepeatMode::Track => current.or_else(|| self.tracks.pop_front()),
            RepeatMode::Queue => {
                if let Some(curr) = current {
                    self.record_history(curr.clone());
                    if self.tracks.is_empty() {
                        return Some(curr);
                    }
                    if self.tracks.len() < self.max_size {
                        self.tracks.push_back(curr);
                    }
                }
                self.tracks.pop_front()
            }
            RepeatMode::Off => {
                if let Some(curr) = current {
                    self.record_history(curr);
                }
                self.tracks.pop_front()
            }
        }
    }

    /// Steps back to the most recently played track, placing `current` back at position 1.
    pub fn pop_previous(&mut self, current: Option<Track>) -> Option<Track> {
        let prev = self.history.pop_back()?;
        if let Some(curr) = current {
            if self.tracks.len() >= self.max_size {
                self.tracks.pop_back();
            }
            self.tracks.push_front(curr);
        }
        Some(prev)
    }

    /// Removes the track at a 1-based position.
    pub fn remove(&mut self, position_1_based: usize) -> Result<Track, MarinError> {
        let idx = self.validate_position(position_1_based)?;
        self.tracks
            .remove(idx)
            .ok_or_else(|| MarinError::NotFound("track not found at position".into()))
    }

    /// Clears all upcoming tracks and returns how many were removed.
    pub fn clear(&mut self) -> usize {
        let count = self.tracks.len();
        self.tracks.clear();
        count
    }

    /// Performs an unbiased Fisher-Yates shuffle over upcoming tracks.
    pub fn shuffle<R: Rng + ?Sized>(&mut self, rng: &mut R) {
        let len = self.tracks.len();
        if len <= 1 {
            return;
        }
        for i in (1..len).rev() {
            let j = rng.gen_range(0..=i);
            self.tracks.swap(i, j);
        }
    }

    /// Moves a track from one 1-based position to another.
    pub fn move_track(
        &mut self,
        from_1_based: usize,
        to_1_based: usize,
    ) -> Result<Track, MarinError> {
        let from_idx = self.validate_position(from_1_based)?;
        let to_idx = self.validate_position(to_1_based)?;
        let track = self
            .tracks
            .remove(from_idx)
            .ok_or_else(|| MarinError::NotFound("source track missing".into()))?;
        self.tracks.insert(to_idx, track.clone());
        Ok(track)
    }

    /// Discards tracks before `position_1_based` and pops the target track.
    pub fn jump_to(&mut self, position_1_based: usize) -> Result<Track, MarinError> {
        let idx = self.validate_position(position_1_based)?;
        for _ in 0..idx {
            if let Some(skipped) = self.tracks.pop_front() {
                self.record_history(skipped);
            }
        }
        self.tracks
            .pop_front()
            .ok_or_else(|| MarinError::NotFound("target track missing".into()))
    }

    /// Pops and returns a uniformly random upcoming track.
    pub fn pop_random<R: Rng + ?Sized>(&mut self, rng: &mut R) -> Option<Track> {
        if self.tracks.is_empty() {
            return None;
        }
        let idx = rng.gen_range(0..self.tracks.len());
        self.tracks.remove(idx)
    }

    pub fn contains_source_url(&self, source_url: &str) -> bool {
        self.tracks.iter().any(|t| t.source_url == source_url)
    }

    /// Removes duplicate tracks (by `source_url`), preserving the first occurrence.
    /// Returns the number of removed duplicates.
    pub fn deduplicate(&mut self) -> usize {
        let mut seen = HashSet::new();
        let before = self.tracks.len();
        self.tracks
            .retain(|track| seen.insert(track.source_url.clone()));
        before.saturating_sub(self.tracks.len())
    }

    /// Computes total known duration in milliseconds, or `None` if empty or no durations known.
    pub fn total_duration_ms(&self) -> Option<u64> {
        let mut total = 0u64;
        let mut saw_any = false;
        for track in &self.tracks {
            if let Some(ms) = track.duration_ms {
                total = total.saturating_add(ms);
                saw_any = true;
            }
        }
        saw_any.then_some(total)
    }

    /// Returns a 1-based paginated view of upcoming tracks.
    pub fn page(&self, page_1_based: usize, page_size: usize) -> QueuePage {
        let size = page_size.max(1);
        let total_tracks = self.tracks.len();
        let total_pages = total_tracks.div_ceil(size).max(1);
        let page = page_1_based.clamp(1, total_pages);
        let start = (page - 1) * size;
        let items = self
            .tracks
            .iter()
            .skip(start)
            .take(size)
            .enumerate()
            .map(|(offset, track)| (start + offset + 1, track.clone()))
            .collect();

        QueuePage {
            page,
            total_pages,
            total_tracks,
            total_duration_ms: self.total_duration_ms(),
            items,
        }
    }

    fn record_history(&mut self, track: Track) {
        if self.history.len() >= MAX_HISTORY_SIZE {
            self.history.pop_front();
        }
        self.history.push_back(track);
    }

    fn validate_position(&self, pos_1_based: usize) -> Result<usize, MarinError> {
        if pos_1_based == 0 || pos_1_based > self.tracks.len() {
            return Err(MarinError::InvalidInput(format!(
                "position {pos_1_based} is out of range (1..={})",
                self.tracks.len()
            )));
        }
        Ok(pos_1_based - 1)
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use marin_common::{TrackId, TrackSourceKind, UserId};
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use super::*;

    fn track(idx: usize) -> Track {
        Track {
            id: TrackId::new(),
            title: format!("Song {idx}"),
            artist: "Artist".to_owned(),
            duration_ms: Some(180_000),
            thumbnail_url: None,
            source_url: format!("https://example.com/{idx}.mp3"),
            stream_url: Some(format!("https://example.com/{idx}.mp3")),
            source_kind: TrackSourceKind::DirectUrl,
            playable: true,
            unavailability_reason: None,
            requested_by: UserId::from(1),
            added_at: Utc::now(),
        }
    }

    #[test]
    fn push_next_remove_move_jump_clear() {
        let mut q = GuildQueue::new(5);
        assert_eq!(q.push_back(track(1)).expect("p1"), 1);
        assert_eq!(q.push_back(track(2)).expect("p2"), 2);
        assert_eq!(q.push_back(track(3)).expect("p3"), 3);
        assert_eq!(q.push_next(track(99)).expect("next"), 1);
        assert_eq!(q.tracks()[0].title, "Song 99");

        // Move forward & backward
        q.move_track(1, 3).expect("move 1->3");
        assert_eq!(q.tracks()[2].title, "Song 99");
        q.move_track(3, 1).expect("move 3->1");
        assert_eq!(q.tracks()[0].title, "Song 99");

        let removed = q.remove(2).expect("remove 2");
        assert_eq!(removed.title, "Song 1");
        assert!(q.remove(0).is_err());
        assert!(q.remove(99).is_err());

        let jumped = q.jump_to(2).expect("jump 2");
        assert_eq!(jumped.title, "Song 2");
        assert_eq!(q.len(), 1);
        assert_eq!(q.clear(), 1);
        assert!(q.is_empty());
    }

    #[test]
    fn enforces_max_size_and_push_many_limit() {
        let mut q = GuildQueue::new(3);
        let (added, skipped) = q.push_many((1..=5).map(track));
        assert_eq!(added, 3);
        assert_eq!(skipped, 2);
        assert!(matches!(
            q.push_back(track(6)),
            Err(MarinError::QueueFull { max_size: 3 })
        ));
    }

    #[test]
    fn repeat_modes_and_history_navigation() {
        let mut q = GuildQueue::new(10);
        q.push_back(track(2)).expect("t2");
        q.push_back(track(3)).expect("t3");

        let t1 = track(1);
        // Repeat Track replays current without consuming queue
        let again = q
            .pop_next(Some(t1.clone()), RepeatMode::Track)
            .expect("repeat track");
        assert_eq!(again.title, "Song 1");
        assert_eq!(q.len(), 2);

        // Repeat Queue advances and pushes current to back
        let next = q
            .pop_next(Some(t1.clone()), RepeatMode::Queue)
            .expect("repeat queue");
        assert_eq!(next.title, "Song 2");
        assert_eq!(q.tracks().back().expect("back").title, "Song 1");
        assert!(q.has_previous());

        // Previous restores Song 1 and places Song 2 back at front
        let prev = q.pop_previous(Some(next)).expect("previous");
        assert_eq!(prev.title, "Song 1");
        assert_eq!(q.tracks()[0].title, "Song 2");

        // History cap enforced at MAX_HISTORY_SIZE
        for i in 10..80 {
            let _ = q.pop_next(Some(track(i)), RepeatMode::Off);
        }
        assert_eq!(q.history().len(), MAX_HISTORY_SIZE);
    }

    #[test]
    fn shuffle_random_dedup_and_pagination() {
        let mut q = GuildQueue::new(1_000);
        let (added, _) = q.push_many((1..=25).map(track));
        assert_eq!(added, 25);
        // Insert duplicate
        q.push_back(track(1)).expect("dup");
        assert!(q.contains_source_url("https://example.com/1.mp3"));
        assert_eq!(q.deduplicate(), 1);
        assert_eq!(q.len(), 25);
        assert_eq!(q.total_duration_ms(), Some(25 * 180_000));

        let page2 = q.page(2, 10);
        assert_eq!(page2.page, 2);
        assert_eq!(page2.total_pages, 3);
        assert_eq!(page2.total_tracks, 25);
        assert_eq!(page2.items.len(), 10);
        assert_eq!(page2.items[0].0, 11);

        let page_oob = q.page(99, 10);
        assert_eq!(page_oob.page, 3);
        assert_eq!(page_oob.items.len(), 5);

        let mut rng = StdRng::seed_from_u64(42);
        let before: Vec<String> = q.tracks().iter().map(|t| t.title.clone()).collect();
        q.shuffle(&mut rng);
        let after: Vec<String> = q.tracks().iter().map(|t| t.title.clone()).collect();
        assert_ne!(before, after);
        assert_eq!(after.len(), 25);

        let picked = q.pop_random(&mut rng).expect("random");
        assert!(picked.title.starts_with("Song "));
        assert_eq!(q.len(), 24);
    }

    #[test]
    fn large_queue_thousand_tracks() {
        let mut q = GuildQueue::new(1_000);
        let (added, skipped) = q.push_many((1..=1_000).map(track));
        assert_eq!(added, 1_000);
        assert_eq!(skipped, 0);
        let mut rng = StdRng::seed_from_u64(7);
        q.shuffle(&mut rng);
        assert_eq!(q.len(), 1_000);
        assert_eq!(q.page(1, 20).items.len(), 20);
        assert_eq!(q.page(50, 20).items.len(), 20);
    }
}
