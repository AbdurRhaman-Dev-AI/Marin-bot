use std::hint::black_box;
use std::time::Instant;

use marin_common::validate_public_http_url;
use marin_providers::{parse_iso8601_duration_ms, parse_user_query};

fn main() {
    let queries = [
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://music.youtube.com/playlist?list=PL1234567890abcdef",
        "https://example.com/audio/track.mp3",
        "local:fixtures/sample.wav",
        "ambient synthwave focus music",
    ];

    let iters = 1_000u32;
    let start = Instant::now();
    for _ in 0..iters {
        for q in queries {
            black_box(parse_user_query(q).is_ok());
        }
    }
    let elapsed = start.elapsed();
    println!(
        "providers/parse_5_mixed_queries: {:.2} us/batch ({} batches, {:?} total)",
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters),
        iters,
        elapsed
    );

    let durations = ["PT45S", "PT3M15S", "PT1H22M10S", "PT0S", "INVALID"];
    let start = Instant::now();
    for _ in 0..iters {
        for d in durations {
            black_box(parse_iso8601_duration_ms(d));
        }
    }
    let elapsed = start.elapsed();
    println!(
        "providers/parse_5_iso8601_durations: {:.2} us/batch ({} batches, {:?} total)",
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters),
        iters,
        elapsed
    );

    let urls = [
        "https://example.com/audio.mp3",
        "http://127.0.0.1/secret",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::ffff:127.0.0.1]/admin",
        "https://cdn.jamendo.example/track.ogg",
    ];
    let start = Instant::now();
    for _ in 0..iters {
        for u in urls {
            black_box(validate_public_http_url(u).is_ok());
        }
    }
    let elapsed = start.elapsed();
    println!(
        "security/validate_5_urls: {:.2} us/batch ({} batches, {:?} total)",
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters),
        iters,
        elapsed
    );
}
