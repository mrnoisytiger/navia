# Architecture

Navia is a Rust core with two native apps on top. The core does the work: the server, the local library,
playback, recommendations and system integration. The apps draw the interface.

The GPUI app calls the core directly. The Mac app reaches it through UniFFI bindings in `crates/navia-ffi`.

## Crates

### `crates/navia-core`

- `client/`: talks to the server. Navia is a Navidrome client first, then OpenSubsonic, then plain Subsonic.
  `native.rs` uses Navidrome's own API for sync counts, discography, scrobble history, playlist images and smart
  playlist rules. The rest is the OpenSubsonic API, with extensions when the server has them. `capabilities`
  records what the server supports. `form.rs` sends the credentials in a POST body instead of the URL when the
  server offers OpenSubsonic `formPost`.
- `library/`: the local SQLite database and its FTS5 search index. The first sync pages through the whole
  library. After that, a sync fetches only what changed on the server, and background refreshes pick up stars,
  play counts, playlists and new albums. Browse pages, genres, discography, Home rows and the album page's
  copyright line are queries over this database.
- `audio/`: the playback engine. Symphonia decodes, with libopus for Opus. `rubato` resamples and `cpal` plays.
  Gapless and crossfade are sample-accurate. AAC gapless reads MP4 edit lists and iTunSMPB directly. Songs stream
  over HTTP range requests, and formats Navia can't decode are transcoded by the server. ReplayGain, the
  equalizer, internet radio (`live.rs`) and AirPlay output (`airplay/`) are here too. The Mix transition measures
  each song's first and last seconds once (`edges.rs`) and plans every join from them (`transition.rs`): its
  length, beat alignment and loudness. Beats and tempo come from aubio, in `crates/navia-aubio`.
- `play_queue`, `queue_order`, `queue_sync`: the queue, shuffle and repeat, and saving the queue to the server so
  another device can resume it.
- `engine/`, `autoplay`, `recommend`, `artist_radio`: the recommendation engine behind Autoplay, song and artist
  radio, and mixes. See [autoplay.md](autoplay.md). `deezer` is a cached, rate-limited client for Deezer's public
  API, used only when the user turns it on. `upcoming` (announced albums by library artists) and `album_heat` (each
  album song's popularity) also come from Deezer.
- `reporting`: scrobbles and now playing. Reports made offline are sent later. `listenbrainz` optionally sends
  listens directly, with its own bounded, persistent queue so a failure never delays server reports.
- `external`: recognizes provider IDs returned by the configured Subsonic server. With Settings > External Media
  on (the default), interactive searches also go to the server, which may forward them to a provider. `getArtist`
  supplements local credits. Album and artist results stay in memory. `external_song` stores song metadata in the
  account database for queue restoration and direct reporting, outside library counts and search. Its row IDs use
  the upper half of the `u32` range. Hiding external media changes queue traversal, not the saved entries. Song,
  album and artist tags can be hidden independently without changing playback or the scrobbling destination.
  Provider artwork uses its original cover ID, not a synthesized `ar-` or `al-` library ID. Artist discographies
  prefer stored releases over matching provider copies; known differing editions, track counts, years and explicit
  statuses stay separate. A playlist track's primary `artistId` supplies navigation when structured credits are absent.
- `downloads`, `songcache`: offline downloads, and the cache of played songs.
- `artwork`, `covers`: cover art on disk, animated covers (`artwork/animated.rs`), and the ready-made playlist
  covers the New Playlist dialog uploads.
- `smart_editor`, `smart_rules`, `song_filters`, `artist_filters`: the smart playlist editor and the filters.
  Their labels are translation keys, so both apps share them.
- `listen_along`, `lanyard/`: listening along with someone on the same server, or with a friend's Spotify
  through Lanyard.
- `settings_transfer/`: the settings file that Export and Import in Settings use, one format for every platform.
  `registry.rs` lists every setting with each app's name for it, its allowed values and its default. Tests fail when a
  setting, `meta` key or table is missing from it, so adding one means deciding whether it belongs in the file. An
  import is staged and applied at the next start, before the app reads its settings. The account's own file makes the
  app like the one it came from, with only the plays added together. Any other file brings its settings and adds its
  equalizer presets. A new file `version` is only needed when a key is renamed, removed or changes type, with a step in
  `migrate.rs` and a sample file in `tests/fixtures/settings/`.
- `accounts`: which data on this computer is an account's. See [Where data is stored](#where-data-is-stored).
- `session`, `connect`: signing in and checking a server address.

### `crates/navia-integrations`

Desktop integrations: MPRIS on Linux (`zbus`), media controls on Windows (SMTC through `souvlaki`), Discord Rich
Presence, cover art lookup for Discord, and metered connection detection. They read a `PlayerSnapshot` and send
commands back through a trait, so the player doesn't depend on them. The Mac app handles Now Playing itself.

### `crates/navia-ffi`

UniFFI bindings that expose the core to Swift. `build-xcframework.sh` builds them as an xcframework. It isn't a
workspace member, since it only builds for Apple targets.

### `crates/navia-aubio`

aubio's beat tracker, tempo estimate and onset detector, built from the vendored C source in `aubio/` and linked
statically.

### `crates/airplay`

AirPlay 2 protocol code (pairing, RTSP, timing, ALAC and RTP), trimmed from airplay2-rs. Navia's sender is in
`navia-core`'s `audio::airplay`.

## Apps

### `apps/navia-gpui` (Linux and Windows)

Built on GPUI from a pinned Zed revision. `vendor/gpui/fetch-gpui.sh` downloads it and applies Navia's patches.
See [vendor/gpui/README.md](../vendor/gpui/README.md). On Linux it runs on Wayland only.

- `theme.rs` has the design tokens. `ui.rs`, `ui_controls.rs` and `ui_scroll.rs` have the shared components that
  every view (`view_*.rs`) is built from.
- `shell.rs` and `shell_data.rs` hold app state and navigation. `core_library.rs` and `core_player.rs` connect to
  the core.
- `i18n.rs` loads the translations from `locales/`.

### `apps/navia-apple` (macOS)

SwiftUI, with AppKit for very large song lists (`NSTableView`) and menus. It links the core through
`NaviaCoreKit`, a local Swift package around the xcframework from `scripts/build-core.sh`.

- `Theme/Tokens.swift` has the design tokens, with the same names as GPUI's `theme.rs`.
- `Views/Controls.swift` and the other shared views are the components.
- `Model/` has the view models. `SampleModels.swift` runs the app without a server.

## Shared

- **Design tokens:** colors, sizes, radii, shadows, glass and motion, with the same names in `theme.rs` and
  `Tokens.swift`.
- **Translations:** `locales/`, keyed by the English text, with CLDR plurals. `tools/i18n.py` manages them and
  copies them into the Mac app.
- **Brand:** `assets/brand/`, the source of every icon.
- **Version:** set once in the root `Cargo.toml` and read by `tools/version.sh`.

## Where data is stored

The library, caches and downloads go in the platform's data folder: XDG on Linux, Application Support on macOS
and `%LocalAppData%\NaviaData` on Windows. Settings go in the config folder, on macOS in the user defaults. Before an
import, the old settings are saved beside them as `settings-before-import.json`. Passwords are kept in the system
keyring: Secret Service on Linux, the Keychain on macOS and Credential Manager on Windows.

Scrobble Plays in Settings chooses one destination: Off, Server or ListenBrainz. Server is the default; ListenBrainz
shows the token controls and sends listens directly without submitting plays or now-playing states to the server.
Existing on/off preferences become Server/Off, with a saved token keeping direct reporting selected. Settings-file
version 2 stores the destination name; version 1 boolean imports become Server/Off without depending on local tokens.
The token is saved in ordinary per-account settings, not the keyring, and is left out of settings exports. Every
destination follows Private mode and the account's play threshold. Playing-now reports go out only once audio is
heard; only counted listens are queued offline, with their original start time. Changing destinations keeps each
destination's pending listens separate, and retains the token. Disconnecting ListenBrainz or replacing its token
discards its queued listens; switching accounts or quitting keeps them. Direct reporting does not write server play
counts. Restoring a queue resolves external track lengths from saved metadata, so they use the same play threshold.
A counted listen is marked submitted only after it is queued, and delivery logs omit tokens and track metadata.
Retries run independently of automatic library sync, checking every 30 seconds
while ListenBrainz reporting is selected and allowed. Requests use the
[ListenBrainz API](https://listenbrainz.readthedocs.io/en/latest/users/api/core.html), with a token in the authorization
header, and respect its rate-limit retry headers.

Each account's data has a folder named after a key, an MD5 of the server address and the username it was first used
with. Its settings use the same key. Navidrome's account id is kept in that folder's library. Signing in at another
address or under a new name finds the folder by that id, and `accounts.json` beside the folders then maps the new
address to it. Folders are never renamed, so an older Navia still finds them. Only a native login gives the id, so on
other servers the address and username decide.

Navidrome 0.64 gives every older account, song, playlist, album and artist a new id, worked out from the old one
(`client/account_id.rs`). Account ids are compared in the new form. For the rest, `library/new_ids.rs` asks the server
once per version which ids it has and moves the library to them, with everything kept under the old ones. That has to
come after a read of the server and before its answer changes anything: to a copy with the old ids everything looks
removed, and downloads, playlist links and favorites would go with it. `Syncer::follow_ids` sits in every read that can
remove something, so a new one needs it too. The move runs in short parts that are each complete, so the app can write
in between and a move that was cut short goes on later.

Joining an older set of the same account and other long work on the library runs in the background after the window is
up (`accounts::bring_over`). The window's thread must not wait for the library's single writer.

An older Navia can open a library that a newer one has upgraded. For that, no index or trigger may call one of
Navia's own SQL functions, and a new column needs a default.
