//! The library the shell shows, backed by navia-core's local SQLite database and the server.
//! Rows load by row id on demand, so memory doesn't grow with the library. The only server
//! writes are ones the user asks for, namely stars and scrobbles when enabled and not in Private
//! mode. `NAVIA_READ_ONLY=1` makes a run read-only.

use crate::i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::ops::Deref;
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use gpui::SharedString;
use navia_core::apple_music::art::{AppleArt, AppleArtSource, ArtAsk, ArtKind, KnownArt, MotionVideo, Portrait, SourceOptions};
use navia_core::apple_music::motion::MotionFile;
use navia_core::artwork::{ArtworkCache, ArtworkConfig};
use navia_core::lyrics::{Lyrics, LyricsCache, LyricsKeeper};
use navia_core::client::native::{PlaylistImageError, PlaylistImageSupport, SmartSaveError};
use navia_core::capabilities::{ServerFeatures, ServerSettings};
use navia_core::client::{Client, ClientConfig, Credentials, Song as CoreSong, StarTarget, WritePolicy};
use navia_core::library::discography;
use navia_core::library::sync::{BackgroundRefresh, OnChange, RefreshHooks, SyncOptions, Syncer};
use navia_core::library::taste::{self, Because};
use navia_core::downloads::DownloadManager;
use navia_core::library::{AlbumSort, Library as CoreDb, LibraryConfig, SongOrder, StarTable};
use navia_core::queue_sync::QueueSync;
use navia_core::similar_artists;
use navia_core::reporting::{PlayReporter, ScrobbleMode};
use tokio::runtime::Runtime;

use crate::core_player::CoreEvent;

pub mod playlist_import;
pub mod spotify_connect;
pub mod spotify_search;
use playlist_import::{PlaylistImport, SourceState};
use crate::model::{Account, Album, Upcoming, UpcomingTrack, UpcomingView, AlbumTrack, Artist, ArtistInfo, Discography, ForYouPage, Genre, GenrePage, HomeTaste, Library, MixInfo, LyricLine, MoreBy, PlaylistCover, PlaylistDetails, PlaylistSummary, RadioStation, RoundupItem, RoundupPage, Song, TopRows};
use crate::shell::SortKey;

pub enum Startup {
    Library(Arc<dyn Library>, Option<Arc<CoreLibrary>>),
    SignIn(crate::account::SignInPrompt),
}

/// Opens the real library, sample data with `NAVIA_SAMPLE=1`, or the sign-in screen when no one
/// is signed in. Doesn't touch the network.
pub fn open_library() -> Startup {
    if std::env::var_os("NAVIA_SAMPLE").is_some() {
        return Startup::Library(crate::sample::open(), None);
    }
    let connection = match crate::account::resolve() {
        Ok(connection) => connection,
        Err(prompt) => return Startup::SignIn(prompt),
    };
    match CoreLibrary::open(connection) {
        Ok(lib) => Startup::Library(lib.clone(), Some(lib)),
        Err(e) => {
            eprintln!("navia: {e}");
            Startup::SignIn(crate::account::SignInPrompt { account: None, note: Some((tr("Couldn't open the library on this device"), e.to_string())) })
        }
    }
}

/// A tokio runtime that can be dropped from any thread, including one of its own.
struct OwnedRuntime(Option<Runtime>);

impl Deref for OwnedRuntime {
    type Target = Runtime;
    fn deref(&self) -> &Runtime {
        self.0.as_ref().expect("runtime")
    }
}

impl Drop for OwnedRuntime {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            std::thread::spawn(move || rt.shutdown_background());
        }
    }
}

/// How often the library, playlists and play counts are refreshed in the background.
const REFRESH_EVERY: Duration = Duration::from_secs(20 * 60);

pub struct Connection {
    pub url: String,
    pub user: String,
    pub password: String,
    /// Whether it came from the `NAVIDROME_*` developer override under `NAVIA_DEV=1`.
    pub from_env: bool,
    /// right after signing in.
    pub signed_in: Option<navia_core::accounts::SignedIn>,
}

/// a scripted or benchmark run.
pub fn driven_run() -> bool {
    std::env::var_os("NAVIA_SCRIPT").is_some() || std::env::var_os("NAVIA_SCROLL_BENCH").is_some()
}

/// Whether this run must never write to the server, whatever the settings say. Scripted and
/// benchmark runs count, unless `NAVIA_REPORT_PLAYS=1` asks for reporting on purpose.
pub fn read_only_run() -> bool {
    let driven = crate::core_library::driven_run();
    let forced_on = std::env::var_os("NAVIA_REPORT_PLAYS").is_some_and(|v| v == "1");
    std::env::var_os("NAVIA_READ_ONLY").is_some_and(|v| v == "1") || (driven && !forced_on)
}

/// Sync options that skip server-side work in read-only runs. Fetching play history and library
/// totals logs in, and fetching downloaded smart playlists re-evaluates them on the server. The
/// `NAVIA_TEST_*` switches enable these against a local stand-in server only.
fn history_sync_options(watch: &Arc<navia_core::library::sync::SyncWatch>) -> SyncOptions {
    let test_override = std::env::var_os("NAVIA_TEST_PLAY_HISTORY").is_some_and(|v| v == "1");
    let totals_override = std::env::var_os("NAVIA_TEST_SERVER_TOTALS").is_some_and(|v| v == "1");
    let native = !read_only_run() || totals_override;
    SyncOptions { play_history: !read_only_run() || test_override, synced_smart: !read_only_run(), watch: Some(watch.clone()), server_totals: native, song_updates: native, ..Default::default() }
}

impl Connection {
    /// The login from `NAVIDROME_URL`, `NAVIDROME_USER` and `NAVIDROME_PASSWORD`, only when
    /// `NAVIA_DEV=1` enables the developer override.
    pub fn from_env() -> Option<Self> {
        let (url, user, password) = navia_core::connect::developer_login()?;
        Some(Self { url, user, password, from_env: true, signed_in: None })
    }

    pub fn saved(url: String, user: String, password: String) -> Self {
        Self { url, user, password, from_env: false, signed_in: None }
    }
}

pub fn data_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NAVIA_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    // On Windows use %LOCALAPPDATA%\NaviaData, beside the install rather than in it, because the
    // installer replaces and the uninstaller removes all of %LOCALAPPDATA%\Navia.
    #[cfg(target_os = "windows")]
    return Some(directories::BaseDirs::new()?.data_local_dir().join("NaviaData"));
    // Local, not roaming. ~/.local/share/navia on Linux, Application Support on the Mac.
    #[cfg(not(target_os = "windows"))]
    return Some(directories::ProjectDirs::from("", "", "Navia")?.data_local_dir().to_path_buf());
}

pub struct CoreLibrary {
    account: String,
    /// Spotify friends through Lanyard, on this runtime.
    pub friends: navia_core::lanyard::watch::FriendsWatch,
    rt: OwnedRuntime,
    pub client: Client,
    pub db: CoreDb,
    pub artwork: ArtworkCache,
    pub apple_art: AppleArtSource,
    /// Lyrics cached on disk, for replays and offline use.
    pub lyrics: LyricsCache,
    lyrics_keeper: Arc<LyricsKeeper>,
    pub reporter: Arc<PlayReporter>,
    /// False for a read-only run, which sends no stars or plays whatever the settings say.
    pub writes_allowed: bool,
    pub from_env: bool,
    /// Whether to refresh the library periodically.
    background_sync: AtomicBool,
    login_rejected: AtomicBool,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    pub downloads: Arc<DownloadManager>,
    events: Arc<Mutex<Option<UnboundedSender<CoreEvent>>>>,
    background: Mutex<Option<BackgroundRefresh>>,
    catalog: Mutex<Option<Arc<Catalog>>>,
    genres: Mutex<Arc<Vec<Genre>>>,
    stations: Mutex<Arc<Vec<RadioStation>>>,
    can_share: AtomicBool,
    /// Whether the server lets this user download, so share links can allow downloads.
    share_downloads: AtomicBool,
    /// What the server allows for playlist images. `None` until connected.
    image_support: Mutex<Option<PlaylistImageSupport>>,
    /// whether the server is Navidrome, `None` until connected.
    navidrome: Mutex<Option<bool>>,
    /// Server answers such as top songs, similar songs and artist info, by artist id.
    remote: Arc<Mutex<Remote>>,
    /// Playlists whose songs were fetched this run, so each is fetched only once.
    opened_playlists: Mutex<HashSet<String>>,
    /// Admin status from `getUser`. `None` until it answers.
    admin: Mutex<Option<bool>>,
    /// once `getOpenSubsonicExtensions` answers.
    features: OnceLock<ServerFeatures>,
    /// The play queue saved on the server.
    pub queue_sync: QueueSync,
    first_sync_done: AtomicBool,
    /// a retry asked for. kept until a check takes it, so one asked mid-check isn't lost.
    retry: tokio::sync::Notify,
    /// a page's refresh is under way.
    refreshing: AtomicBool,
    /// each change sends `CoreEvent::SyncProgress`.
    pub sync_watch: Arc<navia_core::library::sync::SyncWatch>,
    /// art keys whose last answer was the server's no-cover placeholder.
    placeholder_covers: Mutex<HashSet<String>>,
    /// covers whose failure was already logged, so a broken one is reported once per run.
    failed_covers: Mutex<HashSet<String>>,
    import: Arc<Mutex<Option<PlaylistImport>>>,
    sources: Arc<Mutex<SourceState>>,
    imported: Mutex<Option<navia_core::settings_transfer::Finished>>,
}

impl CoreLibrary {
    /// the settings import this library finished as it opened, once.
    pub fn take_imported(&self) -> Option<navia_core::settings_transfer::Finished> {
        self.imported.lock().unwrap().take()
    }

    /// Opens the local database and returns at once. There's no network here, so a missing or slow
    /// server can't delay the first paint. Start the network side with [`Self::start_background`].
    pub fn open(connection: Connection) -> anyhow::Result<Arc<Self>> {
        if external_allowed() {
            navia_core::engine::spotify_src::allow();
        }
        let writes_allowed = !read_only_run();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("navia-core").enable_time().enable_io().build()?;
        let mut config = ClientConfig::new(connection.url.clone(), Credentials::new(connection.user.clone(), connection.password.clone()));
        // The client refuses writes in a read-only run too, not just the callers.
        config.write_policy = if writes_allowed { WritePolicy::Allowed } else { WritePolicy::ReadOnly };
        let client = match &connection.signed_in {
            Some(s) => s.client(config)?,
            None => Client::new(config)?,
        };
        let root = data_root().ok_or_else(|| anyhow::anyhow!(tr("no per-user data directory on this system")))?;
        let account = navia_core::accounts::data_key(&root, &connection.url, &connection.user);
        let base = root.join(&account);
        let db = CoreDb::open(&LibraryConfig { path: base.join("library.sqlite") })?;
        navia_core::accounts::opened(&root, &client, &db);
        // before anything reads this account's settings.
        let imported = crate::persist::config_dir().and_then(|folder| navia_core::settings_transfer::finish(&folder, &account, &db, navia_core::dates::now_ms()));
        let artwork = {
            let _guard = rt.enter();
            ArtworkCache::new(client.clone(), ArtworkConfig { dir: base.join("artwork"), max_bytes: navia_core::artwork::DEFAULT_MAX_BYTES })?
        };
        let apple_art = AppleArtSource::new(db.clone(), client.clone(), artwork.clone(), base.join("motion"), SourceOptions { ask: external_allowed(), barcodes: !read_only_run() })?;
        let lyrics = LyricsCache::new(base.join("lyrics"), navia_core::lyrics::DEFAULT_MAX_BYTES);
        let reporter = Arc::new(PlayReporter::with_store(Arc::new(client.clone()), Arc::new(db.clone())));
        let downloads = Arc::new(DownloadManager::new(db.clone(), client.clone(), base.join("downloads"))?);
        let lyrics_keeper = LyricsKeeper::new(lyrics.clone(), client.clone(), db.clone(), &downloads, rt.handle().clone());
        rt.block_on(reporter.set_private(true));
        let queue_sync = QueueSync::new(client.clone(), db.clone(), reporter.clone(), rt.handle().clone());
        let friends = navia_core::lanyard::watch::FriendsWatch::start(rt.handle());
        let events: Arc<Mutex<Option<UnboundedSender<CoreEvent>>>> = Arc::default();
        let sync_watch = Arc::new(navia_core::library::sync::SyncWatch::new({
            let events = events.clone();
            move || {
                if let Some(tx) = events.lock().unwrap().as_ref() {
                    let _ = tx.unbounded_send(CoreEvent::SyncProgress);
                }
            }
        }));
        let lib = Arc::new(Self {
            account,
            friends,
            rt: OwnedRuntime(Some(rt)),
            client,
            downloads,
            db,
            artwork,
            apple_art,
            lyrics,
            lyrics_keeper,
            reporter,
            writes_allowed,
            from_env: connection.from_env,
            background_sync: AtomicBool::new(true),
            login_rejected: AtomicBool::new(false),
            tasks: Mutex::default(),
            events,
            background: Mutex::new(None),
            catalog: Mutex::new(None),
            genres: Mutex::new(Arc::default()),
            stations: Mutex::new(Arc::default()),
            can_share: AtomicBool::new(false),
            share_downloads: AtomicBool::new(false),
            image_support: Mutex::new(None),
            navidrome: Mutex::new(None),
            remote: Arc::default(),
            opened_playlists: Mutex::new(HashSet::new()),
            placeholder_covers: Mutex::default(),
            failed_covers: Mutex::default(),
            admin: Mutex::new(None),
            features: OnceLock::new(),
            queue_sync,
            first_sync_done: AtomicBool::new(false),
            retry: tokio::sync::Notify::new(),
            refreshing: AtomicBool::new(false),
            sync_watch,
            import: Arc::default(),
            sources: Arc::default(),
            imported: Mutex::new(imported),
        });
        // Built here, off the UI thread, so the first frames don't wait for it.
        lib.rebuild_catalog();
        lib.use_spotify_account();
        lib.register_spotify_reader();
        lib.refresh_linked_playlists();
        lib.load_spotify_account();
        Ok(lib)
    }

    /// before a settings file is saved or read, off the window's thread: it may log in. never in a read-only run.
    pub fn learn_account_id(&self) {
        if !read_only_run() {
            self.rt.block_on(navia_core::accounts::learn(&self.client, &self.db));
        }
    }

    /// the new ids of those here whose server gave them one (`navia_core::library::new_ids`).
    pub fn new_ids<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> HashMap<String, String> {
        self.db.new_ids(ids).unwrap_or_default()
    }

    /// `value` with those new ids in it.
    pub fn with_new_ids(&self, mut value: serde_json::Value) -> serde_json::Value {
        let _ = self.db.follow_ids_in(&mut value);
        value
    }

    pub fn enter_runtime(&self) -> tokio::runtime::EnterGuard<'_> {
        self.rt.enter()
    }

    pub fn song_count(&self) -> usize {
        self.db.counts().map(|c| c.songs as usize).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.song_count() == 0
    }

    pub fn start_background(self: &Arc<Self>, events: UnboundedSender<CoreEvent>) {
        *self.events.lock().unwrap() = Some(events.clone());
        let changed = Arc::downgrade(self);
        // pages on screen still have the old ones.
        self.db.on_new_ids(move || {
            if let Some(core) = changed.upgrade() {
                core.clone().rt.spawn(async move {
                    core.rebuild_catalog();
                    core.send(CoreEvent::SyncDone);
                });
            }
        });
        let db = self.db.clone();
        self.rt.spawn_blocking(move || navia_core::accounts::bring_over(&db));
        let this = self.clone();
        let task = self.rt.spawn(async move {
            // Wait for the server at launch however long it takes, then keep checking so an outage shows
            // even with nothing playing.
            this.wait_for_server(&events).await;
            let monitor = this.clone();
            let monitor_events = events.clone();
            let watcher = this.rt.spawn(async move { monitor.watch_connection(monitor_events).await });
            this.tasks.lock().unwrap().push(watcher.abort_handle());
            let user = this.client.user().await.ok();
            *this.admin.lock().unwrap() = user.as_ref().and_then(|u| u.admin_role);
            this.share_downloads.store(user.and_then(|u| u.download_role).unwrap_or(false), Ordering::Relaxed);
            this.can_share.store(this.client.shares().await.is_ok(), Ordering::Relaxed);
            *this.image_support.lock().unwrap() = this.client.playlist_image_support().await.ok();
            *this.navidrome.lock().unwrap() = this.client.is_navidrome().await.ok();
            if let Some(settings) = ServerSettings::detect(&this.client).await {
                let _ = settings.store(&this.db);
            }
            this.load_server_lists().await;
            if let Some(features) = ServerFeatures::detect(&this.client).await {
                let _ = this.features.set(features);
                this.reporter.set_live_reports(features.playback_report);
                this.queue_sync.set_features(features);
            }
            this.lyrics_keeper.catch_up(this.features.get().copied(), this.downloads.downloaded_ids().unwrap_or_default());

            let syncer = this.syncer();
            let started = Instant::now();
            let first_run = this.is_empty();
            let progress_events = events.clone();
            let on_progress = move |_: navia_core::library::sync::SyncProgress| {
                let _ = progress_events.unbounded_send(CoreEvent::SyncProgress);
            };
            let result = if first_run { syncer.full_sync(&on_progress).await.map(|_| ()) } else { syncer.refresh(false, &on_progress).await.map(|_| ()) };
            if let Err(e) = result {
                eprintln!("navia: library sync failed: {e}");
                let _ = events.unbounded_send(CoreEvent::SyncFailed);
            }
            eprintln!("navia: {} complete in {:.1} s", if first_run { "first sync" } else { "refresh" }, started.elapsed().as_secs_f32());
            this.first_sync_done.store(true, Ordering::Relaxed);
            // List playlists, fetching songs only for ones this user owns. Smart playlists are fetched only
            // when opened.
            if let Err(e) = syncer.sync_playlists().await {
                eprintln!("navia: playlist sync failed: {e}");
            }
            this.rebuild_catalog();
            let _ = events.unbounded_send(CoreEvent::SyncDone);
            if let Err(e) = syncer.refresh_annotations().await {
                eprintln!("navia: annotation refresh failed: {e}");
            }
            this.rebuild_catalog();
            let _ = events.unbounded_send(CoreEvent::SyncDone);
            this.first_sync_done.store(true, Ordering::Relaxed);
            this.apply_background_sync();
            this.start_mixes();
        });
        self.tasks.lock().unwrap().push(task.abort_handle());
    }

    /// the server's genres and internet radio stations; a list the server doesn't answer stays as it was.
    async fn load_server_lists(&self) -> bool {
        let mut changed = false;
        if let Ok(genres) = self.client.genres().await {
            let mut genres: Vec<Genre> = genres.into_iter().filter(|g| g.song_count.unwrap_or(0) > 0).map(|g| Genre { name: g.value.into(), song_count: g.song_count.unwrap_or(0) as u32 }).collect();
            genres.sort_by_key(|g| std::cmp::Reverse(g.song_count));
            let mut slot = self.genres.lock().unwrap();
            changed |= **slot != genres;
            *slot = Arc::new(genres);
        }
        if let Ok(stations) = self.client.internet_radio_stations().await {
            let stations: Vec<RadioStation> = stations
                .into_iter()
                .filter(|s| s.stream_url.as_deref().is_some_and(|u| !u.trim().is_empty()))
                .map(|s| {
                    let home = s.home_page_url.filter(|h| !h.trim().is_empty());
                    RadioStation {
                        id: s.id.into(),
                        name: s.name.into(),
                        url: s.stream_url.unwrap_or_default().into(),
                        home_host: home.as_deref().and_then(navia_core::internet_radio::host).map(Into::into),
                        home_page_url: home.map(Into::into),
                        cover_art: s.cover_art.filter(|c| !c.is_empty()).map(Into::into),
                    }
                })
                .collect();
            let mut slot = self.stations.lock().unwrap();
            changed |= **slot != stations;
            *slot = Arc::new(stations);
        }
        changed
    }

    /// a page's refresh: asks the server what changed since the last look and brings in only that (the library
    /// after a scan, playlists, stars, play counts), and reads the genres and radio stations again. the rows on
    /// screen stay until `SyncDone` brings the new ones; `Refreshed` follows either way. false while one runs.
    pub fn refresh_now(self: &Arc<Self>) -> bool {
        if self.refreshing.swap(true, Ordering::SeqCst) {
            return false;
        }
        let this = self.clone();
        self.rt.spawn(async move {
            let started = Instant::now();
            let syncer = this.syncer();
            let progress = this.events.lock().unwrap().clone();
            let on_progress = move |_: navia_core::library::sync::SyncProgress| {
                if let Some(tx) = progress.as_ref() {
                    let _ = tx.unbounded_send(CoreEvent::SyncProgress);
                }
            };
            let (changes, lists) = tokio::join!(syncer.check_for_changes(&on_progress), this.load_server_lists());
            let changed = match changes {
                Ok(c) => {
                    eprintln!("navia: page refresh in {:.1} s: {c:?}, lists changed {lists}", started.elapsed().as_secs_f32());
                    c.any()
                }
                Err(e) => {
                    eprintln!("navia: refresh failed: {e}");
                    false
                }
            };
            if changed || lists {
                this.rebuild_catalog();
                this.send(CoreEvent::SyncDone);
            }
            this.refreshing.store(false, Ordering::SeqCst);
            this.send(CoreEvent::Refreshed);
        });
        true
    }

    /// whether a page's refresh runs, or with `sync` also any library sync.
    pub fn is_refreshing(&self, sync: bool) -> bool {
        self.refreshing.load(Ordering::SeqCst) || sync && self.sync_watch.current().is_some()
    }

    fn start_mixes(self: &Arc<Self>) {
        if !external_allowed() {
            return;
        }
        let (remote, events) = (self.remote.clone(), self.events.clone());
        let changed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            remote.lock().unwrap().for_you_rev += 1;
            if let Some(tx) = events.lock().unwrap().as_ref() {
                let _ = tx.unbounded_send(CoreEvent::RemoteReady);
            }
        });
        let task = self.rt.spawn(navia_core::library::for_you::keep_mixes_fresh(self.client.clone(), self.db.clone(), changed));
        self.tasks.lock().unwrap().push(task.abort_handle());
    }

    /// starts or stops the periodic refresh and the server's live events to match the setting.
    fn apply_background_sync(self: &Arc<Self>) {
        let on = self.background_sync.load(Ordering::Relaxed) && self.first_sync_done.load(Ordering::Relaxed);
        let mut slot = self.background.lock().unwrap();
        if !on {
            *slot = None;
        } else if slot.is_none() {
            let _guard = self.rt.enter();
            let syncer = self.syncer();
            let core = Arc::downgrade(self);
            let on_change: OnChange = Arc::new(move |_| {
                if let Some(core) = core.upgrade() {
                    core.rebuild_catalog();
                    core.send(CoreEvent::SyncDone);
                }
            });
            let live = !read_only_run() && !driven_run();
            let hooks = RefreshHooks { on_change: Some(on_change), live };
            *slot = Some(BackgroundRefresh::spawn_hooked(syncer, REFRESH_EVERY, self.writes_allowed.then(|| self.reporter.clone()), hooks));
        }
    }

    pub fn set_background_sync(self: &Arc<Self>, on: bool) {
        self.background_sync.store(on, Ordering::Relaxed);
        self.apply_background_sync();
    }

    /// a read-only run is refused by the client.
    pub fn create_playlist(self: &Arc<Self>, name: String) {
        let (this, client, db) = (self.clone(), self.client.clone(), self.db.clone());
        self.rt.spawn(async move {
            let syncer = Syncer::new(client, db, SyncOptions::default());
            let event = match syncer.create_playlist(&name).await {
                Ok(id) => CoreEvent::PlaylistCreated { id: id.unwrap_or_default(), name, with_songs: false },
                Err(e) => CoreEvent::PlaylistCreateFailed { message: create_message(&e) },
            };
            this.send(event);
        });
    }

    /// the library syncer, which draws a renamed playlist's ready-made cover again when the run may write.
    fn syncer(&self) -> Syncer {
        Syncer::new(self.client.clone(), self.db.clone(), history_sync_options(&self.sync_watch)).with_cover_writer(self.client.clone())
    }

    /// with `retitle`, a rename also draws the playlist's ready-made cover again with the new name, when its image is one.
    pub fn update_playlist_details(self: &Arc<Self>, id: String, details: navia_core::client::PlaylistDetails, retitle: bool) {
        let (this, db, client) = (self.clone(), self.db.clone(), self.playlist_client(&id));
        let retitle = (retitle && details.name.is_some()).then(|| self.image_client(&id));
        self.rt.spawn(async move {
            let result = Syncer::new(client, db.clone(), SyncOptions::default()).update_playlist_details(&id, details).await.map_err(|e| match e {
                navia_core::Error::WritesDisabled { .. } => tr("Test and read-only runs can't change playlists.").to_string(),
                e => trf("The server didn't save the change: {error}", &[("error", &e.to_string())]),
            });
            let saved = result.is_ok();
            this.send(CoreEvent::PlaylistDetailsSaved { id: id.clone(), result });
            if let Some(client) = retitle.filter(|_| saved) {
                match Syncer::new(client, db, SyncOptions::default()).retitle_cover(&id).await {
                    Ok(true) => this.send(CoreEvent::PlaylistCoverRedrawn { id, result: Ok(()) }),
                    Ok(false) => {}
                    Err(problem) => this.send(CoreEvent::PlaylistCoverRedrawn { id, result: Err(image_message(&problem, false)) }),
                }
            }
        });
    }

    pub fn delete_playlist(self: &Arc<Self>, id: String) {
        let (this, db, client) = (self.clone(), self.db.clone(), self.playlist_client(&id));
        self.rt.spawn(async move {
            let result = Syncer::new(client, db, SyncOptions::default()).delete_playlist(&id).await.map_err(|e| match e {
                navia_core::Error::WritesDisabled { .. } => tr("Test and read-only runs can't change playlists.").to_string(),
                e => trf("The server didn't delete the playlist: {error}", &[("error", &e.to_string())]),
            });
            // a deleted playlist's download stops, and its songs leave the device unless another download holds them.
            if result.is_ok() && let Err(e) = this.downloads.collection_download_off(navia_core::library::collections::CollectionKind::Playlist, &id, false) {
                eprintln!("navia: couldn't turn off a deleted playlist's download: {e}");
            }
            this.send(CoreEvent::PlaylistDeleted { id, result });
        });
    }

    /// the save is refused if the playlist changed on the server since.
    pub fn save_playlist_move(self: &Arc<Self>, id: String, positions: Vec<usize>, before: usize) {
        let (this, db, client) = (self.clone(), self.db.clone(), self.playlist_client(&id));
        self.rt.spawn(async move {
            let stored = db.playlist(&id).ok().flatten();
            let expected: Vec<String> = stored.map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();
            let order = navia_core::queue_order::moved_order(expected.len(), &positions, before).map(|o| navia_core::queue_order::apply_order(&expected, &o));
            let result = match order {
                Some(order) => Syncer::new(client, db, SyncOptions::default()).save_playlist_order(&id, &expected, &order).await,
                None => Ok(()),
            };
            if result.is_ok() {
                this.after_playlist_edit(id.clone());
            }
            this.send(CoreEvent::PlaylistOrderSaved { id, result });
        });
    }

    pub fn save_playlist_insert(self: &Arc<Self>, id: String, name: String, rowids: Vec<u32>, at: usize) {
        let ids: Vec<String> = self.queue_ids(&rowids).into_iter().map(|(_, id, _)| id).collect();
        let (this, db, client) = (self.clone(), self.db.clone(), self.playlist_client(&id));
        self.rt.spawn(async move {
            let expected: Vec<String> = db.playlist(&id).ok().flatten().map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();
            let result = Syncer::new(client, db, SyncOptions::default()).insert_into_playlist(&id, &expected, &ids, at).await;
            if result.is_ok() {
                this.after_playlist_edit(id.clone());
            }
            this.send(CoreEvent::PlaylistSongsChanged { id, name, added: true, toast: None, result });
        });
    }

    pub fn playlist_targets(&self) -> Vec<(SharedString, SharedString)> {
        self.db.playlist_targets().unwrap_or_default().into_iter().map(|p| (p.id.into(), p.name.into())).collect()
    }

    /// Appends songs to a playlist the user owns, then stores the server's copy. `toast` replaces
    /// "Added to <playlist>" once done.
    pub fn add_to_playlist(self: &Arc<Self>, id: String, name: String, rowids: Vec<u32>, toast: Option<String>) {
        let ids: Vec<String> = self.queue_ids(&rowids).into_iter().map(|(_, id, _)| id).collect();
        let (this, db, client, form) = (self.clone(), self.db.clone(), self.playlist_client(&id), self.form_post());
        self.rt.spawn(async move {
            let result = Syncer::new(client, db, SyncOptions::default()).add_to_playlist(&id, &ids, form).await;
            if result.is_ok() {
                this.after_playlist_edit(id.clone());
            }
            this.send(CoreEvent::PlaylistSongsChanged { id, name, added: true, toast, result });
        });
    }

    /// Which of these songs the stored playlist already holds, for the duplicate warning.
    pub fn already_in_playlist(&self, id: &str, rowids: &[u32]) -> Vec<u32> {
        let rows = self.queue_ids(rowids);
        let ids: Vec<String> = rows.iter().map(|(_, id, _)| id.clone()).collect();
        let held: std::collections::HashSet<String> = self.db.already_in_playlist(id, &ids).unwrap_or_default().into_iter().collect();
        rows.into_iter().filter(|(_, id, _)| held.contains(id)).map(|(rowid, _, _)| rowid).collect()
    }

    /// Removes songs at these positions of the playlist's shown list, which holds the stored songs
    /// that are in the library. They're mapped back to the playlist's own positions, and nothing is
    /// removed if the server's copy changed since.
    pub fn remove_from_playlist(self: &Arc<Self>, id: String, name: String, shown: Vec<usize>) {
        let (this, db, client, form) = (self.clone(), self.db.clone(), self.playlist_client(&id), self.form_post());
        self.rt.spawn(async move {
            let entry: Vec<String> = db.playlist(&id).ok().flatten().map(|p| p.entry.into_iter().map(|s| s.id).collect()).unwrap_or_default();
            // The same filter `playlist_songs` applies, hiding songs missing from the library.
            let present: Vec<usize> = entry.iter().enumerate().filter(|(_, s)| db.song_rowids(std::slice::from_ref(*s)).is_ok_and(|r| !r.is_empty())).map(|(i, _)| i).collect();
            let indexes: Vec<usize> = shown.iter().filter_map(|&k| present.get(k).copied()).collect();
            let result = Syncer::new(client, db, SyncOptions::default()).remove_from_playlist(&id, &entry, &indexes, form).await;
            if result.is_ok() {
                this.after_playlist_edit(id.clone());
            }
            this.send(CoreEvent::PlaylistSongsChanged { id, name, added: false, toast: None, result });
        });
    }

    /// a read-only run is refused by the client.
    pub fn create_playlist_with(self: &Arc<Self>, name: String, rowids: Vec<u32>) {
        let ids: Vec<String> = self.queue_ids(&rowids).into_iter().map(|(_, id, _)| id).collect();
        let (this, client, db, form) = (self.clone(), self.client.clone(), self.db.clone(), self.form_post());
        self.rt.spawn(async move {
            let event = match Syncer::new(client, db, SyncOptions::default()).create_playlist_with(&name, &ids, form).await {
                Ok(id) => CoreEvent::PlaylistCreated { id: id.unwrap_or_default(), name, with_songs: true },
                Err(e) => CoreEvent::PlaylistCreateFailed { message: create_message(&e) },
            };
            this.send(event);
        });
    }

    /// Saves a smart playlist's name and rules in Navidrome's JSON, creating it when `id` is `None`.
    /// The core refuses read-only runs, unusable rules and playlists this user can't change before
    /// sending anything. The stored rules replace the cached ones.
    pub fn save_smart_playlist(self: &Arc<Self>, id: Option<String>, name: String, criteria: String) {
        let (this, db, admin) = (self.clone(), self.db.clone(), *self.admin.lock().unwrap());
        let client = self.playlist_client(id.as_deref().unwrap_or(NEW_SMART_TEST));
        self.rt.spawn(async move {
            let event = match Syncer::new(client, db, SyncOptions::default()).save_smart_playlist(id.as_deref(), &name, &criteria, admin).await {
                Ok(saved) => {
                    if let Some(rules) = saved.rules {
                        this.remote.lock().unwrap().rules.insert(saved.id.clone(), rules);
                    }
                    CoreEvent::SmartSaved { id: saved.id, name: name.trim().to_string(), created: id.is_none() }
                }
                Err(e) => CoreEvent::SmartSaveFailed { message: smart_message(&e) },
            };
            this.send(event);
        });
    }

    fn form_post(&self) -> bool {
        self.features.get().is_some_and(|f| f.form_post)
    }

    /// The client share links are written with. Refused in test and read-only runs, except with
    /// `NAVIA_TEST_SHARE=1` for a check that makes one throwaway link and deletes it.
    fn share_client(&self) -> Client {
        if read_only_run() && std::env::var("NAVIA_TEST_SHARE").is_ok_and(|v| v == "1")
            && let Ok(writable) = self.client.writable_copy()
        {
            return writable;
        }
        self.client.clone()
    }

    /// Whether a link can allow downloads, because the server lets this user download.
    pub fn share_downloads(&self) -> bool {
        self.share_downloads.load(Ordering::Relaxed)
    }

    /// Loads the user's share links, newest first.
    pub fn load_shares(self: &Arc<Self>) {
        let (this, client, db) = (self.clone(), self.client.clone(), self.db.clone());
        self.rt.spawn(async move {
            let result = navia_core::shares::list(&client, &db).await.map_err(|e| share_message(&e));
            this.send(CoreEvent::Shares(result));
        });
    }

    pub fn create_share(self: &Arc<Self>, target: navia_core::shares::ShareTarget, choice: navia_core::shares::ShareChoice) {
        let (this, client, db, downloads) = (self.clone(), self.share_client(), self.db.clone(), self.share_downloads());
        self.rt.spawn(async move {
            let result = navia_core::shares::create(&client, &db, target, choice, downloads).await.map_err(|e| share_message(&e));
            this.send(CoreEvent::ShareCreated(result));
        });
    }

    /// the user's working link for `target`, or a new one with the server's defaults.
    pub fn share_link_for(self: &Arc<Self>, target: navia_core::shares::ShareTarget) {
        let (this, client, db, downloads) = (self.clone(), self.share_client(), self.db.clone(), self.share_downloads());
        self.rt.spawn(async move {
            let result = navia_core::shares::link_for(&client, &db, target, downloads, navia_core::lanyard::now_ms()).await.map_err(|e| share_message(&e));
            this.send(CoreEvent::ShareLinkFound(result));
        });
    }

    pub fn update_share(self: &Arc<Self>, link: navia_core::shares::ShareLink, choice: navia_core::shares::ShareChoice) {
        let (this, client, db, downloads) = (self.clone(), self.share_client(), self.db.clone(), self.share_downloads());
        self.rt.spawn(async move {
            let result = navia_core::shares::update(&client, &db, &link, choice, downloads).await.map_err(|e| share_message(&e));
            this.send(CoreEvent::ShareSaved(result));
        });
    }

    pub fn delete_share(self: &Arc<Self>, id: String) {
        let (this, client, db) = (self.clone(), self.share_client(), self.db.clone());
        self.rt.spawn(async move {
            let result = navia_core::shares::delete(&client, &db, &id).await.map(|_| id).map_err(|e| share_message(&e));
            this.send(CoreEvent::ShareDeleted(result));
        });
    }

    fn playlist_client(&self, id: &str) -> Client {
        if read_only_run() && named_test_playlist(id)
            && let Ok(writable) = self.client.writable_copy()
        {
            return writable;
        }
        self.client.clone()
    }

    fn send(&self, event: CoreEvent) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.unbounded_send(event);
        }
    }

    /// the server says star ratings are off, as last read from it.
    pub fn star_ratings_off(&self) -> bool {
        ServerSettings::stored(&self.db).is_some_and(|s| s.ratings_off())
    }

    /// the server says favorites are off, as last read from it.
    pub fn favorites_off(&self) -> bool {
        self.db.favorites_off()
    }

    /// only Navidrome saves smart playlists. offered until the server says otherwise.
    pub fn saves_smart_playlists(&self) -> bool {
        *self.navidrome.lock().unwrap() != Some(false)
    }

    pub fn can_change_playlist_images(&self) -> bool {
        let admin = *self.admin.lock().unwrap();
        self.image_support.lock().unwrap().as_ref().is_some_and(|s| s.allowed_for(admin))
    }

    /// Replaces a playlist's image with this file, or removes the upload with `None`. A read-only
    /// run is refused unless a test names this exact playlist.
    pub fn change_playlist_image(self: &Arc<Self>, id: String, file: Option<std::path::PathBuf>) {
        let (this, db) = (self.clone(), self.db.clone());
        self.rt.spawn(async move {
            let removed = file.is_none();
            let client = this.image_client(&id);
            let syncer = Syncer::new(client, db, SyncOptions::default());
            let change = match &file {
                Some(path) => syncer.set_playlist_image(&id, path).await,
                None => syncer.remove_playlist_image(&id).await,
            };
            let event = match change {
                Ok(_) => CoreEvent::PlaylistImageChanged { id, removed },
                Err(problem) => CoreEvent::PlaylistImageFailed { message: image_message(&problem, removed) },
            };
            if let Some(tx) = this.events.lock().unwrap().as_ref() {
                let _ = tx.unbounded_send(event);
            }
        });
    }

    /// The client for image changes. `NAVIA_TEST_COVER_PLAYLIST` lets one scripted test change a
    /// playlist it created. Everything else keeps this run's write policy.
    fn image_client(&self, id: &str) -> Client {
        if read_only_run() && std::env::var("NAVIA_TEST_COVER_PLAYLIST").is_ok_and(|named| !named.is_empty() && named == id)
            && let Ok(writable) = self.client.writable_copy()
        {
            return writable;
        }
        self.client.clone()
    }

    /// Notes the listener's queue as rows, never Autoplay's, to save on the server a little later.
    /// Cheap when only the position moved.
    pub fn note_queue(&self, rows: &[u32], index: usize, position_ms: u64) {
        self.queue_sync.note_rows(rows, index, position_ms);
    }

    /// Saves the queue now if it changed since the last save, as on pause. Doesn't wait.
    pub fn flush_queue(&self) {
        let sync = self.queue_sync.clone();
        self.rt.spawn(async move {
            let _ = sync.flush().await;
        });
    }

    /// Saves the queue and ends this player's now-playing entry on quit, waiting at most two seconds.
    pub fn sync_before_quit(&self) {
        let (sync, reporter) = (self.queue_sync.clone(), self.reporter.clone());
        // The timer is created inside the runtime, since it needs its clock.
        self.rt.block_on(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), async move {
                let _ = sync.flush().await;
                reporter.stop_live().await;
            })
            .await;
        });
    }

    /// A newer queue from another client or device, as this library's rows, with who saved it, the
    /// current index and position. Blocks, so call it off the UI thread. Read-only.
    pub fn remote_queue_offer(&self) -> Option<(navia_core::queue_sync::RemoteQueue, Vec<u32>, usize)> {
        let offer = self.rt.block_on(self.queue_sync.remote_offer()).ok().flatten()?;
        let (rows, index) = offer.local_rows(&self.db)?;
        Some((offer, rows, index))
    }

    /// Records the listener's answer to the offer so it isn't offered again.
    pub fn answer_queue_offer(&self, offer: &navia_core::queue_sync::RemoteQueue) {
        self.queue_sync.answered(offer);
    }

    /// Whether top songs can be requested by artist id (`topSongsByArtistId`).
    fn top_by_id(&self) -> bool {
        self.features.get().is_some_and(|f| f.top_songs_by_id)
    }

    pub fn set_reporting(&self, on: bool) {
        let reporter = self.reporter.clone();
        let quiet = !on || self.scrobble_mode() == ScrobbleMode::Off || !self.writes_allowed;
        self.rt.spawn(async move {
            reporter.set_private(quiet).await;
            if !quiet {
                let _ = reporter.flush().await;
            }
        });
    }

    pub fn set_scrobble_mode(&self, mode: ScrobbleMode) {
        let previous = self.reporter.set_scrobble_mode(mode);
        let reporter = self.reporter.clone();
        self.rt.spawn(async move { reporter.scrobble_mode_changed(previous).await; });
    }

    pub fn scrobble_mode(&self) -> ScrobbleMode {
        self.reporter.scrobble_mode()
    }

    pub fn validate_listenbrainz(&self, token: &str) -> bool {
        self.rt.block_on(navia_core::listenbrainz::validate(token))
    }

    pub fn set_listenbrainz(&self, token: String) {
        self.reporter.set_listenbrainz(Some(token));
        let _guard = self.rt.enter();
        self.reporter.flush_listenbrainz();
    }

    /// Stops everything running for this account so another can start. Downloads on disk stay.
    pub fn close(&self) {
        self.reporter.suspend_listenbrainz();
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        *self.background.lock().unwrap() = None;
        *self.events.lock().unwrap() = None;
        self.downloads.cancel_all();
        self.release_spotify();
        spotify_search::reset();
    }

    pub fn server_url(&self) -> &str {
        self.client.base_url()
    }

    /// whether the playback reports' rate says that this Navia shares.
    pub fn set_sharing(&self, on: bool) {
        self.rt.block_on(self.reporter.set_sharing(on));
    }

    /// the reports' rate carries the flags, only while sharing.
    pub fn set_listen_flags(&self, control: bool, following: bool, queued: bool) {
        self.rt.block_on(self.reporter.set_listen_flags(control, following, queued));
    }

    /// `getNowPlaying`, parsed, with live states where the server has `playbackReport`. Blocks, so
    /// call it off the UI thread. `None` when the server can't be reached.
    pub fn now_playing(&self) -> Option<Vec<navia_core::listen_along::NowPlaying>> {
        if self.db.now_playing_off() {
            return Some(Vec::new());
        }
        // Scripted runs can answer from a JSON file of `getNowPlaying` entries, reread on each check so
        // a test can move the other player. That tests following without real people.
        if let Some(path) = std::env::var_os("NAVIA_TEST_NOW_PLAYING").filter(|_| read_only_run()) {
            return Some(navia_core::listen_along::from_json(&std::fs::read(path).ok()?));
        }
        // the answer itself tells until the extensions are known
        let live = self.features.get().is_none_or(|f| f.playback_report);
        self.rt.block_on(navia_core::listen_along::look(&self.client, &self.reporter, live)).ok()
    }

    /// nobody can be seen sharing: the server's setting is off, it has no `playbackReport`, or it leaves our own
    /// session out of now playing or changes its rate.
    pub fn now_playing_hidden(&self) -> bool {
        self.db.now_playing_off() || self.client.listen_channel().hidden() || self.features.get().is_some_and(|f| !f.playback_report)
    }

    /// the server's rings for listen-along ([`navia_core::listen_channel`]).
    pub fn listen_channel(&self) -> std::sync::Arc<navia_core::listen_channel::ListenChannel> {
        self.client.listen_channel().clone()
    }

    /// Sets the Lanyard address and Spotify friends. Nothing contacts Lanyard without friends, and a
    /// scripted run only reads a local stand-in unless `NAVIA_TEST_EXTERNAL=1`.
    pub fn configure_friends(&self, address: &str, friends: Vec<navia_core::lanyard::Friend>) {
        use navia_core::lanyard::{PUBLIC_ADDRESS, is_loopback, parse_address};
        let address = parse_address(address).unwrap_or_else(|| PUBLIC_ADDRESS.to_string());
        let friends = if external_allowed() || is_loopback(&address) { friends } else { Vec::new() };
        self.friends.configure(&address, friends);
    }

    /// Every Spotify friend as Lanyard last reported, with songs matched in the library. Reads the
    /// database, so call it off the UI thread.
    pub fn spotify_friends(&self) -> Vec<navia_core::lanyard::FriendNow> {
        self.friends.friends_matched(&self.db)
    }

    pub fn username(&self) -> &str {
        self.client.credentials().username()
    }

    pub fn data_key(&self) -> &str {
        &self.account
    }

    /// retries with a growing delay.
    async fn wait_for_server(&self, events: &UnboundedSender<CoreEvent>) {
        let mut delay = Duration::from_secs(2);
        loop {
            if self.check(events).await {
                self.downloads.set_online(true);
                let _ = events.unbounded_send(CoreEvent::Connected(true));
                return;
            }
            self.downloads.set_online(false);
            let _ = events.unbounded_send(CoreEvent::Connected(false));
            self.retry_wait(delay).await;
            delay = (delay * 2).min(Duration::from_secs(60));
        }
    }

    /// one connection check. a retry asked for meanwhile starts it over. a refused login asks to
    /// sign in again, once until the next retry, so Cancel on the sign-in screen stays canceled.
    async fn check(&self, events: &UnboundedSender<CoreEvent>) -> bool {
        let result = loop {
            tokio::select! {
                result = self.client.check() => break result,
                () = self.retry.notified() => {}
            }
        };
        match result {
            Ok(_) => true,
            Err(e) => {
                eprintln!("navia: can't reach the server: {e}");
                if e.is_auth_failure() && !self.login_rejected.swap(true, Ordering::Relaxed) {
                    let _ = events.unbounded_send(CoreEvent::LoginRejected);
                }
                false
            }
        }
    }

    /// Sleeps for `delay`, or until the user asks to retry now.
    async fn retry_wait(&self, delay: Duration) {
        let _ = tokio::time::timeout(delay, self.retry.notified()).await;
    }

    async fn watch_connection(self: Arc<Self>, events: UnboundedSender<CoreEvent>) {
        let mut up = true;
        loop {
            self.retry_wait(if up { Duration::from_secs(30) } else { Duration::from_secs(10) }).await;
            let mut reachable = self.check(&events).await;
            if up && !reachable && !self.client.login_refused() {
                // one failed check can be a blip, or a dead connection the next check replaces
                self.retry_wait(Duration::from_secs(2)).await;
                reachable = self.check(&events).await;
            }
            if reachable != up {
                up = reachable;
                // Automatic downloads wait while the server is away. Coming back syncs and retries.
                self.downloads.set_online(up);
                let _ = events.unbounded_send(CoreEvent::Connected(up));
            }
        }
    }

    /// Asks the launch wait and the monitor to try the server now. a refused login gets one more
    /// check, and asks to sign in again if it's refused again.
    pub fn retry_connection(&self) {
        self.client.recheck_login();
        self.login_rejected.store(false, Ordering::Relaxed);
        self.retry.notify_one();
    }

    /// the offline switch. on, every server request fails at once as if it couldn't be reached,
    /// so the connection check reports offline without sending anything; off, it checks now.
    pub fn set_offline(&self, on: bool) {
        self.client.set_offline(on);
        if on {
            self.downloads.set_online(false);
        }
        self.retry_connection();
    }

    /// off the UI thread: a large library takes some ms.
    pub fn order(&self, sort: SortKey, query: &str, filters: &navia_core::song_filters::FilterState) -> Vec<u32> {
        let filter = (!query.trim().is_empty()).then_some(query);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        self.db.filtered_song_order(song_order_of(sort), filter, filters, now).unwrap_or_default()
    }

    /// Row ids of the songs in the song cache, which play offline like downloads.
    pub fn cached_song_rowids(&self) -> Vec<u32> {
        let ids = self.downloads.song_cache().map(|c| c.song_ids()).unwrap_or_default();
        self.db.song_rowids(&ids).unwrap_or_default()
    }

    /// Whether a song is in the song cache, with one indexed lookup.
    pub fn is_row_cached(&self, rowid: u32) -> bool {
        let Some(cache) = self.downloads.song_cache() else { return false };
        self.rows(&[rowid]).first().is_some_and(|(_, s)| cache.contains(&s.id))
    }

    pub fn rowid_for_song(&self, id: &str) -> Option<u32> {
        self.db.song_rowids(&[id.to_string()]).ok()?.into_iter().next()
    }

    /// Artist Radio (`navia_core::artist_radio`) for an artist id, as library rows in the radio's order, cached. slow
    /// the first time, so only call it from a background thread.
    pub fn artist_similar_rowids(&self, id: &str) -> Vec<u32> {
        // A scripted run allows one lookup on purpose with NAVIA_TEST_RADIO.
        if !external_allowed() && std::env::var_os("NAVIA_TEST_RADIO").is_none() {
            return Vec::new();
        }
        let deezer = navia_core::artist_radio::Deezer::shared();
        let radio = self.rt.block_on(navia_core::artist_radio::artist_radio(&self.client, &self.db, deezer, id, ""));
        let ids: Vec<String> = radio.songs.into_iter().map(|s| s.id).collect();
        let rows = self.rowids_in_order(&ids);
        self.remote.lock().unwrap().similar.insert(id.to_string(), rows.clone());
        rows
    }

    /// This account's Deezer recommendations choice. `None` until the listener chooses, which counts as off.
    pub fn deezer_recommendations(&self) -> Option<bool> {
        navia_core::deezer::setting(&self.db)
    }

    /// Saves the choice for this account. `None` forgets it, so the app asks again.
    pub fn set_deezer_recommendations(&self, on: Option<bool>) -> navia_core::Result<()> {
        {
            let mut remote = self.remote.lock().unwrap();
            remote.heat.clear();
            remote.upcoming.generation += 1;
        }
        navia_core::deezer::set_setting(&self.db, on)
    }

    /// an album's Deezer ranks by song row, from the library's song ids.
    fn heat_rows(db: &CoreDb, album_id: &str, ranks: &HashMap<String, u64>) -> HashMap<u32, u64> {
        db.album_rows(album_id).unwrap_or_default().into_iter().filter_map(|(rowid, s)| ranks.get(&s.id).map(|r| (rowid, *r))).collect()
    }

    pub fn autoplay_mode(&self) -> navia_core::engine::AutoplayMode {
        navia_core::engine::mode(&self.db)
    }

    /// Saves the Autoplay mode. Autoplay follows it at its next update.
    pub fn set_autoplay_mode(&self, mode: navia_core::engine::AutoplayMode) -> navia_core::Result<()> {
        navia_core::engine::set_mode(&self.db, mode)
    }

    /// A radio from one song, as the library rows to queue after it. Read-only. Slow the first time,
    /// so never call it on the UI thread.
    pub fn radio_rowids(&self, song_id: &str) -> Vec<u32> {
        let songs = self.rt.block_on(navia_core::autoplay::radio(&self.client, &self.db, song_id));
        let ids: Vec<String> = songs.into_iter().map(|s| s.id).collect();
        self.rowids_in_order(&ids)
    }

    pub fn smart_shuffle_rowids(&self, list: &[u32], exclude: &[u32], want: usize) -> Vec<u32> {
        let songs: Vec<navia_core::client::Song> = self.db.songs_by_rowid(list).unwrap_or_default().into_iter().map(|(_, s)| s).collect();
        let exclude = self.db.song_ids_by_rowid(exclude).unwrap_or_default();
        let picks = self.rt.block_on(navia_core::smart_shuffle::picks(&self.client, &self.db, &songs, &exclude, want));
        let ids: Vec<String> = picks.into_iter().map(|s| s.id).collect();
        self.rowids_in_order(&ids)
    }

    pub fn autoplay_taken(&self, rowids: &[u32]) -> Vec<(u32, navia_core::autoplay::Taken)> {
        self.db.songs_by_rowid(rowids).unwrap_or_default().iter().map(|(r, s)| (*r, navia_core::autoplay::Taken::of(s))).collect()
    }

    /// Autoplay's songs for `ask`. in `private` mode never through the connected account, since an ask names
    /// the queue's songs under it.
    pub fn autoplay_answers(&self, ask: &navia_core::autoplay::Ask, private: bool) -> navia_core::autoplay::Answers {
        let account = if private { None } else { self.spotify_autoplay() };
        self.rt.block_on(navia_core::autoplay::answer(&self.client, &self.db, navia_core::autoplay::Externals::shared(), account, ask))
    }

    /// starts the slow pass that keeps the library's artists' Apple records ready (`AppleArtSource::artist_pass`). it
    /// waits under power saving, heat and a metered connection.
    pub fn start_apple_art_pass(&self) {
        let metered = self.downloads.quality_control();
        let may_run = move || !crate::low_power::on() && !crate::thermal::hot() && !metered.is_metered();
        if let Some(pass) = self.apple_art.artist_pass(navia_core::apple_music::art::PASS_TIMING, may_run) {
            self.rt.spawn(pass);
        }
    }

    /// fetches what a starting list's anchors will need ahead, in the background.
    pub fn autoplay_prefetch(&self, seeds: Vec<String>, private: bool) {
        let (client, db, account) = (self.client.clone(), self.db.clone(), !private && self.spotify_autoplay().is_some());
        self.rt.spawn(async move { navia_core::autoplay::prefetch(&client, &db, navia_core::autoplay::Externals::shared(), account, &seeds).await });
    }

    /// Looks up the BPM of an Autoplay song about to be queued. Background only.
    pub fn autoplay_bpm(&self, rowid: u32) {
        let Some(id) = self.db.songs_by_rowid(&[rowid]).ok().and_then(|s| s.into_iter().next()).map(|(_, s)| s.id) else { return };
        self.rt.block_on(navia_core::autoplay::look_up_bpm(&self.db, &id));
    }

    /// The next Recommended batch for a playlist, as library rows. Asks the server for similar songs
    /// using the playlist's songs and its artists' stored similar artists. `rec` starts the visit's
    /// recommender when empty.
    pub fn recommended_batch(&self, playlist_id: &str, rec: &Mutex<Option<navia_core::recommend::Recommender>>) -> Vec<u32> {
        let songs = self.rt.block_on(navia_core::recommend::batch_for_playlist(&self.client, &self.db, playlist_id, rec));
        let ids: Vec<String> = songs.into_iter().map(|s| s.id).collect();
        self.rowids_in_order(&ids)
    }

    /// skips songs the library doesn't have.
    pub fn rowids_in_order(&self, ids: &[String]) -> Vec<u32> {
        ids.iter().filter_map(|id| self.db.song_rowids(std::slice::from_ref(id)).ok()?.into_iter().next()).collect()
    }

    fn catalog(&self) -> Arc<Catalog> {
        if let Some(c) = self.catalog.lock().unwrap().as_ref() {
            return c.clone();
        }
        self.rebuild_catalog()
    }

    /// Reads every album and artist. Slow on a big library, so never call it from the UI thread.
    fn rebuild_catalog(&self) -> Arc<Catalog> {
        if let Err(e) = self.db.home_refresh() {
            eprintln!("navia: couldn't score recent plays: {e}");
        }
        let built = Arc::new(self.build_catalog());
        // The seeds may have moved. Today's server answers are stored, so this is cheap.
        {
            let mut remote = self.remote.lock().unwrap();
            remote.forget_taste();
            remote.more_by.clear();
            remote.heat.clear();
            remote.footer.clear();
            remote.upcoming.generation += 1;
            // The library may have new albums; ask again on the next visit, showing the old answer meanwhile.
            let answered = std::mem::take(&mut remote.discography);
            remote.discography_stale.extend(answered);
        }
        *self.catalog.lock().unwrap() = Some(built.clone());
        built
    }

    fn build_catalog(&self) -> Catalog {
        let albums_raw = self.db.list_albums(AlbumSort::MostPlayed, 0, u32::MAX, None).unwrap_or_default();
        let mut artist_plays: HashMap<String, u32> = HashMap::new();
        let mut artist_albums: HashMap<String, Vec<u32>> = HashMap::new();
        let albums: Vec<Album> = albums_raw
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                let plays = a.play_count.unwrap_or(0).max(0) as u32;
                if let Some(id) = &a.artist_id {
                    *artist_plays.entry(id.clone()).or_default() += plays;
                    artist_albums.entry(id.clone()).or_default().push(i as u32);
                }
                Self::display_album(a, plays)
            })
            .collect();
        self.finish_catalog(albums, artist_plays, artist_albums)
    }

    fn display_album(a: navia_core::client::Album, plays: u32) -> Album {
                let release_day = navia_core::upcoming::release_day(&a);
                Album {
                    id: a.id.into(),
                    // Shown without the version Navidrome appends to the name.
                    name: navia_core::display::album_name(&a.name, a.version.as_deref()).into_owned().into(),
                    edition: navia_core::display::edition(a.version.as_deref()).map(Into::into),
                    edition_on_card: false,
                    artist: a.artist.unwrap_or_default().into(),
                    artist_id: a.artist_id.map(Into::into),
                    credits: if a.artists.len() > 1 { a.artists.into_iter().map(|c| (c.name.into(), c.id.into())).collect() } else { Vec::new() },
                    year: a.year.unwrap_or(0).max(0) as u32,
                    song_count: a.song_count.unwrap_or(0).max(0) as u32,
                    duration_s: a.duration.unwrap_or(0).max(0) as u32,
                    genre: a.genre.or_else(|| a.genres.first().map(|g| g.name.clone())).unwrap_or_default().into(),
                    added: a.created.as_deref().map_or(0, iso_seconds),
                    plays,
                    last_played: a.played.as_deref().map_or(0, iso_seconds),
                    starred: a.starred.is_some(),
                    explicit: navia_core::client::is_explicit(a.explicit_status.as_deref()),
                    disc_titles: a.disc_titles.iter().filter(|d| d.disc > 0 && !d.title.trim().is_empty()).map(|d| (d.disc as u32, SharedString::from(d.title.clone()))).collect(),
                    release_day,
                }
    }

    fn finish_catalog(&self, albums: Vec<Album>, artist_plays: HashMap<String, u32>, mut artist_albums: HashMap<String, Vec<u32>>) -> Catalog {
        // Cards name an album's edition when another by the same artist has the same name.
        let mut albums = albums;
        {
            let mut seen: HashMap<(String, String), u32> = HashMap::new();
            for a in &albums {
                *seen.entry((a.artist.to_lowercase(), a.name.to_lowercase())).or_default() += 1;
            }
            for a in albums.iter_mut() {
                a.edition_on_card = a.edition.is_some() && seen.get(&(a.artist.to_lowercase(), a.name.to_lowercase())).copied().unwrap_or(0) > 1;
            }
        }
        // newest first, as the trait promises.
        for list in artist_albums.values_mut() {
            list.sort_by_key(|i| std::cmp::Reverse(albums[*i as usize].year));
        }
        let mut artists: Vec<Artist> = self
            .db
            .list_artists(0, u32::MAX)
            .unwrap_or_default()
            .into_iter()
            .map(|a| {
                let plays = artist_plays.get(&a.id).copied().unwrap_or(0);
                let performer = a.is_performer();
                let image = a.cover_art.filter(|c| !c.is_empty()).or_else(|| Some(format!("ar-{}", a.id))).map(Into::into);
                Artist { id: a.id.into(), name: a.name.into(), image, plays, starred: a.starred.is_some(), performer }
            })
            .collect();
        artists.sort_by_key(|a| std::cmp::Reverse(a.plays));
        let artist_index: HashMap<String, u32> = artists.iter().enumerate().map(|(i, a)| (a.id.to_string(), i as u32)).collect();
        let album_index: HashMap<String, u32> = albums.iter().enumerate().map(|(i, a)| (a.id.to_string(), i as u32)).collect();
        let genre_page = self.db.genre_page().map_err(|e| eprintln!("navia: couldn't read genres: {e}")).unwrap_or_default();
        let genre_page = Arc::new(GenrePage::from_core(genre_page, |c| album_index.get(&c.id).copied()));
        Catalog { albums: Arc::new(albums), artists: Arc::new(artists), artist_albums, artist_index, album_index, genre_page }
    }

    pub fn external_search(&self, query: &str, limit: u32) -> Option<(Vec<Artist>, Vec<Album>, Vec<u32>)> {
        let key = format!("external:{limit}:{query}");
        {
            let mut state = self.remote.lock().unwrap();
            if state.external_query == key { return state.external_results.clone(); }
            state.external_query = key.clone();
            state.external_results = None;
        }
        let (client, db, remote, query) = (self.client.clone(), self.db.clone(), self.remote.clone(), query.to_owned());
        self.fetch_remote(key.clone(), move || async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            if remote.lock().unwrap().external_query != key { return; }
            let (artists, albums, songs) = client.external_search(&query, limit, None).await.unwrap_or_default();
            let artists = artists.into_iter().map(Self::display_external_artist).collect();
            let albums = albums.into_iter().map(|a| Self::display_album(a, 0)).collect();
            let rows = songs.iter().filter_map(|s| db.remember_external(s).ok()).collect();
            let mut state = remote.lock().unwrap();
            if state.external_query == key { state.external_results = Some((artists, albums, rows)); }
        });
        None
    }

    fn display_external_artist(a: navia_core::client::Artist) -> Artist {
        let image = a.cover_art.filter(|c| !c.trim().is_empty()).map_or_else(|| a.id.clone(), |c| format!("cover:{c}"));
        Artist { id: a.id.into(), name: a.name.into(), image: Some(image.into()), plays: 0, starred: a.starred.is_some(), performer: true }
    }

    pub fn remember_external_artist_credit(&self, id: &str, name: &str) {
        let mut remote = self.remote.lock().unwrap();
        remote.external_artists.entry(id.to_string()).or_default().artist.get_or_insert_with(|| {
            Self::display_external_artist(navia_core::client::Artist { id: id.to_string(), name: name.to_string(), ..Default::default() })
        });
    }

    pub fn external_artist(&self, id: &str) -> Option<Artist> {
        self.remote.lock().unwrap().external_artists.get(id)?.artist.clone()
    }

    pub fn fetch_external_artist(&self, id: &str) -> bool {
        if !external_allowed() || self.remote.lock().unwrap().external_artists.get(id).is_some_and(|a| a.fetched) {
            return false;
        }
        let (client, remote, id) = (self.client.clone(), self.remote.clone(), id.to_string());
        self.fetch_remote(format!("external-artist:{id}"), move || async move {
            let found = client.artist(&id).await.ok();
            let mut remote = remote.lock().unwrap();
            let entry = remote.external_artists.entry(id.clone()).or_default();
            if let Some(mut found) = found {
                found.id = id;
                if found.name.trim().is_empty() && let Some(artist) = &entry.artist {
                    found.name = artist.name.to_string();
                }
                if !found.name.trim().is_empty() {
                    entry.artist = Some(Self::display_external_artist(found));
                }
            }
            entry.fetched = true;
        });
        true
    }

    /// Fetches one server answer in the background and tells the shell when it lands, so nothing
    /// blocks a frame.
    fn fetch_remote<Fut: std::future::Future<Output = ()> + Send + 'static>(&self, key: String, fetch: impl FnOnce() -> Fut + Send + 'static) {
        if !self.remote.lock().unwrap().pending.insert(key.clone()) {
            return;
        }
        let (remote, events) = (self.remote.clone(), self.events.clone());
        self.rt.spawn(async move {
            fetch().await;
            remote.lock().unwrap().pending.remove(&key);
            if let Some(tx) = events.lock().unwrap().as_ref() {
                let _ = tx.unbounded_send(CoreEvent::RemoteReady);
            }
        });
    }

    /// Fetches the artist page's info from `getArtistInfo2`, once per artist and day. The biography
    /// lands first, then Similar Artists with Deezer's merged in while its switch is on. Runs that
    /// mustn't reach external lookups only read earlier answers.
    fn fetch_artist_page(&self, artist_id: &str) {
        let (client, db, remote, events, id) = (self.client.clone(), self.db.clone(), self.remote.clone(), self.events.clone(), artist_id.to_string());
        let ask = external_allowed();
        self.fetch_remote(format!("artist-page:{artist_id}"), move || async move {
            if ask {
                let info = similar_artists::artist_page_info(&client, &db, &id).await.unwrap_or_default();
                let found = ArtistInfo { biography: navia_core::library::text::html_to_text(&info.biography.unwrap_or_default()).into(), similar: info.similar_artist.into_iter().map(|a| a.name.into()).collect() };
                remote.lock().unwrap().info.insert(id.clone(), found);
                if let Some(tx) = events.lock().unwrap().as_ref() {
                    let _ = tx.unbounded_send(CoreEvent::RemoteReady);
                }
            }
            let found = similar_artists::similar_artists(&client, &db, navia_core::deezer::Deezer::shared(), &id, ask).await;
            remote.lock().unwrap().similar_artists.insert(id, found.into_iter().map(|(_, a)| a.id).collect());
        });
    }

    fn artist_name(&self, artist_id: &str) -> Option<String> {
        self.db.artist(artist_id).ok().flatten().map(|a| a.name)
    }

    /// Sends a star change to the server when writes are allowed. Otherwise the change stays in
    /// memory only. A refused write undoes the local change.
    pub fn send_star(&self, table: StarTable, id: String, rowid: Option<u32>, on: bool) {
        if !self.writes_allowed {
            return;
        }
        let (client, db, events) = (self.client.clone(), self.db.clone(), self.events.clone());
        self.rt.spawn(async move {
            let id = match (rowid, id.is_empty()) {
                (Some(rowid), true) => db.songs_by_rowid(&[rowid]).ok().and_then(|r| r.into_iter().next()).map(|(_, s)| s.id).unwrap_or_default(),
                _ => id,
            };
            if id.is_empty() {
                return;
            }
            let target = match table {
                StarTable::Song => StarTarget::Song(&id),
                StarTable::Album => StarTarget::Album(&id),
                StarTable::Artist => StarTarget::Artist(&id),
            };
            let sent = if on { client.star(target).await } else { client.unstar(target).await };
            match sent {
                Ok(()) => {
                    if let Err(e) = db.set_starred(table, &id, on) {
                        eprintln!("navia: couldn't store a star: {e}");
                    }
                    if table == StarTable::Song {
                        spotify_connect::favorite_changed();
                    }
                }
                Err(e) => {
                    eprintln!("navia: couldn't change a star: {e}");
                    if let Some(tx) = events.lock().unwrap().as_ref() {
                        let _ = tx.unbounded_send(CoreEvent::StarFailed { table, id, rowid, on });
                    }
                }
            }
        });
    }

    /// Today's "Because you've been playing X" as ids, once known. The first request each day runs
    /// in the background with a few `getArtistInfo2` calls at most, and Home fills in when it lands.
    /// Runs that mustn't reach external lookups only use what's stored.
    fn because(&self, day: i64) -> Option<(String, Vec<String>)> {
        let (shown, generation) = {
            let remote = self.remote.lock().unwrap();
            match remote.because.as_ref().map(|answer| remote.taste_answer(answer, day)) {
                Some(TasteAnswer::Current(found)) => return found.clone(),
                Some(TasteAnswer::Stale(found)) => (found.clone(), remote.taste_generation),
                _ => (None, remote.taste_generation),
            }
        };
        let (client, db, remote) = (self.client.clone(), self.db.clone(), self.remote.clone());
        let ask = external_allowed();
        self.fetch_remote(format!("because:{day}:{generation}"), move || async move {
            let state = if ask { taste::refresh_because(&client, &db, day).await } else { db.because(day) };
            let found = match state {
                Ok(Because::Ready { seed, artists }) => {
                    let id_of = |rows: &[u32]| db.artists_by_rowid(rows).unwrap_or_default().into_iter().map(|(_, a)| a.id).collect::<Vec<_>>();
                    id_of(&[seed]).into_iter().next().map(|seed| (seed, id_of(&artists)))
                }
                Ok(_) => None,
                Err(e) => {
                    eprintln!("navia: similar artists: {e}");
                    None
                }
            };
            remote.lock().unwrap().land_taste(generation, |r| r.because = Some(TasteMemo { day, generation, found }));
        });
        shown
    }

    /// Today's Artist Radio stations as ids, once known. Worked out in the background with at most
    /// one `getArtistInfo2` per candidate per day, plus Deezer while its switch is on. Home fills in
    /// when it lands. Runs that mustn't reach external lookups use what's stored.
    fn stations(&self, day: i64) -> Vec<(String, Vec<String>)> {
        let (shown, generation) = {
            let remote = self.remote.lock().unwrap();
            match remote.stations.as_ref().map(|answer| remote.taste_answer(answer, day)) {
                Some(TasteAnswer::Current(found)) => return found.clone(),
                Some(TasteAnswer::Stale(found)) => (found.clone(), remote.taste_generation),
                _ => (Vec::new(), remote.taste_generation),
            }
        };
        let (client, db, remote) = (self.client.clone(), self.db.clone(), self.remote.clone());
        let ask = external_allowed();
        self.fetch_remote(format!("stations:{day}:{generation}"), move || async move {
            let found = navia_core::stations::artist_stations(&client, &db, navia_core::deezer::Deezer::shared(), ask).await;
            let found = found.into_iter().map(|s| (s.seed.1.id, s.neighbors.into_iter().map(|(_, a)| a.id).collect())).collect();
            remote.lock().unwrap().land_taste(generation, |r| r.stations = Some(TasteMemo { day, generation, found }));
        });
        shown
    }

    /// Today's Essentials as artist ids (`navia_core::library::essentials`): the top artists' top
    /// songs, asked a few at once and kept for the day, so a relaunch shows them at once. runs that
    /// mustn't reach external lookups use what's stored.
    fn essentials(&self, day: i64) -> Vec<String> {
        let (shown, generation) = {
            let remote = self.remote.lock().unwrap();
            match remote.essentials.as_ref().map(|answer| remote.taste_answer(answer, day)) {
                Some(TasteAnswer::Current(found)) => return found.clone(),
                Some(TasteAnswer::Stale(found)) => (found.clone(), remote.taste_generation),
                _ => (Vec::new(), remote.taste_generation),
            }
        };
        let (client, db, remote, by_id) = (self.client.clone(), self.db.clone(), self.remote.clone(), self.top_by_id());
        let ask = external_allowed();
        self.fetch_remote(format!("essentials:{day}:{generation}"), move || async move {
            let found = if ask { navia_core::library::essentials::refresh_essentials(&client, &db, by_id, day).await } else { db.essentials(day) };
            let found = found.unwrap_or_default().into_iter().map(|e| e.artist_id).collect();
            remote.lock().unwrap().land_taste(generation, |r| r.essentials = Some(TasteMemo { day, generation, found }));
        });
        shown
    }

    pub fn fetch_playlist_songs(&self, id: &str) {
        let syncer = Syncer::new(self.client.clone(), self.db.clone(), SyncOptions::default());
        if let Err(e) = self.rt.block_on(syncer.refresh_playlist(id)) {
            eprintln!("navia: couldn't fetch a playlist: {e}");
        }
    }

    /// The song's original file as the server describes it, for the quality badge.
    pub fn audio_file(&self, rowid: u32) -> Option<navia_core::audio_quality::FileFacts> {
        let (_, song) = self.db.songs_by_rowid(&[rowid]).ok()?.into_iter().next()?;
        navia_core::audio_quality::FileFacts::from_song(&song)
    }

    pub fn rows(&self, rowids: &[u32]) -> Vec<(u32, Song)> {
        self.db.songs_by_rowid(rowids).unwrap_or_default().into_iter().map(|(r, s)| (r, to_song(s))).collect()
    }

    /// Each row's recency for Fewer Repeats. This session's plays in `heard`, else the server's
    /// last-played date, else 0.
    pub fn recency(&self, rowids: &[u32], heard: &std::collections::HashSet<String>) -> Vec<f32> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        self.db.recency_by_rowid(rowids, heard, now).unwrap_or_else(|_| vec![0.0; rowids.len()])
    }

    pub fn queue_ids(&self, rowids: &[u32]) -> Vec<(u32, String, Option<u64>)> {
        // The database returns each song once, but a queue can hold the same song twice.
        let found: HashMap<u32, (String, Option<u64>)> = self.db.songs_by_rowid(rowids).unwrap_or_default().into_iter().map(|(r, s)| (r, (s.id, s.duration.map(|d| d as u64 * 1000)))).collect();
        rowids.iter().filter_map(|r| found.get(r).map(|(id, d)| (*r, id.clone(), *d))).collect()
    }

    pub fn starred_rowids(&self) -> Vec<u32> {
        self.db.starred_song_rowids().unwrap_or_default()
    }

    /// the album's MusicBrainz id, for Discord art. skips the lookup when not needed.
    pub fn album_mbid(&self, album_id: &str) -> Option<String> {
        self.db.album(album_id).ok().flatten().and_then(|a| a.music_brainz_id)
    }

    /// The song's ISRC from the library, for Discord art. Libraries synced before ISRCs were stored
    /// lack it, and the art thread asks the server instead.
    pub fn song_isrc(&self, song_id: &str) -> Option<String> {
        self.db.song(song_id).ok().flatten().and_then(|s| s.isrc.into_iter().next())
    }

    /// a station's picture as a file for the OS media controls, and its homepage icon's public address for Discord.
    /// looks the picture up first when it isn't cached.
    pub fn station_picture(&self, station: &RadioStation) -> (Option<String>, Option<String>) {
        let found = self.rt.block_on(self.artwork.station(station.cover_art.as_deref(), station.home_page_url.as_deref())).ok();
        (found.map(|f| format!("file://{}", f.path.display())), self.station_icon_link(station))
    }

    /// the public address of the station's homepage icon, looked up now when it isn't cached.
    fn station_icon_link(&self, station: &RadioStation) -> Option<String> {
        let home = station.home_page_url.as_deref()?;
        self.artwork.station_icon_url(home).or_else(|| self.rt.block_on(self.artwork.station_icon(home)).ok().and_then(|_| self.artwork.station_icon_url(home)))
    }

    /// Cover art for the OS media controls, as a file on disk.
    pub fn cover_file(&self, album_id: &str) -> Option<String> {
        let found = self.cover(album_id, Some(512))?;
        Some(format!("file://{}", found.path.display()))
    }

    /// the cover from the core's cache or the server, noting placeholders and logging a failure once.
    fn cover(&self, id: &str, size: Option<u32>) -> Option<navia_core::artwork::CoverArt> {
        let cover = self.cover_id(id);
        match self.rt.block_on(self.artwork.cover(&cover, size)) {
            Ok(found) => {
                let mut placeholders = self.placeholder_covers.lock().unwrap();
                if found.placeholder {
                    placeholders.insert(id.to_string());
                } else {
                    placeholders.remove(id);
                }
                Some(found)
            }
            Err(e) => {
                if self.failed_covers.lock().unwrap().insert(cover.clone()) {
                    eprintln!("navia: cover {cover} failed: {e}");
                }
                None
            }
        }
    }

    fn cover_id(&self, id: &str) -> String {
        let direct = id.strip_prefix("cover:");
        if let Some(cover) = navia_core::external::cover_id(direct.unwrap_or(id)).or(direct) {
            return cover.to_string();
        }
        if id.starts_with("ar-") || id.starts_with("pl-") {
            return id.to_string();
        }
        self.db.album(id).ok().flatten().and_then(|a| a.cover_art).filter(|c| !c.is_empty()).unwrap_or_else(|| format!("al-{id}"))
    }

    fn cover_bytes(&self, id: &str, size: Option<u32>) -> Option<Vec<u8>> {
        // no key (a station without a picture) would get the server's placeholder.
        if id.is_empty() {
            return None;
        }
        if let Some(image) = id.strip_prefix(UPCOMING_COVER) {
            return self.rt.block_on(navia_core::upcoming::cover(&self.db, navia_core::deezer::Deezer::shared(), image, size.unwrap_or(UPCOMING_COVER_MAX)));
        }
        let found = match id.strip_prefix(STATION_ART) {
            Some(station) => {
                let (cover, home) = self.stations.lock().unwrap().iter().find(|s| s.id.as_ref() == station).map(|s| (s.cover_art.clone(), s.home_page_url.clone()))?;
                self.rt.block_on(self.artwork.station(cover.as_deref(), home.as_deref())).ok()?
            }
            None => self.cover(id, size)?,
        };
        match std::fs::read(&found.path) {
            Ok(bytes) => Some(bytes),
            Err(e) => {
                if self.failed_covers.lock().unwrap().insert(found.path.display().to_string()) {
                    eprintln!("navia: cover file {} unreadable: {e}", found.path.display());
                }
                None
            }
        }
    }
}

fn create_message(e: &navia_core::Error) -> String {
    match e {
        navia_core::Error::WritesDisabled { .. } => tr("Test and read-only runs can't create playlists.").to_string(),
        e => trf("Couldn't create the playlist: {error}", &[("error", &e.to_string())]),
    }
}

/// The `NAVIA_TEST_PLAYLIST` value that lets a test create one smart playlist of its own.
const NEW_SMART_TEST: &str = "new-smart";

/// A share link call's failure, in the user's language.
fn share_message(e: &navia_core::Error) -> String {
    match e {
        navia_core::Error::WritesDisabled { .. } => tr("Test and read-only runs can't change share links.").to_string(),
        navia_core::Error::HttpStatus { status: 501, .. } => tr("Sharing is turned off on this server").to_string(),
        e => trf("Couldn't reach the server: {reason}", &[("reason", &e.to_string())]),
    }
}

fn named_test_playlist(id: &str) -> bool {
    std::env::var("NAVIA_TEST_PLAYLIST").is_ok_and(|named| !named.is_empty() && named == id)
}

/// The core's reasons in the user's language. Rules problems name fields, so they're kept as is.
fn smart_message(e: &SmartSaveError) -> String {
    let text = match e {
        SmartSaveError::WritesDisabled => tr("Test and read-only runs can't change playlists."),
        SmartSaveError::NotSmart => tr("This isn't a smart playlist."),
        SmartSaveError::NotAllowed => tr("Only its owner can change this playlist"),
        SmartSaveError::NotFound => tr("This playlist no longer exists on the server."),
        SmartSaveError::Unsupported => tr("This server can't save smart playlists."),
        SmartSaveError::Busy => tr("The server is limiting sign-ins right now. Try again in a little while."),
        SmartSaveError::Invalid(said) => return crate::i18n::tr_dyn(said).to_string(),
        SmartSaveError::Connection(_) | SmartSaveError::Server(_) => return trf("Couldn't save the playlist. {problem}", &[("problem", &e.to_string())]),
    };
    text.to_string()
}

fn image_message(problem: &PlaylistImageError, removed: bool) -> String {
    match problem {
        PlaylistImageError::File(_) | PlaylistImageError::TooLarge | PlaylistImageError::NotAnImage => problem.to_string(),
        _ if removed => trf("Couldn't remove the image. {problem}", &[("problem", &problem.to_string())]),
        _ => trf("Couldn't upload the image. {problem}", &[("problem", &problem.to_string())]),
    }
}

/// a stale item makes Navidrome refresh its stored info (a write), so scripted runs skip external lookups
/// unless `NAVIA_TEST_EXTERNAL=1`.
/// never stored (Deezer's terms).
pub const UPCOMING_COVER: &str = "dz:";
/// the start of a station's picture key (`RadioStation::art`).
pub const STATION_ART: &str = "st-";
/// the start of a playing station's track id.
pub const STATION_ITEM: &str = "station:";
/// the size asked for an upcoming album's cover when no size is given, as the page's tint does.
const UPCOMING_COVER_MAX: u32 = 500;

fn upcoming(album: navia_core::upcoming::UpcomingAlbum) -> Upcoming {
    Upcoming {
        id: album.id,
        release_moment: navia_core::upcoming::release_moment(&album.release_date).unwrap_or_default(),
        title: album.title.into(),
        artist: album.artist.into(),
        artist_id: album.artist_id.into(),
        cover: format!("{UPCOMING_COVER}{}", album.cover).into(),
        release_date: album.release_date.into(),
        total: album.total,
        explicit: album.explicit,
    }
}

/// an empty Apple art answer (offline, nothing yet) is asked again after this long.
const APPLE_ART_REASK: Duration = Duration::from_secs(60);
/// Apple art answers kept at most, since a resized window asks at new sizes.
const APPLE_ART_ANSWERS: usize = 256;

fn external_allowed() -> bool {
    let driven = crate::core_library::driven_run();
    !driven || std::env::var_os("NAVIA_TEST_EXTERNAL").is_some_and(|v| v == "1")
}

/// Albums as catalog indexes.
fn for_you_page(db: &CoreDb, catalog: &Catalog, page: navia_core::library::for_you::ForYou) -> ForYouPage {
    let albums = |rows: &[u32]| -> Vec<u32> { db.albums_by_rowid(rows).unwrap_or_default().into_iter().filter_map(|(_, a)| catalog.album_index.get(&a.id).copied()).collect() };
    let mixes = page
        .mixes
        .into_iter()
        .map(|m| {
            let songs = db.songs_by_rowid(&m.songs).unwrap_or_default();
            MixInfo {
                id: m.id.into(),
                genre: m.kind == navia_core::library::for_you::MixKind::Genre,
                name: m.name.into(),
                duration_s: songs.iter().map(|(_, s)| s.duration.unwrap_or(0).max(0) as u32).sum(),
                songs: m.songs,
                artists: m.artists.into_iter().map(SharedString::from).collect(),
                covers: m.covers.into_iter().map(SharedString::from).collect(),
                seed: m.seed.and_then(|id| catalog.artist_index.get(&id).copied()),
            }
        })
        .collect();
    ForYouPage {
        mixes,
        new_to_you: albums(&page.new_to_you),
        unplayed: albums(&page.unplayed),
        forgotten: page.forgotten,
        on_this_day: albums(&page.on_this_day),
        not_played_recently: albums(&page.not_played_recently),
        top: your_top(db, catalog),
        loading: page.building || (page.needs_refresh && external_allowed()),
    }
}

fn artist_offer(db: &CoreDb, catalog: &Catalog) -> Option<Arc<Vec<u32>>> {
    if !db.artist_picks_offered().unwrap_or(false) {
        return None;
    }
    let popularity = navia_core::deezer::gate(db).is_open();
    let rows = db.artist_offer_page(popularity, 0, crate::theme::size::PICK_OFFER_MAX).unwrap_or_default();
    let offer: Vec<u32> = rows.into_iter().filter_map(|(_, a)| catalog.artist_index.get(&a.id).copied()).collect();
    (!offer.is_empty()).then(|| Arc::new(offer))
}

fn your_top(db: &CoreDb, catalog: &Catalog) -> Vec<TopRows> {
    let albums = |rows: &[u32]| -> Vec<u32> { db.albums_by_rowid(rows).unwrap_or_default().into_iter().filter_map(|(_, a)| catalog.album_index.get(&a.id).copied()).collect() };
    let artists = |rows: &[u32]| -> Vec<u32> { db.artists_by_rowid(rows).unwrap_or_default().into_iter().filter_map(|(_, a)| catalog.artist_index.get(&a.id).copied()).collect() };
    db.your_top()
        .unwrap_or_default()
        .into_iter()
        .map(|(range, list)| TopRows { range, albums: albums(&list.albums), artists: artists(&list.artists), songs: list.songs })
        .collect()
}

fn roundup_page(db: &CoreDb) -> Option<Arc<RoundupPage>> {
    let offer = db.roundup_offer().ok().flatten()?;
    roundup_page_for(db, offer.year, offer.banner)
}

fn roundup_page_for(db: &CoreDb, year: i32, banner: bool) -> Option<Arc<RoundupPage>> {
    let r = db.roundup(year).ok().flatten()?;
    let song = |rowid: u32, plays: u32| {
        let (_, s) = db.songs_by_rowid(&[rowid]).ok()?.into_iter().next()?;
        let s = to_song(s);
        Some(RoundupItem { id: s.id, title: s.title, sub: s.artist, art: (!s.album_id.is_empty()).then_some(s.album_id), plays, minutes: 0, duration: s.duration_s })
    };
    let artist = |rank: &navia_core::library::roundup::Ranked| {
        let (_, a) = db.artists_by_rowid(&[rank.rowid]).ok()?.into_iter().next()?;
        let art = a.cover_art.clone().filter(|c| !c.is_empty()).unwrap_or_else(|| format!("ar-{}", a.id));
        Some(RoundupItem { id: SharedString::default(), title: a.name.into(), sub: SharedString::default(), art: Some(art.into()), plays: rank.plays, minutes: rank.minutes, duration: 0 })
    };
    let album = |rank: &navia_core::library::roundup::Ranked| {
        let (_, a) = db.albums_by_rowid(&[rank.rowid]).ok()?.into_iter().next()?;
        let name = navia_core::display::album_name(&a.name, a.version.as_deref()).into_owned();
        Some(RoundupItem { id: SharedString::default(), title: name.into(), sub: a.display_artist.or(a.artist).unwrap_or_default().into(), art: Some(a.id.into()), plays: rank.plays, minutes: rank.minutes, duration: 0 })
    };
    let month_artist = |rowid: u32| artist(&navia_core::library::roundup::Ranked { rowid, plays: 0, minutes: 0 });
    Some(Arc::new(RoundupPage {
        year: r.year,
        banner,
        complete: r.complete,
        plays: r.plays,
        minutes: r.minutes,
        songs: r.songs,
        artists: r.artists,
        cards: r.cards(),
        top_songs: r.top_songs.iter().filter_map(|s| song(s.rowid, s.plays)).collect(),
        top_artists: r.top_artists.iter().filter_map(artist).collect(),
        top_albums: r.top_albums.iter().filter_map(album).collect(),
        months: r.months.iter().filter_map(|m| Some((m.month, month_artist(m.artist)?))).collect(),
        biggest_day: r.biggest_day.as_ref().and_then(|d| Some((d.day, d.plays, d.minutes, song(d.song, d.song_plays)?))),
        first: song(r.first.song, 0).map(|s| (s, r.first.at)),
        last: song(r.last.song, 0).map(|s| (s, r.last.at)),
        genres: r.genres.iter().map(|g| (SharedString::from(g.name.clone()), g.share)).collect(),
        new_artists: r.new_artists,
        top_new_artists: r.top_new_artists.iter().filter_map(artist).collect(),
        streak: (r.streak.days, r.streak.from, r.streak.to, r.streak.plays),
        active_days: r.active_days,
        laps: r.laps,
        top_artist_song: r.top_artist_song.and_then(|row| song(row, 0)),
        top_album_song: r.top_album_song.and_then(|row| song(row, 0)),
        top_genre_song: r.top_genre_song.and_then(|row| song(row, 0)),
        top_new_artist_song: r.top_new_artist_song.and_then(|row| song(row, 0)),
    }))
}

/// built once per sync.
struct Catalog {
    albums: Arc<Vec<Album>>,
    artists: Arc<Vec<Artist>>,
    artist_albums: HashMap<String, Vec<u32>>,
    artist_index: HashMap<String, u32>,
    album_index: HashMap<String, u32>,
    /// built here so it never runs on the UI thread.
    genre_page: Arc<GenrePage>,
}

#[derive(Default)]
struct Remote {
    external_query: String,
    external_results: Option<(Vec<Artist>, Vec<Album>, Vec<u32>)>,
    external_artists: HashMap<String, ExternalArtist>,
    external_tracks: HashMap<String, Vec<AlbumTrack>>,
    pending: HashSet<String>,
    top: HashMap<String, Vec<u32>>,
    similar: HashMap<String, Vec<u32>>,
    info: HashMap<String, ArtistInfo>,
    similar_artists: HashMap<String, Vec<String>>,
    /// "More by" per album id, from the library. Cleared with the catalog.
    more_by: HashMap<String, Option<navia_core::library::discography::MoreBy>>,
    /// album id to Deezer rank by song row (`navia_core::album_heat`); cleared with the catalog and the Deezer switch.
    heat: HashMap<String, HashMap<u32, u64>>,
    /// copyright lines or record labels by album id and whether it was offline, cleared with the catalog.
    footer: HashMap<(String, bool), Vec<SharedString>>,
    upcoming: UpcomingAnswers,
    rules: HashMap<String, String>,
    /// Artists' albums by release type, as album ids. `discography_stale` holds the answers from
    /// before the last catalog rebuild, shown until new ones land.
    discography: HashMap<String, discography::Discography>,
    discography_stale: HashMap<String, discography::Discography>,
    descriptions: HashMap<String, SharedString>,
    /// Today's "Because you've been playing" as seed id and similar artist ids.
    because: Option<TasteMemo<Option<(String, Vec<String>)>>>,
    /// Today's Artist Radio stations as (seed id, neighbor ids) pairs.
    stations: Option<TasteMemo<Vec<(String, Vec<String>)>>>,
    /// Bumped by every catalog rebuild, so answers worked out before it are stale.
    taste_generation: u64,
    /// For You as (local day, the catalog it was mapped with, `for_you_rev`, the page).
    for_you: Option<(i64, usize, u64, Arc<ForYouPage>)>,
    roundup: Option<(i64, usize, Option<Arc<RoundupPage>>)>,
    picks: Option<(i64, usize, u64, Option<Arc<Vec<u32>>>)>,
    picks_rev: u64,
    /// moves each time something new for For You is stored (a mix landed).
    for_you_rev: u64,
    /// Today's Essentials as artist ids (`navia_core::library::essentials`).
    essentials: Option<TasteMemo<Vec<String>>>,
    /// Apple art answers by what was asked, with when they landed.
    /// answered at, the answer, last used.
    apple_art: HashMap<ArtAsk, (Instant, Option<AppleArt>, Instant)>,
    /// the newest ask for art that shows at another size.
    apple_art_resized: Option<ArtAsk>,
    /// motion videos' files and downloads by variant playlist, `None` when one couldn't start.
    motion_files: HashMap<String, Option<MotionFile>>,
    /// artists' own pictures from Apple by artist and side, `None` when there was none.
    portraits: HashMap<(String, u32), Option<Portrait>>,
    /// artists' logos for pages without a banner, by artist and size.
    logos: HashMap<(String, u32), Option<navia_core::apple_music::art::ArtImage>>,
}

#[derive(Default)]
struct ExternalArtist {
    artist: Option<Artist>,
    fetched: bool,
}

/// an answer from an older generation (a rebuild, the Deezer switch) shows while it's asked again.
#[derive(Default)]
struct UpcomingAnswers {
    generation: u64,
    artists: HashMap<String, (u64, Vec<Upcoming>)>,
    home: Option<(u64, Vec<Upcoming>)>,
    pages: HashMap<u64, (u64, UpcomingView)>,
}

/// A Home row worked out in the background from the play history, with the day and catalog
/// generation it was worked out for.
struct TasteMemo<T> {
    day: i64,
    generation: u64,
    found: T,
}

enum TasteAnswer<'a, T> {
    /// From today and the current library.
    Current(&'a T),
    /// From today but an older library. Shown while it's worked out again.
    Stale(&'a T),
}

impl Remote {
    /// The library changed, so Home's taste rows are worked out again and late answers are dropped.
    fn forget_taste(&mut self) {
        self.taste_generation += 1;
    }

    fn taste_answer<'a, T>(&self, memo: &'a TasteMemo<T>, day: i64) -> TasteAnswer<'a, T> {
        if memo.day == day && memo.generation == self.taste_generation { TasteAnswer::Current(&memo.found) } else { TasteAnswer::Stale(&memo.found) }
    }

    /// Stores an answer unless the library changed since it was started.
    fn land_taste(&mut self, generation: u64, store: impl FnOnce(&mut Self)) {
        if generation == self.taste_generation {
            store(self);
        }
    }
}

/// a server timestamp as Unix seconds, its offset applied. 0 when missing or unreadable.
fn iso_seconds(text: &str) -> i64 {
    navia_core::dates::parse_iso8601_ms(text).map_or(0, |ms| (ms / 1000) as i64)
}

/// A song from the server's data, for one that may not be in the library, like a followed song.
pub fn song_from_core(s: CoreSong) -> Song {
    to_song(s)
}

fn to_song(mut s: CoreSong) -> Song {
    if let Some(credit) = navia_core::external::song_artist_credit(&s) {
        s.artists = vec![credit];
    }
    s.artists.retain(|a| !a.name.trim().is_empty());
    let artist = s.artist_line().unwrap_or_default();
    let (artists, artist_art): (Vec<SharedString>, Vec<SharedString>) = if s.artists.is_empty() {
        (vec![SharedString::from(artist.clone())], vec![])
    } else {
        s.artists.iter().map(|a| (SharedString::from(a.name.clone()), SharedString::from(format!("ar-{}", a.id)))).unzip()
    };
    let artist_ids = s.artists.iter().map(|a| SharedString::from(a.id.clone())).collect();
    let genre = s.genre.clone().or_else(|| s.genres.first().map(|g| g.name.clone())).unwrap_or_default();
    let starred = s.starred.is_some();
    let explicit = navia_core::client::is_explicit(s.explicit_status.as_deref());
    let added = s.created.as_deref().map_or(0, iso_seconds);
    Song {
        id: s.id.into(),
        title: s.title.into(),
        artist: artist.into(),
        album: s.album.as_deref().map(|a| navia_core::display::song_album_name(s.album_id.as_deref(), a)).unwrap_or_default().into(),
        album_id: s.album_id.unwrap_or_default().into(),
        genre: genre.into(),
        year: s.year.unwrap_or(0).max(0) as u32,
        duration_s: s.duration.unwrap_or(0).max(0) as u32,
        plays: s.play_count.unwrap_or(0).max(0) as u32,
        starred,
        downloaded: false,
        // Known only once its lyrics have been fetched. See `Shell::on_lyrics_loaded`.
        has_lyrics: false,
        artists,
        artist_ids,
        artist_art,
        explicit,
        added,
        disc: s.disc_number.unwrap_or(0).max(0) as u32,
    }
}

impl Library for CoreLibrary {
    fn songs(&self) -> Arc<Vec<Song>> {
        Arc::new(Vec::new())
    }

    fn now_playing(&self) -> Option<usize> {
        None
    }

    fn account_key(&self) -> String {
        self.account.clone()
    }

    fn account(&self) -> Option<Account> {
        Some(Account { username: self.client.credentials().username().to_string().into(), admin: *self.admin.lock().unwrap() })
    }

    fn playlists(&self) -> Vec<PlaylistSummary> {
        let me = self.client.credentials().username();
        self.db
            .playlists()
            .unwrap_or_default()
            .into_iter()
            .map(|p| PlaylistSummary {
                smart: p.is_smart(me),
                mine: p.is_mine(me),
                id: p.id.into(),
                name: p.name.into(),
                public: p.public.unwrap_or(false),
                owner: p.owner.unwrap_or_default().into(),
                readonly: p.readonly.unwrap_or(false),
                cover: p.cover_art.unwrap_or_default().into(),
            })
            .collect()
    }

    fn album_artwork(&self, album_id: &str) -> Option<Vec<u8>> {
        self.cover_bytes(album_id, None)
    }

    fn album_thumbnail(&self, id: &str, px: u32) -> Option<Vec<u8>> {
        self.cover_bytes(id, Some(px))
    }

    fn artwork_is_placeholder(&self, id: &str) -> bool {
        self.placeholder_covers.lock().unwrap().contains(id)
    }

    fn photo_field(&self, id: &str) -> Option<navia_core::artwork::PhotoField> {
        self.rt.block_on(self.artwork.photo_field(&self.cover_id(id))).ok().flatten()
    }

    fn release_hidden(&self) {
        self.db.release_hidden();
    }

    fn warm_search(&self) {
        self.db.warm_search();
    }

    fn animated_cover(&self, key: &str, px: u32) -> Option<navia_core::artwork::AnimatedArt> {
        // other `prefix:` keys are art Navia draws itself (Liked Songs, mixes, genre fans, avatars).
        let cover = match key.strip_prefix("pl:") {
            Some(id) => self.db.playlist_header(id).ok().flatten()?.cover_art.filter(|c| !c.is_empty())?,
            None if key.contains(':') || key.starts_with(STATION_ART) => return None,
            None => self.cover_id(key),
        };
        self.rt.block_on(self.artwork.animated_artwork(&cover, px)).ok().flatten()
    }

    fn playlist_cover(&self, id: &str, px: u32) -> PlaylistCover {
        let Some(playlist) = self.db.playlist_header(id).ok().flatten() else { return PlaylistCover::Empty };
        let key = format!("pl:{id}");
        // never `getPlaylist`, which re-evaluates a smart playlist and moves its `changed` stamp.
        let found = playlist.cover_art.as_deref().filter(|c| !c.is_empty()).and_then(|cover| self.cover(cover, Some(px)));
        let stand_in = found.as_ref().is_some_and(|f| f.placeholder);
        if let Some(found) = found.filter(|f| !f.placeholder)
            && let Ok(bytes) = std::fs::read(&found.path)
        {
            self.placeholder_covers.lock().unwrap().remove(&key);
            return PlaylistCover::Server(bytes);
        }
        if stand_in {
            self.placeholder_covers.lock().unwrap().insert(key);
        }
        let albums: Vec<SharedString> = self.db.playlist_albums(id, 4).unwrap_or_default().into_iter().map(SharedString::from).collect();
        if albums.is_empty() { PlaylistCover::Empty } else { PlaylistCover::Albums(albums) }
    }

    fn albums(&self) -> Arc<Vec<Album>> {
        self.catalog().albums.clone()
    }

    fn artists(&self) -> Arc<Vec<Artist>> {
        self.catalog().artists.clone()
    }

    fn genres(&self) -> Arc<Vec<Genre>> {
        self.genres.lock().unwrap().clone()
    }

    fn radio_stations(&self) -> Arc<Vec<RadioStation>> {
        self.stations.lock().unwrap().clone()
    }

    fn can_share(&self) -> bool {
        self.can_share.load(Ordering::Relaxed)
    }

    fn playlist_details(&self) -> Arc<Vec<PlaylistDetails>> {
        let me = self.client.credentials().username().to_string();
        let admin = *self.admin.lock().unwrap();
        let rules = self.remote.lock().unwrap().rules.clone();
        Arc::new(
            self.db
                .playlists()
                .unwrap_or_default()
                .into_iter()
                .map(|p| {
                    let id = p.id.clone();
                    let (mine, owned, smart) = (p.is_mine(&me), p.is_owned(&me, admin), p.is_smart(&me));
                    PlaylistDetails {
                        id: p.id.into(),
                        name: p.name.into(),
                        song_count: p.song_count.unwrap_or(0).max(0) as u32,
                        duration_s: p.duration.unwrap_or(0).max(0) as u32,
                        description: p.comment.unwrap_or_default().into(),
                        smart,
                        public: p.public.unwrap_or(false),
                        owned,
                        mine,
                        owner: p.owner.unwrap_or_default().into(),
                        rules: rules.get(&id).cloned(),
                        // Like `order_editable` in the core, a server that doesn't say counts as read-only.
                        readonly: p.valid_until.is_some() || p.readonly != Some(false),
                    }
                })
                .collect(),
        )
    }

    fn album_tracks(&self, album_id: &str) -> Vec<AlbumTrack> {
        if navia_core::external::provider(album_id).is_some() {
            if let Some(tracks) = self.remote.lock().unwrap().external_tracks.get(album_id) { return tracks.clone(); }
            let (client, db, remote, id) = (self.client.clone(), self.db.clone(), self.remote.clone(), album_id.to_owned());
            self.fetch_remote(format!("external-album:{id}"), move || async move {
                let tracks = client.album(&id).await.map(|album| album.song.iter().filter_map(|s| Some(AlbumTrack {
                    song: db.remember_external(s).ok()?,
                    number: s.track.map(|n| n.max(0) as u32),
                    disc: s.disc_number.unwrap_or(1).max(0) as u32,
                    hi_res: s.bit_depth.unwrap_or(0) > 16 || s.sampling_rate.unwrap_or(0) > 48_000,
                })).collect()).unwrap_or_default();
                remote.lock().unwrap().external_tracks.insert(id, tracks);
            });
            return Vec::new();
        }
        self.db
            .album_rows(album_id)
            .unwrap_or_default()
            .into_iter()
            .map(|(rowid, s)| AlbumTrack {
                song: rowid,
                number: s.track.map(|n| n.max(0) as u32),
                disc: s.disc_number.unwrap_or(1).max(0) as u32,
                hi_res: s.bit_depth.unwrap_or(0) > 16 || s.sampling_rate.unwrap_or(0) > 48_000,
            })
            .collect()
    }

    fn artist_albums(&self, artist_id: &str) -> Vec<u32> {
        self.catalog().artist_albums.get(artist_id).cloned().unwrap_or_default()
    }

    fn genre_page(&self) -> Arc<GenrePage> {
        self.catalog().genre_page.clone()
    }

    fn set_home_on_screen(&self, on: bool) {
        self.db.set_home_on_screen(on);
        let (db, remote, events) = (self.db.clone(), self.remote.clone(), self.events.clone());
        self.rt.spawn_blocking(move || {
            if db.home_settle().unwrap_or(false) {
                remote.lock().unwrap().forget_taste();
                if let Some(tx) = events.lock().unwrap().as_ref() {
                    let _ = tx.unbounded_send(CoreEvent::RemoteReady);
                }
            }
        });
    }

    fn recommendations_changed(&self) {
        {
            let mut remote = self.remote.lock().unwrap();
            remote.forget_taste();
            remote.for_you_rev += 1;
        }
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.unbounded_send(CoreEvent::RemoteReady);
        }
    }

    fn home_taste(&self) -> HomeTaste {
        let catalog = self.catalog();
        let Ok(t) = self.db.home_taste() else { return HomeTaste::default() };
        let artist = |id: &str| catalog.artist_index.get(id).copied();
        let day = taste::local_day(taste::now_unix());
        let rotation = self.db.artists_by_rowid(&t.back_in_rotation).unwrap_or_default().into_iter().filter_map(|(_, a)| artist(&a.id)).collect();
        let because = self.because(day).and_then(|(seed, ids)| {
            let list: Vec<u32> = ids.iter().filter_map(|id| artist(id)).collect();
            artist(&seed).map(|s| (s, list))
        });
        HomeTaste {
            artists: t.artists.iter().filter_map(|a| artist(&a.id)).collect(),
            albums: t.albums.iter().filter_map(|a| catalog.album_index.get(&a.id).copied()).collect(),
            world_of: t.world_of(self.db.home_turn().unwrap_or_default()).and_then(|a| artist(&a.id)),
            on_repeat: t.on_repeat.clone(),
            back_in_rotation: rotation,
            because,
            stations: self
                .stations(day)
                .iter()
                .filter_map(|(seed, list)| Some((artist(seed)?, list.iter().filter_map(|id| artist(id)).collect())))
                .collect(),
            essentials: self.essentials(day).iter().filter_map(|id| artist(id)).collect(),
            inspired: self.db.mixes_inspired().unwrap_or_default(),
        }
    }

    fn artist_songs(&self, artist_id: &str) -> Vec<u32> {
        self.db.artist_album_rowids(artist_id).unwrap_or_default()
    }

    /// For You from the core, worked out in the background. The first visit each day asks the server
    /// for the day's mixes and similar artists, read-only, and the page fills in when it lands. Until
    /// then the last page shows, or nothing.
    fn for_you(&self) -> Arc<ForYouPage> {
        let catalog = self.catalog();
        let day = taste::local_day(taste::now_unix());
        let stamp = Arc::as_ptr(&catalog) as usize;
        let (last, rev) = {
            let remote = self.remote.lock().unwrap();
            (remote.for_you.clone(), remote.for_you_rev)
        };
        if let Some((d, s, r, page)) = &last
            && *d == day
            && *s == stamp
            && *r == rev
        {
            return page.clone();
        }
        let (db, remote) = (self.db.clone(), self.remote.clone());
        self.fetch_remote(format!("for_you:{day}:{stamp}:{rev}"), move || async move {
            let page = match db.for_you(day) {
                Ok(page) => for_you_page(&db, &catalog, page),
                Err(e) => {
                    eprintln!("navia: For You: {e}");
                    ForYouPage::default()
                }
            };
            remote.lock().unwrap().for_you = Some((day, stamp, rev, Arc::new(page)));
        });
        last.map(|(_, _, _, page)| page).unwrap_or_else(|| Arc::new(ForYouPage { loading: true, ..Default::default() }))
    }

    fn roundup_years(&self) -> Vec<i32> {
        self.db.roundup_years().unwrap_or_default()
    }

    fn roundup_year(&self, year: i32) -> Option<Arc<RoundupPage>> {
        roundup_page_for(&self.db, year, false)
    }

    fn roundup(&self) -> Option<Arc<RoundupPage>> {
        let catalog = self.catalog();
        let day = taste::local_day(taste::now_unix());
        let stamp = Arc::as_ptr(&catalog) as usize;
        let last = self.remote.lock().unwrap().roundup.clone();
        if let Some((d, s, page)) = &last
            && *d == day
            && *s == stamp
        {
            return page.clone();
        }
        let (db, remote) = (self.db.clone(), self.remote.clone());
        self.fetch_remote(format!("roundup:{day}:{stamp}"), move || async move {
            let page = roundup_page(&db);
            remote.lock().unwrap().roundup = Some((day, stamp, page));
        });
        last.and_then(|(_, _, page)| page)
    }

    fn artist_picks(&self) -> Option<Arc<Vec<u32>>> {
        let catalog = self.catalog();
        let day = taste::local_day(taste::now_unix());
        let stamp = Arc::as_ptr(&catalog) as usize;
        let (last, rev) = {
            let remote = self.remote.lock().unwrap();
            (remote.picks.clone(), remote.picks_rev)
        };
        if let Some((d, s, r, offer)) = &last
            && *d == day
            && *s == stamp
            && *r == rev
        {
            return offer.clone();
        }
        let (db, remote) = (self.db.clone(), self.remote.clone());
        self.fetch_remote(format!("picks:{day}:{stamp}:{rev}"), move || async move {
            let offer = artist_offer(&db, &catalog);
            remote.lock().unwrap().picks = Some((day, stamp, rev, offer));
        });
        last.filter(|(_, _, r, _)| *r == rev).and_then(|(_, _, _, offer)| offer)
    }

    fn save_artist_picks(&self, ids: &[String]) {
        if let Err(e) = self.db.save_artist_picks(ids) {
            eprintln!("navia: artist picks: {e}");
        }
        self.remote.lock().unwrap().picks_rev += 1;
    }

    fn artist_picks_later(&self) {
        if let Err(e) = self.db.artist_picks_later() {
            eprintln!("navia: artist picks: {e}");
        }
        self.remote.lock().unwrap().picks_rev += 1;
    }

    fn playlist_entry_count(&self, playlist_id: &str) -> usize {
        self.db.playlist(playlist_id).ok().flatten().map_or(0, |p| p.entry.len())
    }

    fn stored_playlist_songs(&self, playlist_id: &str) -> Vec<u32> {
        let Some(playlist) = self.db.playlist(playlist_id).ok().flatten() else { return Vec::new() };
        let ids: Vec<String> = playlist.entry.into_iter().map(|s| {
            if navia_core::external::provider(&s.id).is_some() && self.db.song(&s.id).ok().flatten().is_none() {
                let _ = self.db.remember_external(&s);
            }
            s.id
        }).collect();
        self.db.song_rowids(&ids).unwrap_or_default()
    }

    fn playlist_loading(&self, playlist_id: &str) -> bool {
        self.remote.lock().unwrap().pending.contains(&format!("playlist:{playlist_id}"))
    }

    fn playlist_songs(&self, playlist_id: &str) -> Vec<u32> {
        // A real run fetches the songs once when a playlist is opened. Test and read-only runs never do,
        // because fetching a smart playlist changes its stamp on the server. The exception is the
        // playlist a test created itself and named in `NAVIA_TEST_PLAYLIST`.
        let driven = crate::core_library::driven_run();
        let no_fetch = (driven || read_only_run()) && !named_test_playlist(playlist_id);
        let opening = !no_fetch && self.opened_playlists.lock().unwrap().insert(format!("rules:{playlist_id}"));
        if opening {
            let smart = self.db.playlists().ok().and_then(|ps| ps.into_iter().find(|p| p.id == playlist_id)).is_some_and(|p| p.valid_until.is_some());
            if smart {
                let (client, remote, id) = (self.client.clone(), self.remote.clone(), playlist_id.to_string());
                self.fetch_remote(format!("rules:{playlist_id}"), move || async move {
                    if let Ok(Some(rules)) = client.playlist_rules(&id).await {
                        remote.lock().unwrap().rules.insert(id, rules);
                    }
                });
            }
        }
        if !no_fetch && self.opened_playlists.lock().unwrap().insert(playlist_id.to_string()) {
            let (client, db, id) = (self.client.clone(), self.db.clone(), playlist_id.to_string());
            self.fetch_remote(format!("playlist:{playlist_id}"), move || async move {
                let syncer = Syncer::new(client, db, SyncOptions::default());
                if let Err(e) = syncer.refresh_playlist(&id).await {
                    eprintln!("navia: couldn't fetch a playlist: {e}");
                }
            });
        }
        self.stored_playlist_songs(playlist_id)
    }

    fn album_description(&self, album_id: &str) -> SharedString {
        if let Some(text) = self.remote.lock().unwrap().descriptions.get(album_id) {
            return text.clone();
        }
        if !external_allowed() {
            return SharedString::default();
        }
        let (client, remote, id) = (self.client.clone(), self.remote.clone(), album_id.to_string());
        self.fetch_remote(format!("album:{album_id}"), move || async move {
            let notes = client.album_info2(&id).await.ok().and_then(|i| i.notes).unwrap_or_default();
            remote.lock().unwrap().descriptions.insert(id, navia_core::library::text::html_to_text(&notes).into());
        });
        SharedString::default()
    }

    fn artist_top_songs(&self, artist_id: &str) -> Option<Vec<u32>> {
        if let Some(found) = self.remote.lock().unwrap().top.get(artist_id) {
            return Some(found.clone());
        }
        let Some(name) = self.artist_name(artist_id) else { return Some(Vec::new()) };
        // a prefetched answer shows at once. an empty one shows as none while it's asked again.
        let kept = self.db.kept_top_songs(artist_id, taste::local_day(taste::now_unix())).ok().flatten();
        if let Some(ids) = kept.as_ref().filter(|ids| !ids.is_empty()) {
            let rows = self.db.top_song_rows(ids).unwrap_or_default();
            self.remote.lock().unwrap().top.insert(artist_id.to_string(), rows.clone());
            return Some(rows);
        }
        if !external_allowed() {
            return Some(Vec::new());
        }
        let (client, db, remote, id, by_id) = (self.client.clone(), self.db.clone(), self.remote.clone(), artist_id.to_string(), self.top_by_id());
        self.fetch_remote(format!("top:{artist_id}"), move || async move {
            let day = taste::local_day(taste::now_unix());
            let ids = navia_core::library::essentials::top_songs(&client, &db, &id, &name, by_id, day).await.unwrap_or_default();
            let rows = db.top_song_rows(&ids).unwrap_or_default();
            remote.lock().unwrap().top.insert(id, rows);
        });
        kept.map(|_| Vec::new())
    }

    fn artist_top_prefetch(&self, artist_id: &str) {
        if !external_allowed() {
            return;
        }
        let (client, db, id, by_id) = (self.client.clone(), self.db.clone(), artist_id.to_string(), self.top_by_id());
        self.rt.spawn(async move { navia_core::library::essentials::TopPrefetch::shared().want(client, db, id, by_id).await });
    }

    fn essential_songs(&self, artist_id: &str) -> Vec<u32> {
        self.db.essential_songs(artist_id, taste::local_day(taste::now_unix())).unwrap_or_default()
    }

    fn artist_discography(&self, artist_id: &str, external: bool, albums: &mut Arc<Vec<Album>>) -> Option<Discography> {
        let key = format!("{external}:{artist_id}");
        let (answer, wanted) = {
            let remote = self.remote.lock().unwrap();
            match remote.discography.get(&key) {
                Some(found) => (Some(found.clone()), false),
                None => (remote.discography_stale.get(&key).cloned(), true),
            }
        };
        if wanted {
            let (client, db, remote, id) = (self.client.clone(), self.db.clone(), self.remote.clone(), artist_id.to_string());
            let use_server = discography::server_list_allowed(read_only_run());
            self.fetch_remote(format!("discography:{key}"), move || async move {
                match discography::artist_discography_with_external(&client, &db, &id, use_server, external).await {
                    Ok(found) => {
                        let mut remote = remote.lock().unwrap();
                        remote.discography_stale.remove(&key);
                        remote.discography.insert(key, found);
                    }
                    Err(e) => {
                        // Store an answer, old or empty, so the page doesn't ask again on every redraw.
                        eprintln!("navia: couldn't list an artist's albums: {e}");
                        let mut remote = remote.lock().unwrap();
                        let kept = remote.discography_stale.remove(&key).unwrap_or_else(|| discography::group(&id, Vec::new(), discography::DiscographySource::Library, 0));
                        remote.discography.insert(key, kept);
                    }
                }
            });
        }
        let catalog = self.catalog();
        let found = answer?;
        let mut extra = HashMap::new();
        for a in found.external_albums {
            let index = albums.iter().position(|item| item.id.as_ref() == a.id).unwrap_or_else(|| {
                Arc::make_mut(albums).push(Self::display_album(a.clone(), 0));
                albums.len() - 1
            });
            extra.insert(a.id, index as u32);
        }
        let index = |id: &String| catalog.album_index.get(id).or_else(|| extra.get(id)).copied();
        Some(Discography {
            sections: found
                .sections
                .into_iter()
                .map(|(s, albums)| (s, albums.iter().filter_map(|a| index(&a.id)).collect::<Vec<u32>>()))
                .filter(|(_, list)| !list.is_empty())
                .collect(),
            newest: found.newest.iter().filter_map(|a| index(&a.id)).collect(),
            latest: found.latest.and_then(|a| index(&a.id)),
        })
    }

    fn similar_songs(&self, artist_id: &str) -> Vec<u32> {
        if let Some(found) = self.remote.lock().unwrap().similar.get(artist_id) {
            return found.clone();
        }
        if !external_allowed() {
            return Vec::new();
        }
        let (client, db, remote, id) = (self.client.clone(), self.db.clone(), self.remote.clone(), artist_id.to_string());
        self.fetch_remote(format!("similar:{artist_id}"), move || async move {
            let found = client.similar_songs2(&id, 30).await.unwrap_or_default();
            let ids: Vec<String> = found.into_iter().map(|s| s.id).collect();
            let rows = db.song_rowids(&ids).unwrap_or_default();
            remote.lock().unwrap().similar.insert(id, rows);
        });
        Vec::new()
    }

    fn artist_info(&self, artist_id: &str) -> ArtistInfo {
        if let Some(found) = self.remote.lock().unwrap().info.get(artist_id) {
            return found.clone();
        }
        if external_allowed() {
            self.fetch_artist_page(artist_id);
        }
        ArtistInfo { biography: SharedString::default(), similar: Vec::new() }
    }

    fn apple_art(&self, ask: &ArtAsk) -> Option<AppleArt> {
        // answers kept from before a switch was turned off don't show.
        if !navia_core::apple_music::AppleMusic::shared().switches().allows(ask.kind) {
            return None;
        }
        let known = self.remote.lock().unwrap().apple_art.get_mut(ask).map(|entry| {
            entry.2 = Instant::now();
            (entry.0, entry.1.clone())
        });
        // an empty answer isn't kept once the core knows art shows, as after a lookup that found it.
        if let Some((at, art)) = &known
            && (art.is_some() || (at.elapsed() < APPLE_ART_REASK && !self.apple_art.known(ask.kind, &ask.id, ask.motion, ask.tall).is_some_and(|k| k.shows)))
        {
            return art.clone();
        }
        let (source, remote, ask) = (self.apple_art.clone(), self.remote.clone(), ask.clone());
        let held = self.apple_art.known(ask.kind, &ask.id, ask.motion, ask.tall).and_then(|k| k.art);
        let resized = held.is_some();
        self.fetch_remote(format!("apple-art:{ask:?}"), move || async move {
            // the last size shows meanwhile, so a resize asks once, at the size it ends on.
            if resized {
                remote.lock().unwrap().apple_art_resized = Some(ask.clone());
                tokio::time::sleep(Duration::from_secs_f32(crate::theme::motion::APPLE_ART_SETTLE)).await;
                if remote.lock().unwrap().apple_art_resized.as_ref().is_some_and(|newest| newest.kind == ask.kind && newest.id == ask.id && newest.tall == ask.tall && *newest != ask) {
                    return;
                }
            }
            let art = source.art(&ask).await;
            let mut remote = remote.lock().unwrap();
            if remote.apple_art.len() >= APPLE_ART_ANSWERS
                && let Some(oldest) = remote.apple_art.iter().min_by_key(|(_, entry)| entry.2).map(|(k, _)| k.clone())
            {
                remote.apple_art.remove(&oldest);
            }
            let now = Instant::now();
            remote.apple_art.insert(ask, (now, art, now));
        });
        // while it's asked for, the last answer at another size.
        known.and_then(|(_, art)| art).or(held)
    }

    fn apple_art_known(&self, kind: ArtKind, id: &str, motion: bool, tall: bool) -> Option<KnownArt> {
        self.apple_art.known(kind, id, motion, tall)
    }

    fn apple_art_look_up(&self, kind: ArtKind, id: &str) {
        let (source, wanted) = (self.apple_art.clone(), id.to_string());
        self.fetch_remote(format!("apple-record:{kind:?}:{id}"), move || async move {
            source.record(kind, &wanted).await;
        });
    }

    fn apple_art_looking_up(&self, kind: ArtKind, id: &str) -> bool {
        self.remote.lock().unwrap().pending.contains(&format!("apple-record:{kind:?}:{id}"))
    }

    fn apple_art_record_prefetch(&self, kind: ArtKind, id: &str) {
        if !external_allowed() {
            return;
        }
        let (source, id) = (self.apple_art.clone(), id.to_string());
        self.rt.spawn(async move { source.prefetch_record(kind, &id).await });
    }

    fn apple_portrait_known(&self, id: &str) -> Option<Portrait> {
        self.apple_art.portrait_known(id)
    }

    fn apple_portrait(&self, id: &str, side: u32) -> Option<Portrait> {
        let key = (id.to_string(), side);
        if let Some(known) = self.remote.lock().unwrap().portraits.get(&key) {
            return known.clone();
        }
        let (source, remote) = (self.apple_art.clone(), self.remote.clone());
        self.fetch_remote(format!("apple-portrait:{id}:{side}"), move || async move {
            let portrait = source.portrait(&key.0, side).await;
            remote.lock().unwrap().portraits.insert(key, portrait);
        });
        None
    }

    fn apple_logo(&self, id: &str, side: u32) -> Option<navia_core::apple_music::art::ArtImage> {
        let key = (id.to_string(), side);
        if let Some(known) = self.remote.lock().unwrap().logos.get(&key) {
            return known.clone();
        }
        let (source, remote) = (self.apple_art.clone(), self.remote.clone());
        self.fetch_remote(format!("apple-logo:{id}:{side}"), move || async move {
            let logo = source.logo(&key.0, side).await;
            remote.lock().unwrap().logos.insert(key, logo);
        });
        None
    }

    fn apple_art_prefetch(&self, ask: &ArtAsk) {
        if !external_allowed() {
            return;
        }
        let (source, ask) = (self.apple_art.clone(), ask.clone());
        self.rt.spawn(async move { source.prefetch(ask).await });
    }

    fn apple_art_ready_albums(&self, playing: &str, next: Option<&str>) {
        if !external_allowed() {
            return;
        }
        let (source, playing, next) = (self.apple_art.clone(), playing.to_string(), next.map(str::to_string));
        self.rt.spawn(async move { source.ready_albums(Some(&playing), next.as_deref()).await });
    }

    fn apple_art_missed(&self, ask: &ArtAsk) -> bool {
        self.remote.lock().unwrap().apple_art.get(ask).is_some_and(|(_, art, _)| art.is_none())
    }

    fn apple_motion_file(&self, video: &MotionVideo) -> Option<MotionFile> {
        if let Some(file) = &video.file {
            return Some(MotionFile::Kept(file.clone()));
        }
        let known = self.remote.lock().unwrap().motion_files.get(&video.playlist).cloned();
        match known {
            Some(Some(MotionFile::Growing(growing))) => {
                if let Some(file) = growing.whole() {
                    return Some(MotionFile::Kept(file));
                }
                if growing.gave_up() {
                    return None;
                }
                // drawn again once it's whole, for a size waiting to take over.
                let ending = growing.clone();
                self.fetch_remote(format!("apple-motion-whole:{}", video.playlist), move || async move { ending.done().await });
                return Some(MotionFile::Growing(growing));
            }
            Some(known) => return known,
            None => {}
        }
        let (source, remote, video) = (self.apple_art.clone(), self.remote.clone(), video.clone());
        self.fetch_remote(format!("apple-motion:{}", video.playlist), move || async move {
            let file = source.motion_open(&video).await.inspect_err(|e| tracing::info!("motion art not kept: {e}")).ok();
            remote.lock().unwrap().motion_files.insert(video.playlist, file);
        });
        None
    }

    fn upcoming_for_artist(&self, artist_id: &str) -> Vec<Upcoming> {
        let (found, generation) = {
            let remote = self.remote.lock().unwrap();
            (remote.upcoming.artists.get(artist_id).cloned(), remote.upcoming.generation)
        };
        if found.as_ref().is_none_or(|(g, _)| *g != generation) {
            let (client, db, remote, id, ask, barcode) = (self.client.clone(), self.db.clone(), self.remote.clone(), artist_id.to_string(), external_allowed(), !read_only_run());
            self.fetch_remote(format!("upcoming-artist:{artist_id}"), move || async move {
                let found = navia_core::upcoming::for_artist(barcode.then_some(&client), &db, navia_core::deezer::Deezer::shared(), &id, ask).await;
                remote.lock().unwrap().upcoming.artists.insert(id, (generation, found.into_iter().map(upcoming).collect()));
            });
        }
        found.map(|(_, list)| list).unwrap_or_default()
    }

    fn upcoming_home(&self) -> Vec<Upcoming> {
        let (found, generation) = {
            let remote = self.remote.lock().unwrap();
            (remote.upcoming.home.clone(), remote.upcoming.generation)
        };
        if found.as_ref().is_none_or(|(g, _)| *g != generation) {
            let (client, db, remote, ask, barcode) = (self.client.clone(), self.db.clone(), self.remote.clone(), external_allowed(), !read_only_run());
            self.fetch_remote("upcoming-home".to_string(), move || async move {
                let found = navia_core::upcoming::for_top_artists(barcode.then_some(&client), &db, navia_core::deezer::Deezer::shared(), ask).await;
                remote.lock().unwrap().upcoming.home = Some((generation, found.into_iter().map(upcoming).collect()));
            });
        }
        found.map(|(_, list)| list).unwrap_or_default()
    }

    fn upcoming_matching(&self, query: &str) -> Vec<Upcoming> {
        navia_core::upcoming::kept_matching(&self.db, query).into_iter().map(upcoming).collect()
    }

    fn upcoming_page(&self, id: u64) -> UpcomingView {
        let (found, generation) = {
            let remote = self.remote.lock().unwrap();
            (remote.upcoming.pages.get(&id).cloned(), remote.upcoming.generation)
        };
        if found.as_ref().is_none_or(|(g, _)| *g != generation) {
            let (client, db, remote, ask, barcode) = (self.client.clone(), self.db.clone(), self.remote.clone(), external_allowed(), !read_only_run());
            self.fetch_remote(format!("upcoming-page:{id}"), move || async move {
                let view = match navia_core::upcoming::page(barcode.then_some(&client), &db, navia_core::deezer::Deezer::shared(), id, ask).await {
                    Some(navia_core::upcoming::UpcomingPage::Upcoming { album, tracks }) => {
                        let tracks = tracks
                            .into_iter()
                            .map(|p| UpcomingTrack { title: p.track.title.into(), artist: p.track.artist.into(), duration_s: p.track.duration_s as u32, explicit: p.track.explicit, song: p.song.map(|(rowid, _)| rowid) })
                            .collect();
                        UpcomingView::Upcoming(upcoming(album), tracks)
                    }
                    Some(navia_core::upcoming::UpcomingPage::OnServer(album_id)) => UpcomingView::OnServer(album_id.into()),
                    None => UpcomingView::Missing,
                };
                remote.lock().unwrap().upcoming.pages.insert(id, (generation, view));
            });
        }
        found.map_or(UpcomingView::Loading, |(_, view)| view)
    }

    fn similar_artists(&self, artist_id: &str) -> Vec<u32> {
        let found = self.remote.lock().unwrap().similar_artists.get(artist_id).cloned();
        let Some(ids) = found else {
            self.fetch_artist_page(artist_id);
            return Vec::new();
        };
        let catalog = self.catalog();
        ids.iter().filter_map(|id| catalog.artist_index.get(id).copied()).collect()
    }

    fn more_by(&self, album_id: &str) -> Option<MoreBy> {
        let known = self.remote.lock().unwrap().more_by.get(album_id).cloned();
        let found = match known {
            Some(found) => found,
            None => {
                // Local and quick, one album artist's albums. Kept until the catalog is rebuilt.
                let found = self.db.more_by(album_id).map_err(|e| eprintln!("navia: more by: {e}")).ok().flatten();
                self.remote.lock().unwrap().more_by.insert(album_id.to_string(), found.clone());
                found
            }
        }?;
        let catalog = self.catalog();
        let artist = catalog.artist_index.get(&found.artist_id).copied()?;
        let albums: Vec<u32> = found.albums.iter().filter_map(|a| catalog.album_index.get(&a.id).copied()).collect();
        (!albums.is_empty()).then_some(MoreBy { artist, albums })
    }

    fn album_heat(&self, album_id: &str) -> HashMap<u32, u64> {
        if let Some(found) = self.remote.lock().unwrap().heat.get(album_id) {
            return found.clone();
        }
        // what's kept shows at once, while a fresh answer is asked for when it's over a week old.
        let kept = navia_core::album_heat::kept_album_heat(&self.db, album_id).map(|r| Self::heat_rows(&self.db, album_id, &r)).unwrap_or_default();
        if !external_allowed() {
            self.remote.lock().unwrap().heat.insert(album_id.to_string(), kept.clone());
            return kept;
        }
        let (db, remote, id) = (self.db.clone(), self.remote.clone(), album_id.to_string());
        self.fetch_remote(format!("heat:{album_id}"), move || async move {
            let found = navia_core::album_heat::album_heat(&db, navia_core::deezer::Deezer::shared(), &id).await;
            let rows = Self::heat_rows(&db, &id, &found);
            remote.lock().unwrap().heat.insert(id, rows);
        });
        kept
    }

    fn album_footer(&self, album_id: &str) -> Vec<SharedString> {
        // offline has its own entry, so the labels shown then don't stand in for the copyright lines later.
        let key = (album_id.to_string(), self.client.is_offline());
        if let Some(lines) = self.remote.lock().unwrap().footer.get(&key) {
            return lines.clone();
        }
        let (client, db, remote) = (self.client.clone(), self.db.clone(), self.remote.clone());
        let use_server = discography::server_list_allowed(read_only_run());
        self.fetch_remote(format!("footer:{album_id}:{}", key.1), move || async move {
            let found = navia_core::library::copyright::album_footer(&client, &db, &key.0, use_server).await;
            let lines = found.ok().flatten().map(|f| f.lines.into_iter().map(SharedString::from).collect()).unwrap_or_default();
            remote.lock().unwrap().footer.insert(key, lines);
        });
        Vec::new()
    }

    fn reask_missing_heat(&self, album_id: &str) {
        let mut remote = self.remote.lock().unwrap();
        if remote.heat.get(album_id).is_some_and(HashMap::is_empty) {
            remote.heat.remove(album_id);
        }
    }

    fn lyrics_writers(&self, song_id: &str) -> Vec<String> {
        let Ok(Some(info)) = self.db.song_info(song_id) else { return Vec::new() };
        let names = |role: &str| info.credits.iter().filter(|c| c.role == role).flat_map(|c| c.names.iter().map(|n| n.name.clone())).collect::<Vec<_>>();
        let lyricists = names("lyricist");
        if lyricists.is_empty() { names("composer") } else { lyricists }
    }

    fn lyrics(&self, song_id: &str) -> Vec<LyricLine> {
        let Some(found) = self.rt.block_on(navia_core::lyrics::lyrics_for(&self.client, Some(&self.lyrics), song_id, None, self.features.get().copied())) else { return Vec::new() };
        shown_lyrics(found)
    }

    fn chorus_ms(&self, song_id: &str) -> Option<u32> {
        let found = self.rt.block_on(navia_core::lyrics::lyrics_for(&self.client, Some(&self.lyrics), song_id, None, self.features.get().copied()))?;
        if found.synced { navia_core::lyrics::chorus_start_ms(&found.lines) } else { None }
    }

    fn refreshed_lyrics(&self, song_id: &str) -> Option<Vec<LyricLine>> {
        let changed = self.rt.block_on(navia_core::lyrics::refresh_lyrics(&self.client, &self.lyrics, song_id, None, self.features.get().copied()))?;
        Some(changed.map(shown_lyrics).unwrap_or_default())
    }
}

fn shown_lyrics(found: Lyrics) -> Vec<LyricLine> {
    let synced = found.synced;
    let layers: std::sync::Arc<[crate::model::LyricLayer]> = found.layers.iter().map(|l| crate::model::LyricLayer { kind: l.kind, lang: l.lang.clone().into() }).collect();
    found
        .lines
        .into_iter()
        .map(|l| LyricLine {
            start_ms: l.start_ms.unwrap_or(0),
            text: l.text.clone().into(),
            end_ms: l.end_ms,
            synced,
            voice: l.voice,
            layers: layers.clone(),
            seconds: l.layers.iter().map(|t| t.clone().map(Into::into)).collect(),
            timed: (!l.words.is_empty()).then(|| Arc::new(l)),
            backing: None,
            backing_timed: None,
            backing_first: false,
            rtl: false,
        })
        .collect()
}

/// Discord art's server lookups. Only the art thread asks, so never in Private mode, with Discord
/// status off or in a test run.
impl navia_integrations::art::ServerLookup for CoreLibrary {
    fn album_image_link(&self, album_id: &str) -> Result<Option<String>, navia_integrations::art::ArtError> {
        let info = self.rt.block_on(self.client.album_info2(album_id)).map_err(|e| navia_integrations::art::ArtError(e.to_string()))?;
        Ok(info.large_image_url.filter(|u| !u.is_empty()))
    }

    fn song_isrc(&self, song_id: &str) -> Result<Option<String>, navia_integrations::art::ArtError> {
        if let Some(isrc) = CoreLibrary::song_isrc(self, song_id) {
            return Ok(Some(isrc));
        }
        let song = self.rt.block_on(self.client.song(song_id)).map_err(|e| navia_integrations::art::ArtError(e.to_string()))?;
        Ok(song.isrc.into_iter().next())
    }

    fn station_image(&self, track_id: &str) -> Result<Option<String>, navia_integrations::art::ArtError> {
        let Some(id) = track_id.strip_prefix(STATION_ITEM) else { return Ok(None) };
        let station = self.stations.lock().unwrap().iter().find(|s| s.id.as_ref() == id).cloned();
        Ok(station.and_then(|s| self.station_icon_link(&s)))
    }
}

pub fn song_order_of(sort: SortKey) -> SongOrder {
    match sort {
        SortKey::MostPlayed => SongOrder::MostPlayed,
        SortKey::Title => SongOrder::Title,
        SortKey::Artist => SongOrder::Artist,
        SortKey::Album => SongOrder::Album,
        SortKey::Year => SongOrder::Year,
        SortKey::Length => SongOrder::Duration,
        SortKey::Added => SongOrder::Added,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stations(remote: &Remote, day: i64) -> Option<(bool, usize)> {
        match remote.taste_answer(remote.stations.as_ref()?, day) {
            TasteAnswer::Current(found) => Some((true, found.len())),
            TasteAnswer::Stale(found) => Some((false, found.len())),
        }
    }

    /// An answer worked out before the first sync goes stale at the rebuild, and a late one is dropped.
    #[test]
    fn a_catalog_rebuild_makes_taste_rows_stale_and_drops_late_answers() {
        let mut remote = Remote::default();
        let early = remote.taste_generation;
        remote.land_taste(early, |r| r.stations = Some(TasteMemo { day: 7, generation: early, found: Vec::new() }));
        assert_eq!(stations(&remote, 7), Some((true, 0)));

        let in_flight = remote.taste_generation;
        remote.forget_taste();
        assert_eq!(stations(&remote, 7), Some((false, 0)), "shown until worked out again");
        remote.land_taste(in_flight, |r| r.stations = Some(TasteMemo { day: 7, generation: in_flight, found: Vec::new() }));
        assert_eq!(stations(&remote, 7), Some((false, 0)), "a late answer from the old library isn't kept");

        let now = remote.taste_generation;
        let found = vec![("queen".to_string(), vec!["a".to_string(), "b".to_string()])];
        remote.land_taste(now, |r| r.stations = Some(TasteMemo { day: 7, generation: now, found }));
        assert_eq!(stations(&remote, 7), Some((true, 1)));
        assert_eq!(stations(&remote, 8), Some((false, 1)), "another day's shows while today's is asked");
    }
}
