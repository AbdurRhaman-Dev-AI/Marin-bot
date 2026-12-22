use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use marin_audio::{generate_test_wav_bytes, MockVoiceBackend, ReconnectPolicy};
use marin_commands::{MarinApp, MemberAccess, SlashInput};
use marin_common::{ChannelId, GuildId, Locale, UserId};
use marin_config::{PlaybackConfig, ProvidersConfig};
use marin_database::{DataStore, InMemoryStore, UserPreferencesDoc};
use marin_monitoring::BotMetrics;
use marin_music::MusicManager;
use marin_playlists::PlaylistService;
use marin_providers::ProviderHub;

fn test_app(audio_dir: std::path::PathBuf) -> Arc<MarinApp<MockVoiceBackend, InMemoryStore>> {
    let playback_cfg = PlaybackConfig {
        default_volume: 80,
        max_queue_size: 100,
        max_playlist_import_tracks: 100,
        idle_disconnect_secs: 60,
        allow_24_7_mode: true,
        enable_history: true,
        enable_stats: true,
        history_retention_days: 30,
        default_locale: Locale::En,
    };
    let providers_cfg = ProvidersConfig {
        youtube_api_key: None,
        spotify_client_id: None,
        spotify_client_secret: None,
        jamendo_client_id: None,
        audius_app_name: "marin-bot".into(),
        allowed_local_audio_dir: Some(audio_dir),
        ffmpeg_path: "ffmpeg".into(),
    };
    let voice = Arc::new(MockVoiceBackend::new());
    let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
    let store = Arc::new(InMemoryStore::new());
    let music = Arc::new(MusicManager::new(
        voice,
        Arc::clone(&metrics),
        playback_cfg.clone(),
        ReconnectPolicy::default(),
    ));
    let providers = Arc::new(ProviderHub::from_config(&providers_cfg).expect("providers"));
    let playlists = Arc::new(PlaylistService::new(Arc::clone(&store)));

    Arc::new(MarinApp::new(
        music,
        providers,
        playlists,
        store,
        metrics,
        Duration::from_secs(0),
        playback_cfg,
    ))
}

#[allow(clippy::too_many_arguments)]
fn slash(
    guild_id: u64,
    user_id: u64,
    command: &str,
    subcommand: Option<&str>,
    args: &[(&str, &str)],
    is_admin: bool,
    has_dj: bool,
    vc: Option<u64>,
) -> SlashInput {
    SlashInput {
        guild_id: Some(GuildId::from(guild_id)),
        channel_id: ChannelId::from(999),
        user_id: UserId::from(user_id),
        command_name: command.to_owned(),
        subcommand: subcommand.map(str::to_owned),
        args: args
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<HashMap<_, _>>(),
        access: MemberAccess {
            user_id: UserId::from(user_id),
            is_admin,
            has_dj_role: has_dj,
            user_voice_channel: vc.map(ChannelId::from),
            bot_voice_channel: vc.map(ChannelId::from),
            requester_id: Some(UserId::from(user_id)),
        },
        voice_listeners: 3,
        locale: Locale::En,
    }
}

fn embed_title(reply: &marin_commands::RichReply) -> String {
    let val = serde_json::to_value(reply.embed.clone().expect("embed")).expect("json");
    val["title"].as_str().expect("title").to_owned()
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn end_to_end_playback_buttons_playlists_votes_and_privacy() {
    let dir = std::env::temp_dir().join(format!("marin_app_e2e_{}", std::process::id()));
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    tokio::fs::write(dir.join("alpha.wav"), generate_test_wav_bytes(440.0, 400))
        .await
        .expect("write alpha");
    tokio::fs::write(dir.join("beta.wav"), generate_test_wav_bytes(520.0, 400))
        .await
        .expect("write beta");

    let app = test_app(dir.clone());
    let g = GuildId::from(10);

    // Join & play two real local WAV fixtures
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(10, 1, "join", None, &[], false, false, Some(50)))
                .await
        ),
        "Connected"
    );
    let play1 = app
        .handle_slash(&slash(
            10,
            1,
            "play",
            None,
            &[("query", "local:alpha.wav")],
            false,
            false,
            Some(50),
        ))
        .await;
    assert!(play1.is_player_message);
    assert!(embed_title(&play1).contains("alpha"));

    let play2 = app
        .handle_slash(&slash(
            10,
            1,
            "play",
            None,
            &[("query", "local:beta.wav")],
            false,
            false,
            Some(50),
        ))
        .await;
    assert_eq!(embed_title(&play2), "Added to Queue");

    // Interactive button toggle pauses and resumes
    let access_dj = MemberAccess {
        user_id: UserId::from(1),
        is_admin: true,
        has_dj_role: true,
        user_voice_channel: Some(ChannelId::from(50)),
        bot_voice_channel: Some(ChannelId::from(50)),
        requester_id: Some(UserId::from(1)),
    };
    let paused = app.handle_button(g, "marin:toggle", &access_dj).await;
    assert!(embed_title(&paused).contains("Paused"));
    let resumed = app.handle_button(g, "marin:toggle", &access_dj).await;
    assert!(embed_title(&resumed).contains("Now Playing"));

    // Repeat, shuffle, volume, filter
    assert_eq!(
        embed_title(&app.handle_button(g, "marin:repeat", &access_dj).await),
        embed_title(
            &app.handle_slash(&slash(10, 1, "nowplaying", None, &[], true, true, Some(50)))
                .await
        )
    );
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(
                10,
                1,
                "volume",
                None,
                &[("level", "110")],
                true,
                true,
                Some(50)
            ))
            .await
        ),
        "Volume Updated"
    );
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(
                10,
                1,
                "filter",
                None,
                &[("preset", "bass_boost")],
                true,
                true,
                Some(50)
            ))
            .await
        ),
        "Audio Filter"
    );

    // Save & view personal playlist
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(
                10,
                1,
                "playlist",
                Some("save"),
                &[("name", "MyMix")],
                false,
                false,
                Some(50)
            ))
            .await
        ),
        "Playlist Saved"
    );
    assert!(embed_title(
        &app.handle_slash(&slash(
            10,
            1,
            "playlist",
            Some("view"),
            &[("name", "MyMix")],
            false,
            false,
            Some(50)
        ))
        .await
    )
    .contains("MyMix"));
    // Another user cannot view private playlist
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(
                10,
                2,
                "playlist",
                Some("view"),
                &[("name", "MyMix")],
                false,
                false,
                Some(50)
            ))
            .await
        ),
        "Action Failed"
    );

    // Vote skip threshold with 3 listeners at 50% => needs 2 votes
    let v1 = app
        .handle_slash(&slash(10, 2, "voteskip", None, &[], false, false, Some(50)))
        .await;
    assert_eq!(embed_title(&v1), "Vote Recorded");
    let v2 = app
        .handle_slash(&slash(10, 3, "voteskip", None, &[], false, false, Some(50)))
        .await;
    assert_eq!(embed_title(&v2), "Vote Passed");

    // History & stats recorded for user 1; user 4 opts out
    app.store
        .upsert_user_preferences(&UserPreferencesDoc {
            user_id: 4,
            locale: Locale::En,
            history_opt_out: true,
            updated_at: chrono::Utc::now(),
        })
        .await
        .expect("opt out");
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(10, 1, "history", None, &[], false, false, Some(50)))
                .await
        ),
        "Recently Played"
    );
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(10, 1, "stats", None, &[], false, false, Some(50)))
                .await
        ),
        "Server Music Stats"
    );

    // Admin sets DJ role, leaves cleanly
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(
                10,
                1,
                "djrole",
                None,
                &[("role", "777")],
                true,
                false,
                Some(50)
            ))
            .await
        ),
        "DJ Role Updated"
    );
    assert_eq!(app.guild_settings(g).await.dj_role_id, Some(777));
    assert_eq!(
        embed_title(
            &app.handle_slash(&slash(10, 1, "leave", None, &[], true, true, Some(50)))
                .await
        ),
        "Disconnected"
    );

    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[tokio::test]
async fn six_guilds_stay_isolated_under_concurrent_commands() {
    let dir = std::env::temp_dir().join(format!("marin_app_multi_{}", std::process::id()));
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await.expect("mkdir");
    tokio::fs::write(dir.join("song.wav"), generate_test_wav_bytes(440.0, 250))
        .await
        .expect("write wav");

    let app = test_app(dir.clone());
    let mut tasks = Vec::new();
    for g in 1_u64..=6 {
        let app_c = Arc::clone(&app);
        tasks.push(tokio::spawn(async move {
            let vol = (g * 25).to_string();
            let _ = app_c
                .handle_slash(&slash(
                    g,
                    g,
                    "play",
                    None,
                    &[("query", "local:song.wav")],
                    true,
                    true,
                    Some(100 + g),
                ))
                .await;
            let _ = app_c
                .handle_slash(&slash(
                    g,
                    g,
                    "volume",
                    None,
                    &[("level", &vol)],
                    true,
                    true,
                    Some(100 + g),
                ))
                .await;
            if g % 2 == 0 {
                let _ = app_c
                    .handle_slash(&slash(g, g, "pause", None, &[], true, true, Some(100 + g)))
                    .await;
            }
        }));
    }
    for t in tasks {
        t.await.expect("guild task");
    }

    for g in 1_u64..=6 {
        let snap = app.music.snapshot(GuildId::from(g)).await.expect("snap");
        assert_eq!(snap.volume, u8::try_from(g * 25).expect("vol"));
        let expected = if g % 2 == 0 {
            marin_common::PlaybackState::Paused
        } else {
            marin_common::PlaybackState::Playing
        };
        assert_eq!(snap.state, expected);
    }

    let _ = tokio::fs::remove_dir_all(&dir).await;
}
