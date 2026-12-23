//! Saved interface choices, in a plain JSON file so nothing depends on the server or core.

use std::path::PathBuf;
use std::sync::Mutex;

use navia_core::reporting::ScrobbleMode;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayerMode {
    Dock,
    Bar,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockView {
    Lyrics,
    Artwork,
    Queue,
}

/// Navidrome has no pins, so they stay on the device. own playlists start pinned and others' don't; these lists hold the exceptions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SidebarPins {
    pub pinned: Vec<String>,
    pub unpinned: Vec<String>,
}

impl SidebarPins {
    pub fn is_pinned(&self, id: &str, by_default: bool) -> bool {
        if self.pinned.iter().any(|p| p == id) {
            return true;
        }
        if self.unpinned.iter().any(|p| p == id) {
            return false;
        }
        by_default
    }

    pub fn set(&mut self, id: &str, on: bool, by_default: bool) {
        self.pinned.retain(|p| p != id);
        self.unpinned.retain(|p| p != id);
        if on != by_default {
            if on { &mut self.pinned } else { &mut self.unpinned }.push(id.to_string());
        }
    }
}

impl Prefs {
    /// the active account's lists and sorts, with the new ids `new` knows for old ones. true when anything changed.
    pub fn follow_new_ids(&mut self, new: impl FnOnce(&[String]) -> std::collections::HashMap<String, String>) -> bool {
        use navia_core::library::new_ids::follow_lists;
        let account = self.active.clone();
        let (mut order, mut pins) = (self.sidebar_orders.remove(&account), self.sidebar_pins.remove(&account));
        let sorts = &mut self.account_mut().list_sorts;
        let pinned = pins.iter().flat_map(|p| p.pinned.iter().chain(&p.unpinned));
        let ids: Vec<String> = order.iter().flatten().chain(pinned).chain(sorts.keys()).cloned().collect();
        let new = new(&ids);
        for (old, id) in &new {
            if let Some(sort) = sorts.remove(old) {
                sorts.entry(id.clone()).or_insert(sort);
            }
        }
        if let Some(order) = &mut order {
            follow_lists([order], &new);
        }
        if let Some(pins) = &mut pins {
            follow_lists([&mut pins.pinned, &mut pins.unpinned], &new);
        }
        self.sidebar_orders.extend(order.map(|o| (account.clone(), o)));
        self.sidebar_pins.extend(pins.map(|p| (account, p)));
        !new.is_empty()
    }
}

/// what happens between songs. Smart crossfades except where the next song continues the album in order (gapless).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BetweenSongs {
    Gapless,
    Crossfade,
    Smart,
    /// Smart transitions: each join shaped from the songs; the crossfade length is only its fallback.
    Mix,
}

impl BetweenSongs {
    /// album tracks in order join gapless.
    pub fn smart(self) -> bool {
        matches!(self, BetweenSongs::Smart | BetweenSongs::Mix)
    }
}

/// what each account chooses for itself.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountPrefs {
    /// Settings > Playback > Autoplay, on by default.
    pub autoplay: bool,
    /// Plays aren't reported and Discord is hidden. Stays on until turned off.
    pub private_mode: bool,
    /// the song tables' optional columns in `view_rows::OptCol` order.
    pub song_columns: [bool; 5],
    /// the album tables' columns in `view_rows::AlbumCol` order, kept apart from `song_columns`.
    /// heat starts on (shown only while offered) and a pick flips just that column, so it stays on unless hidden itself.
    pub album_columns: [bool; 3],
    /// each list's sort by playlist id, Liked Songs' under its own name.
    pub list_sorts: std::collections::HashMap<String, String>,
}

impl Default for AccountPrefs {
    fn default() -> Self {
        Self { autoplay: true, private_mode: false, song_columns: [true, true, false, false, false], album_columns: [true, false, true], list_sorts: Default::default() }
    }
}

impl AccountPrefs {
    fn from_json(v: &Value) -> Self {
        let mut out = Self::default();
        let on = |key: &str| v.get(key).and_then(Value::as_bool);
        let names = |key: &str| v.get(key).and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).collect::<Vec<&str>>());
        out.autoplay = on("autoplay").unwrap_or(out.autoplay);
        out.private_mode = on("private_mode").unwrap_or(out.private_mode);
        if let Some(names) = names("song_columns") {
            out.song_columns = crate::view_rows::OptCol::ALL.map(|c| names.contains(&c.key()));
        }
        if let Some(names) = names("album_columns") {
            out.album_columns = crate::view_rows::AlbumCol::ALL.map(|c| names.contains(&c.key()));
        }
        if let Some(sorts) = v.get("list_sorts").and_then(Value::as_object) {
            out.list_sorts = sorts.iter().filter_map(|(id, v)| v.as_str().map(|v| (id.clone(), v.to_string()))).collect();
        }
        out
    }

    fn to_json(&self) -> Value {
        json!({
            "autoplay": self.autoplay,
            "private_mode": self.private_mode,
            "song_columns": crate::view_rows::OptCol::ALL.iter().filter(|c| self.song_columns[**c as usize]).map(|c| c.key()).collect::<Vec<_>>(),
            "album_columns": crate::view_rows::AlbumCol::ALL.iter().filter(|c| self.album_columns[**c as usize]).map(|c| c.key()).collect::<Vec<_>>(),
            "list_sorts": self.list_sorts,
        })
    }

    /// what files from before these were per account held for all of them.
    fn app_wide(file: &Value) -> Option<Self> {
        if file.get("accounts").is_some() {
            return None;
        }
        let mut old = json!({});
        for (was, key) in ONCE_APP_WIDE {
            if let Some(v) = file.get(was) {
                old[key] = v.clone();
            }
        }
        // older files only have `show_genre`.
        if old.get("song_columns").is_none() && file.get("show_genre").and_then(Value::as_bool) == Some(true) {
            old["song_columns"] = json!(["artist", "album", "genre"]);
        }
        Some(Self::from_json(&old))
    }
}

/// what 0.4.1 and older keep once for the whole app, and its name within an account since.
const ONCE_APP_WIDE: [(&str, &str); 5] = [("autoplay", "autoplay"), ("private_mode", "private_mode"), ("columns", "song_columns"), ("album_columns", "album_columns"), ("playlist_sorts", "list_sorts")];

/// the account of the sample library, and of nobody signed in.
pub const NO_ACCOUNT: &str = "local";

#[derive(Clone, Debug)]
pub struct Prefs {
    /// by `account_key`.
    accounts: std::collections::HashMap<String, AccountPrefs>,
    /// the account open now.
    active: String,
    /// settings from before they were per account, until the accounts here have them.
    app_wide: Option<AccountPrefs>,
    pub mode: PlayerMode,
    pub view: DockView,
    pub sidebar_open: bool,
    /// Interface size in percent, 70 to 130.
    pub zoom: u32,
    pub zoom_rebased: bool,
    pub accent: u32,
    /// follows the desktop's accent, snapped to the closest preset, instead of `accent`.
    pub accent_system: bool,
    pub volume: f32,
    pub muted: bool,
    /// The user's Translucency choice. `None` follows the desktop, on only where blur behind
    /// windows was detected. See `translucent_on`.
    pub translucent: Option<bool>,
    /// The desktop draws the title bar and window buttons instead of Navia's own frame, where the
    /// Linux compositor offers it. Off by default. The legacy `own_frame` key is ignored.
    pub system_title_bar: bool,
    /// The dock's width in tokens, so it survives interface size changes.
    pub dock_width: f32,
    /// The sidebar's width in tokens, dragged on its right edge. `SIDEBAR_W` by default.
    pub sidebar_width: f32,
    /// Share what I'm playing. Listen-along sharing is opt-in, so it's off by default.
    pub share_listening: bool,
    /// Let listeners control playback. Off by default.
    pub listeners_control: bool,
    /// Friends followed through Lanyard, and the Lanyard address. An empty address means the public one.
    pub spotify_friends: Vec<navia_core::lanyard::Friend>,
    pub lanyard_address: String,
    /// Lyrics blur and dim by distance from the current line.
    pub lyric_blur: bool,
    /// lyric effects.
    pub lyric_effects: bool,
    pub lyric_sweep: LyricSweep,
    pub lyric_sweep_migrated: bool,
    /// off, bracketed backing vocals stay inline, as written.
    pub backing_vocals_line: bool,
    pub lyric_layer: Option<crate::model::LyricLayer>,
    pub lyric_layer_last: Option<crate::model::LyricLayer>,
    pub between_songs: BetweenSongs,
    /// Crossfade length, 1 to 12 seconds.
    pub crossfade_s: u32,
    /// The chosen output's device id, or `None` for the system default.
    pub output_device: Option<String>,
    /// The sidebar's custom playlist order, by account, as playlist ids. Absent means the default.
    pub sidebar_orders: std::collections::HashMap<String, Vec<String>>,
    /// sidebar pins by account; only changes from the default are kept.
    pub sidebar_pins: std::collections::HashMap<String, SidebarPins>,
    /// Shuffle style, Fewer Repeats by default or Standard.
    pub shuffle_style: navia_core::queue_order::ShuffleStyle,
    pub smart_shuffle: bool,
    /// Per-account destinations; missing means Server. Private mode overrides reporting.
    pub scrobble_choices: std::collections::HashMap<String, ScrobbleMode>,
    /// Parsed choices need saving by the startup migration pass.
    scrobble_choices_changed: bool,
    pub listenbrainz_tokens: std::collections::HashMap<String, String>,
    /// accounts with the offline switch on.
    pub offline_accounts: std::collections::BTreeSet<String>,
    /// Discord status. Off until the user turns it on. Private mode overrides it.
    pub discord_status: bool,
    pub discord_art: DiscordArt,
    /// An `https` address Discord can load the server's covers from. Empty by default.
    pub discord_public_address: String,
    /// Where Discord covers come from. Automatic guesses from the server's address.
    pub discord_covers_from: navia_integrations::art::CoverSource,
    /// Refresh the library in the background. It always refreshes at launch.
    pub library_sync: bool,
    pub external_media: bool,
    pub external_song_tags: bool,
    pub external_album_tags: bool,
    pub external_artist_tags: bool,
    /// Interface language as a code, or `None` to follow the system.
    pub language: Option<String>,
    /// The mini player's last size in tokens, width and height. `None` is the compact size.
    pub mini_size: Option<(f32, f32)>,
    /// The mini player's top-left corner in logical pixels, relative to the work area on Linux
    /// layer-shell or the screen on Windows. `None` opens it in the bottom-right corner.
    pub mini_at: Option<(f32, f32)>,
    /// The one-time Always on Top hint was dismissed, on desktops without layer-shell.
    pub mini_hint_seen: bool,
    /// the last internet radio station played, by its stream address.
    pub last_station: Option<String>,
    /// accounts (`account_key`) that answered the question about connecting one, or had one connected.
    pub spotify_asked: std::collections::BTreeSet<String>,
    pub mini_on_minimize: bool,
    pub mini_line: MiniLine,
    /// the keys recorded for shortcuts in other apps, by action id, on Windows. Linux leaves them to the desktop.
    pub global_keys: std::collections::BTreeMap<String, String>,
    pub top_nav: TopNav,
    /// the top navigation was picked in Settings, so a later default doesn't replace it.
    pub top_nav_chosen: bool,
    pub close_to_tray: bool,
    /// Check for updates automatically. On by default.
    pub check_updates: bool,
    /// Albums and Artists show the split view instead of the grid.
    pub album_split: bool,
    pub artist_split: bool,
    /// the time under the seek bar shows what's left (`-1:23`) rather than the length.
    pub time_remaining: bool,
    /// Apple Music art for artists: banners, logos and motion.
    pub artist_art: bool,
    /// Apple Music motion covers for albums.
    pub album_art: bool,
    /// the full screen player shows an album's video in its cover's place.
    pub expanded_video: bool,
    /// that video shows in its 3:4 version where there is one.
    pub expanded_video_tall: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LyricSweep {
    Off,
    Words,
    #[default]
    All,
}

impl LyricSweep {
    const KEYS: [(Self, &'static str); 3] = [(Self::Off, "off"), (Self::Words, "words"), (Self::All, "all")];

    fn from_saved(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(on) => Some(if *on { Self::All } else { Self::Off }),
            Value::String(key) => Self::KEYS.iter().find(|k| k.1 == key).map(|k| k.0),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MiniLine {
    #[default]
    Lyrics,
    Album,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TopNav {
    Always,
    #[default]
    Auto,
    Off,
}

impl TopNav {
    pub fn id(self) -> &'static str {
        match self {
            TopNav::Always => "always",
            TopNav::Auto => "auto",
            TopNav::Off => "off",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "auto" => TopNav::Auto,
            "off" => TopNav::Off,
            _ => TopNav::Always,
        }
    }

    pub fn pill_shown(self, sidebar_shown: bool) -> bool {
        match self {
            TopNav::Always => true,
            TopNav::Auto => !sidebar_shown,
            TopNav::Off => false,
        }
    }
}

/// Where Discord's album art comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiscordArt {
    /// Look the album up on public cover art sites.
    MatchPublic,
    /// Always the app's default image.
    Default,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { external_media: true, external_song_tags: true, external_album_tags: true, external_artist_tags: true,
            accounts: Default::default(), active: NO_ACCOUNT.to_string(), app_wide: None, mode: PlayerMode::Dock, view: DockView::Artwork, sidebar_open: true, zoom: 100, zoom_rebased: false, accent: crate::color::DEFAULT_ACCENT, accent_system: false, volume: 80.0, muted: false, translucent: None, system_title_bar: false, dock_width: crate::theme::size::DOCK_W, sidebar_width: crate::theme::size::SIDEBAR_W, share_listening: false, listeners_control: false, spotify_friends: Vec::new(), lanyard_address: String::new(), lyric_blur: true, lyric_effects: true, lyric_sweep: LyricSweep::All, lyric_sweep_migrated: false, backing_vocals_line: true, lyric_layer: None, lyric_layer_last: None, between_songs: BetweenSongs::Gapless, crossfade_s: 6, output_device: None, sidebar_orders: Default::default(), sidebar_pins: Default::default(), shuffle_style: Default::default(), smart_shuffle: false, scrobble_choices: Default::default(), scrobble_choices_changed: false, listenbrainz_tokens: Default::default(), offline_accounts: Default::default(), discord_status: false, discord_art: DiscordArt::MatchPublic, discord_public_address: String::new(), discord_covers_from: Default::default(), library_sync: true, language: None, mini_size: None, mini_at: None, mini_hint_seen: false, last_station: None, spotify_asked: Default::default(), mini_on_minimize: false, mini_line: MiniLine::Lyrics, global_keys: Default::default(), top_nav: TopNav::Auto, top_nav_chosen: false, close_to_tray: true, check_updates: true, album_split: false, artist_split: false, time_remaining: false, artist_art: true, album_art: true, expanded_video: true, expanded_video_tall: false }
    }
}

static ACCOUNT_KEY: Mutex<Option<String>> = Mutex::new(None);

/// Says which server and user per-account files belong to.
pub fn set_active_account(key: Option<String>) {
    *ACCOUNT_KEY.lock().unwrap() = key;
}

/// The folder for one server and user's files, such as the queue and sidebar order. `None`
/// before anyone signs in.
pub fn account_dir() -> Option<PathBuf> {
    let key = ACCOUNT_KEY.lock().unwrap().clone()?;
    Some(config_dir()?.join("accounts").join(key))
}

/// A file in the active account's folder.
pub fn account_file(name: &str) -> Option<PathBuf> {
    account_dir().map(|d| d.join(name))
}

/// Whether Navia runs inside a Flatpak sandbox.
pub fn in_flatpak() -> bool {
    cfg!(target_os = "linux") && std::path::Path::new("/.flatpak-info").exists()
}

/// Where the shell keeps its files. `NAVIA_CONFIG_DIR` overrides it for tests.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NAVIA_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(target_os = "linux")]
    {
        let dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(dir.join("navia"))
    }
    // Windows has no XDG or HOME, so use %APPDATA%\Navia\config.
    #[cfg(not(target_os = "linux"))]
    {
        directories::ProjectDirs::from("", "", "Navia").map(|d| d.config_dir().to_path_buf())
    }
}

fn path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("shell.json"))
}

/// a copy of each save, for when the file itself can't be read. 0.4.1 writes its file without what it doesn't know, so
/// after going back to it and returning, that comes from here too.
fn kept_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("shell-kept.json"))
}

fn read_json(path: Option<PathBuf>) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path?).ok()?).ok()
}

/// replaces a file in one step, so a crash leaves the old one whole.
fn replace_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let part = path.with_extension("part");
    let mut file = std::fs::File::create(&part)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&part, path)
}

/// writes files on a thread of its own, because a crash-safe write waits for the disk. of several waiting only the newest
/// is written.
struct Saver {
    state: std::sync::Mutex<Saving>,
    changed: std::sync::Condvar,
    started: std::sync::Once,
}

struct Saving {
    waiting: Option<(Vec<PathBuf>, Vec<u8>)>,
    writing: bool,
}

static SAVER: Saver = Saver::new();

impl Saver {
    const fn new() -> Self {
        Self { state: std::sync::Mutex::new(Saving { waiting: None, writing: false }), changed: std::sync::Condvar::new(), started: std::sync::Once::new() }
    }

    fn save(&'static self, files: Vec<PathBuf>, bytes: Vec<u8>) {
        self.state.lock().unwrap().waiting = Some((files, bytes));
        self.started.call_once(|| {
            std::thread::spawn(|| self.run());
        });
        self.changed.notify_all();
    }

    fn run(&self) {
        let mut state = self.state.lock().unwrap();
        loop {
            let Some((files, bytes)) = state.waiting.take() else {
                state = self.changed.wait(state).unwrap();
                continue;
            };
            state.writing = true;
            drop(state);
            for path in files {
                if let Err(e) = replace_file(&path, &bytes) {
                    eprintln!("navia: couldn't save the settings to {}: {e}", path.display());
                }
            }
            state = self.state.lock().unwrap();
            state.writing = false;
            self.changed.notify_all();
        }
    }

    fn finish(&self) {
        let state = self.state.lock().unwrap();
        let _ = self.changed.wait_timeout_while(state, std::time::Duration::from_secs(3), |s| s.waiting.is_some() || s.writing);
    }
}

/// waits until the last save is on the disk, for quitting.
pub fn finish_saves() {
    SAVER.finish();
}

/// the settings file, else the copy of its last save when it's there but broken.
fn read_saved(file: Option<PathBuf>, kept: Option<PathBuf>) -> Option<Value> {
    let file = file?;
    read_json(Some(file.clone())).or_else(|| if file.exists() { read_json(kept) } else { None })
}

/// the file an older version wrote, with what it left out put back from our last save. what was changed there is the open
/// account's `key`.
fn after_older(mut value: Value, kept: Value, key: Option<&str>) -> Value {
    let (Some(file), Value::Object(kept)) = (value.as_object_mut(), kept) else { return value };
    let changed: Vec<(&str, Value)> = ONCE_APP_WIDE.iter().filter_map(|(was, name)| Some((*name, file.get(*was).filter(|v| Some(*v) != kept.get(*was))?.clone()))).collect();
    for (name, v) in kept {
        file.entry(name).or_insert(v);
    }
    if let Some(key) = key {
        for (name, v) in changed {
            value["accounts"][key][name] = v;
        }
    }
    value
}

impl Prefs {
    /// tells the core which Apple Music art it may ask for. at launch and on every change of either switch.
    pub fn apply_apple_art(&self) {
        navia_core::apple_music::AppleMusic::shared().set_switches(navia_core::apple_music::ArtSwitches { artists: self.artist_art, albums: self.album_art });
    }

    /// Whether the window is translucent. The user's choice, else on only where the desktop blurs
    /// behind windows. Some desktops blur through extensions, so the user can still turn it on.
    pub fn translucent_on(&self, blur_detected: bool) -> bool {
        self.translucent.unwrap_or(blur_detected)
    }

    pub fn sweeps_timed(&self) -> bool {
        self.lyric_effects && self.lyric_sweep != LyricSweep::Off
    }

    pub fn sweeps_untimed(&self) -> bool {
        self.lyric_effects && self.lyric_sweep == LyricSweep::All
    }

    pub fn account(&self) -> &AccountPrefs {
        static NEW: std::sync::LazyLock<AccountPrefs> = std::sync::LazyLock::new(AccountPrefs::default);
        self.accounts.get(&self.active).unwrap_or(&NEW)
    }

    pub fn account_mut(&mut self) -> &mut AccountPrefs {
        self.accounts.entry(self.active.clone()).or_default()
    }

    pub fn scrobble_mode(&self, key: &str) -> ScrobbleMode {
        self.scrobble_choices.get(key).copied().unwrap_or_default()
    }

    /// `key` is open now, an account's or [`NO_ACCOUNT`]. true when it took over settings worth saving.
    pub fn open_account(&mut self, key: &str) -> bool {
        self.active = key.to_string();
        if key == NO_ACCOUNT || self.accounts.contains_key(key) {
            return false;
        }
        let Some(old) = self.app_wide.take() else { return false };
        self.accounts.insert(key.to_string(), old);
        true
    }

    /// once, the settings every account shared go to each account used on this device.
    fn migrate_accounts(&mut self, used: &[String]) -> bool {
        if used.is_empty() {
            return false;
        }
        let Some(old) = self.app_wide.take() else { return false };
        for key in used {
            self.accounts.entry(key.clone()).or_insert_with(|| old.clone());
        }
        true
    }

    /// the one-time changes to settings from older versions. true when something wants saving.
    pub fn migrate(&mut self) -> bool {
        let used = used_accounts(self);
        std::mem::take(&mut self.scrobble_choices_changed) | self.migrate_lyric_sweep() | self.migrate_zoom() | self.migrate_accounts(&used)
    }

    fn migrate_lyric_sweep(&mut self) -> bool {
        if self.lyric_sweep_migrated {
            return false;
        }
        self.lyric_sweep = LyricSweep::Words;
        self.lyric_sweep_migrated = true;
        true
    }

    fn migrate_zoom(&mut self) -> bool {
        if self.zoom_rebased {
            return false;
        }
        if self.zoom == 95 {
            self.zoom = 100;
        }
        self.zoom_rebased = true;
        true
    }

    pub fn load() -> Self {
        let Some(mut value) = read_saved(path(), kept_path()) else { return Self::default() };
        let older = if value.get("accounts").is_none() { read_json(kept_path()) } else { None };
        if let Some(kept) = older.clone() {
            value = after_older(value, kept, saved_account().as_deref());
        }
        let prefs = Self::from_json(&value);
        if older.is_some() {
            prefs.save();
        }
        // Drop the legacy "generated_covers" key from the file.
        if value.get("generated_covers").is_some() {
            prefs.save();
        }
        prefs
    }

    pub fn from_json(value: &Value) -> Self {
        let mut prefs = Self { app_wide: AccountPrefs::app_wide(value), ..Self::default() };
        if let Some(accounts) = value.get("accounts").and_then(Value::as_object) {
            prefs.accounts = accounts.iter().map(|(key, v)| (key.clone(), AccountPrefs::from_json(v))).collect();
        }
        if let Some(m) = value.get("mode").and_then(Value::as_str) {
            prefs.mode = if m == "bar" { PlayerMode::Bar } else { PlayerMode::Dock };
        }
        if let Some(v) = value.get("view").and_then(Value::as_str) {
            prefs.view = match v {
                "lyrics" => DockView::Lyrics,
                "queue" => DockView::Queue,
                _ => DockView::Artwork,
            };
        }
        if let Some(b) = value.get("sidebar").and_then(Value::as_bool) {
            prefs.sidebar_open = b;
        }
        if let Some(z) = value.get("zoom").and_then(Value::as_u64) {
            prefs.zoom = z.clamp(70, 130) as u32;
        }
        prefs.zoom_rebased = value.get("zoom_rebased").and_then(Value::as_bool).unwrap_or(false);
        if let Some(a) = value.get("accent").and_then(Value::as_str) {
            if let Ok(c) = u32::from_str_radix(a.trim_start_matches('#'), 16) {
                prefs.accent = c;
            }
        }
        if let Some(on) = value.get("accent_system").and_then(Value::as_bool) {
            prefs.accent_system = on;
        }
        if let Some(v) = value.get("volume").and_then(Value::as_f64) {
            prefs.volume = v as f32;
        }
        if let Some(m) = value.get("muted").and_then(Value::as_bool) {
            prefs.muted = m;
        }
        // Legacy files always wrote "translucent", so only a false there was a real choice.
        prefs.translucent = match value.get("translucency_choice").and_then(Value::as_bool) {
            Some(chosen) => Some(chosen),
            None => value.get("translucent").and_then(Value::as_bool).filter(|on| !on),
        };
        if let Some(f) = value.get("system_title_bar").and_then(Value::as_bool) {
            prefs.system_title_bar = f;
        }
        prefs.share_listening = value.get("share_listening").and_then(Value::as_bool).unwrap_or(false);
        prefs.listeners_control = value.get("listeners_control").and_then(Value::as_bool).unwrap_or(false);
        prefs.spotify_friends = value.get("spotify_friends").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        prefs.lanyard_address = value.get("lanyard_address").and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(w) = value.get("dock_width").and_then(Value::as_f64) {
            prefs.dock_width = (w as f32).clamp(crate::theme::size::DOCK_MIN_W, crate::theme::size::DOCK_MAX_W);
        }
        if let Some(w) = value.get("sidebar_width").and_then(Value::as_f64) {
            prefs.sidebar_width = (w as f32).clamp(crate::theme::size::SIDEBAR_W_MIN, crate::theme::size::SIDEBAR_W_MAX);
        }
        if value.get("shuffle_style").and_then(Value::as_str) == Some("standard") {
            prefs.shuffle_style = navia_core::queue_order::ShuffleStyle::Standard;
        }
        prefs.smart_shuffle = value.get("smart_shuffle").and_then(Value::as_bool).unwrap_or(false);
        if let Some(map) = value.get("sidebar_pins").and_then(Value::as_object) {
            let ids = |v: &Value, key: &str| v.get(key).and_then(Value::as_array).map(|ids| ids.iter().filter_map(|i| i.as_str().map(str::to_string)).collect()).unwrap_or_default();
            prefs.sidebar_pins = map.iter().map(|(k, v)| (k.clone(), SidebarPins { pinned: ids(v, "pinned"), unpinned: ids(v, "unpinned") })).collect();
        }
        if let Some(map) = value.get("sidebar_orders").and_then(Value::as_object) {
            prefs.sidebar_orders = map.iter().map(|(k, v)| (k.clone(), v.as_array().map(|ids| ids.iter().filter_map(|i| i.as_str().map(str::to_string)).collect()).unwrap_or_default())).collect();
        }
        // A legacy "pins" list is ignored and dropped at the next save.
        if let Some(b) = value.get("lyric_blur").and_then(Value::as_bool) {
            prefs.lyric_blur = b;
        }
        if let Some(b) = value.get("lyric_effects").and_then(Value::as_bool) {
            prefs.lyric_effects = b;
        }
        if let Some(sweep) = value.get("lyric_sweep").and_then(LyricSweep::from_saved) {
            prefs.lyric_sweep = sweep;
        }
        prefs.lyric_sweep_migrated = value.get("lyric_sweep_migrated").and_then(Value::as_bool).unwrap_or(false);
        if let Some(b) = value.get("backing_vocals_line").and_then(Value::as_bool) {
            prefs.backing_vocals_line = b;
        }
        prefs.lyric_layer = value.get("lyric_layer").and_then(Value::as_str).and_then(crate::model::LyricLayer::from_key);
        if let Some(layer) = value.get("lyric_layer_last").and_then(Value::as_str).and_then(crate::model::LyricLayer::from_key) {
            prefs.lyric_layer_last = Some(layer);
        }
        prefs.language = value.get("language").and_then(Value::as_str).filter(|l| *l != "system").map(str::to_string);
        if let Some(s) = value.get("between_songs").and_then(Value::as_str) {
            prefs.between_songs = match s {
                "crossfade" => BetweenSongs::Crossfade,
                "smart" => BetweenSongs::Smart,
                "mix" => BetweenSongs::Mix,
                _ => BetweenSongs::Gapless,
            };
        }
        if let Some(n) = value.get("crossfade_s").and_then(Value::as_u64) {
            prefs.crossfade_s = (n as u32).clamp(1, 12);
        }
        prefs.output_device = value.get("output_device").and_then(Value::as_str).map(str::to_string);
        if let Some(map) = value.get("listenbrainz_tokens").and_then(Value::as_object) {
            prefs.listenbrainz_tokens = map.iter().filter_map(|(k, v)| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| (k.clone(), s.to_owned()))).collect();
        }
        if let Some(map) = value.get("scrobble_choices").and_then(Value::as_object) {
            prefs.scrobble_choices = map.iter().filter_map(|(k, v)| {
                let mode = match v {
                    Value::String(s) => ScrobbleMode::from_stored(s).unwrap_or_default(),
                    Value::Bool(false) => ScrobbleMode::Off,
                    Value::Bool(true) if prefs.listenbrainz_tokens.contains_key(k) => ScrobbleMode::ListenBrainz,
                    Value::Bool(true) => ScrobbleMode::Server,
                    _ => return None,
                };
                Some((k.clone(), mode))
            }).collect();
        }
        for key in prefs.listenbrainz_tokens.keys() {
            prefs.scrobble_choices.entry(key.clone()).or_insert(ScrobbleMode::ListenBrainz);
        }
        prefs.scrobble_choices_changed = value.get("scrobble_choices").map_or(!prefs.scrobble_choices.is_empty(), |stored| stored != &json!(prefs.scrobble_choices));
        if let Some(list) = value.get("offline_accounts").and_then(Value::as_array) {
            prefs.offline_accounts = list.iter().filter_map(Value::as_str).map(str::to_string).collect();
        }
        if let Some(b) = value.get("discord_status").and_then(Value::as_bool) {
            prefs.discord_status = b;
        }
        if let Some(address) = value.get("discord_public_address").and_then(Value::as_str) {
            prefs.discord_public_address = address.to_string();
        }
        prefs.discord_covers_from = match value.get("discord_covers_from").and_then(Value::as_str) {
            Some("server") => navia_integrations::art::CoverSource::Server,
            Some("search") => navia_integrations::art::CoverSource::Search,
            _ => navia_integrations::art::CoverSource::Automatic,
        };
        if value.get("discord_art").and_then(Value::as_str) == Some("default") {
            prefs.discord_art = DiscordArt::Default;
        }
        if let Some(b) = value.get("library_sync").and_then(Value::as_bool) {
            prefs.library_sync = b;
        }
        prefs.external_media = value.get("external_media").and_then(Value::as_bool).unwrap_or(true);
        prefs.external_song_tags = value.get("external_song_tags").and_then(Value::as_bool).unwrap_or(true);
        prefs.external_album_tags = value.get("external_album_tags").and_then(Value::as_bool).unwrap_or(true);
        prefs.external_artist_tags = value.get("external_artist_tags").and_then(Value::as_bool).unwrap_or(true);
        // Legacy "compact" or "large" values fall back to the compact size.
        if let Some([w, h]) = value.get("mini_size").and_then(Value::as_array).map(Vec::as_slice) {
            prefs.mini_size = w.as_f64().zip(h.as_f64()).map(|(w, h)| (w as f32, h as f32));
        }
        if let Some([x, y]) = value.get("mini_at").and_then(Value::as_array).map(Vec::as_slice) {
            prefs.mini_at = x.as_f64().zip(y.as_f64()).map(|(x, y)| (x as f32, y as f32));
        }
        prefs.mini_hint_seen = value.get("mini_hint_seen").and_then(Value::as_bool).unwrap_or(false);
        prefs.last_station = value.get("last_station").and_then(Value::as_str).map(str::to_string);
        // 0.4.1 asked about other things, so its `spotify_step_accounts` don't count.
        if let Some(list) = value.get("spotify_asked_accounts").and_then(Value::as_array) {
            prefs.spotify_asked = list.iter().filter_map(Value::as_str).map(str::to_string).collect();
        }
        prefs.mini_on_minimize = value.get("mini_on_minimize").and_then(Value::as_bool).unwrap_or(false);
        prefs.global_keys = value.get("global_keys").and_then(Value::as_object).map(|map| map.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
        let chosen = value.get("top_nav_chosen").and_then(Value::as_bool).unwrap_or(false);
        let stored = value.get("top_nav").and_then(Value::as_str).map(TopNav::from_id);
        // every save wrote "always" while it was the default, so only a marked or non-default choice counts.
        prefs.top_nav = match stored {
            Some(TopNav::Always) if !chosen => TopNav::Auto,
            Some(top_nav) => top_nav,
            None => TopNav::Auto,
        };
        prefs.top_nav_chosen = chosen || matches!(stored, Some(TopNav::Auto | TopNav::Off));
        prefs.mini_line = if value.get("mini_line").and_then(Value::as_str) == Some("album") { MiniLine::Album } else { MiniLine::Lyrics };
        prefs.close_to_tray = value.get("close_to_tray").and_then(Value::as_bool).unwrap_or(true);
        prefs.check_updates = value.get("check_updates").and_then(Value::as_bool).unwrap_or(true);
        prefs.time_remaining = value.get("time_remaining").and_then(Value::as_bool).unwrap_or(false);
        prefs.artist_art = value.get("artist_art").and_then(Value::as_bool).unwrap_or(true);
        prefs.album_art = value.get("album_art").and_then(Value::as_bool).unwrap_or(true);
        prefs.expanded_video = value.get("expanded_video").and_then(Value::as_bool).unwrap_or(true);
        prefs.expanded_video_tall = value.get("expanded_video_tall").and_then(Value::as_bool).unwrap_or(false);
        prefs.album_split = value.get("album_layout").and_then(Value::as_str) == Some("split");
        prefs.artist_split = value.get("artist_layout").and_then(Value::as_str) == Some("split");
        prefs
    }

    pub fn crossfade_ms(&self) -> u32 {
        if self.between_songs == BetweenSongs::Gapless { 0 } else { self.crossfade_s * 1000 }
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::to_vec_pretty(&self.saved_json(saved_account())).unwrap_or_default();
        SAVER.save([Some(path), kept_path()].into_iter().flatten().collect(), text);
    }

    /// the settings with one account's also where 0.4.1 looks for them, so going back to it keeps them: the account open now,
    /// or before one is, the one signed in here. it has one private mode for everyone, which is on there when any account's is.
    fn saved_json(&self, signed_in: Option<String>) -> Value {
        let account = [Some(self.active.clone()), signed_in].into_iter().flatten().find_map(|key| self.accounts.get(&key)).cloned().unwrap_or_default().to_json();
        let mut value = self.to_json();
        for (was, name) in ONCE_APP_WIDE {
            value[was] = account[name].clone();
        }
        value["private_mode"] = self.accounts.values().any(|a| a.private_mode).into();
        value
    }

    /// the settings file. a new entry must be named in `navia_core::settings_transfer::registry`.
    pub fn to_json(&self) -> Value {
        json!({
            "accounts": self.accounts.iter().map(|(k, a)| (k.clone(), a.to_json())).collect::<serde_json::Map<String, Value>>(),
            "mode": if self.mode == PlayerMode::Bar { "bar" } else { "dock" },
            "view": match self.view {
                DockView::Lyrics => "lyrics",
                DockView::Artwork => "artwork",
                DockView::Queue => "queue",
            },
            "sidebar": self.sidebar_open,
            "zoom": self.zoom,
            "zoom_rebased": self.zoom_rebased,
            "accent": format!("#{:06X}", self.accent),
            "accent_system": self.accent_system,
            "volume": self.volume,
            "muted": self.muted,
            "translucency_choice": self.translucent,
            "system_title_bar": self.system_title_bar,
            "share_listening": self.share_listening,
            "listeners_control": self.listeners_control,
            "spotify_friends": self.spotify_friends,
            "lanyard_address": self.lanyard_address,
            "dock_width": self.dock_width,
            "sidebar_width": self.sidebar_width,
            "lyric_blur": self.lyric_blur,
            "lyric_effects": self.lyric_effects,
            "lyric_sweep": LyricSweep::KEYS.iter().find(|k| k.0 == self.lyric_sweep).map_or("all", |k| k.1),
            "lyric_sweep_migrated": self.lyric_sweep_migrated,
            "backing_vocals_line": self.backing_vocals_line,
            "lyric_layer": self.lyric_layer.as_ref().map_or_else(|| "off".to_string(), crate::model::LyricLayer::key),
            "lyric_layer_last": self.lyric_layer_last.as_ref().map(crate::model::LyricLayer::key),
            "language": self.language,
            "between_songs": match self.between_songs {
                BetweenSongs::Gapless => "gapless",
                BetweenSongs::Crossfade => "crossfade",
                BetweenSongs::Smart => "smart",
                BetweenSongs::Mix => "mix",
            },
            "crossfade_s": self.crossfade_s,
            "output_device": self.output_device,
            "scrobble_choices": self.scrobble_choices,
            "listenbrainz_tokens": self.listenbrainz_tokens,
            "offline_accounts": self.offline_accounts,
            "discord_status": self.discord_status,
            "discord_art": if self.discord_art == DiscordArt::Default { "default" } else { "public" },
            "discord_public_address": self.discord_public_address,
            "discord_covers_from": match self.discord_covers_from {
                navia_integrations::art::CoverSource::Automatic => "auto",
                navia_integrations::art::CoverSource::Server => "server",
                navia_integrations::art::CoverSource::Search => "search",
            },
            "library_sync": self.library_sync,
            "external_media": self.external_media,
            "external_song_tags": self.external_song_tags,
            "external_album_tags": self.external_album_tags,
            "external_artist_tags": self.external_artist_tags,
            "sidebar_orders": self.sidebar_orders,
            "sidebar_pins": self.sidebar_pins.iter().map(|(k, p)| (k.clone(), serde_json::json!({ "pinned": p.pinned, "unpinned": p.unpinned }))).collect::<serde_json::Map<String, Value>>(),
            "shuffle_style": if self.shuffle_style == navia_core::queue_order::ShuffleStyle::Standard { "standard" } else { "fewer" },
            "smart_shuffle": self.smart_shuffle,
            "mini_size": self.mini_size.map(|(w, h)| [w, h]),
            "mini_at": self.mini_at.map(|(x, y)| [x, y]),
            "mini_hint_seen": self.mini_hint_seen,
            "last_station": self.last_station,
            "spotify_asked_accounts": self.spotify_asked,
            "mini_on_minimize": self.mini_on_minimize,
            "global_keys": self.global_keys,
            "top_nav": self.top_nav.id(),
            "top_nav_chosen": self.top_nav_chosen,
            "mini_line": if self.mini_line == MiniLine::Album { "album" } else { "lyrics" },
            "close_to_tray": self.close_to_tray,
            "check_updates": self.check_updates,
            "album_layout": if self.album_split { "split" } else { "grid" },
            "time_remaining": self.time_remaining,
            "artist_art": self.artist_art,
            "album_art": self.album_art,
            "expanded_video": self.expanded_video,
            "expanded_video_tall": self.expanded_video_tall,
            "artist_layout": if self.artist_split { "split" } else { "grid" },
        })
    }
}

/// the key of the account signed in here.
fn saved_account() -> Option<String> {
    crate::account::load_saved().map(|a| crate::account::account_key(&a.url, &a.user))
}

/// accounts that left something on this device: a folder, or an entry in a setting kept by account.
fn used_accounts(prefs: &Prefs) -> Vec<String> {
    let folders = config_dir().and_then(|d| std::fs::read_dir(d.join("accounts")).ok()).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    let mut keys: Vec<String> = folders.chain(saved_account()).chain(prefs.scrobble_choices.keys().cloned()).chain(prefs.sidebar_orders.keys().cloned()).chain(prefs.sidebar_pins.keys().cloned()).collect();
    keys.retain(|k| k != NO_ACCOUNT);
    keys.sort();
    keys.dedup();
    keys
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn old_scrobble_choices_keep_the_accounts_destination_and_token() {
        let mut prefs = Prefs::from_json(&json!({
            "accounts": {}, "zoom_rebased": true, "lyric_sweep_migrated": true,
            "scrobble": false,
            "scrobble_choices": {"off": false, "server": true, "direct": true, "off_with_token": false},
            "listenbrainz_tokens": {"direct": " token-a ", "missing": "token-b", "off_with_token": "token-c", "empty": " "},
        }));
        assert_eq!(prefs.scrobble_mode("off"), ScrobbleMode::Off);
        assert_eq!(prefs.scrobble_mode("server"), ScrobbleMode::Server);
        assert_eq!(prefs.scrobble_mode("direct"), ScrobbleMode::ListenBrainz);
        assert_eq!(prefs.scrobble_mode("missing"), ScrobbleMode::ListenBrainz);
        assert_eq!(prefs.scrobble_mode("off_with_token"), ScrobbleMode::Off);
        assert_eq!(prefs.scrobble_mode("empty"), ScrobbleMode::Server);
        assert_eq!(prefs.scrobble_mode("new"), ScrobbleMode::Server);
        assert_eq!(prefs.listenbrainz_tokens["direct"], "token-a");
        assert_eq!(prefs.listenbrainz_tokens["off_with_token"], "token-c");
        assert!(!prefs.listenbrainz_tokens.contains_key("empty"));
        assert!(prefs.migrate());
        assert!(!prefs.migrate());
        let saved = prefs.to_json();
        assert_eq!(saved["scrobble_choices"], json!({"off": "off", "server": "server", "direct": "listenbrainz", "missing": "listenbrainz", "off_with_token": "off"}));
        let restored = Prefs::from_json(&saved);
        assert_eq!(restored.scrobble_choices, prefs.scrobble_choices);
        assert_eq!(restored.listenbrainz_tokens, prefs.listenbrainz_tokens);
        assert!(!restored.scrobble_choices_changed);
    }

    #[test]
    fn explicit_scrobble_modes_override_tokens_and_round_trip() {
        for (mode, stored) in [(ScrobbleMode::Off, "off"), (ScrobbleMode::Server, "server"), (ScrobbleMode::ListenBrainz, "listenbrainz")] {
            for token in ["test-token", ""] {
                let prefs = Prefs::from_json(&json!({"scrobble_choices": {"a": stored}, "listenbrainz_tokens": {"a": token}}));
                assert_eq!(prefs.scrobble_mode("a"), mode);
                assert!(!prefs.scrobble_choices_changed);
                assert_eq!(prefs.to_json()["scrobble_choices"]["a"], stored);
                let restored = Prefs::from_json(&prefs.to_json());
                assert_eq!(restored.scrobble_choices, prefs.scrobble_choices);
                assert_eq!(restored.listenbrainz_tokens, prefs.listenbrainz_tokens);
            }
        }
        let prefs = Prefs::from_json(&json!({}));
        assert_eq!(prefs.scrobble_mode("new"), ScrobbleMode::Server);
        assert!(!prefs.scrobble_choices_changed);
    }

    #[test]
    fn saving_never_waits_and_the_newest_state_ends_on_the_disk() {
        static SAVER: super::Saver = super::Saver::new();
        let dir = std::env::temp_dir().join(format!("navia-saver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = vec![dir.join("a.json"), dir.join("b.json")];
        for n in 0..500 {
            SAVER.save(files.clone(), n.to_string().into_bytes());
        }
        SAVER.finish();
        let read: Vec<String> = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read, ["499", "499"]);
    }

    #[test]
    fn a_broken_settings_file_gives_way_to_the_copy_of_the_last_save() {
        let dir = std::env::temp_dir().join(format!("navia-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, kept) = (dir.join("shell.json"), dir.join("shell-kept.json"));
        let read = || read_saved(Some(file.clone()), Some(kept.clone()));
        replace_file(&kept, br#"{"zoom": 110}"#).unwrap();
        assert_eq!(read(), None, "a first start has no settings");
        replace_file(&file, br#"{"zoom": 120}"#).unwrap();
        assert_eq!(read(), Some(json!({"zoom": 120})));
        for broken in [&b""[..], &br#"{"zoom": 1"#[..]] {
            std::fs::write(&file, broken).unwrap();
            assert_eq!(read(), Some(json!({"zoom": 110})));
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "nothing half-written is left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_lyric_sweep_switch_becomes_its_choice() {
        assert_eq!(LyricSweep::from_saved(&Value::Bool(true)), Some(LyricSweep::All));
        assert_eq!(LyricSweep::from_saved(&Value::Bool(false)), Some(LyricSweep::Off));
        for (choice, key) in LyricSweep::KEYS {
            assert_eq!(LyricSweep::from_saved(&Value::String(key.into())), Some(choice));
        }
        assert_eq!(LyricSweep::from_saved(&Value::String("later".into())), None);
        assert_eq!(Prefs::default().lyric_sweep, LyricSweep::All);
    }

    #[test]
    fn every_sweep_moves_to_word_timed_once() {
        for sweep in [LyricSweep::Off, LyricSweep::Words, LyricSweep::All] {
            let mut prefs = Prefs { lyric_sweep: sweep, ..Prefs::default() };
            assert!(prefs.migrate_lyric_sweep());
            assert_eq!(prefs.lyric_sweep, LyricSweep::Words);
        }
    }

    #[test]
    fn a_saved_95_moves_to_100_once() {
        let mut prefs = Prefs { zoom: 95, ..Prefs::default() };
        assert!(prefs.migrate_zoom());
        assert_eq!(prefs.zoom, 100);
        prefs.zoom = 95;
        assert!(!prefs.migrate_zoom());
        assert_eq!(prefs.zoom, 95);
        let mut other = Prefs { zoom: 110, ..Prefs::default() };
        assert!(other.migrate_zoom());
        assert_eq!(other.zoom, 110);
    }

    #[test]
    fn settings_once_shared_go_to_each_account_used_here_once() {
        let old = json!({"autoplay": false, "private_mode": true, "columns": ["artist", "genre"], "album_columns": ["plays"], "playlist_sorts": {"p1": "title:asc"}});
        let used = ["a".to_string(), "b".to_string()];
        let mut prefs = Prefs::from_json(&old);
        assert!(prefs.migrate_accounts(&used));
        for key in &used {
            prefs.open_account(key);
            let account = prefs.account();
            assert!(!account.autoplay && account.private_mode);
            assert_eq!((account.song_columns, account.album_columns), ([true, false, true, false, false], [false, true, false]));
            assert_eq!(account.list_sorts["p1"], "title:asc");
        }
        assert!(!prefs.open_account("new") && *prefs.account() == AccountPrefs::default(), "a later account starts fresh");
        prefs.account_mut().autoplay = false;
        let mut again = Prefs::from_json(&prefs.to_json());
        assert!(!again.migrate_accounts(&used));
        again.open_account("a");
        assert!(again.account().private_mode);
        again.open_account("new");
        assert!(!again.account().autoplay && !again.account().private_mode);
    }

    #[test]
    fn going_back_to_an_older_version_and_returning_keeps_every_accounts_settings() {
        let mut prefs = Prefs { artist_art: false, top_nav: TopNav::Always, top_nav_chosen: true, ..Prefs::default() };
        prefs.open_account("a");
        *prefs.account_mut() = AccountPrefs { private_mode: true, autoplay: false, ..AccountPrefs::default() };
        prefs.open_account("b");
        prefs.account_mut().list_sorts.insert("p1".into(), "title:asc".into());
        let ours = prefs.saved_json(None);
        // "b" is open, and "a" had private mode on.
        assert_eq!((&ours["private_mode"], &ours["autoplay"], &ours["playlist_sorts"]), (&json!(true), &json!(true), &json!({"p1": "title:asc"})));
        assert!(prefs.to_json().get("private_mode").is_none(), "only the saved file says it twice");
        // the first save of a start comes before any account is open.
        let mut starting = prefs.clone();
        starting.active = NO_ACCOUNT.into();
        assert_eq!(starting.saved_json(Some("b".into())), ours);

        // 0.4.1 writes what it knows.
        let mut older = ours.clone();
        for new in ["accounts", "artist_art", "top_nav_chosen"] {
            older.as_object_mut().unwrap().remove(new);
        }
        let back = Prefs::from_json(&after_older(older.clone(), ours.clone(), Some("b")));
        assert_eq!((&back.accounts, back.artist_art, back.top_nav), (&prefs.accounts, false, TopNav::Always));

        older["autoplay"] = json!(false);
        older["private_mode"] = json!(false);
        older["zoom"] = json!(110);
        let back = Prefs::from_json(&after_older(older, ours, Some("b")));
        assert!(back.accounts["a"] == prefs.accounts["a"] && !back.accounts["b"].autoplay && !back.accounts["b"].private_mode, "a change there is the open account's");
        assert_eq!(back.zoom, 110);
    }

    #[test]
    fn with_no_account_used_yet_the_next_one_takes_them_over() {
        let mut prefs = Prefs::from_json(&json!({"private_mode": true, "show_genre": true}));
        assert!(!prefs.migrate_accounts(&[]));
        assert!(!prefs.open_account(NO_ACCOUNT) && !prefs.account().private_mode);
        assert!(prefs.open_account("a") && prefs.account().private_mode && prefs.account().song_columns[2]);
        assert!(!prefs.open_account("b") && !prefs.account().private_mode);
        assert!(!Prefs::from_json(&Prefs::default().to_json()).open_account("c"), "a file of this version has nothing to hand over");
    }

    #[test]
    fn a_sweep_chosen_after_the_migration_sticks() {
        let mut prefs = Prefs { lyric_sweep: LyricSweep::All, lyric_sweep_migrated: true, ..Prefs::default() };
        assert!(!prefs.migrate_lyric_sweep());
        assert_eq!(prefs.lyric_sweep, LyricSweep::All);
    }

    #[test]
    fn the_sidebar_and_the_sorts_follow_new_ids() {
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut prefs = Prefs::default();
        prefs.open_account("0af9");
        prefs.sidebar_orders.insert("0af9".into(), ids(&["old1", "p", "old2"]));
        prefs.sidebar_orders.insert("other".into(), ids(&["old1"]));
        prefs.sidebar_pins.insert("0af9".into(), SidebarPins { pinned: ids(&["old1", "old2"]), unpinned: ids(&["new2"]) });
        prefs.account_mut().list_sorts.extend([("old1".to_string(), "title:asc".to_string()), ("liked".into(), "added:desc".into())]);
        let new = |asked: &[String]| [("old1", "new1"), ("old2", "new2")].iter().filter(|(old, _)| asked.iter().any(|a| a == old)).map(|(old, new)| (old.to_string(), new.to_string())).collect();
        assert!(prefs.follow_new_ids(new));
        assert_eq!(prefs.sidebar_orders["0af9"], ["new1", "p", "new2"]);
        assert_eq!(prefs.sidebar_orders["other"], ["old1"], "another account's server is another matter");
        assert_eq!((&prefs.sidebar_pins["0af9"].pinned, &prefs.sidebar_pins["0af9"].unpinned), (&ids(&["new1"]), &ids(&["new2"])), "what was chosen since counts");
        assert_eq!(prefs.account().list_sorts, [("new1".to_string(), "title:asc".to_string()), ("liked".into(), "added:desc".into())].into());
        assert!(!prefs.follow_new_ids(new));
    }
}
