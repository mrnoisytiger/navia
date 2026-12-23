//! the one list of settings, with each app's name for them. a setting that isn't here, or named as internal below,
//! fails a test, so adding one means deciding whether it goes into the settings file.

use serde_json::Value;

use super::values::{Codec, Kind};

/// changes only when a key is renamed, removed or changes type, with a step in [`super::migrate`]. a new key needs none.
pub const VERSION: u64 = 2;

/// file keys once used. never use one again.
pub const RETIRED: &[&str] = &[];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    Mac,
    Linux,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Platform::Mac => "mac",
            Platform::Linux => "linux",
            Platform::Windows => "windows",
        }
    }
}

/// where an app keeps a setting. `{account}` stands for the account's key. the Mac's names are its defaults keys, the
/// desktop app's are paths in its settings file.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub name: &'static str,
    pub codec: Codec,
    /// one-time migration and "was chosen" flags that go with it, set on import so the app keeps the imported value.
    pub marks: &'static [&'static str],
}

#[derive(Clone, Copy, Debug)]
pub struct Setting {
    /// its name in the settings file.
    pub key: &'static str,
    pub account: bool,
    /// about the person, not the app: who they follow and what they share. left out of another person's file.
    pub personal: bool,
    pub kind: Kind,
    /// what the apps start with, as JSON. exported when nothing is stored. empty for a choice not made yet.
    default: &'static str,
    pub mac: Option<Slot>,
    pub desktop: Option<Slot>,
    /// the only desktop platform that has it.
    desktop_only: Option<Platform>,
    /// a row of the account library's `meta` table, shared by every app.
    pub meta: Option<Slot>,
}

const fn slot(name: &'static str) -> Slot {
    Slot { name, codec: Codec::Same, marks: &[] }
}

const fn setting(key: &'static str, kind: Kind, default: &'static str) -> Setting {
    Setting { key, account: false, personal: false, kind, default, mac: None, desktop: None, desktop_only: None, meta: None }
}

const fn switch(key: &'static str, default: &'static str) -> Setting {
    setting(key, Kind::Switch, default)
}

impl Setting {
    const fn mac(mut self, name: &'static str) -> Self {
        self.mac = Some(slot(name));
        self
    }

    const fn desktop(mut self, name: &'static str) -> Self {
        self.desktop = Some(slot(name));
        self
    }

    const fn mac_as(mut self, name: &'static str, codec: Codec, marks: &'static [&'static str]) -> Self {
        self.mac = Some(Slot { name, codec, marks });
        self
    }

    const fn desktop_as(mut self, name: &'static str, codec: Codec, marks: &'static [&'static str]) -> Self {
        self.desktop = Some(Slot { name, codec, marks });
        self
    }

    const fn only(mut self, platform: Platform) -> Self {
        self.desktop_only = Some(platform);
        self
    }

    const fn account(mut self) -> Self {
        self.account = true;
        self
    }

    const fn personal(mut self) -> Self {
        self.personal = true;
        self
    }

    const fn meta(mut self, name: &'static str, codec: Codec) -> Self {
        self.account = true;
        self.meta = Some(Slot { name, codec, marks: &[] });
        self
    }

    /// where this platform's app keeps it, `None` when it has no such setting or the library keeps it.
    pub fn slot(&self, platform: Platform) -> Option<&Slot> {
        match platform {
            Platform::Mac => self.mac.as_ref(),
            _ if self.desktop_only.is_some_and(|only| only != platform) => None,
            _ => self.desktop.as_ref(),
        }
    }

    pub fn applies_on(&self, platform: Platform) -> bool {
        self.meta.is_some() || self.slot(platform).is_some()
    }

    pub fn default(&self) -> Option<Value> {
        serde_json::from_str(self.default).ok()
    }
}

const LAYOUTS: Kind = Kind::Choice(&["grid", "split"]);

pub const SETTINGS: &[Setting] = &[
    setting("appearance.accent", Kind::Color, "\"#5a93f5\"").mac("accentHex").desktop("accent"),
    switch("appearance.accent_follows_system", "false").mac("accentSystem").desktop("accent_system"),
    setting("appearance.interface_size", Kind::Whole(70, 130), "100")
        .mac_as("interfaceSize", Codec::Same, &["interfaceSizeRebased"])
        .desktop_as("zoom", Codec::Same, &["zoom_rebased"]),
    setting("appearance.top_navigation", Kind::Choice(&["always", "auto", "off"]), "\"auto\"").mac("topNav").desktop_as("top_nav", Codec::Same, &["top_nav_chosen"]),
    switch("appearance.artist_banners", "true").mac("artistArt").desktop("artist_art"),
    switch("appearance.motion_covers", "true").mac("albumArt").desktop("album_art"),
    setting("appearance.language", Kind::Choice(&["system", "en", "fr", "es", "de"]), "\"system\"").mac("language").desktop_as("language", Codec::NullIsSystem, &[]),
    // apart, so a desktop without blur doesn't make the Mac's window opaque.
    switch("appearance.translucency_mac", "true").mac("windowTranslucency"),
    setting("appearance.translucency_desktop", Kind::SwitchOrAuto, "null").desktop("translucency_choice"),
    switch("appearance.desktop_title_bar", "false").desktop("system_title_bar").only(Platform::Linux),
    setting("sidebar.width", Kind::Number(200.0, 360.0), "245.0").mac("sidebarWidth").desktop("sidebar_width"),
    setting("player.side_width", Kind::Number(340.0, 640.0), "437.0").mac("dockWidth").desktop("dock_width"),
    setting("player.position", Kind::Choice(&["dock", "bar"]), "\"dock\"").mac("playerMode").desktop("mode"),
    switch("player.time_remaining", "false").mac("timeShowsRemaining").desktop("time_remaining"),
    switch("player.full_screen_video", "true").mac("expandedVideo").desktop("expanded_video"),
    switch("player.full_screen_video_tall", "false").mac("expandedVideoTall").desktop("expanded_video_tall"),
    switch("lyrics.effects", "true").mac("lyricEffects").desktop("lyric_effects"),
    setting("lyrics.sweep", Kind::Choice(&["off", "words", "all"]), "\"words\"")
        .mac_as("lyricSweep", Codec::Same, &["lyricSweepMigrated"])
        .desktop_as("lyric_sweep", Codec::Same, &["lyric_sweep_migrated"]),
    switch("lyrics.blur", "true").mac("lyricBlur").desktop("lyric_blur"),
    switch("lyrics.backing_vocals_line", "true").mac("backingVocalsLine").desktop("backing_vocals_line"),
    setting("lyrics.layer", Kind::LyricLayer, "\"off\"").mac("lyricLayer").desktop("lyric_layer"),
    setting("playback.between_songs", Kind::Choice(&["gapless", "crossfade", "smart", "mix"]), "\"gapless\"").mac("betweenSongs").desktop("between_songs"),
    setting("playback.crossfade_seconds", Kind::Whole(1, 12), "6").mac("crossfadeSeconds").desktop("crossfade_s"),
    setting("playback.shuffle_style", Kind::Choice(&["fewer", "standard"]), "\"fewer\"").mac("shuffleStyle").desktop("shuffle_style"),
    switch("playback.smart_shuffle", "false").mac("smartShuffle").desktop("smart_shuffle"),
    switch("playback.match_sample_rate", "true").mac_as("outputPolicy", Codec::FollowsSong, &[]),
    switch("mini_player.when_put_away", "false").mac("miniOnMinimize").desktop("mini_on_minimize"),
    setting("mini_player.shows", Kind::Choice(&["lyrics", "album"]), "\"lyrics\"").mac("miniLine").desktop("mini_line"),
    switch("discord.status", "false").mac("discordStatus").desktop("discord_status").personal(),
    setting("discord.public_address", Kind::Address, "\"\"").mac("discordPublicAddress").desktop("discord_public_address").personal(),
    setting("discord.covers_from", Kind::Choice(&["auto", "server", "search"]), "\"auto\"").mac("discordCoversFrom").desktop("discord_covers_from"),
    setting("discord.album_art", Kind::Choice(&["public", "default"]), "\"public\"").desktop("discord_art"),
    switch("sharing.listening", "false").mac("shareListening").desktop("share_listening").personal(),
    switch("sharing.listeners_control", "false").mac("listenersControl").desktop("listeners_control").personal(),
    setting("friends.list", Kind::Friends, "[]").mac("spotifyFriends").desktop("spotify_friends").personal(),
    setting("friends.address", Kind::Address, "\"\"").mac("lanyardAddress").desktop("lanyard_address").personal(),
    switch("library.background_sync", "true").mac("backgroundSync").desktop("library_sync"),
    switch("external.enabled", "true").mac("externalMedia").desktop("external_media"),
    switch("external.song_tags", "true").mac("externalSongTags").desktop("external_song_tags"),
    switch("external.album_tags", "true").mac("externalAlbumTags").desktop("external_album_tags"),
    switch("external.artist_tags", "true").mac("externalArtistTags").desktop("external_artist_tags"),
    setting("library.album_layout", LAYOUTS, "\"grid\"").mac("albumLayout").desktop("album_layout"),
    setting("library.artist_layout", LAYOUTS, "\"grid\"").mac("artistLayout").desktop("artist_layout"),
    setting("library.playlist_layout", Kind::Choice(&["grid", "list"]), "\"grid\"").mac("playlistLayout"),
    switch("updates.check", "true").mac("checkUpdates").desktop("check_updates"),
    // the system keeps it, so each app adds it to what it hands over and registers itself after an import.
    switch("startup.open_at_login", "false").mac("openAtLogin").desktop("open_at_login"),
    switch("startup.open_hidden", "false").desktop("open_hidden"),
    switch("startup.close_to_tray", "true").desktop("close_to_tray"),
    switch("island.shown", "true").mac("islandShown"),
    switch("island.glow", "false").mac("islandGlow"),
    switch("island.lyrics", "true").mac("islandLyrics"),
    setting("island.full_screen", Kind::Choice(&["hide", "hover"]), "\"hide\"").mac("islandFullScreen"),
    setting("island.display", Kind::IslandDisplay, "\"automatic\"").mac("islandDisplay"),
    switch("island.covers_menus", "true").mac("islandCoversMenus"),
    // apart, since key codes differ. on Linux the desktop keeps the keys.
    setting("shortcuts.mac", Kind::Shortcuts, "{}").mac("globalShortcuts"),
    setting("shortcuts.windows", Kind::Shortcuts, "{}").desktop("global_keys").only(Platform::Windows),
    switch("playback.autoplay", "true").account().mac("account.{account}.autoplay").desktop("accounts/{account}/autoplay"),
    switch("privacy.private_mode", "false").account().personal().mac("account.{account}.privateMode").desktop("accounts/{account}/private_mode"),
    setting("reporting.scrobble", Kind::Choice(&["off", "server", "listenbrainz"]), "\"server\"").account().personal().mac("account.{account}.scrobbleChoice").desktop("scrobble_choices/{account}"),
    setting("tables.song_columns", Kind::Names(&["artist", "album", "genre", "added", "plays"]), "[\"artist\",\"album\"]")
        .account()
        .mac("account.{account}.songColumns")
        .desktop("accounts/{account}/song_columns"),
    setting("tables.album_columns", Kind::Names(&["time", "plays", "heat"]), "[\"time\",\"heat\"]")
        .account()
        .mac("account.{account}.albumColumns")
        .desktop("accounts/{account}/album_columns"),
    setting("playback.autoplay_mode", Kind::Choice(&["navia", "server"]), "\"navia\"").meta("autoplay_mode", Codec::Text),
    switch("recommendations.outside_sources", "").meta("deezer_recommendations", Codec::Flag).personal(),
    setting("quality.streaming", Kind::Quality, "{\"format\":\"original\"}").meta("quality.streaming", Codec::JsonText),
    setting("quality.metered", Kind::Quality, "{\"format\":\"original\"}").meta("quality.metered", Codec::JsonText),
    setting("quality.download", Kind::Quality, "{\"format\":\"original\"}").meta("quality.download", Codec::JsonText),
    switch("quality.download_on_metered", "false").meta("quality.download_on_metered", Codec::Flag),
    setting("quality.leveling", Kind::Choice(&["off", "album", "track"]), "\"off\"").meta("quality.leveling", Codec::Text),
    setting("cache.song_limit", Kind::Whole(0, 1 << 50), "2000000000").meta("cache.songs.limit", Codec::JsonText),
    setting("reporting.play_threshold", Kind::Threshold, "{\"percent\":60,\"or_four_minutes\":true}").meta("reporting.threshold", Codec::Threshold),
];

/// what belongs to a playlist, checked against the library. see [`super::items`].
pub const ITEMS: &[(&str, Slot, Slot)] = &[
    ("list_sorts", slot("account.{account}.playlistSorts"), slot("accounts/{account}/list_sorts")),
    ("sidebar_order", slot("sidebarPlaylistOrder.{account}"), slot("sidebar_orders/{account}")),
    ("sidebar_pins", slot("sidebarPins.{account}"), slot("sidebar_pins/{account}")),
];

/// the chosen output's id, and the equalizer as JSON text. both go through [`super::equalizer`], which matches outputs
/// by name.
pub const OUTPUT: (&str, &str) = ("outputDevice", "output_device");
pub const EQUALIZER: &str = "equalizer";

pub fn find(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}

/// the Mac's defaults left out of the file, with why. a trailing `*` matches the rest.
pub const MAC_INTERNAL: &[(&str, &str)] = &[
    ("listenBrainzTokens", "account tokens"),
    ("volume", "state"),
    ("muted", "state"),
    ("shuffle", "state"),
    ("repeat", "state"),
    ("repeatMode", "state"),
    ("sidebarOpen", "state"),
    ("playerView", "state"),
    ("lyricLayerLast", "state"),
    ("lastStation", "state"),
    ("miniPlayer.*", "window position"),
    ("account.{account}.offline", "state"),
    ("account.{account}.localStars", "favorites waiting to be sent"),
    ("account.{account}.spotifyAsked", "asked once"),
    ("interfaceSizeRebased", "migration"),
    ("lyricSweepMigrated", "migration"),
    ("accountStateMigrated", "migration"),
    ("settingsCarriedOver", "migration"),
    ("accentSystemMigrated", "older builds"),
    ("serverEnvHandled", "older builds"),
    ("spotifyStepAsked", "older builds"),
    ("account.{account}.spotifyStepAsked", "older builds"),
    ("localStars", "older builds"),
    ("privateMode", "older builds"),
    ("albumPins", "older builds"),
    ("account.{account}.albumPins", "older builds"),
    ("account.{account}.generatedCovers", "older builds"),
    ("generatedCovers", "older builds"),
    ("showGenreColumn", "older builds"),
    ("scrobblePlays", "older builds"),
    ("autoplay", "older builds"),
    ("compactRows", "older builds"),
    ("startRoute", "developer"),
    ("sampleScale", "developer"),
    ("roundup*", "developer"),
    ("navia*", "developer"),
    ("NAVIA_*", "developer"),
    ("NS*", "the system's"),
    ("Apple*", "the system's"),
    ("com.apple.*", "the system's"),
    ("WebKit*", "the system's"),
    ("METAL_*", "the system's"),
];

/// the desktop app's settings file entries left out, likewise.
pub const DESKTOP_INTERNAL: &[(&str, &str)] = &[
    ("listenbrainz_tokens", "account tokens"),
    ("volume", "state"),
    ("muted", "state"),
    ("view", "state"),
    ("sidebar", "state"),
    ("lyric_layer_last", "state"),
    ("last_station", "state"),
    ("offline_accounts", "state"),
    ("mini_size", "window position"),
    ("mini_at", "window position"),
    ("mini_hint_seen", "asked once"),
    ("spotify_asked_accounts", "asked once"),
    ("spotify_step_accounts", "older builds"),
    ("spotify_step_asked", "older builds"),
    ("zoom_rebased", "migration"),
    ("lyric_sweep_migrated", "migration"),
    ("top_nav_chosen", "goes with top_nav"),
];

/// `meta` keys that aren't settings.
pub const META_INTERNAL: &[(&str, &str)] = &[
    ("apple_music.token", "secret"),
    ("import_linked_profile", "exported with the links"),
    ("spotify_liked_mode", "exported with the links"),
    ("autoplay_mode_migration", "migration"),
    ("older_names", "migration"),
    ("account_id", "whose library it is"),
    ("account_address", "whose library it is"),
    ("account_joined", "whose library it is"),
    ("server_settings", "what the server allows"),
    ("search_queries", "recent searches"),
    ("search_opened", "recent searches"),
    ("artist_picks", "picks"),
    ("artist_picks_later", "picks"),
    ("last_scan_marker", "sync"),
    ("last_completed_at", "sync"),
    ("last_full_sync_at", "sync"),
    ("playlists_synced", "sync"),
    ("needs_reconcile", "sync"),
    ("ids_version", "sync"),
    ("ids_look", "sync"),
    ("song_update_mark:*", "sync"),
    ("song_updates_ok", "sync"),
    ("annotation_played_mark", "sync"),
    ("shrink_held:*", "sync"),
    ("play_history_fetched_at", "sync"),
    ("play_history_played_mark", "sync"),
    ("queue.local", "the queue"),
    ("queue.saved", "the queue"),
    ("queue.dismissed", "the queue"),
    ("autoplay_offer", "the queue"),
    ("share:*", "share links"),
    ("for_you_mixes", "today's mixes"),
    ("home_turn", "Home's rotation"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TableUse {
    /// in the file, under this section of the account.
    Exported(&'static str),
    Internal,
}

/// every table of the account library.
pub const TABLES: &[(&str, TableUse)] = &[
    ("play_event", TableUse::Exported("autoplay")),
    ("song_stat", TableUse::Exported("autoplay")),
    ("artist_stat", TableUse::Exported("autoplay")),
    ("autoplay_shown", TableUse::Exported("autoplay")),
    ("autoplay_passed", TableUse::Exported("autoplay")),
    ("not_recommended", TableUse::Exported("autoplay")),
    ("playlist_source", TableUse::Exported("links")),
    ("playlist_source_track", TableUse::Exported("links")),
    ("playlist_sync_base", TableUse::Exported("links")),
    ("liked_sync_base", TableUse::Exported("links")),
    ("meta", TableUse::Exported("settings")),
    ("library", TableUse::Internal),
    ("artist", TableUse::Internal),
    ("artist_library", TableUse::Internal),
    ("album", TableUse::Internal),
    ("song", TableUse::Internal),
    ("external_song", TableUse::Internal),
    ("song_isrc", TableUse::Internal),
    ("playlist", TableUse::Internal),
    ("playlist_song", TableUse::Internal),
    ("sync_state", TableUse::Internal),
    ("unsent_play", TableUse::Internal),
    ("listenbrainz_queue", TableUse::Internal),
    ("recent_play", TableUse::Internal),
    ("similar_artist", TableUse::Internal),
    ("top_songs", TableUse::Internal),
    ("deezer_cache", TableUse::Internal),
    ("song_edges", TableUse::Internal),
    ("apple_art", TableUse::Internal),
    ("liked_unstarred", TableUse::Internal),
    // what this computer keeps offline, left to it.
    ("download", TableUse::Internal),
    ("synced_collection", TableUse::Internal),
    ("collection_song", TableUse::Internal),
];

/// whether `name` is the pattern: `{account}` stands for one account's key, a trailing `*` for the rest.
fn named(pattern: &str, name: &str) -> bool {
    if let Some((before, after)) = pattern.split_once("{account}") {
        let Some(rest) = name.strip_prefix(before) else { return false };
        let key = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        return key > 0 && &rest[key..] == after;
    }
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern,
    }
}

fn unclassified<'a>(names: impl IntoIterator<Item = &'a str>, known: &[&str]) -> Vec<String> {
    names.into_iter().filter(|name| !known.iter().any(|k| named(k, name))).map(str::to_string).collect()
}

/// the Mac's defaults keys that are neither a setting here nor named as internal.
pub fn unclassified_mac<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut known: Vec<&str> = SETTINGS.iter().filter_map(|s| s.mac.map(|m| m.name)).collect();
    known.extend(ITEMS.iter().map(|i| i.1.name));
    known.extend([OUTPUT.0, EQUALIZER]);
    known.extend(MAC_INTERNAL.iter().map(|i| i.0));
    unclassified(names, &known)
}

/// the desktop app's settings file entries, as paths, likewise.
pub fn unclassified_desktop<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut known: Vec<&str> = SETTINGS.iter().filter_map(|s| s.desktop.map(|m| m.name)).collect();
    known.extend(ITEMS.iter().map(|i| i.2.name));
    known.push(OUTPUT.1);
    known.extend(DESKTOP_INTERNAL.iter().map(|i| i.0));
    unclassified(names, &known)
}

#[cfg(any(test, debug_assertions))]
pub(crate) fn meta_known(key: &str) -> bool {
    SETTINGS.iter().any(|s| s.meta.is_some_and(|m| m.name == key)) || META_INTERNAL.iter().any(|(k, _)| named(k, key))
}
