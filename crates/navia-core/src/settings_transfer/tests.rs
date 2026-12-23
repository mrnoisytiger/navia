use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rusqlite::types::Value as Sql;

use super::registry::{DESKTOP_INTERNAL, MAC_INTERNAL, META_INTERNAL, RETIRED, TABLES, TableUse, find, unclassified_desktop, unclassified_mac};
use super::*;
use crate::audio::eq_model::EqState;
use crate::client::{Artist, ArtistRef, MusicFolder, Playlist, Song};
use crate::engine::playlog::{self, Ended, Origin, SongStat};
use crate::engine::{AutoplayMode, offers};
use crate::library::LibraryConfig;
use crate::library::not_recommended::NotRecommendedKind;

const SERVER: &str = "https://music.example.org";
const NOW: i64 = 1_800_100_000_000;
const T0: i64 = 1_800_000_000_000;
const SAMPLE: &str = include_str!("../../tests/fixtures/settings/v2.json");

fn key() -> String {
    account_key(SERVER, "sam")
}

fn account_key(server: &str, username: &str) -> String {
    crate::client::Credentials::new(username, "").account_key(server)
}

const ID: &str = "7rke2SAWaicSeSYzkhww6R";
const OTHER_ID: &str = "5cLJPkLA5DK2BADhoeotPk";

struct Home {
    dir: tempfile::TempDir,
    db: Library,
    store: Value,
    platform: Platform,
    server: &'static str,
    username: &'static str,
    account: String,
}

impl Home {
    /// songs `s1` by A and `s2` by B, and playlists `p1` and `p2`.
    fn new(platform: Platform, store: Value) -> Self {
        Self::with_songs(platform, store, &[("s1", "One", "A"), ("s2", "Two", "B")])
    }

    fn with_songs(platform: Platform, store: Value, songs: &[(&str, &str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Library::open(&LibraryConfig { path: dir.path().join("library.sqlite") }).unwrap();
        db.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cursor = db.begin_sync("1", None, false).unwrap();
        let songs: Vec<Song> = songs
            .iter()
            .map(|(id, title, artist)| Song { id: (*id).into(), title: (*title).into(), artist: Some((*artist).into()), artists: vec![ArtistRef { id: format!("ar-{artist}"), name: (*artist).into() }], ..Default::default() })
            .collect();
        let artists: Vec<Artist> = ["A", "B"].iter().map(|n| Artist { id: format!("ar-{n}"), name: (*n).into(), ..Default::default() }).collect();
        db.apply_artists("1", &cursor, 2, &artists).unwrap();
        db.apply_songs("1", &cursor, songs.len() as u32, &songs).unwrap();
        for id in ["p1", "p2"] {
            db.store_playlist(&Playlist { id: id.into(), name: id.into(), owner: Some("sam".into()), ..Default::default() }).unwrap();
        }
        Self { dir, db, store, platform, server: SERVER, username: "sam", account: key() }
    }

    fn app(&self) -> App<'_> {
        App { platform: self.platform, version: "0.5.0", package: "", store: &self.store, folder: self.dir.path(), account: &self.account, server: self.server, username: self.username }
    }

    /// what a login said about the account here.
    fn is_account(&self, id: &str) {
        self.db.set_meta("account_id", Some(id)).unwrap();
    }

    fn key(&self) -> String {
        self.account.clone()
    }

    fn export(&self) -> SettingsFile {
        export(&self.db, &self.app(), NOW).unwrap()
    }

    fn play(&self, song: &str, at: i64, heard_ms: u64, ended: Ended, origin: Origin) {
        let row = playlog::record_start(&self.db, song, Some(200_000), origin, at).unwrap();
        playlog::record_end(&self.db, row, heard_ms, ended, origin == Origin::Along, at + heard_ms as i64).unwrap();
    }

    /// stages the file, restarts, and applies it, as the apps do.
    fn import(&mut self, file: &SettingsFile) -> Finished {
        stage(file, &self.db, &self.app(), NOW).unwrap();
        for (name, value) in staged_settings(self.dir.path(), self.platform, &self.store).expect("an import is waiting") {
            if self.platform == Platform::Mac { self.store[name] = value } else { put(&mut self.store, &name, value) }
        }
        staged_settings_done(self.dir.path()).unwrap();
        self.db = Library::open(&LibraryConfig { path: self.dir.path().join("library.sqlite") }).unwrap();
        finish(self.dir.path(), &self.key(), &self.db, NOW).expect("the library's part")
    }

    fn rows(&self, sql: &str) -> Vec<Vec<Sql>> {
        self.db
            .read(|c| {
                let mut st = c.prepare(sql)?;
                let n = st.column_count();
                let rows = st.query_map([], |r| (0..n).map(|i| r.get(i)).collect())?.collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })
            .unwrap()
    }
}

fn settings(file: &SettingsFile) -> &Value {
    &file.root["settings"]
}

fn account_settings(file: &SettingsFile) -> &Value {
    &file.root["account"]["settings"]
}

fn parse(v: &Value) -> SettingsFile {
    SettingsFile::parse(&v.to_string()).unwrap()
}

fn sample() -> Value {
    serde_json::from_str(SAMPLE).unwrap()
}

#[test]
fn every_released_files_settings_still_arrive() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings");
    let samples = std::fs::read_dir(&folder).unwrap().count() as u64;
    assert_eq!(samples, registry::VERSION, "each version keeps one sample file");
    for version in 1..=registry::VERSION {
        let text = std::fs::read_to_string(folder.join(format!("v{version}.json"))).unwrap();
        let file = SettingsFile::parse(&text).unwrap();
        assert_eq!(file.root["version"], version);
        for platform in [Platform::Mac, Platform::Linux, Platform::Windows] {
            let mut home = Home::new(platform, json!({}));
            home.db.set_meta("spotify_liked_mode", None).unwrap();
            let done = home.import(&file);
            assert_eq!(done, Finished { complete: true, two_way: true });
            let out = home.export();
            let (sent, got) = (&file.root, &out.root);
            assert_eq!(got["version"], registry::VERSION);
            for (key, value) in sent["settings"].as_object().unwrap() {
                // this output was never seen here.
                if key != OUTPUT_KEY {
                    assert_eq!(got["settings"].get(key), Some(value), "{key} on {platform:?}, version {version}");
                }
            }
            assert_eq!(got["account"]["settings"], sent["account"]["settings"], "{platform:?}, version {version}");
            assert_eq!(got["account"]["items"], json!({"list_sorts": {"p1": "added:asc", "liked": "title:desc"}, "sidebar_order": ["p2", "p1"], "sidebar_pins": {"pinned": ["p2"], "unpinned": []}}));
            assert_eq!(got["equalizer"]["custom"], sent["equalizer"]["custom"]);
            assert_eq!(got["equalizer"]["headphones"][0]["name"], "HD 600");
            let profile = &got["equalizer"]["outputs"][0]["profile"];
            assert_eq!((&profile["compressorPreset"], &profile["reverbPreset"], &profile["preamp"]), (&json!("medium"), &json!("hall"), &json!(-2.0)));
            assert_eq!(got["account"]["links"]["profile"], sent["account"]["links"]["profile"]);
            assert_eq!((&got["account"]["links"]["liked_mode"], &got["account"]["links"]["liked_base"]), (&json!("two_way"), &json!([])), "both ways starts with nothing agreed");
        }
    }
}

#[test]
fn old_scrobbling_exports_import_without_a_token_dependent_choice() {
    let k = key();
    for (enabled, choice) in [(false, "off"), (true, "server")] {
        let mut old: Value = serde_json::from_str(include_str!("../../tests/fixtures/settings/v1.json")).unwrap();
        old["account"]["settings"]["reporting.scrobble"] = json!(enabled);
        let file = parse(&old);
        assert_eq!(account_settings(&file)["reporting.scrobble"], choice);
        for platform in [Platform::Mac, Platform::Linux, Platform::Windows] {
            let tokens = json!({"listenBrainzTokens": {&k: "mac-token"}, "listenbrainz_tokens": {&k: "desktop-token"}});
            let mut home = Home::new(platform, tokens.clone());
            home.import(&file);
            let slot = find("reporting.scrobble").unwrap().slot(platform).unwrap().name.replace("{account}", &k);
            assert_eq!(values::stored(&home.store, &slot), Some(&json!(choice)));
            assert_eq!(home.store["listenBrainzTokens"], tokens["listenBrainzTokens"]);
            assert_eq!(home.store["listenbrainz_tokens"], tokens["listenbrainz_tokens"]);
            let out = home.export();
            assert_eq!(out.root["version"], 2);
            assert_eq!(account_settings(&out)["reporting.scrobble"], choice);
            assert!(!out.text().contains("-token"));
        }
    }
}

#[test]
fn all_scrobbling_choices_round_trip_in_the_same_app_slots() {
    let k = key();
    for choice in ["off", "server", "listenbrainz"] {
        let mut file = sample();
        file["account"]["settings"]["reporting.scrobble"] = json!(choice);
        for platform in [Platform::Mac, Platform::Linux, Platform::Windows] {
            let mut home = Home::new(platform, json!({}));
            home.import(&parse(&file));
            let slot = if platform == Platform::Mac { format!("account.{k}.scrobbleChoice") } else { format!("scrobble_choices/{k}") };
            assert_eq!(values::stored(&home.store, &slot), Some(&json!(choice)));
            assert_eq!(account_settings(&home.export())["reporting.scrobble"], choice);
        }
    }
    let setting = find("reporting.scrobble").unwrap();
    for invalid in [json!(false), json!(true), Value::Null, json!(1), json!("on"), json!("ListenBrainz")] {
        assert_eq!(setting.kind.clean(&invalid), None, "{invalid}");
    }
}

#[test]
fn a_file_goes_from_the_mac_to_the_desktop_app_and_back_unchanged() {
    let mut mac = Home::new(Platform::Mac, json!({"externalMedia": true, "externalAlbumTags": false, "externalArtistTags": true, "externalSongTags": false}));
    mac.import(&SettingsFile::parse(SAMPLE).unwrap());
    assert_eq!(mac.store["outputPolicy"], "device");
    assert_eq!(mac.store[format!("account.{}.privateMode", key())], true);
    assert_eq!(mac.store[format!("account.{}.scrobbleChoice", key())], "listenbrainz");
    let first = mac.export();
    assert_eq!(settings(&first)["island.full_screen"], "hover");

    let mut linux = Home::new(Platform::Linux, json!({"close_to_tray": false, "discord_art": "default", "system_title_bar": true, "translucency_choice": true}));
    linux.import(&parse(&Value::Object(first.root.clone())));
    let k = key();
    assert_eq!(linux.store["accounts"][&k]["private_mode"], true);
    assert_eq!(linux.store["scrobble_choices"][&k], "listenbrainz");
    assert_eq!(linux.store["external_song_tags"], false);
    assert_eq!(linux.store["accounts"][&k]["list_sorts"], json!({"p1": "added:asc", "liked": "title:desc"}));
    assert_eq!(linux.store["top_nav_chosen"], true);
    assert_eq!(linux.store["translucency_choice"], true, "the Mac's translucency isn't the desktop's");
    assert!(linux.store.get("islandShown").is_none() && linux.store.get("outputPolicy").is_none());

    let second = linux.export();
    assert_eq!(settings(&second)["shortcuts.mac"], json!({"playPause": "ctrl+alt+49"}));
    assert_eq!(settings(&second)["startup.close_to_tray"], false);
    let mut back = Home::new(Platform::Mac, json!({}));
    back.import(&parse(&Value::Object(second.root.clone())));
    let third = back.export();
    for (key, value) in settings(&first).as_object().unwrap() {
        assert_eq!(settings(&third).get(key), Some(value), "{key}");
    }
    assert_eq!(settings(&third)["startup.close_to_tray"], false, "the desktop's own settings go on through the Mac");
    assert_eq!(third.root["account"], first.root["account"]);
    assert_eq!(back.store.as_object().unwrap().iter().filter(|(_, v)| !v.is_null()).collect::<Vec<_>>(), mac.store.as_object().unwrap().iter().collect::<Vec<_>>());
}

#[test]
fn windows_keys_never_land_on_a_mac_or_linux() {
    let windows = Home::new(Platform::Windows, json!({"global_keys": {"playPause": "ctrl+alt+80"}}));
    let file = windows.export();
    assert_eq!(settings(&file)["shortcuts.windows"], json!({"playPause": "ctrl+alt+80"}));
    let mut linux = Home::new(Platform::Linux, json!({"global_keys": {}}));
    linux.import(&file);
    assert_eq!(linux.store["global_keys"], json!({}));
    assert!(settings(&Home::new(Platform::Linux, json!({})).export()).get("shortcuts.windows").is_none());
    assert_eq!(settings(&linux.export())["shortcuts.windows"], json!({"playPause": "ctrl+alt+80"}), "kept for Windows");
}

#[test]
fn no_secret_reaches_the_file() {
    const SECRET: &str = "s3ntinel";
    let k = key();
    for platform in [Platform::Mac, Platform::Linux] {
        let store = json!({
            "password": SECRET, "spotify-refresh-token": SECRET, "airplay-identity": SECRET, "pairings": {"tv": SECRET}, "naviaPassword": SECRET,
            "lanyardAddress": format!("https://sam:{SECRET}@lanyard.example.org"), "lanyard_address": format!("https://sam:{SECRET}@lanyard.example.org"),
            "discordPublicAddress": format!("https://music.example.org?token={SECRET}"), "discord_public_address": format!("https://music.example.org?token={SECRET}"),
            "spotifyFriends": [{"id": "123456789012345678", "token": SECRET}], "spotify_friends": [{"id": "123456789012345678", "token": SECRET}],
            "accounts": {&k: {"password": SECRET, "list_sorts": {"p1": SECRET}}}, format!("account.{k}.password"): SECRET, format!("account.{k}.localStars"): {SECRET: true},
            "listenBrainzTokens": {&k: SECRET}, "listenbrainz_tokens": {&k: SECRET},
        });
        let home = Home::new(platform, store);
        for (key, _) in META_INTERNAL.iter().filter(|(k, _)| !k.ends_with('*') && !["import_linked_profile", "spotify_liked_mode", "account_id"].contains(k)) {
            home.db.set_meta(key, Some(SECRET)).unwrap();
        }
        home.db.set_meta("share:x", Some(SECRET)).unwrap();
        let server = format!("https://sam:{SECRET}@music.example.org");
        let file = export(&home.db, &App { server: &server, ..home.app() }, NOW).unwrap();
        let text = file.text();
        assert!(!text.contains(SECRET), "{text}");
        assert_eq!((file.username(), &file.root["account"]["server"]), (Some("sam"), &json!(SERVER)));
        assert_eq!(settings(&file)["friends.address"], "https://lanyard.example.org");
    }
}

#[test]
fn a_fresh_app_exports_its_defaults_so_an_import_sets_them() {
    let k = key();
    let fresh = Home::new(Platform::Mac, json!({}));
    fresh.is_account(ID);
    let file = fresh.export();
    assert_eq!(settings(&file)["appearance.accent"], "#5a93f5");
    assert_eq!(account_settings(&file)["recommendations.outside_sources"], Value::Null, "nobody chose yet");
    assert_eq!(account_settings(&file)["reporting.scrobble"], "server");
    assert_eq!(file.root["account"]["items"], json!({"list_sorts": {}, "sidebar_order": [], "sidebar_pins": {"pinned": [], "unpinned": []}}));
    let mut home = Home::new(Platform::Linux, json!({"accent": "#FF0000", "mode": "bar", "accounts": {&k: {"autoplay": false, "list_sorts": {"p1": "title:asc"}}}, "sidebar_orders": {&k: ["p2", "p1"]}, "sidebar_pins": {&k: {"pinned": ["p2"], "unpinned": ["p1"]}}}));
    home.is_account(ID);
    home.db.set_meta("deezer_recommendations", Some("1")).unwrap();
    home.db.set_meta("quality.leveling", Some("track")).unwrap();
    home.import(&file);
    assert_eq!((&home.store["accent"], &home.store["mode"], &home.store["accounts"][&k]["autoplay"]), (&json!("#5a93f5"), &json!("dock"), &json!(true)));
    assert_eq!(home.db.meta("quality.leveling").unwrap().as_deref(), Some("off"));
    assert_eq!(home.db.meta("deezer_recommendations").unwrap(), None, "so it asks here as well");
    assert_eq!(home.store["scrobble_choices"][&k], "server");
    assert_eq!((&home.store["accounts"][&k]["list_sorts"], &home.store["sidebar_orders"][&k], &home.store["sidebar_pins"][&k]), (&json!({}), &json!([]), &json!({"pinned": [], "unpinned": []})), "never arranged there, so not here");
}

#[test]
fn a_bad_value_is_left_out_on_its_own() {
    let mut file = sample();
    file["settings"]["appearance.interface_size"] = json!(900);
    file["settings"]["player.position"] = json!({"left": true});
    file["account"]["settings"]["quality.streaming"] = json!("loud");
    file["account"]["items"] = json!(["p1"]);
    file["account"]["autoplay"]["play_log"]["rows"] = json!([["s1"], "s2", ["s2", null, 1, NOW + 1_000_000, 0, 0, 0, "finished", "user", null], ["s1", null, 1, -5, 0, 0, 0, "finished", "user", null], ["s1", null, 1, T0, T0, 5, 5, "melted", "user", null]]);
    file["equalizer"]["outputs"] = json!([{"id": "default"}, 7]);
    let mut home = Home::new(Platform::Linux, json!({"zoom": 90, "mode": "dock"}));
    assert!(home.import(&parse(&file)).complete);
    assert_eq!((&home.store["zoom"], &home.store["mode"]), (&json!(90), &json!("dock")));
    assert_eq!(home.store["accent"], "#e879a6");
    assert!(home.db.meta("quality.streaming").unwrap().is_none());
    assert!(home.rows("SELECT * FROM play_event").is_empty());
}

#[test]
fn a_newer_file_applies_what_is_known_and_keeps_the_rest() {
    let mut file = sample();
    file["version"] = json!(7);
    file["settings"]["visualizer.style"] = json!("bars");
    file["account"]["settings"]["radio.quality"] = json!("high");
    file["account"]["moods"] = json!({"calm": ["s1"]});
    file["themes"] = json!([{"name": "Dusk"}]);
    let file = parse(&file);
    assert!(file.newer);
    let mut home = Home::new(Platform::Windows, json!({}));
    home.import(&file);
    assert_eq!(home.store["accent"], "#e879a6");
    assert!(home.store.get("visualizer.style").is_none());
    let out = home.export();
    assert_eq!(settings(&out)["visualizer.style"], "bars");
    assert_eq!(account_settings(&out)["radio.quality"], "high");
    assert_eq!((&out.root["themes"], &out.root["account"]["moods"]), (&json!([{"name": "Dusk"}]), &json!({"calm": ["s1"]})));
    assert_eq!(out.root["version"], registry::VERSION);
    // another account's own extras stay with it.
    let other = Home { username: "alex", account: account_key(SERVER, "alex"), ..home };
    assert!(other.export().root["account"].get("moods").is_none());
}

/// saved while the server still had the ids a Navidrome before 0.64 gave, and imported after it was updated.
#[test]
fn an_own_file_from_before_the_servers_ids_changed_still_fits() {
    let (a, b, list) = ("9autKHvHixDoYnIUmua4Kl", "dp7BT6uagNNv7OcM1j2ZBo", "H4fCEhVOirufMKQJUrtTTz");
    let new = crate::client::account_id::canonical;
    let text = SAMPLE.replace("\"s1\"", &format!("\"{a}\"")).replace("\"s2\"", &format!("\"{b}\"")).replace("\"p1\"", &format!("\"{list}\""));
    let mut home = Home::with_songs(Platform::Linux, json!({}), &[(&new(a), "One", "A"), (&new(b), "Two", "B")]);
    home.db.store_playlist(&Playlist { id: new(list), name: "p1".into(), owner: Some("sam".into()), ..Default::default() }).unwrap();
    let mut plain = Home::new(Platform::Linux, json!({}));
    for (home, text) in [(&mut home, text.as_str()), (&mut plain, SAMPLE)] {
        assert!(home.import(&SettingsFile::parse(text).unwrap()).complete);
    }
    let count = |home: &Home, table: &str| home.rows(&format!("SELECT count(*) FROM {table}"));
    for table in ["play_event", "song_stat", "playlist_source", "not_recommended"] {
        assert_eq!(count(&home, table), count(&plain, table), "{table}");
    }
    assert_eq!(home.rows("SELECT count(*) FROM play_event WHERE song_id NOT IN (SELECT id FROM song)"), [vec![Sql::Integer(0)]]);
    let renamed = |v: &Value| serde_json::from_str::<Value>(&v.to_string().replace("\"p1\"", &format!("\"{}\"", new(list)))).unwrap();
    for (name, what) in [("sidebar_orders", "the order"), ("sidebar_pins", "the pins")] {
        assert_eq!(home.store[name], renamed(&plain.store[name]), "{what}");
    }
    assert_eq!(home.store["accounts"][key()]["list_sorts"], renamed(&plain.store["accounts"][key()]["list_sorts"]));
}

/// what is about the person: their playlists, listening, friends and what they share.
const PERSONAL: [&str; 9] = ["discord.status", "discord.public_address", "sharing.listening", "sharing.listeners_control", "friends.list", "friends.address", "privacy.private_mode", "reporting.scrobble", "recommendations.outside_sources"];

#[test]
fn without_an_id_the_name_and_the_files_songs_tell() {
    for (server, username) in [("http://192.168.1.20:4533", "sam"), ("https://music.example.org/", "SAM")] {
        let mut home = Home::new(Platform::Linux, json!({}));
        (home.server, home.username, home.account) = (server, username, account_key(server, username));
        let file = SettingsFile::parse(SAMPLE).unwrap();
        assert!(file.is_of(username, &home.db).unwrap());
        assert_eq!(home.import(&file), Finished { complete: true, two_way: true });
        let (here, got) = (home.key(), home.export());
        assert!(home.store["accounts"].get(key()).is_none() && home.store["accounts"][&here]["private_mode"] == true, "under the account here");
        for (name, value) in sample()["account"]["settings"].as_object().unwrap() {
            assert_eq!(account_settings(&got).get(name), Some(value), "{name}");
        }
        assert_eq!(home.store["accounts"][&here]["list_sorts"], json!({"p1": "added:asc", "liked": "title:desc"}));
        assert_eq!(home.store["sidebar_orders"][&here], json!(["p2", "p1"]));
        assert_eq!(settings(&got)["friends.list"], sample()["settings"]["friends.list"]);
        assert_eq!(home.rows("SELECT count(*) FROM play_event"), [vec![Sql::Integer(2)]]);
        assert_eq!(home.rows("SELECT playlist_id, two_way FROM playlist_source"), [vec![Sql::Text("p1".into()), Sql::Integer(1)]]);
        assert_eq!(home.db.meta("spotify_liked_mode").unwrap().as_deref(), Some("two_way"));
    }
}

/// one server, so every song is the same, and `sam`'s playlists are public and listed here too.
#[test]
fn another_accounts_file_brings_settings_only_even_where_playlists_are_shared() {
    let here = account_key(SERVER, "alex");
    let stays = json!({
        "share_listening": false, "listeners_control": false, "discord_status": false, "discord_public_address": "https://alex.example.org",
        "spotify_friends": [{"id": "999999999999999999"}], "lanyard_address": "",
        "scrobble_choices": {&here: "server"}, "sidebar_orders": {&here: ["p1"]}, "sidebar_pins": {&here: {"pinned": ["p1"], "unpinned": []}},
    });
    let mut store = stays.clone();
    store["accent"] = json!("#ff0000");
    store["accounts"] = json!({&here: {"private_mode": true, "list_sorts": {"p2": "time:asc"}, "autoplay": true}});
    let mut home = Home::new(Platform::Linux, store);
    (home.username, home.account) = ("alex", here.clone());
    let mut file = sample();
    file["settings"]["sharing.new_thing"] = json!(true);
    file["account"]["settings"]["privacy.private_mode"] = json!(false);
    file["account"]["new_section"] = json!({"s1": 1});
    let file = parse(&file);
    assert!(!file.is_of("alex", &home.db).unwrap());
    assert_eq!(home.import(&file), Finished { complete: true, two_way: false });

    assert_eq!((&home.store["accent"], &home.store["mode"]), (&json!("#e879a6"), &json!("bar")));
    let account = &home.store["accounts"][&here];
    assert_eq!((&account["autoplay"], &account["song_columns"]), (&json!(false), &json!(["artist", "album", "genre"])));
    assert_eq!(home.db.meta("quality.leveling").unwrap().as_deref(), Some("album"));
    let eq = &home.export().root["equalizer"];
    assert!(!eq["custom"].as_array().unwrap().is_empty());
    assert_eq!((&eq["custom"], &eq["headphones"]), (&sample()["equalizer"]["custom"], &json!([])), "presets they made come along, headphones they loaded don't");
    assert_eq!(eq["outputs"][0]["profile"]["preamp"], json!(-2.0), "the curve in use is a setting");

    for (name, value) in stays.as_object().unwrap() {
        assert_eq!(home.store.get(name), Some(value), "{name} stays");
    }
    assert_eq!((&account["private_mode"], &account["list_sorts"]), (&json!(true), &json!({"p2": "time:asc"})));
    assert!(home.db.meta("deezer_recommendations").unwrap().is_none() && home.db.meta("spotify_liked_mode").unwrap().is_none() && home.db.meta("import_linked_profile").unwrap().is_none());
    for table in TABLES.iter().filter(|(t, u)| matches!(u, TableUse::Exported("autoplay" | "links")) && !t.is_empty()) {
        assert!(home.rows(&format!("SELECT * FROM {}", table.0)).is_empty(), "{} stays empty", table.0);
    }
    let again = home.export().text();
    assert!(!again.contains("new_thing") && !again.contains("new_section"), "nothing unknown of theirs is kept for later");
}

#[test]
fn what_is_about_the_person_is_marked() {
    let marked: Vec<&str> = SETTINGS.iter().filter(|s| s.personal).map(|s| s.key).collect();
    assert_eq!(marked.iter().collect::<BTreeSet<_>>(), PERSONAL.iter().collect());
}

#[test]
fn a_link_never_lands_on_another_users_playlist() {
    let mut home = Home::new(Platform::Linux, json!({}));
    for (id, owner) in [("p1", Some("alex")), ("p2", Some("Sam")), ("p3", None)] {
        home.db.store_playlist(&Playlist { id: id.into(), name: id.into(), owner: owner.map(Into::into), public: Some(true), ..Default::default() }).unwrap();
    }
    let mut file = sample();
    let link = file["account"]["links"]["playlists"][0].clone();
    file["account"]["links"]["playlists"] = ["p1", "p2", "p3"].iter().map(|id| { let mut l = link.clone(); l["playlist_id"] = json!(id); l }).collect();
    home.import(&parse(&file));
    assert_eq!(home.rows("SELECT playlist_id FROM playlist_source"), [vec![Sql::Text("p2".into())]], "only the one they own here");
    assert_eq!(home.rows("SELECT DISTINCT playlist_id FROM playlist_source_track UNION SELECT playlist_id FROM playlist_sync_base"), [vec![Sql::Text("p2".into())]]);
}

#[test]
fn suggest_less_finds_a_song_under_another_id() {
    let mut home = Home::with_songs(Platform::Linux, json!({}), &[("x1", "Two (Live)", "B"), ("x2", "Other", "A")]);
    home.import(&SettingsFile::parse(SAMPLE).unwrap());
    let less: Vec<(NotRecommendedKind, String)> = home.db.not_recommended().unwrap().into_iter().map(|e| (e.kind, e.id)).collect();
    assert_eq!(less, [(NotRecommendedKind::Song, "x1".to_string())]);
    assert!(home.rows("SELECT * FROM play_event").is_empty(), "plays go by id only");
}

#[test]
fn nothing_changes_until_the_restart_and_then_only_once() {
    let home = Home::new(Platform::Linux, json!({"accent": "#FF0000"}));
    let folder = home.dir.path();
    assert_eq!(staged_settings(folder, Platform::Linux, &home.store), None);
    stage(&SettingsFile::parse(SAMPLE).unwrap(), &home.db, &home.app(), NOW).unwrap();
    assert!(home.db.meta("quality.leveling").unwrap().is_none());
    // the library opening in the same run, or another account's, leaves it waiting.
    assert_eq!(finish(folder, &key(), &home.db, NOW), None);
    assert!(staged_settings(folder, Platform::Linux, &home.store).is_some());
    staged_settings_done(folder).unwrap();
    assert_eq!(staged_settings(folder, Platform::Linux, &home.store), None);
    assert_eq!(finish(folder, &account_key(SERVER, "alex"), &home.db, NOW), None);
    assert!(finish(folder, &key(), &home.db, NOW).is_some());
    assert_eq!(finish(folder, &key(), &home.db, NOW), None);

    let backup = SettingsFile::read(&folder.join("settings-before-import.json")).unwrap();
    assert_eq!(settings(&backup)["appearance.accent"], "#ff0000");
    #[cfg(unix)]
    for entry in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap()).filter(|e| e.path().extension().is_some_and(|e| e == "json")) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o600, "{:?}", entry.path());
    }
}

#[test]
fn a_saved_v1_pending_import_migrates_scrobbling_before_app_settings() {
    let k = key();
    for (enabled, choice) in [(false, "off"), (true, "server")] {
        let mut file: Value = serde_json::from_str(include_str!("../../tests/fixtures/settings/v1.json")).unwrap();
        file["account"]["settings"]["reporting.scrobble"] = json!(enabled);
        let text = json!({"account": &k, "username": "sam", "settings_done": false, "file": file}).to_string();
        for platform in [Platform::Mac, Platform::Linux, Platform::Windows] {
            let slot = if platform == Platform::Mac { format!("account.{k}.scrobbleChoice") } else { format!("scrobble_choices/{k}") };
            for has_token in [false, true] {
                let mut store = json!({"listenBrainzTokens": {}, "listenbrainz_tokens": {}});
                if has_token {
                    store["listenBrainzTokens"][&k] = json!("mac-token");
                    store["listenbrainz_tokens"][&k] = json!("desktop-token");
                }
                put(&mut store, &slot, json!("listenbrainz"));
                let mut home = Home::new(platform, store.clone());
                let path = home.dir.path().join("pending-import.json");
                std::fs::write(&path, &text).unwrap();
                assert_eq!(finish(home.dir.path(), &k, &home.db, NOW), None);
                let writes = staged_settings(home.dir.path(), platform, &home.store).unwrap();
                assert!(writes.contains(&(slot.clone(), json!(choice))), "{platform:?}, enabled {enabled}, token {has_token}: {writes:?}");
                assert_eq!(home.store, store, "reading does not change app settings");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "reading does not rewrite the pending file");
                assert_eq!(home.db.meta("quality.leveling").unwrap(), None);
                for (name, value) in writes {
                    put(&mut home.store, &name, value);
                }
                assert_eq!(values::stored(&home.store, &slot), Some(&json!(choice)));
                assert_eq!(home.store["listenBrainzTokens"], store["listenBrainzTokens"]);
                assert_eq!(home.store["listenbrainz_tokens"], store["listenbrainz_tokens"]);
                staged_settings_done(home.dir.path()).unwrap();
                assert_eq!(finish(home.dir.path(), &k, &home.db, NOW), Some(Finished { complete: true, two_way: true }));
                assert!(!path.exists());
                assert_eq!(home.db.meta("quality.leveling").unwrap().as_deref(), Some("album"));
                assert_eq!(account_settings(&home.export())["reporting.scrobble"], choice);
            }
        }
    }
}

#[test]
fn a_saved_v2_pending_import_does_not_convert_scrobbling_again() {
    let k = key();
    for value in [json!("off"), json!("server"), json!("listenbrainz"), json!(false), json!(true)] {
        let mut file = sample();
        file["account"]["settings"]["reporting.scrobble"] = value.clone();
        let text = json!({"account": &k, "username": "sam", "settings_done": false, "file": file}).to_string();
        for platform in [Platform::Mac, Platform::Linux, Platform::Windows] {
            let slot = if platform == Platform::Mac { format!("account.{k}.scrobbleChoice") } else { format!("scrobble_choices/{k}") };
            let mut store = json!({"listenBrainzTokens": {&k: "mac-token"}, "listenbrainz_tokens": {&k: "desktop-token"}});
            put(&mut store, &slot, json!("listenbrainz"));
            let mut home = Home::new(platform, store.clone());
            let path = home.dir.path().join("pending-import.json");
            std::fs::write(&path, &text).unwrap();
            let writes = staged_settings(home.dir.path(), platform, &home.store).unwrap();
            assert_eq!(writes.iter().find(|(name, _)| name == &slot).map(|(_, value)| value), value.as_str().map(|_| &value));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert_eq!(home.store, store);
            for (name, value) in writes {
                put(&mut home.store, &name, value);
            }
            assert_eq!(values::stored(&home.store, &slot), Some(&json!(value.as_str().unwrap_or("listenbrainz"))));
            assert_eq!(home.store["listenBrainzTokens"], store["listenBrainzTokens"]);
            assert_eq!(home.store["listenbrainz_tokens"], store["listenbrainz_tokens"]);
        }
    }
}

#[test]
fn an_invalid_saved_settings_file_is_not_applied_or_deleted() {
    let k = key();
    let home = Home::new(Platform::Linux, json!({"accent": "#ff0000"}));
    let path = home.dir.path().join("pending-import.json");
    let files = [
        json!({}),
        json!([]),
        json!({"format": "other", "version": 1, "settings": {}}),
        json!({"format": "navia-settings", "settings": {}}),
        json!({"format": "navia-settings", "version": 0, "settings": {}}),
        json!({"format": "navia-settings", "version": "1", "settings": {}}),
        json!({"format": "navia-settings", "version": 1, "settings": []}),
    ];
    for file in files {
        for settings_done in [false, true] {
            let text = json!({"account": &k, "username": "sam", "settings_done": settings_done, "file": file}).to_string();
            std::fs::write(&path, &text).unwrap();
            assert_eq!(staged_settings(home.dir.path(), Platform::Linux, &home.store), None);
            assert_eq!(finish(home.dir.path(), &k, &home.db, NOW), None);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert_eq!(home.store, json!({"accent": "#ff0000"}));
            assert_eq!(home.db.meta("quality.leveling").unwrap(), None);
        }
    }
}

#[test]
fn a_damaged_staged_import_is_ignored() {
    let home = Home::new(Platform::Linux, json!({}));
    for text in ["", "{", "{}", r#"{"account": 4, "settings_done": false, "file": {}}"#] {
        std::fs::write(home.dir.path().join("pending-import.json"), text).unwrap();
        assert_eq!(staged_settings(home.dir.path(), Platform::Linux, &home.store), None, "{text}");
        assert_eq!(finish(home.dir.path(), &key(), &home.db, NOW), None, "{text}");
    }
}

#[test]
fn plays_merge_once_in_time_order_and_count_as_if_played_here() {
    let from = Home::new(Platform::Mac, json!({}));
    let mut to = Home::new(Platform::Linux, json!({}));
    let whole = Home::new(Platform::Linux, json!({}));
    let auto = Origin::Autoplay(AutoplayMode::Navia);
    let hour = 3_600_000;
    let plays = [
        ("s1", T0, 200_000, Ended::Finished, Origin::User, "both"),
        ("s2", T0 + 200_000, 4_000, Ended::Replaced, auto, "there"),
        ("s2", T0 + 204_000, 40_000, Ended::Skipped, Origin::User, "here"),
        ("s1", T0 + 3 * hour, 9_000, Ended::Skipped, Origin::User, "there"),
        ("s2", T0 + 6 * hour, 200_000, Ended::Finished, Origin::Along, "there"),
        ("s2", T0 + 9 * hour, 200_000, Ended::Finished, Origin::User, "here"),
    ];
    for (song, at, heard, ended, origin, side) in plays {
        whole.play(song, at, heard, ended, origin);
        if side != "here" {
            from.play(song, at, heard, ended, origin);
        }
        if side != "there" {
            to.play(song, at, heard, ended, origin);
        }
    }
    // still playing over there, so not a play yet.
    playlog::record_start(&from.db, "s1", Some(200_000), Origin::User, T0 + 10 * hour).unwrap();
    let suggested = |id: &str, track: &str| offers::Suggested { song_id: id.into(), track: Some(track.into()) };
    offers::note_shown(&from.db, "s1", AutoplayMode::Navia, &[suggested("s1", "sp1"), suggested("s2", "sp2")], NOW - hour);
    offers::note_shown(&to.db, "s2", AutoplayMode::Navia, &[suggested("s1", "here")], NOW);
    offers::note_passed(&from.db, &["s2".into()], NOW - hour);
    let file = from.export();
    let same = |a: &Home, b: &Home, sql: &str| assert_eq!(a.rows(sql), b.rows(sql), "{sql}");
    for _ in 0..2 {
        to.import(&file);
        same(&to, &whole, "SELECT song_id, artist_id, started_ms, ended_ms, heard_ms, duration_ms, ended, origin, mode FROM play_event ORDER BY id");
        same(&to, &whole, "SELECT * FROM song_stat ORDER BY song_id");
        same(&to, &whole, "SELECT * FROM artist_stat ORDER BY artist_id");
        assert_eq!(offers::suggested(&to.db), [suggested("s1", "sp1"), suggested("s2", "sp2")], "the suggestions are the file's");
        assert_eq!(to.rows("SELECT count(*) FROM autoplay_passed"), [vec![Sql::Integer(1)]]);
    }
    let events = playlog::events_since(&to.db, 0).unwrap();
    let sessions: Vec<i64> = events.iter().map(|e| e.session).collect();
    assert_eq!(sessions[0], sessions[1], "the session both know goes on");
    assert_eq!(sessions[1], sessions[2]);
    assert_eq!(sessions.iter().collect::<BTreeSet<_>>().len(), 4);
    assert_eq!(sessions.iter().max(), sessions.last(), "the next session counts up from the newest play's");
    // the next play starts a session of its own.
    to.play("s1", T0 + 20 * hour, 200_000, Ended::Finished, Origin::User);
    let last = playlog::events_since(&to.db, 0).unwrap().pop().unwrap();
    assert!(!sessions.contains(&last.session));
}

#[test]
fn counts_for_plays_the_log_no_longer_lists_are_kept() {
    let mut home = Home::new(Platform::Linux, json!({}));
    home.import(&SettingsFile::parse(SAMPLE).unwrap());
    assert_eq!(playlog::song_stat(&home.db, "s1"), SongStat { completions: 12, early_skips: 0, late_skips: 1 });
    assert_eq!(playlog::song_stat(&home.db, "s2"), SongStat { completions: 0, early_skips: 1, late_skips: 0 });
    assert_eq!(playlog::artist_stat(&home.db, "ar-A").completions, 12);
    assert_eq!(home.rows("SELECT count(*) FROM play_event"), [vec![Sql::Integer(2)]], "the missing song's play is dropped");
    let less: Vec<String> = home.db.not_recommended().unwrap().into_iter().map(|e| e.id).collect();
    assert_eq!(less, ["s2"], "an artist not here is dropped");
}

/// every link with what it agreed on, and how many songs it took already.
const LINKS: &str = "SELECT playlist_id, source_id, sync, two_way, source_revision, (SELECT count(*) FROM playlist_sync_base b WHERE b.playlist_id = s.playlist_id), (SELECT count(*) FROM playlist_source_track t WHERE t.playlist_id = s.playlist_id) FROM playlist_source s ORDER BY 1";

#[test]
fn links_become_the_files_and_none_takes_over_what_it_agreed_on() {
    let text = |t: &str| Sql::Text(t.into());
    let n = Sql::Integer;
    let mut home = Home::new(Platform::Linux, json!({}));
    home.db.write_quiet(|tx| Ok(tx.execute_batch("INSERT INTO playlist_source(playlist_id, service, source_id, source_revision, sync, two_way) VALUES ('p1', 'spotify', 'src1', 7, 0, 1), ('p2', 'deezer', 'old', NULL, 1, 0);
        INSERT INTO playlist_sync_base(playlist_id, position, remote_id, song_id) VALUES ('p1', 0, 'r1', 's1'); INSERT INTO playlist_source_track VALUES ('p1', 'r0'), ('p2', 'd1')")?)).unwrap();
    home.import(&SettingsFile::parse(SAMPLE).unwrap());
    assert_eq!(home.rows(LINKS), [vec![text("p1"), text("src1"), n(1), n(1), n(7), n(1), n(3)]], "the same link goes on from what it agreed on here, and one the file doesn't have goes");

    let mut later = sample();
    later["account"]["links"]["playlists"][0]["source_id"] = json!("other");
    home.import(&parse(&later));
    assert_eq!(home.rows(LINKS), [vec![text("p1"), text("other"), n(1), n(1), Sql::Null, n(0), n(2)]], "another source starts with nothing agreed, even where the file has it");
    assert_eq!(home.rows("SELECT count(*) FROM playlist"), [vec![n(2)]], "the playlists stay");
    assert!(home.export().text().find("\"base\"").is_none());

    later["account"]["links"]["profile"] = Value::Null;
    later["account"]["links"]["liked_mode"] = json!("off");
    later["account"]["links"]["playlists"] = json!([]);
    assert!(!home.import(&parse(&later)).two_way);
    assert!(home.rows(LINKS).is_empty() && home.db.meta("spotify_liked_mode").unwrap().is_none() && home.db.meta("import_linked_profile").unwrap().is_none());
}

#[test]
fn one_way_likes_go_on_from_the_file_and_both_ways_never_do() {
    let pairs = |home: &Home| home.rows("SELECT remote_id, song_id FROM liked_sync_base ORDER BY 1");
    let mut file = sample();
    let mut home = Home::new(Platform::Linux, json!({}));
    home.db.write_quiet(|tx| Ok(tx.execute_batch("INSERT INTO liked_sync_base(remote_id, song_id) VALUES ('here', 's2'); INSERT INTO liked_unstarred VALUES ('s2')")?)).unwrap();
    file["account"]["links"]["liked_mode"] = json!("sync");
    home.import(&parse(&file));
    assert_eq!(pairs(&home), [vec![Sql::Text("r1".into()), Sql::Text("s1".into())], vec![Sql::Text("r9".into()), Sql::Null]], "a favorite taken back by hand stays so");
    assert!(home.rows("SELECT * FROM liked_unstarred").is_empty(), "nothing is taken back on Spotify for it");
    home.import(&SettingsFile::parse(SAMPLE).unwrap());
    assert!(pairs(&home).is_empty() && home.db.meta("spotify_liked_mode").unwrap().as_deref() == Some("two_way"));
    home.db.write_quiet(|tx| Ok(tx.execute_batch("INSERT INTO liked_sync_base(remote_id, song_id) VALUES ('since', 's2')")?)).unwrap();
    home.import(&SettingsFile::parse(SAMPLE).unwrap());
    assert_eq!(pairs(&home).len(), 1, "the same way of merging goes on from here");
}

#[test]
fn the_id_decides_whose_file_it_is() {
    let file = |id: Option<&str>, name: &str| {
        let mut file = sample();
        file["account"]["id"] = json!(id);
        file["account"]["username"] = json!(name);
        parse(&file)
    };
    let home = Home::new(Platform::Linux, json!({}));
    home.is_account(ID);
    let own = |file: &SettingsFile| file.is_of("sam", &home.db).unwrap();
    assert!(own(&file(Some(ID), "sam")) && own(&file(Some(ID), "renamed")));
    assert!(own(&file(Some("f47ac10b-58cc-4372-a567-0e02b2c3d479"), "sam")), "saved before the server wrote its ids anew");
    assert!(!own(&file(Some(OTHER_ID), "sam")) && !own(&file(Some(OTHER_ID), "alex")), "another account, whatever its name");
    assert!(own(&file(None, "Sam")) && !own(&file(None, "alex")), "without one the name counts, with the songs");
    let unknown = Home::new(Platform::Linux, json!({}));
    assert!(file(Some(OTHER_ID), "sam").is_of("sam", &unknown.db).unwrap(), "and the same where this server told none");
}

#[test]
fn a_file_without_an_id_is_ones_own_when_a_quarter_of_it_is_here() {
    let home = Home::new(Platform::Linux, json!({}));
    let own = |songs: &[&str], lists: &[&str]| {
        let mut file = sample();
        let rows: Vec<Value> = songs.iter().map(|id| json!(["song", id, "", "", 1])).collect();
        file["account"]["autoplay"] = json!({"not_recommended": {"columns": ["kind", "id", "name", "artist", "added_at"], "rows": rows}});
        file["account"]["items"] = json!({"sidebar_order": lists});
        file["account"]["links"] = json!({});
        parse(&file).is_of("sam", &home.db).unwrap()
    };
    assert!(own(&["s1"], &[]) && own(&[], &["p2"]), "one is enough where there's only one");
    assert!(own(&["s1", "x1", "x2"], &["x3"]) && !own(&["s1", "x1", "x2", "x4"], &["x3"]), "most of it can be gone since");
    assert!(!own(&["x1"], &["x2"]) && !own(&[], &[]), "nothing of it here, or nothing to tell by");
}

#[test]
fn the_backup_made_before_an_import_brings_the_old_state_back() {
    let k = key();
    let mut eq = EqState::default();
    eq.save_preset(crate::audio::eq_model::CustomPreset { name: "Mine".into(), mode: crate::audio::eq_model::EqMode::Graphic, gains: Some([2.0; 10]), filters: None });
    let mut home = Home::new(Platform::Linux, json!({"accent": "#FF0000", "equalizer": eq.to_json().to_string(), "accounts": {&k: {"private_mode": true, "list_sorts": {"p2": "time:asc"}}}, "sidebar_orders": {&k: ["p1", "p2"]}}));
    home.is_account(ID);
    home.play("s2", T0 + 900_000, 200_000, Ended::Finished, Origin::User);
    home.db.dont_recommend(NotRecommendedKind::Song, "s1").unwrap();
    home.db.write_quiet(|tx| Ok(tx.execute_batch("INSERT INTO playlist_source(playlist_id, service, source_id, sync, two_way) VALUES ('p2', 'deezer', 'd', 1, 0); INSERT INTO playlist_source_track VALUES ('p2', 'd1')")?)).unwrap();
    let before = home.export();
    let mut file = sample();
    file["account"]["id"] = json!(ID);
    home.import(&parse(&file));
    assert_ne!(home.export().root["account"]["links"], before.root["account"]["links"]);
    let backup = SettingsFile::read(&home.dir.path().join("settings-before-import.json")).unwrap();
    home.import(&backup);
    let after = home.export();
    assert_eq!(after.root["settings"], before.root["settings"]);
    // each computer numbers its filters itself.
    let equalizer = |file: &SettingsFile| {
        let mut eq = file.root["equalizer"].clone();
        for output in eq["outputs"].as_array_mut().unwrap() {
            for filter in output["profile"]["filters"].as_array_mut().unwrap() {
                filter["id"] = Value::Null;
            }
        }
        eq
    };
    assert_eq!(equalizer(&after), equalizer(&before));
    for part in ["id", "settings", "items", "links"] {
        assert_eq!(after.root["account"][part], before.root["account"][part], "{part}");
    }
    for part in ["shown", "passed", "not_recommended"] {
        assert_eq!(after.root["account"]["autoplay"][part]["rows"], before.root["account"]["autoplay"][part]["rows"], "{part}");
    }
    assert_eq!(home.rows("SELECT count(*) FROM play_event"), [vec![Sql::Integer(3)]], "plays are the one thing added up");
}

#[test]
fn two_sets_of_one_account_join_and_nothing_is_replaced() {
    let (here, there) = (Home::new(Platform::Linux, json!({})), Home::new(Platform::Linux, json!({})));
    let suggested = |id: &str, track: &str| offers::Suggested { song_id: id.into(), track: Some(track.into()) };
    offers::note_shown(&here.db, "s1", AutoplayMode::Navia, &[suggested("s2", "here")], T0 + 2);
    offers::note_shown(&there.db, "s1", AutoplayMode::Navia, &[suggested("s2", "there")], T0 + 1);
    offers::note_shown(&there.db, "s1", AutoplayMode::Navia, &[suggested("s1", "there")], T0 + 3);
    here.db.dont_recommend(NotRecommendedKind::Song, "s1").unwrap();
    there.db.dont_recommend(NotRecommendedKind::Song, "s2").unwrap();
    let theirs = rusqlite::Connection::open(there.db.path()).unwrap();
    for _ in 0..2 {
        join_history(&here.db, &theirs, NOW, None).unwrap();
        assert_eq!(offers::suggested(&here.db), [suggested("s2", "here"), suggested("s1", "there")], "in the order they were suggested, each once, the latest time counts");
        assert_eq!(here.db.not_recommended().unwrap().len(), 2);
    }
}

#[test]
fn liked_songs_merge_only_where_its_songs_are() {
    let pairs = |found: usize, missing: usize| {
        let mut file = sample();
        let found = (0..found).map(|_| json!(["r", "s1"]));
        file["account"]["links"]["liked_base"] = found.chain((0..missing).map(|i| json!([format!("m{i}"), "gone"]))).collect();
        file
    };
    for (file, on) in [(pairs(9, 1), true), (pairs(8, 2), false), (pairs(0, 0), true)] {
        let mut home = Home::new(Platform::Linux, json!({}));
        home.import(&parse(&file));
        assert_eq!(home.db.meta("spotify_liked_mode").unwrap().is_some(), on);
    }
}

#[test]
fn an_import_waits_for_the_library_and_its_playlists() {
    let home = Home::new(Platform::Linux, json!({}));
    assert!(!can_import(&home.db));
    home.db.set_meta("last_completed_at", Some("1800000000")).unwrap();
    assert!(!can_import(&home.db));
    home.db.set_meta("playlists_synced", Some("1")).unwrap();
    assert!(can_import(&home.db));
}

#[test]
fn the_suggested_name_has_the_date() {
    let name = file_name(NOW);
    assert!(name.starts_with("Navia Settings 2027-01-") && name.ends_with(".json"), "{name}");
}

#[test]
fn every_table_is_exported_or_internal() {
    let dir = tempfile::tempdir().unwrap();
    let db = Library::open(&LibraryConfig { path: dir.path().join("l.sqlite") }).unwrap();
    let tables: BTreeSet<String> = db
        .read(|c| Ok(c.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'fts_%'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?))
        .unwrap();
    let named: BTreeSet<String> = TABLES.iter().map(|(t, _)| t.to_string()).collect();
    assert_eq!(tables, named, "name each table in registry.rs");
    let sections = ["settings", "autoplay", "links"];
    assert!(TABLES.iter().all(|(_, u)| !matches!(u, TableUse::Exported(s) if !sections.contains(s))));
}

#[test]
fn the_registry_holds_together() {
    assert_eq!(migrate::STEPS.len() as u64, registry::VERSION - 1, "each version change needs a migration step");
    let mut keys = BTreeSet::new();
    for s in SETTINGS {
        assert!(keys.insert(s.key), "{} is there twice", s.key);
        assert!(!RETIRED.contains(&s.key), "{} was retired", s.key);
        assert!(s.meta.is_some() != (s.mac.is_some() || s.desktop.is_some()), "{} needs one place", s.key);
        for name in [s.mac, s.desktop].into_iter().flatten().map(|slot| slot.name) {
            assert_eq!(name.contains("{account}"), s.account, "{name}");
        }
        if let Some(default) = s.default() {
            assert_eq!(s.kind.clean(&default), Some(default.clone()), "{}'s default", s.key);
            for slot in [s.mac, s.desktop, s.meta].into_iter().flatten() {
                assert_eq!(slot.codec.read(&slot.codec.write(&default)), Some(default.clone()), "{}", s.key);
            }
        } else {
            assert_eq!(s.key, "recommendations.outside_sources", "a setting without a default");
        }
    }
    let threshold = crate::reporting::PlayThreshold::default();
    assert_eq!(find("reporting.play_threshold").unwrap().default(), Some(json!({"percent": threshold.percent, "or_four_minutes": threshold.cap_at_four_minutes})));
    assert_eq!(find("cache.song_limit").unwrap().default(), Some(json!(crate::songcache::DEFAULT_LIMIT)));
}

fn swift_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            swift_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "swift") {
            out.push(path);
        }
    }
}

/// the text in quotes after each `start`.
fn quoted<'a>(text: &'a str, start: &str) -> Vec<&'a str> {
    text.match_indices(start).filter_map(|(at, _)| text[at + start.len()..].split('"').next()).collect()
}

#[test]
fn every_default_the_mac_app_names_is_a_setting_or_internal() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/navia-apple/Navia");
    let mut files = Vec::new();
    swift_files(&app, &mut files);
    let mut names = BTreeSet::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        // animations and bundle lookups have keys too.
        for line in text.lines().filter(|l| l.contains("efaults") || l.contains("@AppStorage")) {
            for start in ["forKey: \"", "@AppStorage(\""] {
                names.extend(quoted(line, start).into_iter().filter(|n| !n.contains('\\')).map(str::to_string));
            }
        }
        names.extend(quoted(&text, "AccountPrefs.key(\"").into_iter().map(|n| format!("account.{}.{n}", key())));
    }
    assert!(names.contains("accentHex") && names.contains(&format!("account.{}.privateMode", key())), "{names:?}");
    let unknown = unclassified_mac(names.iter().map(String::as_str));
    assert!(unknown.is_empty(), "name these in settings_transfer/registry.rs: {unknown:?}");
}

#[test]
fn internal_names_are_never_also_settings() {
    for (name, _) in MAC_INTERNAL.iter().filter(|(n, _)| !n.contains(['*', '{'])) {
        assert!(SETTINGS.iter().all(|s| s.mac.is_none_or(|m| m.name != *name)), "{name}");
    }
    for (name, _) in DESKTOP_INTERNAL {
        assert!(SETTINGS.iter().all(|s| s.desktop.is_none_or(|m| m.name != *name)), "{name}");
    }
    assert_eq!(unclassified_mac(["volume", "account.0af9.privateMode", "miniPlayer.frame.1", "shoeSize"]), ["shoeSize"]);
    assert_eq!(unclassified_desktop(["zoom", "accounts/0af9/autoplay", "accounts/0af9/shoe_size"]), ["accounts/0af9/shoe_size"]);
}

#[test]
fn the_equalizer_comes_along_with_the_output_it_belongs_to() {
    let mut eq = EqState { output: "alsa:usb".into(), ..Default::default() };
    eq.profile().preamp = -3.0;
    eq.note_outputs(&[("alsa:usb".into(), "USB Audio".into())]);
    let from = Home::new(Platform::Linux, json!({"equalizer": eq.to_json().to_string(), "output_device": "alsa:usb"}));
    let mut here = EqState::default();
    here.note_outputs(&[("coreaudio:4".into(), "USB Audio".into())]);
    let mut to = Home::new(Platform::Mac, json!({"equalizer": here.to_json().to_string()}));
    to.import(&from.export());
    assert_eq!(to.store["outputDevice"], "coreaudio:4");
    assert_eq!(EqState::from_json_text(to.store["equalizer"].as_str().unwrap()).profiles["coreaudio:4"].preamp, -3.0);
    let mut without = Home::new(Platform::Mac, json!({"outputDevice": "coreaudio:1"}));
    without.import(&from.export());
    assert_eq!(without.store["outputDevice"], "coreaudio:1", "an output that isn't here changes nothing");
}
