//! Settings > Backup: saving the settings to a file and loading one. the core's `settings_transfer` decides what goes in
//! and what may come out, this hands it the stored settings, asks, and starts the app again.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{Context, SharedString, Window, div};
use navia_core::dates::now_ms;
use navia_core::settings_transfer::{self as transfer, App, Platform, ReadError, SettingsFile, registry};
use serde_json::{Value, json};

use crate::autostart::{self, OpenAtLogin};
use crate::eq_model::{EqState, Stored};
use crate::focus::FocusStop;
use crate::i18n::{n_, tr, trf};
use crate::persist::{Prefs, config_dir};
use crate::shell::Shell;
use crate::theme::size::SETTINGS_BUTTONS_GAP;
use crate::view_connect::Confirm;
use crate::view_settings::{SettingRow, settings_button, settings_card};

const HINT: &str = n_("Save Navia's settings, equalizer and Autoplay memory to a file, or load them on another computer. Passwords and the Spotify sign-in aren't included.");
const NOT_SYNCED: &str = n_("Import is available once your library has finished syncing.");
const OPEN_AT_LOGIN: &str = "open_at_login";
const OPEN_HIDDEN: &str = "open_hidden";
const IMPORTED_TOAST: Duration = Duration::from_secs(6);

/// the settings as the core reads them: the settings file, with what is kept elsewhere under the registry's names.
fn store(prefs: &Prefs, eq: &EqState, login: OpenAtLogin) -> Value {
    let mut store = prefs.to_json();
    store[registry::EQUALIZER] = eq.to_json().to_string().into();
    store[OPEN_AT_LOGIN] = json!(login != OpenAtLogin::Off);
    store[OPEN_HIDDEN] = json!(login == OpenAtLogin::Hidden);
    store
}

struct Staged {
    prefs: Prefs,
    eq: EqState,
    login: OpenAtLogin,
}

/// an import waiting in `folder`, laid over the settings here.
fn staged(folder: &Path, prefs: &Prefs, eq: &EqState, login: OpenAtLogin) -> Option<Staged> {
    let mut store = store(prefs, eq, login);
    let writes = transfer::staged_settings(folder, Platform::current(), &store)?;
    // a file from the Mac says on or off only, so a hidden start stays one.
    let says_hidden = writes.iter().any(|(name, _)| name == OPEN_HIDDEN);
    for (name, value) in writes {
        transfer::put(&mut store, &name, value);
    }
    let on = |name: &str| store[name].as_bool() == Some(true);
    let login = match (on(OPEN_AT_LOGIN), on(OPEN_HIDDEN)) {
        (false, _) => OpenAtLogin::Off,
        (true, true) => OpenAtLogin::Hidden,
        (true, false) if !says_hidden && login == OpenAtLogin::Hidden => login,
        (true, false) => OpenAtLogin::On,
    };
    Some(Staged { prefs: Prefs::from_json(&store), eq: EqState::from_json_text(store[registry::EQUALIZER].as_str().unwrap_or_default()), login })
}

/// at start, once no other copy is running and before anything reads the settings.
pub fn apply_staged(prefs: &mut Prefs) {
    let Some(folder) = config_dir().filter(|f| transfer::import_waiting(f)) else { return };
    let login = autostart::current();
    let Some(found) = staged(&folder, prefs, &EqState::load(), login) else { return };
    found.prefs.save();
    found.eq.save();
    if found.login != login
        && let Err(e) = autostart::set(found.login)
    {
        eprintln!("navia: open at login: {e}");
    }
    *prefs = found.prefs;
    if let Err(e) = transfer::staged_settings_done(&folder) {
        eprintln!("navia: settings import: {e}");
    }
}

/// how Navia was installed, for the file's information only.
fn package() -> &'static str {
    if crate::persist::in_flatpak() {
        "flatpak"
    } else if std::env::var_os("APPIMAGE").is_some() {
        "appimage"
    } else {
        ""
    }
}

/// what a background save or load needs, taken from the shell first.
struct Job {
    lib: Arc<crate::core_library::CoreLibrary>,
    account: String,
    store: Value,
    folder: PathBuf,
}

impl Job {
    fn app(&self) -> App<'_> {
        App { platform: Platform::current(), version: env!("CARGO_PKG_VERSION"), package: package(), store: &self.store, folder: &self.folder, account: &self.account, server: self.lib.server_url(), username: self.lib.username() }
    }
}

fn problem(error: ReadError) -> &'static str {
    match error {
        ReadError::Unreadable => tr("That file couldn't be read."),
        ReadError::NotSettings => tr("This isn't a Navia settings file."),
        ReadError::Damaged => tr("This settings file is damaged."),
    }
}

/// the confirmation's text. one that isn't this account's own says what it leaves alone, a newer version's that some may be
/// missing.
pub fn import_text(file: &SettingsFile, name: &str, own: bool) -> String {
    let mut text = if own {
        trf("Importing “{file}” will replace your current settings. Your listening history will be merged, and the app will restart to apply the changes.", &[("file", name)])
    } else {
        tr("This file is from another account. Only its settings and equalizer presets will be imported, and the app will restart to apply the changes.").to_string()
    };
    if file.newer {
        text.push_str("\n\n");
        text.push_str(tr("It's from a newer Navia, so a few settings may be left out."));
    }
    text
}

impl Shell {
    pub fn render_settings_backup(&mut self, _main_tokens: f32, _window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let t = self.theme;
        let signed_in = self.core.is_some();
        let synced = self.import_allowed();
        let export = settings_button(&t, "settings-export", tr("Export…"), signed_in).when(signed_in, |d| d.stop(&t).on_click(cx.listener(|this, _, _, cx| this.export_settings_prompt(cx))));
        let import = settings_button(&t, "settings-import", tr("Import…"), synced).when(synced, |d| d.stop(&t).on_click(cx.listener(|this, _, _, cx| this.import_settings_prompt(cx))));
        let hint = if signed_in && !synced { tr(NOT_SYNCED) } else { tr(HINT) };
        let buttons = div().flex().flex_row().items_center().flex_none().gap(t.s(SETTINGS_BUTTONS_GAP)).child(export).child(import).into_any_element();
        let row = SettingRow::new(&t, tr("Settings file"), Some(hint.into()), false, Some(buttons)).terms(&[n_("import"), n_("export"), n_("backup"), n_("transfer")]);
        settings_card(&t, &self.settings_words(), tr("Backup"), vec![row])
    }

    /// asked on every frame of Settings, so the library is only asked until it says yes.
    fn import_allowed(&mut self) -> bool {
        let Some(core) = self.core.as_ref() else { return false };
        if self.import_ready != Some(self.core_generation) && transfer::can_import(&core.lib.db) {
            self.import_ready = Some(self.core_generation);
        }
        self.import_ready == Some(self.core_generation)
    }

    fn settings_job(&self) -> Option<Job> {
        let lib = self.core.as_ref()?.lib.clone();
        Some(Job { account: lib.data_key().to_string(), lib, store: store(&self.prefs, &self.eq, autostart::current()), folder: config_dir()? })
    }

    fn export_settings_prompt(&mut self, cx: &mut Context<Self>) {
        let folder = directories::UserDirs::new().and_then(|d| d.document_dir().map(Path::to_path_buf).or_else(|| Some(d.home_dir().to_path_buf()))).unwrap_or_default();
        let asked = cx.prompt_for_new_path(&folder, Some(&transfer::file_name(now_ms())));
        cx.spawn(async move |this, cx| {
            let picked = asked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(path))) => this.export_settings(path, cx),
                Ok(Err(error)) => this.show_toast(trf("Couldn't open a file picker: {error}", &[("error", &error.to_string())]), cx),
                _ => {}
            });
        })
        .detach();
    }

    pub fn export_settings(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(job) = self.settings_job() else { return };
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move {
                    job.lib.learn_account_id();
                    transfer::export_to(&path, &job.lib.db, &job.app(), now_ms())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = &saved {
                    eprintln!("navia: settings export: {e}");
                }
                this.show_toast(if saved.is_ok() { tr("Settings exported") } else { tr("Couldn't save the settings file.") }, cx);
            });
        })
        .detach();
    }

    fn import_settings_prompt(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let picked = asked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.ask_to_import(path, cx);
                    }
                }
                Ok(Err(error)) => this.show_toast(trf("Couldn't open a file picker: {error}", &[("error", &error.to_string())]), cx),
                _ => {}
            });
        })
        .detach();
    }

    pub fn ask_to_import(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let name: SharedString = path.file_name().unwrap_or_default().to_string_lossy().into_owned().into();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let file = SettingsFile::read(&path)?;
                    lib.learn_account_id();
                    let own = file.is_of(lib.username(), &lib.db).unwrap_or(false);
                    Ok::<_, ReadError>((file, own))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((file, own)) if this.import_allowed() => this.confirm = Some(Confirm::ImportSettings { file: Arc::new(file), name, own }),
                    Ok(_) => {}
                    Err(error) => this.show_toast(problem(error), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// keeps the file for the next start and starts again: the running app writes its settings until it quits.
    pub fn import_settings(&mut self, file: Arc<SettingsFile>, cx: &mut Context<Self>) {
        self.confirm = None;
        cx.notify();
        let Some(job) = self.settings_job() else { return };
        cx.spawn(async move |this, cx| {
            let staged = cx.background_spawn(async move { transfer::stage(&file, &job.lib.db, &job.app(), now_ms()) }).await;
            let _ = this.update(cx, |this, cx| match staged {
                Ok(()) => {
                    if let Some(program) = autostart::program() {
                        cx.set_restart_path(program.into());
                    }
                    cx.restart();
                }
                Err(e) => {
                    eprintln!("navia: settings import: {e}");
                    this.show_toast(tr("Couldn't import the settings."), cx);
                }
            });
        })
        .detach();
    }

    /// after the restart, once the library has taken its part.
    pub fn tell_imported(&mut self, done: transfer::Finished, cx: &mut Context<Self>) {
        let text = if !done.complete {
            tr("Some settings couldn't be imported.")
        } else if done.two_way && !self.spotify_connected() {
            tr("Settings imported. Connect Spotify in Settings to keep your two-way playlists in sync.")
        } else {
            tr("Settings imported")
        };
        self.show_toast_for(text, IMPORTED_TOAST, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use navia_core::library::{Library, LibraryConfig};
    use navia_core::reporting::ScrobbleMode;

    const SERVER: &str = "https://music.example.org";

    fn app<'a>(store: &'a Value, folder: &'a Path) -> App<'a> {
        static KEY: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| crate::account::account_key(SERVER, "sam"));
        App { platform: Platform::current(), version: "0", package: "", store, folder, account: &KEY, server: SERVER, username: "sam" }
    }

    /// the library of one account, as a login would have noted it.
    fn library(folder: &Path) -> Library {
        let path = folder.join("library.sqlite");
        let library = Library::open(&LibraryConfig { path: path.clone() }).unwrap();
        rusqlite::Connection::open(path).unwrap().execute("INSERT INTO meta(key, value) VALUES ('account_id', '7rke2SAWaicSeSYzkhww6R')", []).unwrap();
        library
    }

    #[test]
    fn every_entry_in_the_settings_file_is_a_setting_or_internal() {
        let mut prefs = Prefs::default();
        prefs.open_account("0af9");
        prefs.account_mut().autoplay = false;
        prefs.scrobble_choices.insert("0af9".into(), ScrobbleMode::Off);
        prefs.sidebar_orders.insert("0af9".into(), vec![]);
        prefs.sidebar_pins.entry("0af9".into()).or_default();
        let file = prefs.to_json();
        let mut names = Vec::new();
        for (key, value) in file.as_object().unwrap() {
            match key.as_str() {
                "accounts" => names.extend(value["0af9"].as_object().unwrap().keys().map(|k| format!("accounts/0af9/{k}"))),
                "scrobble_choices" | "sidebar_orders" | "sidebar_pins" => names.push(format!("{key}/0af9")),
                _ => names.push(key.clone()),
            }
        }
        assert!(names.len() > 60 && names.contains(&"accounts/0af9/list_sorts".to_string()));
        let unknown = registry::unclassified_desktop(names.iter().map(String::as_str));
        assert!(unknown.is_empty(), "name these in navia-core's settings_transfer/registry.rs: {unknown:?}");
    }

    #[test]
    fn listenbrainz_tokens_stay_in_local_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = Prefs::default();
        let key = crate::account::account_key(SERVER, "sam");
        prefs.scrobble_choices.insert(key.clone(), ScrobbleMode::Server);
        prefs.scrobble_choices.insert("other".into(), ScrobbleMode::Off);
        prefs.listenbrainz_tokens.insert(key.clone(), "local-test-token".into());
        prefs.listenbrainz_tokens.insert("other".into(), "other-test-token".into());
        let local = store(&prefs, &EqState::default(), OpenAtLogin::Off);
        let mut restored = Prefs::from_json(&local);
        assert_eq!(restored.scrobble_choices, prefs.scrobble_choices);
        assert_eq!(restored.listenbrainz_tokens, prefs.listenbrainz_tokens);
        restored.listenbrainz_tokens.remove(&key);
        let again = Prefs::from_json(&restored.to_json());
        assert!(!again.listenbrainz_tokens.contains_key(&key));
        assert_eq!(again.listenbrainz_tokens["other"], "other-test-token");
        let exported = transfer::export(&library(dir.path()), &app(&local, dir.path()), 0).unwrap().text();
        assert!(!exported.contains("listenbrainz_tokens") && !exported.contains("-test-token"));
    }

    #[test]
    fn the_registrys_defaults_are_this_apps() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path());
        let mut prefs = Prefs::default();
        prefs.migrate();
        let key = crate::account::account_key(SERVER, "sam");
        assert_eq!(prefs.scrobble_mode(&key), ScrobbleMode::Server);
        prefs.scrobble_choices.insert(key, ScrobbleMode::Server);
        let ours = store(&prefs, &EqState::default(), OpenAtLogin::Off);
        let exported = |store: &Value| serde_json::from_str::<Value>(&transfer::export(&db, &app(store, dir.path()), 0).unwrap().text()).unwrap();
        assert_eq!(exported(&ours)["settings"], exported(&json!({}))["settings"]);
        assert_eq!(exported(&ours)["account"], exported(&json!({}))["account"]);
        for (code, _) in crate::i18n::LANGUAGE_NAMES {
            prefs.language = Some(code.into());
            let file = exported(&store(&prefs, &EqState::default(), OpenAtLogin::Off));
            assert_eq!(file["settings"]["appearance.language"], code, "name each language in registry.rs");
        }
    }

    #[test]
    fn an_import_is_in_the_settings_before_the_app_reads_them() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let key = crate::account::account_key(SERVER, "sam");
        let mut prefs = Prefs::default();
        prefs.migrate();
        prefs.lyric_sweep = crate::persist::LyricSweep::All;
        prefs.zoom = 95;
        prefs.top_nav = crate::persist::TopNav::Always;
        prefs.top_nav_chosen = true;
        prefs.scrobble_choices.insert(key.clone(), ScrobbleMode::ListenBrainz);
        prefs.open_account(&key);
        prefs.account_mut().private_mode = true;
        prefs.account_mut().song_columns = [false, true, true, false, true];
        prefs.account_mut().list_sorts.insert("liked".into(), "added:desc".into());
        let mut eq = EqState { enabled: true, ..Default::default() };
        eq.profile().preamp = -4.0;
        let sent = store(&prefs, &eq, OpenAtLogin::Hidden);
        let file = transfer::export(&library(from.path()), &app(&sent, from.path()), 0).unwrap();

        // a new install, its own one-time changes not made yet.
        let mut here = Prefs::default();
        here.volume = 12.0;
        here.scrobble_choices.insert(key.clone(), ScrobbleMode::Off);
        here.listenbrainz_tokens.insert(key.clone(), "local-test-token".into());
        let before = store(&here, &EqState::default(), OpenAtLogin::Off);
        assert!(staged(to.path(), &here, &EqState::default(), OpenAtLogin::Off).is_none());
        transfer::stage(&file, &library(to.path()), &app(&before, to.path()), 0).unwrap();
        let mut got = staged(to.path(), &here, &EqState::default(), OpenAtLogin::Off).unwrap();
        got.prefs.migrate();
        got.prefs.open_account(&key);
        assert_eq!((got.prefs.zoom, got.prefs.lyric_sweep, got.prefs.top_nav), (95, crate::persist::LyricSweep::All, crate::persist::TopNav::Always));
        assert_eq!(got.prefs.account(), prefs.account());
        assert_eq!(got.prefs.scrobble_mode(&key), ScrobbleMode::ListenBrainz);
        assert_eq!(got.prefs.listenbrainz_tokens, here.listenbrainz_tokens);
        assert_eq!(got.prefs.volume, 12.0, "the volume stays this computer's");
        assert!(got.eq.enabled && got.eq.profile().preamp == -4.0);
        assert_eq!(got.login, OpenAtLogin::Hidden);
    }

    #[test]
    fn the_confirmation_says_what_a_file_replaces_and_what_stays() {
        let file = |version: u32| SettingsFile::parse(&format!(r#"{{"format": "navia-settings", "version": {version}, "settings": {{}}}}"#)).unwrap();
        let own = import_text(&file(99), "a.json", true);
        assert!(own.contains("“a.json”") && own.contains("will be merged") && own.contains("newer Navia"));
        let other = import_text(&file(1), "a.json", false);
        assert!(other.contains("from another account") && other.contains("equalizer presets") && !other.contains("newer Navia"));
    }
}
