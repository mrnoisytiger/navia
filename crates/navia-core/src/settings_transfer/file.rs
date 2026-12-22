//! the settings file: what it holds, reading one safely and writing one out.

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Map, Value};

use super::registry::{Platform, VERSION, find};
use super::{equalizer, items, links, memory, migrate};
use crate::Result;
use crate::client::account_id::canonical;
use crate::client::same_user;
use crate::library::Library;

const FORMAT: &str = "navia-settings";
/// the sections this version reads. any other comes from a newer one.
pub(super) const SECTIONS: [&str; 7] = ["format", "version", "app", "exported_at", "settings", "equalizer", "account"];
/// far above any real one, which is mostly the play log.
const SIZE_MAX: u64 = 64 * 1024 * 1024;
/// one in this many of a file's songs and playlists has to be here for it to be this account's, when no id tells: most of a
/// library can be gone since. servers before 0.55 made a song's id from its path, so two can share a few.
const OWN_SHARE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    #[error("that file couldn't be read")]
    Unreadable,
    #[error("this isn't a Navia settings file")]
    NotSettings,
    #[error("this settings file is damaged")]
    Damaged,
}

/// a settings file, brought up to this version.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsFile {
    pub(super) root: Map<String, Value>,
    /// written by a newer Navia: what this one doesn't know stays out.
    pub newer: bool,
}

impl SettingsFile {
    pub fn read(path: &Path) -> std::result::Result<Self, ReadError> {
        let meta = std::fs::metadata(path).map_err(|_| ReadError::Unreadable)?;
        if !meta.is_file() || meta.len() > SIZE_MAX {
            return Err(ReadError::NotSettings);
        }
        let bytes = std::fs::read(path).map_err(|_| ReadError::Unreadable)?;
        Self::parse(&String::from_utf8_lossy(&bytes))
    }

    pub fn parse(text: &str) -> std::result::Result<Self, ReadError> {
        let text = text.trim_start_matches('\u{feff}');
        let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
            return Err(if text.contains(&format!("\"{FORMAT}\"")) { ReadError::Damaged } else { ReadError::NotSettings });
        };
        Self::from_root(root)
    }

    pub(super) fn from_root(mut root: Map<String, Value>) -> std::result::Result<Self, ReadError> {
        if root.get("format").and_then(Value::as_str) != Some(FORMAT) {
            return Err(ReadError::NotSettings);
        }
        let version = root.get("version").and_then(Value::as_u64).filter(|v| *v > 0).ok_or(ReadError::Damaged)?;
        if !root.get("settings").is_some_and(Value::is_object) {
            return Err(ReadError::Damaged);
        }
        migrate::upgrade(&mut root, version, migrate::STEPS);
        Ok(Self { root, newer: version > VERSION })
    }

    pub(super) fn new(app: Value, exported_at: String) -> Self {
        let mut root = Map::new();
        root.insert("format".into(), FORMAT.into());
        root.insert("version".into(), VERSION.into());
        root.insert("app".into(), app);
        root.insert("exported_at".into(), exported_at.into());
        Self { root, newer: false }
    }

    pub(super) fn account(&self) -> Option<&Map<String, Value>> {
        self.root.get("account")?.as_object()
    }

    /// the username it was saved for.
    pub fn username(&self) -> Option<&str> {
        self.account()?.get("username")?.as_str()
    }

    /// the id of the account it was saved for, where its server has one.
    fn account_id(&self) -> Option<String> {
        self.account()?.get("id")?.as_str().map(canonical)
    }

    /// whether it's this account's own. its id says so, whatever the name or address. without one on either side, the name
    /// and the file's songs and playlists do: their ids are random, so they're in this library only if it's the same server's.
    pub fn is_of(&self, username: &str, db: &Library) -> Result<bool> {
        if let (Some(theirs), Some(ours)) = (self.account_id(), db.meta(crate::accounts::META_ID)?) {
            return Ok(theirs == ours);
        }
        if !self.username().is_some_and(|user| same_user(user, username)) {
            return Ok(false);
        }
        let of = |section: &str| self.account().and_then(|a| a.get(section)).unwrap_or(&Value::Null);
        let songs = memory::song_ids(of("autoplay"));
        let playlists: HashSet<&str> = items::playlist_ids(of("items")).chain(links::playlist_ids(of("links"))).collect();
        let found = known(&songs, &db.song_ids()?) + known(&playlists, &db.playlist_ids()?);
        Ok(found > 0 && found * OWN_SHARE >= songs.len() + playlists.len())
    }

    /// another person's file without what is about them: their playlists, listening, friends and what they share.
    pub(super) fn without_the_person(&self) -> Self {
        let plain = |settings: &mut Value| {
            if let Some(map) = settings.as_object_mut() {
                // one this version doesn't know could be about them too.
                map.retain(|key, _| key == super::OUTPUT_KEY || find(key).is_some_and(|s| !s.personal));
            }
        };
        let mut root = self.root.clone();
        root.retain(|key, _| SECTIONS.contains(&key.as_str()));
        root.get_mut("settings").map(plain);
        if let Some(equalizer) = root.get_mut("equalizer").and_then(Value::as_object_mut) {
            equalizer::as_anothers(equalizer);
        }
        if let Some(account) = root.get_mut("account").and_then(Value::as_object_mut) {
            account.retain(|key, _| matches!(key.as_str(), "server" | "username" | "settings"));
            account.get_mut("settings").map(plain);
        }
        Self { root, newer: self.newer }
    }

    pub fn platform(&self) -> Option<Platform> {
        let id = self.root.get("app")?.get("platform")?.as_str()?;
        [Platform::Mac, Platform::Linux, Platform::Windows].into_iter().find(|p| p.id() == id)
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        lay_out(&Value::Object(self.root.clone()), 0, &mut out);
        out.push('\n');
        out
    }
}

/// how many of these a library has, also under the ids its server may have given them since.
fn known(ids: &HashSet<&str>, here: &HashSet<String>) -> usize {
    ids.iter().filter(|id| here.contains(**id) || here.contains(&canonical(id))).count()
}

/// JSON with a line per entry, and a list of plain values on one, so each play is one line.
fn lay_out(v: &Value, depth: usize, out: &mut String) {
    let plain = |v: &Value| !matches!(v, Value::Object(m) if !m.is_empty()) && !matches!(v, Value::Array(a) if !a.is_empty());
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    match v {
        Value::Object(map) if !map.is_empty() => {
            out.push('{');
            for (i, (key, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                line(out, depth + 1);
                out.push_str(&Value::from(key.as_str()).to_string());
                out.push_str(": ");
                lay_out(v, depth + 1, out);
            }
            line(out, depth);
            out.push('}');
        }
        Value::Array(list) if !list.iter().all(plain) => {
            out.push('[');
            for (i, v) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                line(out, depth + 1);
                lay_out(v, depth + 1, out);
            }
            line(out, depth);
            out.push(']');
        }
        v => out.push_str(&v.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_bad_file_says_what_is_wrong() {
        let cases = [
            ("", ReadError::NotSettings),
            ("not json", ReadError::NotSettings),
            ("[1, 2]", ReadError::NotSettings),
            (r#"{"volume": 80}"#, ReadError::NotSettings),
            (r#"{"format": "something-else", "version": 1, "settings": {}}"#, ReadError::NotSettings),
            (r#"{"format": "navia-settings", "version": 1, "settings": {"#, ReadError::Damaged),
            (r#"{"format": "navia-settings", "settings": {}}"#, ReadError::Damaged),
            (r#"{"format": "navia-settings", "version": 0, "settings": {}}"#, ReadError::Damaged),
            (r#"{"format": "navia-settings", "version": "1", "settings": {}}"#, ReadError::Damaged),
            (r#"{"format": "navia-settings", "version": 1, "settings": []}"#, ReadError::Damaged),
        ];
        for (text, problem) in cases {
            assert_eq!(SettingsFile::parse(text), Err(problem), "{text}");
        }
        assert!(!SettingsFile::parse("\u{feff}{\"format\": \"navia-settings\", \"version\": 1, \"settings\": {}}").unwrap().newer);
        assert!(SettingsFile::parse(r#"{"format": "navia-settings", "version": 9, "settings": {}}"#).unwrap().newer);
    }

    #[test]
    fn a_huge_or_missing_file_is_refused_unread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.json");
        std::fs::File::create(&path).unwrap().set_len(SIZE_MAX + 1).unwrap();
        assert_eq!(SettingsFile::read(&path), Err(ReadError::NotSettings));
        assert_eq!(SettingsFile::read(dir.path()), Err(ReadError::NotSettings));
        assert_eq!(SettingsFile::read(&dir.path().join("gone.json")), Err(ReadError::Unreadable));
    }

    #[test]
    fn the_text_reads_back_and_keeps_a_row_on_one_line() {
        let mut file = SettingsFile::new(json!({"platform": "linux"}), "2026-12-19T10:00:00Z".into());
        file.root.insert("settings".into(), json!({"a": {}, "b": [], "c": ["x", "y"], "quote\"d": "line\nbreak"}));
        file.root.insert("rows".into(), json!([["s1", 1, null], ["s2", 2, true]]));
        let text = file.text();
        assert_eq!(SettingsFile::parse(&text).unwrap(), file);
        assert!(text.contains("\n    [\"s1\",1,null],\n") && text.contains("\"c\": [\"x\",\"y\"]"), "{text}");
        assert_eq!(file.platform(), Some(Platform::Linux));
    }
}
