# Slash Commands & Interactive Controls

MARIN BOT uses short, clash-free **`/m...`** slash commands so other Discord music bots in your server never steal your commands. All commands respond immediately (voice/provider/playlist commands defer instantly so Discord never times out).

## Playback Commands

| Command | Options | Permission | Description |
| :--- | :--- | :--- | :--- |
| `/mplay` | `query` (required) | In voice | Play a song (Audius), direct audio URL, `local:<path>`, or import playlist metadata. |
| `/msearch` | `query` (required) | Everyone | Search authorized audio providers. |
| `/mnext` | `query` (required) | In voice | Insert a track at position `#1` in the queue. |
| `/mjoin` | — | In voice | Join your current voice channel. |
| `/mleave` | — | DJ / Admin | Disconnect and clean up this server's session. |
| `/mpause` | — | In voice (same VC) | Pause playback. |
| `/mresume` | — | In voice (same VC) | Resume playback. |
| `/mskip` | — | DJ / Admin / Requester | Skip current track (advances queue or triggers autoplay). |
| `/mstop` | — | DJ / Admin | Stop playback and clear queue. |
| `/mrestart` | — | DJ / Admin / Requester | Restart the current track from `0:00`. |
| `/mseek` | `seconds` (≥ 0) | DJ / Admin / Requester | Seek inside seekable audio streams. |
| `/mvol` | `level` (0–200) | DJ / Admin | Adjust server playback volume. |
| `/mnow` | — | Everyone | Display the interactive Now Playing player embed & buttons. |

## Queue & Playback Modes

| Command | Options | Permission | Description |
| :--- | :--- | :--- | :--- |
| `/mqueue view` | `page` (optional) | Everyone | View paginated upcoming queue. |
| `/mqueue remove` | `position` (≥ 1) | DJ / Admin / Requester | Remove a queued track. |
| `/mqueue clear` | — | DJ / Admin | Clear all upcoming tracks. |
| `/mqueue shuffle` | — | DJ / Admin | Shuffle upcoming tracks (Fisher-Yates). |
| `/mqueue move` | `from`, `to` (≥ 1) | DJ / Admin | Move a track to a new position. |
| `/mqueue jump` | `position` (≥ 1) | DJ / Admin | Jump straight to a queued position. |
| `/mrepeat` | `mode` (`off`/`track`/`queue`) | DJ / Admin | Configure repeat mode. |
| `/mshuffle` | — | DJ / Admin | Toggle shuffle mode. |
| `/mautoplay` | `enabled` (bool) | DJ / Admin | Enable/disable authorized recommendation autoplay. |
| `/mrandom` | — | DJ / Admin | Play a random track from the queue. |
| `/mfilter` | `preset` | DJ / Admin | Select `off`, `bass_boost`, `treble_boost`, `nightcore`, `slowed`, or `normalize`. |

## Saved Playlists

| Subcommand | Description |
| :--- | :--- |
| `/mplaylist create` | Create a personal (private) or shared server playlist (DJ/Admin for server). |
| `/mplaylist save` | Save the current track and queue into a personal playlist. |
| `/mplaylist delete` | Delete a playlist you own (or server playlist if DJ/Admin). |
| `/mplaylist rename` | Rename a playlist you own. |
| `/mplaylist add` | Resolve and append a track to a playlist (max 500 tracks). |
| `/mplaylist remove` | Remove a track by 1-based position. |
| `/mplaylist view` | View paginated tracks (blocks reading other users' private playlists). |
| `/mplaylist play` | Load and queue a saved playlist. |
| `/mplaylist list` | List your personal and this server's playlists. |

## DJ, Voting, History & Utility

| Command | Permission | Description |
| :--- | :--- | :--- |
| `/mdj [role]` | Admin | Set or clear the guild DJ role. |
| `/mvoteskip` | In voice | Cast a vote to skip (majority threshold based on voice listeners). |
| `/mvotestop` | In voice | Cast a vote to stop playback. |
| `/msettings` | Everyone | View active server configuration. |
| `/mhistory` | Everyone | View recently played tracks in this server. |
| `/mstats` | Everyone | View total plays and top requested tracks. |
| `/mping` | Everyone | Check bot latency, uptime, and active server/voice counts. |
| `/mhelp` | Everyone | Display quick-reference help for all MARIN BOT commands. |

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
