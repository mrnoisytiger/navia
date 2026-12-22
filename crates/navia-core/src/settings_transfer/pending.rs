//! an import between the moment it is chosen and the start that applies it, the backup made before it, and what came
//! with a file that this app has no use for, kept for the next file it saves.

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::file::SECTIONS;
use super::registry::{EQUALIZER, ITEMS, OUTPUT, SETTINGS, find};
use super::{App, OUTPUT_KEY, Platform, SettingsFile, equalizer, export, items, links, memory};
use crate::Result;
use crate::audio::eq_model::EqState;
use crate::library::{Library, put_meta};
use crate::private_file;

const PENDING: &str = "pending-import.json";
const BACKUP: &str = "settings-before-import.json";
const CARRIED: &str = "carried-settings.json";
/// a newer version's extra data is kept only while it's small.
const CARRIED_MAX: usize = 1024 * 1024;

/// as [`SECTIONS`], within the account.
const ACCOUNT_SECTIONS: [&str; 7] = ["id", "server", "username", "settings", "items", "links", "autoplay"];

/// saves a backup of the settings here, then leaves `file` for the next start. nothing changes until then. the account's own
/// file makes this copy of the app like the one it came from. any other brings its settings only.
pub fn stage(file: &SettingsFile, db: &Library, app: &App, now_ms: i64) -> Result<()> {
    let key = app.account;
    let backup = export(db, app, now_ms)?;
    private_file::replace(&app.folder.join(BACKUP), backup.text().as_bytes())?;
    let own = file.is_of(app.username, db)?;
    let file = if own { file.clone() } else { file.without_the_person() };
    keep_rest(&file, app, key, own)?;
    let mut root = file.root;
    if let Some(account) = root.get_mut("account") {
        db.follow_ids_in(account)?;
    }
    // the account's library is open now and won't be when its settings are written.
    if let Some(Value::Object(items)) = root.get_mut("account").and_then(|a| a.get_mut("items")) {
        let playlists: HashSet<String> = db.playlist_ids()?;
        *items = items.iter().filter_map(|(name, v)| Some((name.clone(), items::known(name, v, &playlists)?))).collect();
    }
    let staged = json!({ "account": key, "username": app.username, "settings_done": false, "file": root });
    Ok(private_file::replace(&app.folder.join(PENDING), staged.to_string().as_bytes())?)
}

/// whether an import waits for this start. asked at every start, so it only looks for the file.
pub fn import_waiting(folder: &Path) -> bool {
    folder.join(PENDING).exists()
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// at start, before settings load: what to write where, in the app's own names and forms. `None` without an import.
/// `store` is what [`App::store`] would be.
pub fn staged_settings(folder: &Path, platform: Platform, store: &Value) -> Option<Vec<(String, Value)>> {
    let staged = read(&folder.join(PENDING))?;
    if staged.get("settings_done")?.as_bool()? {
        return None;
    }
    let key = staged.get("account")?.as_str()?;
    let file = SettingsFile::from_root(staged.get("file")?.as_object()?.clone()).ok()?.root;
    let mac = platform == Platform::Mac;
    let empty = Map::new();
    let map = |v: Option<&Value>| v.and_then(Value::as_object).cloned();
    let app_wide = map(file.get("settings")).unwrap_or_default();
    let account = file.get("account").and_then(Value::as_object).unwrap_or(&empty);
    let of_account = map(account.get("settings")).unwrap_or_default();
    let mut writes = Vec::new();
    for s in SETTINGS {
        let Some(slot) = s.slot(platform) else { continue };
        let values = if s.account { &of_account } else { &app_wide };
        let Some(value) = values.get(s.key).and_then(|v| s.kind.clean(v)) else { continue };
        writes.push((slot.name.replace("{account}", key), slot.codec.write(&value)));
        writes.extend(slot.marks.iter().map(|mark| (mark.to_string(), Value::Bool(true))));
    }
    let file_items = map(account.get("items")).unwrap_or_default();
    for (name, on_mac, on_desktop) in ITEMS {
        let slot = if mac { on_mac } else { on_desktop }.name.replace("{account}", key);
        if let Some(value) = file_items.get(*name).and_then(|v| items::stored(name, v, mac)) {
            writes.push((slot, value));
        }
    }
    let mut eq = EqState::from_json_text(super::stored_text(store, EQUALIZER).unwrap_or_default());
    if let Some(section) = file.get("equalizer").filter(|v| v.is_object()) {
        equalizer::import(&mut eq, section);
        writes.push((EQUALIZER.into(), Value::from(eq.to_json().to_string())));
    }
    if let Some(output) = app_wide.get(OUTPUT_KEY).and_then(|v| equalizer::import_output(&eq, v)) {
        writes.push((if mac { OUTPUT.0 } else { OUTPUT.1 }.into(), output));
    }
    Some(writes)
}

/// the app wrote [`staged_settings`]. the account's library has its part left.
pub fn staged_settings_done(folder: &Path) -> Result<()> {
    let path = folder.join(PENDING);
    if let Some(mut staged) = read(&path) {
        staged["settings_done"] = true.into();
        private_file::replace(&path, staged.to_string().as_bytes())?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finished {
    /// false when part of it couldn't be written. the backup is still there.
    pub complete: bool,
    /// two-way playlists or Liked Songs came in, which need their account connected.
    pub two_way: bool,
}

/// as the account's library opens, before anything reads its settings: applies the rest and clears the import away.
pub fn finish(folder: &Path, account_key: &str, db: &Library, now_ms: i64) -> Option<Finished> {
    let path = folder.join(PENDING);
    let staged = read(&path)?;
    if staged.get("account")?.as_str()? != account_key || !staged.get("settings_done")?.as_bool()? {
        return None;
    }
    let file = SettingsFile::from_root(staged.get("file")?.as_object()?.clone()).ok()?;
    let empty = Map::new();
    let account = file.account().unwrap_or(&empty);
    let mut done = Finished { complete: true, two_way: false };
    let mut failed = |what: &str, e: crate::Error| {
        tracing::warn!("settings import, {what}: {e}");
        done.complete = false;
    };
    if let Some(settings) = account.get("settings").and_then(Value::as_object)
        && let Err(e) = import_meta(db, settings)
    {
        failed("settings", e);
    }
    if let Some(section) = account.get("autoplay")
        && let Err(e) = memory::import(db, section, now_ms)
    {
        failed("Autoplay memory", e);
    }
    let mut two_way = false;
    if let Some(section) = account.get("links") {
        match links::import(db, section, staged.get("username").and_then(Value::as_str).unwrap_or_default()) {
            Ok(found) => two_way = found,
            Err(e) => failed("linked playlists", e),
        }
    }
    done.two_way = two_way;
    if let Err(e) = std::fs::remove_file(&path) {
        tracing::warn!("settings import left behind: {e}");
    }
    Some(done)
}

fn import_meta(db: &Library, settings: &Map<String, Value>) -> Result<()> {
    db.write_quiet(|tx| {
        for s in SETTINGS {
            let Some(slot) = &s.meta else { continue };
            match settings.get(s.key) {
                // nobody has chosen yet where the file is from.
                Some(Value::Null) if s.default().is_none() => put_meta(tx, slot.name, None)?,
                value => {
                    if let Some(value) = value.and_then(|v| s.kind.clean(v)) {
                        put_meta(tx, slot.name, slot.codec.write(&value).as_str())?;
                    }
                }
            }
        }
        Ok(())
    })
}

/// a setting this app can't use: another platform's, or one it doesn't know yet.
fn foreign(key: &str, platform: Platform) -> bool {
    key != OUTPUT_KEY && !super::registry::RETIRED.contains(&key) && find(key).is_none_or(|s| !s.applies_on(platform))
}

fn extend(into: &mut Value, key: &str, more: Map<String, Value>) {
    let map = into.as_object_mut().expect("an object");
    if let Value::Object(old) = map.entry(key).or_insert_with(|| json!({})) {
        old.extend(more);
    }
}

/// what an own file holds replaces what earlier ones left, another's is added.
fn keep_rest(file: &SettingsFile, app: &App, account_key: &str, own: bool) -> Result<()> {
    let rest = |from: &Map<String, Value>, keep: &dyn Fn(&str) -> bool| from.iter().filter(|(k, _)| keep(k)).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<String, Value>>();
    let settings = |of: Option<&Value>| of.and_then(Value::as_object).map(|m| rest(m, &|k| foreign(k, app.platform))).unwrap_or_default();
    let path = app.folder.join(CARRIED);
    let mut carried = read(&path).filter(Value::is_object).unwrap_or_else(|| json!({}));
    if own {
        carried = json!({ "accounts": carried.get("accounts").and_then(Value::as_object).map(|all| all.iter().filter(|(key, _)| *key != account_key).map(|(key, v)| (key.clone(), v.clone())).collect::<Map<String, Value>>()).unwrap_or_default() });
    }
    extend(&mut carried, "settings", settings(file.root.get("settings")));
    extend(&mut carried, "sections", rest(&file.root, &|k| !SECTIONS.contains(&k)));
    if let Some(account) = file.account() {
        let mut mine = carried.get("accounts").and_then(|a| a.get(account_key)).filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
        extend(&mut mine, "settings", settings(account.get("settings")));
        extend(&mut mine, "sections", rest(account, &|k| !ACCOUNT_SECTIONS.contains(&k)));
        extend(&mut carried, "accounts", Map::from_iter([(account_key.to_string(), mine)]));
    }
    let text = carried.to_string();
    if text.len() > CARRIED_MAX {
        tracing::warn!("settings import: {} bytes this app can't use weren't kept", text.len());
        return Ok(());
    }
    Ok(private_file::replace(&path, text.as_bytes())?)
}

/// puts back what earlier files held for other platforms and newer versions.
pub(super) fn add_carried(app: &App, account_key: &str, file: &mut SettingsFile) {
    let Some(carried) = read(&app.folder.join(CARRIED)) else { return };
    let fill = |into: &mut Map<String, Value>, from: Option<&Value>, may: &dyn Fn(&str) -> bool| {
        for (k, v) in from.and_then(Value::as_object).into_iter().flatten().filter(|(k, _)| may(k)) {
            into.entry(k.clone()).or_insert_with(|| v.clone());
        }
    };
    let settings = |k: &str| foreign(k, app.platform);
    if let Some(Value::Object(into)) = file.root.get_mut("settings") {
        fill(into, carried.get("settings"), &settings);
    }
    if let (Some(Value::Object(into)), Some(mine)) = (file.root.get_mut("account"), carried.get("accounts").and_then(|a| a.get(account_key))) {
        if let Some(Value::Object(into)) = into.get_mut("settings") {
            fill(into, mine.get("settings"), &settings);
        }
        fill(into, mine.get("sections"), &|k| !ACCOUNT_SECTIONS.contains(&k));
    }
    fill(&mut file.root, carried.get("sections"), &|k| !SECTIONS.contains(&k));
}
