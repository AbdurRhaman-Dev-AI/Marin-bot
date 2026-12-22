use std::collections::HashMap;

use axum::extract::Query;
use axum::routing::get;
use axum::{Json, Router};
use marin_audio::{build_streaming_http_client, generate_test_wav_bytes};
use marin_common::{MarinError, SecretString, TrackSourceKind, UserId};
use marin_providers::{
    AudioSourceProvider, AudiusProvider, DirectAudioProvider, ImportProgress, JamendoProvider,
    LocalAudioProvider, MetadataProvider, YouTubeMetadataProvider,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use url::Url;

async fn spawn_mock_server(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn local_provider_resolves_wav_and_blocks_traversal() {
    let base = std::env::temp_dir().join(format!("marin_local_provider_{}", std::process::id()));
    let _ = tokio::fs::remove_dir_all(&base).await;
    tokio::fs::create_dir_all(&base)
        .await
        .expect("create temp audio dir");

    let wav_path = base.join("fixture.wav");
    tokio::fs::write(&wav_path, generate_test_wav_bytes(440.0, 500))
        .await
        .expect("write wav");
    let txt_path = base.join("notes.txt");
    tokio::fs::write(&txt_path, b"not audio")
        .await
        .expect("write txt");

    let provider = LocalAudioProvider::new(base.clone());
    let track = provider
        .resolve_relative("fixture.wav", UserId::from(42))
        .expect("resolve valid wav");
    assert!(track.playable);
    assert_eq!(track.source_kind, TrackSourceKind::LocalFile);
    assert_eq!(track.duration_ms, Some(500));
    assert_eq!(track.title, "fixture");

    assert!(provider
        .resolve_relative("../escape.wav", UserId::from(42))
        .is_err());
    assert!(provider
        .resolve_relative("/abs/path.wav", UserId::from(42))
        .is_err());
    assert!(provider
        .resolve_relative("C:\\Windows\\a.wav", UserId::from(42))
        .is_err());
    assert!(matches!(
        provider.resolve_relative("notes.txt", UserId::from(42)),
        Err(MarinError::AudioUnsupported(_))
    ));

    let _ = tokio::fs::remove_dir_all(&base).await;
}

fn mock_playlist_page(page_token: Option<&str>) -> Value {
    let (items, next): (Vec<Value>, Option<&str>) = match page_token {
        None => {
            let v = (1..=20)
                .map(|i| {
                    json!({
                        "snippet": {
                            "title": format!("Track {i}"),
                            "videoOwnerChannelTitle": format!("Artist {i}"),
                            "resourceId": { "videoId": format!("vid_{i}") },
                            "thumbnails": { "high": { "url": format!("https://img.example/{i}.jpg") } }
                        },
                        "status": { "privacyStatus": "public" }
                    })
                })
                .collect();
            (v, Some("page2"))
        }
        Some("page2") => {
            let mut v = vec![
                json!({
                    "snippet": { "title": "Private video", "resourceId": { "videoId": "priv_1" } },
                    "status": { "privacyStatus": "private" }
                }),
                json!({
                    "snippet": { "title": "Deleted video", "resourceId": { "videoId": "del_1" } },
                    "status": { "privacyStatus": "public" }
                }),
            ];
            for i in 21..=38 {
                v.push(json!({
                    "snippet": {
                        "title": format!("Track {i}"),
                        "channelTitle": format!("Artist {i}"),
                        "resourceId": { "videoId": format!("vid_{i}") }
                    },
                    "status": { "privacyStatus": "public" }
                }));
            }
            (v, Some("page3"))
        }
        Some("page3") => {
            let v = (39..=58)
                .map(|i| {
                    json!({
                        "snippet": {
                            "title": format!("Track {i}"),
                            "channelTitle": format!("Artist {i}"),
                            "resourceId": { "videoId": format!("vid_{i}") }
                        },
                        "status": { "privacyStatus": "unlisted" }
                    })
                })
                .collect();
            (v, None)
        }
        _ => (Vec::new(), None),
    };

    json!({
        "items": items,
        "nextPageToken": next,
        "pageInfo": { "totalResults": 60 }
    })
}

fn build_youtube_mock_router() -> Router {
    Router::new()
        .route(
            "/playlists",
            get(|| async {
                Json(json!({
                    "items": [{ "snippet": { "title": "MARIN Test Playlist" } }]
                }))
            }),
        )
        .route(
            "/playlistItems",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                Json(mock_playlist_page(
                    params.get("pageToken").map(String::as_str),
                ))
            }),
        )
        .route(
            "/videos",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                let ids = params.get("id").cloned().unwrap_or_default();
                let items: Vec<Value> = ids
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|id| {
                        json!({
                            "id": id,
                            "snippet": {
                                "title": format!("Single {id}"),
                                "channelTitle": "Test Channel",
                                "thumbnails": { "medium": { "url": "https://img.example/single.jpg" } }
                            },
                            "contentDetails": { "duration": "PT3M15S" }
                        })
                    })
                    .collect();
                Json(json!({ "items": items }))
            }),
        )
}

#[tokio::test]
async fn youtube_provider_paginates_preserves_order_reports_unavailable_and_truncates() {
    let base = spawn_mock_server(build_youtube_mock_router()).await;
    let client = build_streaming_http_client().expect("http client");
    let provider =
        YouTubeMetadataProvider::with_base_url(client, SecretString::new("test-key"), base);

    // Single video lookup
    let single = provider
        .fetch_track_metadata("vid_1", UserId::from(1))
        .await
        .expect("single video metadata");
    assert_eq!(single.source_kind, TrackSourceKind::YouTubeMetadataOnly);
    assert!(!single.playable);
    assert_eq!(single.duration_ms, Some(195_000));

    // Full 3-page import with progress channel
    let (tx, mut rx) = mpsc::channel::<ImportProgress>(16);
    let result = provider
        .import_playlist("PL_TEST", UserId::from(1), 100, Some(tx))
        .await
        .expect("import playlist");

    assert_eq!(result.title, "MARIN Test Playlist");
    assert_eq!(result.tracks.len(), 58);
    assert_eq!(result.unavailable_tracks.len(), 2);
    assert!(!result.truncated_by_limit);
    assert!(result.audio_playable_notice.is_some());
    assert_eq!(result.tracks[0].title, "Track 1");
    assert_eq!(result.tracks[57].title, "Track 58");
    assert_eq!(result.tracks[0].duration_ms, Some(195_000));
    assert!(result
        .tracks
        .iter()
        .all(|t| !t.playable && t.source_kind == TrackSourceKind::YouTubeMetadataOnly));

    let mut saw_done = false;
    while let Ok(p) = rx.try_recv() {
        if p.done {
            saw_done = true;
            assert_eq!(p.imported, 58);
            assert_eq!(p.unavailable, 2);
        }
    }
    assert!(saw_done, "expected final done=true ImportProgress event");

    // Truncation limit test
    let limited = provider
        .import_playlist("PL_TEST", UserId::from(1), 25, None)
        .await
        .expect("limited import");
    assert_eq!(limited.tracks.len(), 25);
    assert!(limited.truncated_by_limit);
    assert_eq!(limited.unavailable_tracks.len(), 2);
}

#[tokio::test]
async fn audius_and_jamendo_search_and_recommend() {
    let audius_app = Router::new().route(
        "/tracks/search",
        get(|| async {
            Json(json!({
                "data": [
                    {
                        "id": "a1",
                        "title": "Sunset Drive",
                        "duration": 200,
                        "permalink": "/artist/sunset-drive",
                        "user": { "name": "Synthwave" },
                        "artwork": { "150x150": "https://img.example/a1.jpg" }
                    },
                    {
                        "id": "a2",
                        "title": "Night Lights",
                        "duration": 180,
                        "permalink": "/artist/night-lights",
                        "user": { "name": "Synthwave" }
                    }
                ]
            }))
        }),
    );
    let audius_base = spawn_mock_server(audius_app).await;
    let client = build_streaming_http_client().expect("http client");
    let audius = AudiusProvider::with_base_url(client.clone(), "marin-bot", audius_base);
    let found = audius
        .search("synth", 5, UserId::from(7))
        .await
        .expect("audius search");
    assert_eq!(found.len(), 2);
    assert!(found[0].playable);
    assert_eq!(found[0].source_kind, TrackSourceKind::Audius);
    assert_eq!(found[0].duration_ms, Some(200_000));

    let recs = audius
        .recommend(&found[0], 5, UserId::from(7))
        .await
        .expect("audius recommend");
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].title, "Night Lights");

    let jamendo_app = Router::new().route(
        "/tracks/",
        get(|| async {
            Json(json!({
                "results": [
                    {
                        "name": "Morning Breeze",
                        "artist_name": "Acoustic Duo",
                        "duration": 240,
                        "audio": "https://cdn.jamendo.example/morning.mp3",
                        "image": "https://cdn.jamendo.example/cover.jpg",
                        "shareurl": "https://jamendo.com/track/1"
                    },
                    {
                        "name": "Quiet Forest",
                        "artist_name": "Acoustic Duo",
                        "duration": 210,
                        "audio": "https://cdn.jamendo.example/forest.mp3",
                        "shareurl": "https://jamendo.com/track/2"
                    }
                ]
            }))
        }),
    );
    let jamendo_base = spawn_mock_server(jamendo_app).await;
    let jamendo = JamendoProvider::with_base_url(client, SecretString::new("j-id"), jamendo_base);
    let j_found = jamendo
        .search("acoustic", 5, UserId::from(7))
        .await
        .expect("jamendo search");
    assert_eq!(j_found.len(), 2);
    assert!(j_found[0].playable);
    assert_eq!(j_found[0].source_kind, TrackSourceKind::Jamendo);
    let j_recs = jamendo
        .recommend(&j_found[0], 5, UserId::from(7))
        .await
        .expect("jamendo recommend");
    assert_eq!(j_recs.len(), 1);
    assert_eq!(j_recs[0].title, "Quiet Forest");
}

#[tokio::test]
async fn direct_provider_allows_public_and_blocks_ssrf() {
    let client = build_streaming_http_client().expect("http client");
    let direct = DirectAudioProvider::new(client, false);

    let ok_url = Url::parse("https://example.com/audio/song.mp3").expect("url");
    let track = direct
        .resolve_url(&ok_url, UserId::from(1))
        .await
        .expect("direct track");
    assert!(track.playable);
    assert_eq!(track.source_kind, TrackSourceKind::DirectUrl);
    assert_eq!(track.title, "song.mp3");

    let bad_url = Url::parse("http://127.0.0.1/internal.mp3").expect("url");
    assert!(direct.resolve_url(&bad_url, UserId::from(1)).await.is_err());

    let meta_url = Url::parse("http://169.254.169.254/latest/meta-data/").expect("url");
    assert!(direct
        .resolve_url(&meta_url, UserId::from(1))
        .await
        .is_err());
}

#[tokio::test]
async fn audius_resolve_playlist_preserves_order_and_skips_unstreamable() {
    use marin_providers::ResolvedAudiusUrl;

    let app = Router::new().route(
        "/resolve",
        get(|| async {
            Json(json!({
                "data": [
                    {
                        "id": "pl_123",
                        "playlist_name": "Late Night Mix",
                        "tracks": [
                            {
                                "id": "t1",
                                "title": "First Song",
                                "duration": 120,
                                "is_streamable": true,
                                "stream": { "url": "https://cdn.audius.example/t1.mp3" },
                                "user": { "name": "Artist One" }
                            },
                            {
                                "id": "t2",
                                "title": "Blocked Song",
                                "duration": 150,
                                "is_streamable": false,
                                "user": { "name": "Artist Two" }
                            },
                            {
                                "id": "t3",
                                "title": "Second Song",
                                "duration": 180,
                                "is_streamable": true,
                                "stream": { "url": "https://cdn.audius.example/t3.mp3" },
                                "user": { "name": "Artist Three" }
                            }
                        ]
                    }
                ]
            }))
        }),
    );
    let base = spawn_mock_server(app).await;
    let client = build_streaming_http_client().expect("http client");
    let audius = AudiusProvider::with_base_url(client, "marin-bot", base);

    let resolved = audius
        .resolve_url(
            "https://audius.co/dj/playlist/late-night-mix",
            UserId::from(9),
            10,
        )
        .await
        .expect("resolve playlist");
    let ResolvedAudiusUrl::Playlist(pl) = resolved else {
        panic!("expected playlist result");
    };
    assert_eq!(pl.title, "Late Night Mix");
    assert_eq!(pl.tracks.len(), 2);
    assert_eq!(pl.tracks[0].title, "First Song");
    assert_eq!(
        pl.tracks[0].stream_url.as_deref(),
        Some("https://cdn.audius.example/t1.mp3")
    );
    assert_eq!(pl.tracks[1].title, "Second Song");
    assert!(pl.audio_playable_notice.is_none());
}
