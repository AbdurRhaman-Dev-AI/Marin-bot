//! Self-contained live demonstration mode (`marin-bot --demo`).
//!
//! Exercises the real Axum health server, real Symphonia WAV decoding, real FFmpeg
//! DSP filters, multi-server command & button execution, saved playlists, voting,
//! playback history/stats, and clean shutdown without requiring a live Discord token.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use marin_audio::{
    apply_ffmpeg_filter_to_pcm, generate_test_wav_bytes, probe_audio_duration_ms,
    AudioFilterConfig, MockVoiceBackend, ReconnectPolicy,
};
use marin_commands::{MarinApp, MemberAccess, SlashInput};
use marin_common::{AudioFilterPreset, ChannelId, GuildId, Locale, UserId};
use marin_config::{PlaybackConfig, ProvidersConfig};
use marin_database::InMemoryStore;
use marin_monitoring::{serve_health, BotMetrics};
use marin_music::MusicManager;
use marin_playlists::PlaylistService;
use marin_providers::ProviderHub;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn demo_slash(
    guild: u64,
    user: u64,
    cmd: &str,
    sub: Option<&str>,
    args: &[(&str, &str)],
    is_admin: bool,
    vc: u64,
) -> SlashInput {
    SlashInput {
        guild_id: Some(GuildId::from(guild)),
        channel_id: ChannelId::from(500 + guild),
        user_id: UserId::from(user),
        command_name: cmd.to_owned(),
        subcommand: sub.map(str::to_owned),
        args: args
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<HashMap<_, _>>(),
        access: MemberAccess {
            user_id: UserId::from(user),
            is_admin,
            has_dj_role: is_admin,
            user_voice_channel: Some(ChannelId::from(vc)),
            bot_voice_channel: Some(ChannelId::from(vc)),
            requester_id: Some(UserId::from(user)),
        },
        voice_listeners: 3,
        locale: Locale::En,
    }
}

fn show_reply(label: &str, reply: &marin_commands::RichReply) {
    if let Some(ref embed) = reply.embed {
        if let Ok(json) = serde_json::to_value(embed) {
            let title = json["title"].as_str().unwrap_or("");
            let desc = json["description"]
                .as_str()
                .unwrap_or("")
                .replace('\n', " | ");
            let buttons = if reply.components.is_empty() {
                0
            } else {
                reply.components.len()
            };
            println!("  [{label}] {title} -> {desc} (button_rows={buttons})");
        }
    }
}

#[allow(clippy::too_many_lines)]
pub async fn run_demo() -> anyhow::Result<()> {
    println!("============================================================");
    println!(
        "  MARIN BOT v{} — LIVE END-TO-END DEMO",
        env!("CARGO_PKG_VERSION")
    );
    println!("============================================================");

    // 1. Live Axum health & metrics server on an ephemeral local port
    let metrics = Arc::new(BotMetrics::new(env!("CARGO_PKG_VERSION")));
    let shutdown = CancellationToken::new();
    let probe_listener = TcpListener::bind("127.0.0.1:0").await?;
    let health_addr = probe_listener.local_addr()?;
    drop(probe_listener);

    let health_handle = tokio::spawn(serve_health(
        health_addr,
        Arc::clone(&metrics),
        shutdown.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    metrics.set_ready(true);

    let http = reqwest::Client::new();
    let health_body = http
        .get(format!("http://{health_addr}/health"))
        .send()
        .await?
        .text()
        .await?;
    let ready_status = http
        .get(format!("http://{health_addr}/ready"))
        .send()
        .await?
        .status();
    println!("\n[1] Health Server ({health_addr})");
    println!("  GET /health -> {health_body}");
    println!("  GET /ready  -> HTTP {ready_status}");

    // 2. Real WAV fixture generation + Symphonia decode probe + real FFmpeg DSP filters
    let demo_dir = std::env::temp_dir().join(format!("marin_demo_{}", std::process::id()));
    let _ = tokio::fs::remove_dir_all(&demo_dir).await;
    tokio::fs::create_dir_all(&demo_dir).await?;
    let track1_path = demo_dir.join("midnight_synth.wav");
    let track2_path = demo_dir.join("ocean_breeze.wav");
    tokio::fs::write(&track1_path, generate_test_wav_bytes(440.0, 600)).await?;
    tokio::fs::write(&track2_path, generate_test_wav_bytes(528.0, 450)).await?;

    let probed_ms = probe_audio_duration_ms(&track1_path)?;
    let bass_graph = AudioFilterConfig::with_preset(AudioFilterPreset::BassBoost)
        .ffmpeg_filter_graph()
        .unwrap_or_default();
    let nc_graph = AudioFilterConfig::with_preset(AudioFilterPreset::Nightcore)
        .ffmpeg_filter_graph()
        .unwrap_or_default();
    let bass_pcm = apply_ffmpeg_filter_to_pcm("ffmpeg", &track1_path, &bass_graph).await?;
    let nc_pcm = apply_ffmpeg_filter_to_pcm("ffmpeg", &track1_path, &nc_graph).await?;

    println!("\n[2] Real Audio Engine Verification");
    println!("  Symphonia probed midnight_synth.wav duration: {probed_ms:?} ms");
    println!(
        "  FFmpeg BassBoost filtered PCM output: {} bytes",
        bass_pcm.len()
    );
    println!(
        "  FFmpeg Nightcore filtered PCM output: {} bytes",
        nc_pcm.len()
    );

    // 3. Multi-server MARIN BOT command, queue, button, playlist, voting & stats walkthrough
    let playback_cfg = PlaybackConfig {
        default_volume: 80,
        max_queue_size: 100,
        max_playlist_import_tracks: 100,
        idle_disconnect_secs: 300,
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
        allowed_local_audio_dir: Some(demo_dir.clone()),
        ffmpeg_path: "ffmpeg".into(),
    };

    let voice = Arc::new(MockVoiceBackend::new());
    let store = Arc::new(InMemoryStore::new());
    let music = Arc::new(MusicManager::new(
        voice,
        Arc::clone(&metrics),
        playback_cfg.clone(),
        ReconnectPolicy::default(),
    ));
    let providers = Arc::new(ProviderHub::from_config(&providers_cfg)?);
    let playlists = Arc::new(PlaylistService::new(Arc::clone(&store)));
    let app = MarinApp::new(
        music,
        providers,
        playlists,
        store,
        Arc::clone(&metrics),
        Duration::from_secs(0),
        playback_cfg,
    );

    println!("\n[3] Two Independent Guild Sessions (Multi-Server Demo)");
    metrics.inc_active_guilds();
    metrics.inc_active_guilds();

    show_reply(
        "Guild A /play #1",
        &app.handle_slash(&demo_slash(
            1001,
            42,
            "play",
            None,
            &[("query", "local:midnight_synth.wav")],
            true,
            10,
        ))
        .await,
    );
    show_reply(
        "Guild A /play #2",
        &app.handle_slash(&demo_slash(
            1001,
            42,
            "play",
            None,
            &[("query", "local:ocean_breeze.wav")],
            true,
            10,
        ))
        .await,
    );
    show_reply(
        "Guild B /play #1",
        &app.handle_slash(&demo_slash(
            2002,
            88,
            "play",
            None,
            &[("query", "local:ocean_breeze.wav")],
            true,
            20,
        ))
        .await,
    );

    let dj_a = MemberAccess {
        user_id: UserId::from(42),
        is_admin: true,
        has_dj_role: true,
        user_voice_channel: Some(ChannelId::from(10)),
        bot_voice_channel: Some(ChannelId::from(10)),
        requester_id: Some(UserId::from(42)),
    };
    show_reply(
        "Guild A btn:toggle (pause)",
        &app.handle_button(GuildId::from(1001), "marin:toggle", &dj_a)
            .await,
    );
    show_reply(
        "Guild A /volume 125",
        &app.handle_slash(&demo_slash(
            1001,
            42,
            "volume",
            None,
            &[("level", "125")],
            true,
            10,
        ))
        .await,
    );
    show_reply(
        "Guild A /filter bass_boost",
        &app.handle_slash(&demo_slash(
            1001,
            42,
            "filter",
            None,
            &[("preset", "bass_boost")],
            true,
            10,
        ))
        .await,
    );
    show_reply(
        "Guild A /playlist save",
        &app.handle_slash(&demo_slash(
            1001,
            42,
            "playlist",
            Some("save"),
            &[("name", "ChillMix")],
            false,
            10,
        ))
        .await,
    );
    show_reply(
        "Guild A /playlist view",
        &app.handle_slash(&demo_slash(
            1001,
            42,
            "playlist",
            Some("view"),
            &[("name", "ChillMix")],
            false,
            10,
        ))
        .await,
    );
    show_reply(
        "Guild A /voteskip (1/2)",
        &app.handle_slash(&demo_slash(1001, 50, "voteskip", None, &[], false, 10))
            .await,
    );
    show_reply(
        "Guild A /voteskip (2/2)",
        &app.handle_slash(&demo_slash(1001, 51, "voteskip", None, &[], false, 10))
            .await,
    );
    show_reply(
        "Guild A /history",
        &app.handle_slash(&demo_slash(1001, 42, "history", None, &[], false, 10))
            .await,
    );
    show_reply(
        "Guild A /stats",
        &app.handle_slash(&demo_slash(1001, 42, "stats", None, &[], false, 10))
            .await,
    );

    let snap_a = app
        .music
        .snapshot(GuildId::from(1001))
        .await
        .expect("snap A");
    let snap_b = app
        .music
        .snapshot(GuildId::from(2002))
        .await
        .expect("snap B");
    println!("\n[4] Isolation Check");
    println!(
        "  Guild A -> state={:?}, vol={}%, filter={}, track={}",
        snap_a.state,
        snap_a.volume,
        snap_a.filter.preset,
        snap_a.current_track.map(|t| t.title).unwrap_or_default()
    );
    println!(
        "  Guild B -> state={:?}, vol={}%, filter={}, track={}",
        snap_b.state,
        snap_b.volume,
        snap_b.filter.preset,
        snap_b.current_track.map(|t| t.title).unwrap_or_default()
    );

    // 4. Final live /metrics snapshot & clean shutdown
    let metrics_body = http
        .get(format!("http://{health_addr}/metrics"))
        .send()
        .await?
        .text()
        .await?;
    println!("\n[5] Live Metrics Endpoint");
    println!("  GET /metrics -> {metrics_body}");

    app.music.shutdown_all().await;
    metrics.set_ready(false);
    shutdown.cancel();
    let _ = health_handle.await;
    let _ = tokio::fs::remove_dir_all(&demo_dir).await;

    println!("\nDEMO COMPLETED CLEANLY — 0 ERRORS.");
    Ok(())
}
