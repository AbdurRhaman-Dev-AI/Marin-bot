# Slash Commands & Interactive Controls

All commands are server-only unless noted and enforce per-guild cooldowns (`COMMAND_COOLDOWN_SECS`).

## Playback Commands

| Command | Options | Permission | Description |
| :--- | :--- | :--- | :--- |
| `/play` | `query` (required) | In voice | Play direct audio URL, `local:<path>`, authorized search, or import playlist metadata. |
| `/search` | `query` (required) | Everyone | Search authorized audio providers (Audius, Jamendo). |
| `/playnext` | `query` (required) | In voice | Insert a track at position `#1` in the queue. |
| `/join` | — | In voice | Join your current voice channel. |
| `/leave` | — | DJ / Admin | Disconnect and clean up this server's session. |
| `/pause` | — | In voice (same VC) | Pause playback. |
| `/resume` | — | In voice (same VC) | Resume playback. |
| `/skip` | — | DJ / Admin / Requester | Skip current track (advances queue or triggers autoplay). |
| `/stop` | — | DJ / Admin | Stop playback and clear queue. |
| `/restart` | — | DJ / Admin / Requester | Restart the current track from `0:00`. |
| `/seek` | `seconds` (≥ 0) | DJ / Admin / Requester | Seek inside seekable audio streams. |
| `/volume` | `level` (0–200) | DJ / Admin | Adjust server playback volume. |
| `/nowplaying` | — | Everyone | Display the interactive Now Playing player embed & buttons. |

## Queue & Playback Modes

| Command | Options | Permission | Description |
| :--- | :--- | :--- | :--- |
| `/queue view` | `page` (optional) | Everyone | View paginated upcoming queue. |
| `/queue remove` | `position` (≥ 1) | DJ / Admin / Requester | Remove a queued track. |
| `/queue clear` | — | DJ / Admin | Clear all upcoming tracks. |
| `/queue shuffle` | — | DJ / Admin | Shuffle upcoming tracks (Fisher-Yates). |
| `/queue move` | `from`, `to` (≥ 1) | DJ / Admin | Move a track to a new position. |
| `/queue jump` | `position` (≥ 1) | DJ / Admin | Jump straight to a queued position. |
| `/repeat` | `mode` (`off`/`track`/`queue`) | DJ / Admin | Configure repeat mode. |
| `/shuffle` | — | DJ / Admin | Toggle shuffle mode. |
| `/autoplay` | `enabled` (bool) | DJ / Admin | Enable/disable authorized recommendation autoplay. |
| `/random` | — | DJ / Admin | Play a random track from the queue. |
| `/filter` | `preset` | DJ / Admin | Select `off`, `bass_boost`, `treble_boost`, `nightcore`, `slowed`, or `normalize`. |

## Saved Playlists

| Subcommand | Description |
| :--- | :--- |
| `/playlist create` | Create a personal (private) or shared server playlist (DJ/Admin for server). |
| `/playlist save` | Save the current track and queue into a personal playlist. |
| `/playlist delete` | Delete a playlist you own (or server playlist if DJ/Admin). |
| `/playlist rename` | Rename a playlist you own. |
| `/playlist add` | Resolve and append a track to a playlist (max 500 tracks). |
| `/playlist remove` | Remove a track by 1-based position. |
| `/playlist view` | View paginated tracks (blocks reading other users' private playlists). |
| `/playlist play` | Load and queue a saved playlist. |
| `/playlist list` | List your personal and this server's playlists. |

## DJ, Voting, History & Utility

| Command | Permission | Description |
| :--- | :--- | :--- |
| `/djrole [role]` | Admin | Set or clear the guild DJ role. |
| `/voteskip` | In voice | Cast a vote to skip (majority threshold based on voice listeners). |
| `/votestop` | In voice | Cast a vote to stop playback. |
| `/settings` | Everyone | View active server configuration. |
| `/history` | Everyone | View recently played tracks in this server. |
| `/stats` | Everyone | View total plays and top requested tracks. |
| `/ping` | Everyone | Check bot latency, uptime, and active server/voice counts. |

## Interactive Now Playing Buttons

| Button | Custom ID | Action |
| :--- | :--- | :--- |
| Previous | `marin:prev` | Restore previous track from history (disabled when empty). |
| Pause / Resume | `marin:toggle` | Toggle pause state and update embed live. |
| Skip | `marin:skip` | Skip to next track (DJ/Requester). |
| Stop | `marin:stop` | Stop playback & clear queue (DJ/Admin). |
| Shuffle | `marin:shuffle` | Toggle shuffle mode & shuffle upcoming tracks (DJ/Admin). |
| Repeat | `marin:repeat` | Cycle `Off → Track → Queue → Off` (DJ/Admin). |
| Queue | `marin:queue:1` | Open ephemeral paginated queue view. |
