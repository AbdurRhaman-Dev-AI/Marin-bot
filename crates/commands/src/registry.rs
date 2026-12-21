use serenity::all::{CommandOptionType, CreateCommand, CreateCommandOption};

/// Builds the complete MARIN BOT slash command definitions for Discord registration.
pub fn all_slash_commands() -> Vec<CreateCommand> {
    let mut commands = build_playback_commands();
    commands.push(build_queue_command());
    commands.extend(build_mode_and_utility_commands());
    commands.push(build_playlist_command());
    commands
}

fn build_playback_commands() -> Vec<CreateCommand> {
    vec![
        CreateCommand::new("play")
            .description(
                "Play an authorized audio link, local track, or search/import playlist metadata",
            )
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "query",
                    "Track URL, playlist URL, or search query",
                )
                .required(true),
            ),
        CreateCommand::new("search")
            .description("Search supported music providers for tracks")
            .add_option(
                CreateCommandOption::new(CommandOptionType::String, "query", "Search keywords")
                    .required(true),
            ),
        CreateCommand::new("pause").description("Pause the currently playing track"),
        CreateCommand::new("resume").description("Resume playback of the paused track"),
        CreateCommand::new("skip").description("Skip the currently playing track"),
        CreateCommand::new("stop").description("Stop playback and clear the current player state"),
        CreateCommand::new("leave").description("Disconnect MARIN BOT from the voice channel"),
        CreateCommand::new("join").description("Join your current voice channel"),
        CreateCommand::new("nowplaying").description("Show the interactive Now Playing player"),
        CreateCommand::new("restart")
            .description("Restart the currently playing track from the beginning"),
        CreateCommand::new("seek")
            .description("Seek to a position in the current track (when supported)")
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::Integer,
                    "seconds",
                    "Target position in seconds",
                )
                .min_int_value(0)
                .required(true),
            ),
        CreateCommand::new("volume")
            .description("Set the playback volume for this server (0-200%)")
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::Integer,
                    "level",
                    "Volume percentage between 0 and 200",
                )
                .min_int_value(0)
                .max_int_value(200)
                .required(true),
            ),
        CreateCommand::new("playnext")
            .description("Queue a track immediately after the current track")
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "query",
                    "Track URL or search query",
                )
                .required(true),
            ),
    ]
}

fn build_mode_and_utility_commands() -> Vec<CreateCommand> {
    vec![
        CreateCommand::new("repeat")
            .description("Set queue repeat mode")
            .add_option(
                CreateCommandOption::new(CommandOptionType::String, "mode", "Repeat mode")
                    .add_string_choice("Off", "off")
                    .add_string_choice("Current Track", "track")
                    .add_string_choice("Entire Queue", "queue")
                    .required(true),
            ),
        CreateCommand::new("shuffle").description("Toggle or shuffle the current server queue"),
        CreateCommand::new("autoplay")
            .description("Enable or disable autoplay using authorized recommendations")
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::Boolean,
                    "enabled",
                    "Whether autoplay is enabled",
                )
                .required(true),
            ),
        CreateCommand::new("random").description("Select and play a random track from the queue"),
        CreateCommand::new("filter")
            .description("Apply or disable an audio filter preset")
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "preset",
                    "Audio filter preset",
                )
                .add_string_choice("Off", "off")
                .add_string_choice("Bass Boost", "bass_boost")
                .add_string_choice("Treble Boost", "treble_boost")
                .add_string_choice("Nightcore", "nightcore")
                .add_string_choice("Slowed", "slowed")
                .add_string_choice("Normalize", "normalize")
                .required(true),
            ),
        CreateCommand::new("djrole")
            .description("Configure or clear the server DJ role (admin only)")
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::Role,
                    "role",
                    "Role granted DJ controls (omit to clear)",
                )
                .required(false),
            ),
        CreateCommand::new("voteskip")
            .description("Start or add your vote to skip the current track"),
        CreateCommand::new("votestop").description("Start or add your vote to stop playback"),
        CreateCommand::new("settings").description("View or update server music settings"),
        CreateCommand::new("history").description("View recently played tracks"),
        CreateCommand::new("stats").description("View server playback statistics"),
        CreateCommand::new("ping").description("Check MARIN BOT latency and status"),
    ]
}

fn build_queue_command() -> CreateCommand {
    CreateCommand::new("queue")
        .description("Manage this server's playback queue")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "view",
                "View the queued tracks",
            )
            .add_sub_option(
                CreateCommandOption::new(CommandOptionType::Integer, "page", "Page number")
                    .min_int_value(1),
            ),
        )
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "remove",
                "Remove a track by queue position",
            )
            .add_sub_option(
                CreateCommandOption::new(
                    CommandOptionType::Integer,
                    "position",
                    "1-based position in the queue",
                )
                .min_int_value(1)
                .required(true),
            ),
        )
        .add_option(CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "clear",
            "Clear all upcoming tracks in the queue",
        ))
        .add_option(CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "shuffle",
            "Shuffle all upcoming tracks in the queue",
        ))
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "move",
                "Move a track from one position to another",
            )
            .add_sub_option(
                CreateCommandOption::new(CommandOptionType::Integer, "from", "Source position")
                    .min_int_value(1)
                    .required(true),
            )
            .add_sub_option(
                CreateCommandOption::new(CommandOptionType::Integer, "to", "Destination position")
                    .min_int_value(1)
                    .required(true),
            ),
        )
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::SubCommand,
                "jump",
                "Jump straight to a queued track position",
            )
            .add_sub_option(
                CreateCommandOption::new(
                    CommandOptionType::Integer,
                    "position",
                    "1-based target position",
                )
                .min_int_value(1)
                .required(true),
            ),
        )
}

fn build_playlist_command() -> CreateCommand {
    let mut cmd =
        CreateCommand::new("playlist").description("Create, manage, and play saved playlists");
    for sub in playlist_manage_subcommands() {
        cmd = cmd.add_option(sub);
    }
    for sub in playlist_view_subcommands() {
        cmd = cmd.add_option(sub);
    }
    cmd
}

fn playlist_name_opt() -> CreateCommandOption {
    CreateCommandOption::new(CommandOptionType::String, "name", "Playlist name").required(true)
}

fn playlist_manage_subcommands() -> Vec<CreateCommandOption> {
    vec![
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "create",
            "Create a new saved playlist",
        )
        .add_sub_option(playlist_name_opt())
        .add_sub_option(CreateCommandOption::new(
            CommandOptionType::String,
            "description",
            "Optional description",
        ))
        .add_sub_option(CreateCommandOption::new(
            CommandOptionType::Boolean,
            "server",
            "Create as a shared server playlist instead of personal",
        )),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "save",
            "Save the current queue as a playlist",
        )
        .add_sub_option(playlist_name_opt()),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "delete",
            "Delete a saved playlist",
        )
        .add_sub_option(playlist_name_opt()),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "rename",
            "Rename a saved playlist",
        )
        .add_sub_option(playlist_name_opt())
        .add_sub_option(
            CreateCommandOption::new(CommandOptionType::String, "new_name", "New playlist name")
                .required(true),
        ),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "add",
            "Add a track URL or query to a playlist",
        )
        .add_sub_option(playlist_name_opt())
        .add_sub_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "query",
                "Track URL or search query",
            )
            .required(true),
        ),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "remove",
            "Remove a track position from a playlist",
        )
        .add_sub_option(playlist_name_opt())
        .add_sub_option(
            CreateCommandOption::new(
                CommandOptionType::Integer,
                "position",
                "1-based position in the playlist",
            )
            .min_int_value(1)
            .required(true),
        ),
    ]
}

fn playlist_view_subcommands() -> Vec<CreateCommandOption> {
    vec![
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "view",
            "View tracks inside a saved playlist",
        )
        .add_sub_option(playlist_name_opt())
        .add_sub_option(
            CreateCommandOption::new(CommandOptionType::Integer, "page", "Page number")
                .min_int_value(1),
        ),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "play",
            "Load and play a saved playlist",
        )
        .add_sub_option(playlist_name_opt()),
        CreateCommandOption::new(
            CommandOptionType::SubCommand,
            "list",
            "List your personal and server playlists",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn registry_contains_unique_well_formed_commands() {
        let commands = all_slash_commands();
        let mut names = HashSet::new();

        for cmd in &commands {
            let json = serde_json::to_value(cmd).expect("serialize command");
            let name = json["name"].as_str().expect("command name");
            let desc = json["description"].as_str().expect("command description");
            assert_ne!(name, "");
            assert!(!desc.is_empty(), "empty description for /{name}");
            assert!(desc.len() <= 100, "description too long for /{name}");
            assert!(names.insert(name.to_owned()), "duplicate command /{name}");
        }

        for expected in [
            "play",
            "search",
            "pause",
            "resume",
            "skip",
            "stop",
            "leave",
            "join",
            "nowplaying",
            "restart",
            "seek",
            "volume",
            "queue",
            "playnext",
            "repeat",
            "shuffle",
            "autoplay",
            "random",
            "filter",
            "playlist",
            "djrole",
            "voteskip",
            "votestop",
            "settings",
            "history",
            "stats",
            "ping",
        ] {
            assert!(names.contains(expected), "missing command /{expected}");
        }
    }
}
