use std::hint::black_box;
use std::time::Instant;

use chrono::Utc;
use marin_common::{Track, TrackId, TrackSourceKind, UserId};
use marin_queue::GuildQueue;
use rand::rngs::StdRng;
use rand::SeedableRng;

fn make_track(idx: usize) -> Track {
    Track {
        id: TrackId::new(),
        title: format!("Bench Track {idx}"),
        artist: "Bench Artist".to_owned(),
        duration_ms: Some(180_000),
        thumbnail_url: None,
        source_url: format!("https://example.com/bench/{idx}.mp3"),
        stream_url: Some(format!("https://example.com/bench/{idx}.mp3")),
        source_kind: TrackSourceKind::DirectUrl,
        playable: true,
        unavailability_reason: None,
        requested_by: UserId::from(1),
        added_at: Utc::now(),
    }
}

fn main() {
    let sample_tracks: Vec<Track> = (0..1_000).map(make_track).collect();

    // 1. Push 1,000 tracks
    let iters = 100u32;
    let start = Instant::now();
    for _ in 0..iters {
        let mut q = GuildQueue::new(1_000);
        let (added, _) = q.push_many(sample_tracks.iter().cloned());
        black_box(added);
    }
    let elapsed = start.elapsed();
    println!(
        "queue/push_1000_tracks: {:.2} us/iter ({} iters, {:?} total)",
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters),
        iters,
        elapsed
    );

    // 2. Shuffle 1,000 tracks
    let mut q = GuildQueue::new(1_000);
    let _ = q.push_many(sample_tracks.iter().cloned());
    let mut rng = StdRng::seed_from_u64(42);
    let iters = 200u32;
    let start = Instant::now();
    for _ in 0..iters {
        q.shuffle(&mut rng);
        black_box(q.len());
    }
    let elapsed = start.elapsed();
    println!(
        "queue/shuffle_1000_tracks: {:.2} us/iter ({} iters, {:?} total)",
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters),
        iters,
        elapsed
    );

    // 3. Paginate + deduplicate 1,000 tracks
    let iters = 100u32;
    let start = Instant::now();
    for _ in 0..iters {
        let mut copy = q.clone();
        let page = copy.page(25, 20);
        let removed = copy.deduplicate();
        black_box((page.items.len(), removed));
    }
    let elapsed = start.elapsed();
    println!(
        "queue/paginate_and_dedup_1000_tracks: {:.2} us/iter ({} iters, {:?} total)",
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters),
        iters,
        elapsed
    );
}
