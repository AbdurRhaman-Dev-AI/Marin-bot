//! Interactive Discord music player UI: Now Playing embeds, live button controls,
//! queue pagination embeds, and playlist import summaries.

use std::fmt::Write as _;

use marin_common::{format_duration, PlaybackState, RepeatMode, Track};
use marin_music::{BatchEnqueueOutcome, SessionSnapshot};
use marin_providers::PlaylistImportResult;
use marin_queue::QueuePage;
use serenity::all::{ButtonStyle, CreateActionRow, CreateButton, CreateEmbed, CreateEmbedFooter};

use crate::responses::{MARIN_COLOR, MARIN_SUCCESS_COLOR, MARIN_WARN_COLOR};

/// Real, actionable interactive buttons rendered on the Now Playing player message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerButtonAction {
    Previous,
    TogglePause,
    Skip,
    Stop,
    Shuffle,
    Repeat,
    QueuePage(usize),
}

impl PlayerButtonAction {
    pub fn custom_id(self) -> String {
        match self {
            Self::Previous => "marin:prev".to_owned(),
            Self::TogglePause => "marin:toggle".to_owned(),
            Self::Skip => "marin:skip".to_owned(),
            Self::Stop => "marin:stop".to_owned(),
            Self::Shuffle => "marin:shuffle".to_owned(),
            Self::Repeat => "marin:repeat".to_owned(),
            Self::QueuePage(page) => format!("marin:queue:{page}"),
        }
    }

    pub fn parse(custom_id: &str) -> Option<Self> {
        match custom_id {
            "marin:prev" => Some(Self::Previous),
            "marin:toggle" => Some(Self::TogglePause),
            "marin:skip" => Some(Self::Skip),
            "marin:stop" => Some(Self::Stop),
            "marin:shuffle" => Some(Self::Shuffle),
            "marin:repeat" => Some(Self::Repeat),
            other => other
                .strip_prefix("marin:queue:")
                .and_then(|p| p.parse::<usize>().ok())
                .map(|p| Self::QueuePage(p.max(1))),
        }
    }
}

/// Builds the branded MARIN BOT Now Playing embed.
pub fn build_now_playing_embed(snap: &SessionSnapshot) -> CreateEmbed {
    let mut embed = CreateEmbed::new()
        .color(MARIN_COLOR)
        .footer(CreateEmbedFooter::new(format!(
            "MARIN BOT • Vol: {}% • Repeat: {} • Shuffle: {} • Autoplay: {} • Filter: {}",
            snap.volume,
            snap.repeat_mode.label(),
            if snap.shuffle { "On" } else { "Off" },
            if snap.autoplay { "On" } else { "Off" },
            snap.filter.preset,
        )));

    let Some(ref track) = snap.current_track else {
        return embed
            .title("Nothing Playing")
            .description(
                "Use `/mplay` to add an authorized audio track or import playlist metadata.",
            )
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
        .map_or_else(|| "Live / Unknown".to_owned(), format_duration);

    embed = embed
        .title(format!("{status_label} — {}", track.title))
        .description(format!(
            "**Artist:** {}\n**Duration:** `{pos_text} / {dur_text}`\n**Requested by:** <@{}>\n**Up next in queue:** `{}` track(s)",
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

/// Builds the interactive player button rows bound to real actions.
pub fn build_player_components(snap: &SessionSnapshot) -> Vec<CreateActionRow> {
    let has_track = snap.current_track.is_some();
    let is_paused = snap.state == PlaybackState::Paused;

    let prev_btn = CreateButton::new(PlayerButtonAction::Previous.custom_id())
        .label("Previous")
        .style(ButtonStyle::Secondary)
        .disabled(!snap.has_previous);

    let toggle_btn = CreateButton::new(PlayerButtonAction::TogglePause.custom_id())
        .label(if is_paused { "Resume" } else { "Pause" })
        .style(if is_paused {
            ButtonStyle::Success
        } else {
            ButtonStyle::Primary
        })
        .disabled(!has_track);

    let skip_btn = CreateButton::new(PlayerButtonAction::Skip.custom_id())
        .label("Skip")
        .style(ButtonStyle::Primary)
        .disabled(!has_track);

    let stop_btn = CreateButton::new(PlayerButtonAction::Stop.custom_id())
        .label("Stop")
        .style(ButtonStyle::Danger)
        .disabled(!has_track && snap.queue_len == 0);

    let shuffle_btn = CreateButton::new(PlayerButtonAction::Shuffle.custom_id())
        .label(if snap.shuffle {
            "Shuffle: On"
        } else {
            "Shuffle: Off"
        })
        .style(if snap.shuffle {
            ButtonStyle::Success
        } else {
            ButtonStyle::Secondary
        });

    let repeat_label = match snap.repeat_mode {
        RepeatMode::Off => "Repeat: Off",
        RepeatMode::Track => "Repeat: Track",
        RepeatMode::Queue => "Repeat: Queue",
    };
    let repeat_btn = CreateButton::new(PlayerButtonAction::Repeat.custom_id())
        .label(repeat_label)
        .style(if snap.repeat_mode == RepeatMode::Off {
            ButtonStyle::Secondary
        } else {
            ButtonStyle::Success
        });

    let queue_btn = CreateButton::new(PlayerButtonAction::QueuePage(1).custom_id())
        .label(format!("Queue ({})", snap.queue_len))
        .style(ButtonStyle::Secondary);

    vec![
        CreateActionRow::Buttons(vec![prev_btn, toggle_btn, skip_btn, stop_btn]),
        CreateActionRow::Buttons(vec![shuffle_btn, repeat_btn, queue_btn]),
    ]
}

/// Builds a paginated Discord embed for `/queue view` and the `Queue` button.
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
            PlayerButtonAction::Previous,
            PlayerButtonAction::TogglePause,
            PlayerButtonAction::Skip,
            PlayerButtonAction::Stop,
            PlayerButtonAction::Shuffle,
            PlayerButtonAction::Repeat,
            PlayerButtonAction::QueuePage(3),
        ] {
            let id = action.custom_id();
            assert_eq!(PlayerButtonAction::parse(&id), Some(action));
        }
        assert_eq!(PlayerButtonAction::parse("unknown"), None);
    }

    #[test]
    fn renders_now_playing_embed_and_two_button_rows() {
        let snap = sample_snap(true, true, false);
        let embed_json = serde_json::to_value(build_now_playing_embed(&snap)).expect("embed json");
        assert!(embed_json["title"]
            .as_str()
            .expect("title")
            .contains("Paused"));
        assert!(embed_json["description"]
            .as_str()
            .expect("desc")
            .contains("0:45 / 3:30"));

        let rows = build_player_components(&snap);
        assert_eq!(rows.len(), 2);
        let first_row = serde_json::to_value(&rows[0]).expect("first row");
        assert_eq!(first_row["components"][0]["disabled"], true); // Previous disabled when !has_prev
        assert_eq!(first_row["components"][1]["label"], "Resume"); // Toggle label updates when paused
    }
}
