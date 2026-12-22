//! Interactive Discord music player UI: Now Playing embeds, sleek 4×4 control panel,
//! track info embeds, queue pagination embeds, and playlist import summaries.

use std::fmt::Write as _;

use marin_common::{format_duration, PlaybackState, RepeatMode, Track};
use marin_music::{BatchEnqueueOutcome, SessionSnapshot};
use marin_providers::PlaylistImportResult;
use marin_queue::QueuePage;
use serenity::all::{
    ButtonStyle, CreateActionRow, CreateButton, CreateEmbed, CreateEmbedAuthor, CreateEmbedFooter,
};

use crate::responses::{MARIN_COLOR, MARIN_SUCCESS_COLOR, MARIN_WARN_COLOR};

const PANEL_ACCENT_COLOR: u32 = 0x007B_5CFF;
const PANEL_DIVIDER: &str = "━━━━━━━━  M A R I N   B O T  ━━━━━━━━";
const WAVEFORM_BARS: &str = "▁▃▆█▅▂▇█▄▂▆▅▃▁";

/// Real, actionable interactive buttons rendered on the Now Playing control panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerButtonAction {
    Pause,
    Resume,
    Skip,
    Shuffle,
    SeekBack,
    Previous,
    SeekForward,
    Repeat,
    VolumeDown,
    VolumeReset,
    VolumeUp,
    ToggleMute,
    QueuePage(usize),
    TrackInfo,
    Autoplay,
    Disconnect,
    // Backward-compatible aliases for legacy player messages / tests
    TogglePause,
    Stop,
}

impl PlayerButtonAction {
    pub fn custom_id(self) -> String {
        match self {
            Self::Pause => "marin:pause".to_owned(),
            Self::Resume => "marin:resume".to_owned(),
            Self::Skip => "marin:skip".to_owned(),
            Self::Shuffle => "marin:shuffle".to_owned(),
            Self::SeekBack => "marin:seek_back".to_owned(),
            Self::Previous => "marin:prev".to_owned(),
            Self::SeekForward => "marin:seek_fwd".to_owned(),
            Self::Repeat => "marin:repeat".to_owned(),
            Self::VolumeDown => "marin:vol_down".to_owned(),
            Self::VolumeReset => "marin:vol_reset".to_owned(),
            Self::VolumeUp => "marin:vol_up".to_owned(),
            Self::ToggleMute => "marin:mute".to_owned(),
            Self::QueuePage(page) => format!("marin:queue:{page}"),
            Self::TrackInfo => "marin:info".to_owned(),
            Self::Autoplay => "marin:autoplay".to_owned(),
            Self::Disconnect => "marin:disconnect".to_owned(),
            Self::TogglePause => "marin:toggle".to_owned(),
            Self::Stop => "marin:stop".to_owned(),
        }
    }

    pub fn parse(custom_id: &str) -> Option<Self> {
        match custom_id {
            "marin:pause" => Some(Self::Pause),
            "marin:resume" => Some(Self::Resume),
            "marin:skip" => Some(Self::Skip),
            "marin:shuffle" => Some(Self::Shuffle),
            "marin:seek_back" => Some(Self::SeekBack),
            "marin:prev" => Some(Self::Previous),
            "marin:seek_fwd" => Some(Self::SeekForward),
            "marin:repeat" => Some(Self::Repeat),
            "marin:vol_down" => Some(Self::VolumeDown),
            "marin:vol_reset" => Some(Self::VolumeReset),
            "marin:vol_up" => Some(Self::VolumeUp),
            "marin:mute" => Some(Self::ToggleMute),
            "marin:info" => Some(Self::TrackInfo),
            "marin:autoplay" => Some(Self::Autoplay),
            "marin:disconnect" => Some(Self::Disconnect),
            "marin:toggle" => Some(Self::TogglePause),
            "marin:stop" => Some(Self::Stop),
            other => other
                .strip_prefix("marin:queue:")
                .and_then(|p| p.parse::<usize>().ok())
                .map(|p| Self::QueuePage(p.max(1))),
        }
    }
}

fn render_progress_bar(position_ms: u64, duration_ms: Option<u64>) -> String {
    const SEGMENTS: u64 = 16;
    let Some(total) = duration_ms.filter(|d| *d > 0) else {
        return "▬▬▬▬▬▬▬▬🔘▬▬▬▬▬▬▬".to_owned();
    };
    let scaled = (u128::from(position_ms.min(total)) * u128::from(SEGMENTS)) / u128::from(total);
    let idx = usize::try_from(scaled)
        .unwrap_or(0)
        .min(usize::try_from(SEGMENTS - 1).unwrap_or(15));
    let seg_count = usize::try_from(SEGMENTS).unwrap_or(16);
    let mut bar = String::with_capacity(seg_count * 4);
    for i in 0..seg_count {
        if i == idx {
            bar.push('🔘');
        } else {
            bar.push('▬');
        }
    }
    bar
}

/// Builds the branded MARIN BOT Now Playing control-panel embed.
pub fn build_now_playing_embed(snap: &SessionSnapshot) -> CreateEmbed {
    let vol_display = if snap.is_muted {
        "Muted".to_owned()
    } else {
        format!("{}%", snap.volume)
    };
    let mut embed = CreateEmbed::new()
        .author(CreateEmbedAuthor::new("MARIN BOT"))
        .color(PANEL_ACCENT_COLOR)
        .footer(CreateEmbedFooter::new(format!(
            "Vol: {vol_display} • Repeat: {} • Shuffle: {} • Autoplay: {} • Filter: {}",
            snap.repeat_mode.label(),
            if snap.shuffle { "On" } else { "Off" },
            if snap.autoplay { "On" } else { "Off" },
            snap.filter.preset,
        )));

    let Some(ref track) = snap.current_track else {
        return embed
            .title("Nothing Playing")
            .description(format!(
                "Use `/play` or `/mplay` to start a song, direct audio link, or Audius playlist.\n\n{PANEL_DIVIDER}"
            ))
            .color(MARIN_WARN_COLOR);
    };

    let status_label = match snap.state {
        PlaybackState::Playing => "Now Playing",
        PlaybackState::Paused => "Paused",
        PlaybackState::Loading => "Loading...",
        PlaybackState::Stopped => "Stopped",
        PlaybackState::Idle => "Idle",
    };

    let pos_text = format_duration(snap.position_ms);
    let dur_text = track
        .duration_ms
        .map_or_else(|| "Live".to_owned(), format_duration);
    let progress = render_progress_bar(snap.position_ms, track.duration_ms);

    embed = embed
        .title(format!("{status_label} — {}", track.title))
        .description(format!(
            "**{}** • `{dur_text}`\n`{pos_text}` {progress} `{dur_text}`\n`{WAVEFORM_BARS}`\n\nRequested by <@{}> • Up next: `{}` track(s)\n{PANEL_DIVIDER}",
            track.artist,
            track.requested_by.get(),
            snap.queue_len,
        ))
        .url(&track.source_url);

    if let Some(ref thumb) = track.thumbnail_url {
        embed = embed.thumbnail(thumb);
    }

    embed
}

/// Builds the ephemeral Track Info embed shown when clicking `Track info`.
pub fn build_track_info_embed(snap: &SessionSnapshot) -> CreateEmbed {
    let Some(ref track) = snap.current_track else {
        return CreateEmbed::new()
            .title("Track Info")
            .description("Nothing is currently playing.")
            .color(MARIN_WARN_COLOR)
            .footer(CreateEmbedFooter::new("MARIN BOT"));
    };
    let pos_text = format_duration(snap.position_ms);
    let dur_text = track
        .duration_ms
        .map_or_else(|| "Live / Unknown".to_owned(), format_duration);
    let vol_text = if snap.is_muted {
        "Muted".to_owned()
    } else {
        format!("{}%", snap.volume)
    };
    let mut embed = CreateEmbed::new()
        .title(format!("Track Info — {}", track.title))
        .url(&track.source_url)
        .color(PANEL_ACCENT_COLOR)
        .description(format!(
            "**Artist:** {}\n**Duration:** `{pos_text} / {dur_text}`\n**Source:** `{}`\n**Requested by:** <@{}>\n**Volume:** `{vol_text}` • **Filter:** `{}`\n**Repeat:** `{}` • **Shuffle:** `{}` • **Autoplay:** `{}`\n**Queue remaining:** `{}` track(s)",
            track.artist,
            track.source_kind.label(),
            track.requested_by.get(),
            snap.filter.preset,
            snap.repeat_mode.label(),
            if snap.shuffle { "On" } else { "Off" },
            if snap.autoplay { "On" } else { "Off" },
            snap.queue_len,
        ))
        .footer(CreateEmbedFooter::new("MARIN BOT"));
    if let Some(ref thumb) = track.thumbnail_url {
        embed = embed.thumbnail(thumb);
    }
    embed
}

/// Builds the sleek 4×4 interactive control panel bound to real actions.
pub fn build_player_components(snap: &SessionSnapshot) -> Vec<CreateActionRow> {
    let has_track = snap.current_track.is_some();
    vec![
        build_transport_row(snap, has_track),
        build_navigation_row(snap, has_track),
        build_volume_row(snap, has_track),
        build_utility_row(snap, has_track),
    ]
}

fn build_transport_row(snap: &SessionSnapshot, has_track: bool) -> CreateActionRow {
    let is_paused = snap.state == PlaybackState::Paused;
    let is_playing = snap.state == PlaybackState::Playing;
    let shuffle_label = if snap.shuffle {
        "🔀 Shuffle: On"
    } else {
        "🔀 Shuffle"
    };
    let shuffle_style = if snap.shuffle {
        ButtonStyle::Success
    } else {
        ButtonStyle::Secondary
    };
    CreateActionRow::Buttons(vec![
        CreateButton::new(PlayerButtonAction::Pause.custom_id())
            .label("⏸ Pause")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track || !is_playing),
        CreateButton::new(PlayerButtonAction::Resume.custom_id())
            .label("▶ Resume")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track || !is_paused),
        CreateButton::new(PlayerButtonAction::Skip.custom_id())
            .label("⏭ Skip")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::Shuffle.custom_id())
            .label(shuffle_label)
            .style(shuffle_style),
    ])
}

fn build_navigation_row(snap: &SessionSnapshot, has_track: bool) -> CreateActionRow {
    let repeat_label = match snap.repeat_mode {
        RepeatMode::Off => "🔁 Loop mode",
        RepeatMode::Track => "🔂 Loop: Track",
        RepeatMode::Queue => "🔁 Loop: Queue",
    };
    let repeat_style = if snap.repeat_mode == RepeatMode::Off {
        ButtonStyle::Secondary
    } else {
        ButtonStyle::Success
    };
    CreateActionRow::Buttons(vec![
        CreateButton::new(PlayerButtonAction::SeekBack.custom_id())
            .label("⏪ -10 Seconds")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::Previous.custom_id())
            .label("⏮ Previous")
            .style(ButtonStyle::Secondary)
            .disabled(!snap.has_previous),
        CreateButton::new(PlayerButtonAction::SeekForward.custom_id())
            .label("⏩ +10 Seconds")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::Repeat.custom_id())
            .label(repeat_label)
            .style(repeat_style),
    ])
}

fn build_volume_row(snap: &SessionSnapshot, has_track: bool) -> CreateActionRow {
    let vol_label = if snap.is_muted {
        "🔇 Vol 0%".to_owned()
    } else {
        format!("🔊 Vol {}%", snap.volume)
    };
    let mute_label = if snap.is_muted {
        "🔊 Unmute"
    } else {
        "🔇 Toggle mute"
    };
    let mute_style = if snap.is_muted {
        ButtonStyle::Success
    } else {
        ButtonStyle::Secondary
    };
    CreateActionRow::Buttons(vec![
        CreateButton::new(PlayerButtonAction::VolumeDown.custom_id())
            .label("🔉 -10 Volume")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::VolumeReset.custom_id())
            .label(vol_label)
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::VolumeUp.custom_id())
            .label("🔊 +10 Volume")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::ToggleMute.custom_id())
            .label(mute_label)
            .style(mute_style)
            .disabled(!has_track),
    ])
}

fn build_utility_row(snap: &SessionSnapshot, has_track: bool) -> CreateActionRow {
    let autoplay_label = if snap.autoplay {
        "✨ Autoplay: On"
    } else {
        "✨ Autoplay"
    };
    CreateActionRow::Buttons(vec![
        CreateButton::new(PlayerButtonAction::QueuePage(1).custom_id())
            .label(format!("📜 Next in queue ({})", snap.queue_len))
            .style(ButtonStyle::Secondary),
        CreateButton::new(PlayerButtonAction::TrackInfo.custom_id())
            .label("ℹ️ Track info")
            .style(ButtonStyle::Secondary)
            .disabled(!has_track),
        CreateButton::new(PlayerButtonAction::Autoplay.custom_id())
            .label(autoplay_label)
            .style(ButtonStyle::Primary),
        CreateButton::new(PlayerButtonAction::Disconnect.custom_id())
            .label("⏹ Disconnect")
            .style(ButtonStyle::Danger),
    ])
}

/// Builds a paginated Discord embed for `/mqueue view` and the `Next in queue` button.
pub fn build_queue_embed(page: &QueuePage, current: Option<&Track>) -> CreateEmbed {
    let mut lines = Vec::new();
    if let Some(track) = current {
        let dur = track
            .duration_ms
            .map_or_else(|| "?".to_owned(), format_duration);
        lines.push(format!(
            "**Now Playing:** {} — *{}* (`{dur}`)\n",
            track.title, track.artist
        ));
    }

    if page.items.is_empty() {
        lines.push("The upcoming queue is empty.".to_owned());
    } else {
        for (pos, track) in &page.items {
            let dur = track
                .duration_ms
                .map_or_else(|| "?".to_owned(), format_duration);
            lines.push(format!(
                "`{pos}.` **{}** — {} (`{dur}`) • <@{}>",
                track.title,
                track.artist,
                track.requested_by.get()
            ));
        }
    }

    let total_dur = page
        .total_duration_ms
        .map_or_else(|| "Unknown".to_owned(), format_duration);

    CreateEmbed::new()
        .title("Server Music Queue")
        .description(lines.join("\n"))
        .color(MARIN_COLOR)
        .footer(CreateEmbedFooter::new(format!(
            "MARIN BOT • Page {}/{} • {} track(s) • Total duration: {total_dur}",
            page.page, page.total_pages, page.total_tracks
        )))
}

/// Builds pagination buttons for queue pages when multiple pages exist.
pub fn build_queue_components(page: &QueuePage) -> Vec<CreateActionRow> {
    if page.total_pages <= 1 {
        return Vec::new();
    }
    let prev = CreateButton::new(
        PlayerButtonAction::QueuePage(page.page.saturating_sub(1).max(1)).custom_id(),
    )
    .label("Prev Page")
    .style(ButtonStyle::Secondary)
    .disabled(page.page <= 1);
    let next = CreateButton::new(
        PlayerButtonAction::QueuePage((page.page + 1).min(page.total_pages)).custom_id(),
    )
    .label("Next Page")
    .style(ButtonStyle::Secondary)
    .disabled(page.page >= page.total_pages);
    vec![CreateActionRow::Buttons(vec![prev, next])]
}

/// Builds a clear summary embed after importing playlist metadata.
pub fn build_playlist_import_embed(
    result: &PlaylistImportResult,
    batch: &BatchEnqueueOutcome,
) -> CreateEmbed {
    let mut desc = format!(
        "**Playlist:** {}\n**Imported metadata:** `{}` track(s)\n**Unavailable / private / deleted:** `{}` track(s)\n**Queued for playback:** `{}` track(s)",
        result.title,
        result.tracks.len(),
        result.unavailable_tracks.len(),
        batch.queued_count + usize::from(batch.started_track.is_some()),
    );
    if result.truncated_by_limit {
        desc.push_str("\n*Note: Import stopped at the configured server playlist limit.*");
    }
    if batch.skipped_queue_full > 0 {
        let _ = write!(
            desc,
            "\n*{} track(s) skipped because the queue reached its maximum capacity.*",
            batch.skipped_queue_full
        );
    }
    if let Some(ref notice) = result.audio_playable_notice {
        let _ = write!(desc, "\n\n**Audio notice:** {notice}");
    }

    CreateEmbed::new()
        .title("Playlist Metadata Imported")
        .description(desc)
        .color(if batch.unplayable_count > 0 {
            MARIN_WARN_COLOR
        } else {
            MARIN_SUCCESS_COLOR
        })
        .footer(CreateEmbedFooter::new("MARIN BOT"))
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use marin_audio::AudioFilterConfig;
    use marin_common::{GuildId, TrackId, TrackSourceKind, UserId};

    use super::*;

    fn sample_snap(with_track: bool, paused: bool, has_prev: bool) -> SessionSnapshot {
        SessionSnapshot {
            guild_id: GuildId::from(1),
            state: if !with_track {
                PlaybackState::Idle
            } else if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            },
            voice_channel: None,
            current_track: with_track.then(|| Track {
                id: TrackId::new(),
                title: "Test Track".into(),
                artist: "Artist".into(),
                duration_ms: Some(210_000),
                thumbnail_url: Some("https://img.example/cover.jpg".into()),
                source_url: "https://example.com/t.mp3".into(),
                stream_url: Some("https://example.com/t.mp3".into()),
                source_kind: TrackSourceKind::DirectUrl,
                playable: true,
                unavailability_reason: None,
                requested_by: UserId::from(7),
                added_at: Utc::now(),
            }),
            queue_len: 3,
            has_previous: has_prev,
            volume: 80,
            is_muted: false,
            repeat_mode: RepeatMode::Queue,
            shuffle: true,
            autoplay: false,
            twenty_four_seven: false,
            filter: AudioFilterConfig::off(),
            position_ms: 45_000,
            worker_active: with_track,
        }
    }

    #[test]
    fn parses_all_button_custom_ids() {
        for action in [
            PlayerButtonAction::Pause,
            PlayerButtonAction::Resume,
            PlayerButtonAction::Skip,
            PlayerButtonAction::Shuffle,
            PlayerButtonAction::SeekBack,
            PlayerButtonAction::Previous,
            PlayerButtonAction::SeekForward,
            PlayerButtonAction::Repeat,
            PlayerButtonAction::VolumeDown,
            PlayerButtonAction::VolumeReset,
            PlayerButtonAction::VolumeUp,
            PlayerButtonAction::ToggleMute,
            PlayerButtonAction::QueuePage(3),
            PlayerButtonAction::TrackInfo,
            PlayerButtonAction::Autoplay,
            PlayerButtonAction::Disconnect,
            PlayerButtonAction::TogglePause,
            PlayerButtonAction::Stop,
        ] {
            let id = action.custom_id();
            assert_eq!(PlayerButtonAction::parse(&id), Some(action));
        }
        assert_eq!(PlayerButtonAction::parse("unknown"), None);
    }

    #[test]
    fn renders_now_playing_embed_and_four_by_four_panel() {
        let snap = sample_snap(true, true, false);
        let embed_json = serde_json::to_value(build_now_playing_embed(&snap)).expect("embed json");
        assert!(embed_json["title"]
            .as_str()
            .expect("title")
            .contains("Paused"));
        let desc = embed_json["description"].as_str().expect("desc");
        assert!(desc.contains("0:45"));
        assert!(desc.contains("3:30"));
        assert!(desc.contains("M A R I N"));

        let rows = build_player_components(&snap);
        assert_eq!(rows.len(), 4);
        for row in &rows {
            let row_json = serde_json::to_value(row).expect("row json");
            assert_eq!(row_json["components"].as_array().expect("buttons").len(), 4);
        }

        let first_row = serde_json::to_value(&rows[0]).expect("first row");
        assert_eq!(first_row["components"][0]["disabled"], true); // Pause disabled while paused
        assert_eq!(first_row["components"][1]["disabled"], false); // Resume enabled while paused
        let second_row = serde_json::to_value(&rows[1]).expect("second row");
        assert_eq!(second_row["components"][1]["disabled"], true); // Previous disabled when !has_prev
    }
}
