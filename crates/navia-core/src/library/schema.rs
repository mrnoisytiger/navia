//! SQLite schema and migrations. `PRAGMA user_version` holds the applied migration count.

use rusqlite::Connection;

use crate::error::Result;

const FTS_OPTIONS: &str = "content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2', prefix='2 3'";

/// Migrations in order. Never edit an entry once shipped; append a new one.
fn migrations() -> Vec<String> {
    vec![format!(
        "CREATE TABLE library (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL
        );
        CREATE TABLE artist (
            rowid INTEGER PRIMARY KEY,
            id TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            sort_name TEXT NOT NULL,
            album_count INTEGER NOT NULL DEFAULT 0,
            starred TEXT,
            content_hash TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX idx_artist_sort ON artist(sort_name);
        CREATE TABLE artist_library (
            artist_rowid INTEGER NOT NULL REFERENCES artist(rowid) ON DELETE CASCADE,
            library_id TEXT NOT NULL,
            generation INTEGER NOT NULL,
            PRIMARY KEY (artist_rowid, library_id)
        ) WITHOUT ROWID;
        CREATE INDEX idx_artist_library ON artist_library(library_id, generation);
        CREATE TABLE album (
            rowid INTEGER PRIMARY KEY,
            id TEXT NOT NULL UNIQUE,
            library_id TEXT NOT NULL,
            name TEXT NOT NULL,
            sort_name TEXT NOT NULL,
            artist TEXT,
            artist_id TEXT,
            year INTEGER,
            created TEXT,
            play_count INTEGER NOT NULL DEFAULT 0,
            played TEXT,
            starred TEXT,
            generation INTEGER NOT NULL,
            content_hash TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX idx_album_library ON album(library_id, generation);
        CREATE INDEX idx_album_sort ON album(sort_name);
        CREATE INDEX idx_album_artist ON album(artist_id);
        CREATE INDEX idx_album_created ON album(created);
        CREATE TABLE song (
            rowid INTEGER PRIMARY KEY,
            id TEXT NOT NULL UNIQUE,
            library_id TEXT NOT NULL,
            title TEXT NOT NULL,
            sort_name TEXT NOT NULL,
            album_id TEXT,
            artist_id TEXT,
            track INTEGER,
            disc INTEGER,
            year INTEGER,
            duration INTEGER,
            created TEXT,
            play_count INTEGER NOT NULL DEFAULT 0,
            played TEXT,
            starred TEXT,
            generation INTEGER NOT NULL,
            content_hash TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX idx_song_library ON song(library_id, generation);
        CREATE INDEX idx_song_album ON song(album_id, disc, track);
        CREATE INDEX idx_song_artist ON song(artist_id);
        CREATE INDEX idx_song_sort ON song(sort_name);
        CREATE INDEX idx_song_created ON song(created);
        CREATE VIRTUAL TABLE fts_artist USING fts5(name, {FTS_OPTIONS});
        CREATE VIRTUAL TABLE fts_album USING fts5(name, artist, {FTS_OPTIONS});
        CREATE VIRTUAL TABLE fts_song USING fts5(title, artist, album, album_artist, {FTS_OPTIONS});
        CREATE TABLE sync_state (
            library_id TEXT PRIMARY KEY,
            generation INTEGER NOT NULL DEFAULT 0,
            active INTEGER NOT NULL DEFAULT 0,
            phase TEXT NOT NULL DEFAULT 'artists',
            offset INTEGER NOT NULL DEFAULT 0,
            scan_marker TEXT,
            hold_removal INTEGER NOT NULL DEFAULT 0,
            pending_shrink INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);"
    ),
    // Local copy of playlists, and plays waiting to reach the server.
    "CREATE TABLE playlist (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        sort_name TEXT NOT NULL,
        song_count INTEGER NOT NULL DEFAULT 0,
        changed TEXT,
        readonly INTEGER NOT NULL DEFAULT 0,
        data TEXT NOT NULL
    );
    CREATE INDEX idx_playlist_sort ON playlist(sort_name);
    CREATE TABLE playlist_song (
        playlist_id TEXT NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        song_id TEXT NOT NULL,
        data TEXT NOT NULL,
        PRIMARY KEY (playlist_id, position)
    ) WITHOUT ROWID;
    CREATE INDEX idx_playlist_song_song ON playlist_song(song_id);
    CREATE TABLE unsent_play (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        song_id TEXT NOT NULL,
        played_at_ms INTEGER NOT NULL
    );".to_string(),
    // Song list sorting walks these instead of sorting the table for every page.
    "CREATE INDEX idx_song_plays ON song(play_count DESC, sort_name);
    CREATE INDEX idx_song_year ON song(year DESC, sort_name);
    CREATE INDEX idx_song_duration ON song(duration DESC, sort_name);
    CREATE INDEX idx_song_artist_name ON song(lower(coalesce(json_extract(data, '$.displayArtist'), json_extract(data, '$.artist'), '')), sort_name);
    CREATE INDEX idx_song_album_name ON song(lower(coalesce(json_extract(data, '$.album'), '')), album_id, disc, track);".to_string(),
    // Files kept for offline playback. Paths are relative to the downloads folder.
    "CREATE TABLE download (
        song_id TEXT PRIMARY KEY,
        path TEXT NOT NULL,
        size INTEGER NOT NULL,
        added_at INTEGER NOT NULL
    ) WITHOUT ROWID;".to_string(),
    // What each download was made as. Null means the original file.
    "ALTER TABLE download ADD COLUMN quality_format TEXT;
    ALTER TABLE download ADD COLUMN quality_kbps INTEGER;".to_string(),
    // This account's plays inside the Top Songs window, from the server's scrobble history.
    "CREATE TABLE recent_play (
        id INTEGER PRIMARY KEY,
        song_id TEXT NOT NULL,
        played_at INTEGER NOT NULL
    );
    CREATE INDEX idx_recent_play_time ON recent_play(played_at);".to_string(),
    // Library artists the server calls similar, kept for the local day they were asked on.
    "CREATE TABLE similar_artist (
        artist_id TEXT PRIMARY KEY,
        day INTEGER NOT NULL,
        similar TEXT NOT NULL
    ) WITHOUT ROWID;".to_string(),
    // Albums keep their disc titles: forget the last scan so the next sync reads them again.
    "DELETE FROM meta WHERE key = 'last_scan_marker';".to_string(),
    // Playlists and albums kept on the device, each with its songs as of its last sync.
    "CREATE TABLE synced_collection (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        since_ms INTEGER NOT NULL,
        complete INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (kind, id)
    ) WITHOUT ROWID;
    CREATE TABLE collection_song (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        song_id TEXT NOT NULL,
        PRIMARY KEY (kind, id, song_id),
        FOREIGN KEY (kind, id) REFERENCES synced_collection(kind, id) ON DELETE CASCADE
    ) WITHOUT ROWID;
    CREATE INDEX idx_collection_song_song ON collection_song(song_id);
    ALTER TABLE download ADD COLUMN single INTEGER NOT NULL DEFAULT 1;".to_string(),
    // The Autoplay play log, plus running counts per song and artist. `ended` stays null when
    // the app quit mid-song.
    "CREATE TABLE play_event (
        id INTEGER PRIMARY KEY,
        song_id TEXT NOT NULL,
        artist_id TEXT,
        session INTEGER NOT NULL,
        started_ms INTEGER NOT NULL,
        ended_ms INTEGER,
        heard_ms INTEGER,
        duration_ms INTEGER,
        ended TEXT,
        origin TEXT NOT NULL,
        mode TEXT
    );
    CREATE INDEX idx_play_event_session ON play_event(session, started_ms);
    CREATE INDEX idx_play_event_song ON play_event(song_id);
    CREATE TABLE song_stat (
        song_id TEXT PRIMARY KEY,
        completions INTEGER NOT NULL DEFAULT 0,
        early_skips INTEGER NOT NULL DEFAULT 0,
        late_skips INTEGER NOT NULL DEFAULT 0,
        last_completed_ms INTEGER,
        last_early_skip_ms INTEGER
    ) WITHOUT ROWID;
    CREATE TABLE artist_stat (
        artist_id TEXT PRIMARY KEY,
        completions INTEGER NOT NULL DEFAULT 0,
        early_skips INTEGER NOT NULL DEFAULT 0,
        late_skips INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;".to_string(),
    // Cached Deezer answers for Autoplay and Artist Radio, evicted least recently used first.
    "CREATE TABLE deezer_cache (
        key TEXT PRIMARY KEY,
        fetched_ms INTEGER NOT NULL,
        used_ms INTEGER NOT NULL,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX idx_deezer_cache_used ON deezer_cache(used_ms);".to_string(),
    // Smart transitions: each played song's measured start and end (`audio::edges`), as JSON,
    // with the analysis version and the file size it was measured from.
    "CREATE TABLE song_edges (
        song_id TEXT PRIMARY KEY,
        version INTEGER NOT NULL,
        size INTEGER,
        data TEXT NOT NULL
    ) WITHOUT ROWID;".to_string(),
    // an artist's top song ids as the server answered them, kept for the local day they were asked on.
    "CREATE TABLE top_songs (
        artist_id TEXT PRIMARY KEY,
        day INTEGER NOT NULL,
        ids TEXT NOT NULL
    ) WITHOUT ROWID;".to_string(),
    "CREATE TABLE song_isrc (isrc TEXT NOT NULL, song INTEGER NOT NULL, PRIMARY KEY (isrc, song)) WITHOUT ROWID;
    CREATE INDEX idx_song_isrc_song ON song_isrc(song);
    INSERT OR IGNORE INTO song_isrc(isrc, song) SELECT upper(trim(j.value)), s.rowid FROM song s, json_each(s.data, '$.isrc') j WHERE trim(j.value) <> '';
    CREATE TRIGGER song_isrc_insert AFTER INSERT ON song BEGIN
        INSERT OR IGNORE INTO song_isrc(isrc, song) SELECT upper(trim(j.value)), new.rowid FROM json_each(new.data, '$.isrc') j WHERE trim(j.value) <> '';
    END;
    CREATE TRIGGER song_isrc_update AFTER UPDATE OF data ON song BEGIN
        DELETE FROM song_isrc WHERE song = old.rowid;
        INSERT OR IGNORE INTO song_isrc(isrc, song) SELECT upper(trim(j.value)), new.rowid FROM json_each(new.data, '$.isrc') j WHERE trim(j.value) <> '';
    END;
    CREATE TRIGGER song_isrc_delete AFTER DELETE ON song BEGIN
        DELETE FROM song_isrc WHERE song = old.rowid;
    END;".to_string(),
    "CREATE TABLE playlist_source (
        playlist_id TEXT PRIMARY KEY,
        service TEXT NOT NULL,
        source_id TEXT NOT NULL,
        name TEXT NOT NULL DEFAULT '',
        owner_name TEXT NOT NULL DEFAULT '',
        owner_picture TEXT,
        profile_id TEXT,
        sync INTEGER NOT NULL DEFAULT 0,
        updated_ms INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE TABLE playlist_source_track (
        playlist_id TEXT NOT NULL,
        track_id TEXT NOT NULL,
        PRIMARY KEY (playlist_id, track_id)
    ) WITHOUT ROWID;".to_string(),
    "ALTER TABLE playlist_source ADD COLUMN two_way INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE playlist_source ADD COLUMN reviewed INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE playlist_sync_base (
        playlist_id TEXT NOT NULL,
        position INTEGER NOT NULL,
        remote_id TEXT,
        song_id TEXT,
        title TEXT NOT NULL DEFAULT '',
        artists TEXT NOT NULL DEFAULT '',
        album TEXT NOT NULL DEFAULT '',
        duration_ms INTEGER,
        isrc TEXT,
        hidden INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (playlist_id, position)
    ) WITHOUT ROWID;".to_string(),
    "ALTER TABLE playlist_source DROP COLUMN reviewed;
    ALTER TABLE playlist_source ADD COLUMN source_revision INTEGER;
    CREATE TABLE liked_sync_base (
        remote_id TEXT,
        song_id TEXT
    );
    CREATE INDEX liked_sync_base_remote ON liked_sync_base(remote_id);
    UPDATE playlist_source SET sync = 0, two_way = 0 WHERE source_id = 'liked';".to_string(),
    "CREATE TABLE not_recommended (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        name TEXT NOT NULL DEFAULT '',
        artist TEXT NOT NULL DEFAULT '',
        version TEXT NOT NULL DEFAULT '',
        added_at INTEGER NOT NULL,
        PRIMARY KEY (kind, id)
    ) WITHOUT ROWID;".to_string(),
    // which source a kept top songs answer is for, so a changed setting asks again.
    "ALTER TABLE top_songs ADD COLUMN source TEXT NOT NULL DEFAULT 'server';".to_string(),
    // favorites taken off while Liked Songs is two-way: only these unlike on Spotify. they are
    // recorded where the cause is known (extras.rs), so a sync's own updates never count.
    "CREATE TABLE liked_unstarred (song_id TEXT PRIMARY KEY) WITHOUT ROWID;
    CREATE TRIGGER liked_unstarred_drop AFTER UPDATE OF starred ON song
        WHEN OLD.starred IS NULL AND NEW.starred IS NOT NULL
        BEGIN DELETE FROM liked_unstarred WHERE song_id = NEW.id; END;".to_string(),
    "DROP TRIGGER IF EXISTS liked_unstarred_add;".to_string(),
    // the version key now folds accents, "&" and a leading "the", and reads the main artist out of a joined credit, so
    // hidden songs are keyed again from what was stored and stay hidden.
    "UPDATE not_recommended SET version = navia_version_key(name, artist) WHERE kind = 'song';".to_string(),
    // names sort with their numbers by value ("Track 2" before "Track 10"): every sort name becomes a natural key.
    "UPDATE artist SET sort_name = navia_sort_key(sort_name);
    UPDATE album SET sort_name = navia_sort_key(sort_name);
    UPDATE song SET sort_name = navia_sort_key(sort_name);
    UPDATE playlist SET sort_name = navia_sort_key(name);
    DROP INDEX IF EXISTS idx_song_artist_name;
    DROP INDEX IF EXISTS idx_song_album_name;".to_string(),
    // Apple Music's art for library artists and albums (`apple_music::art`): the match and the art's addresses as JSON,
    // with when they were last asked for.
    "CREATE TABLE apple_art (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        checked_ms INTEGER NOT NULL,
        data TEXT NOT NULL,
        PRIMARY KEY (kind, id)
    ) WITHOUT ROWID;".to_string(),
    // what's kept of Autoplay's offers across launches (`engine::offers`): the songs they showed, and the rows the
    // listener passed over. it replaces the per-anchor list kept in `meta`.
    "CREATE TABLE autoplay_shown (
        song_id TEXT PRIMARY KEY,
        lead TEXT NOT NULL,
        shown_ms INTEGER NOT NULL,
        mode TEXT NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX idx_autoplay_shown_at ON autoplay_shown(shown_ms);
    CREATE TABLE autoplay_passed (song_id TEXT NOT NULL, at_ms INTEGER NOT NULL);
    CREATE INDEX idx_autoplay_passed_at ON autoplay_passed(at_ms);
    DELETE FROM meta WHERE key = 'autoplay_recent';".to_string(),
    // the songs Autoplay suggested become a list of the last 200 in the order they were, with their Spotify ids.
    "ALTER TABLE autoplay_shown ADD COLUMN place INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE autoplay_shown ADD COLUMN track TEXT;
    UPDATE autoplay_shown SET place = (SELECT count(*) FROM autoplay_shown b WHERE (b.shown_ms, b.song_id) <= (autoplay_shown.shown_ms, autoplay_shown.song_id));
    DELETE FROM autoplay_shown WHERE place <= (SELECT max(place) FROM autoplay_shown) - 200;
    DROP INDEX idx_autoplay_shown_at;
    CREATE INDEX idx_autoplay_shown_place ON autoplay_shown(place);".to_string(),
    // the artist and album orders' keys, in columns of their own: an index that calls a function of ours keeps 0.4.1 from
    // writing any song, when someone goes back to it. the triggers note the names it writes, for [`key_older_names`].
    format!("DROP INDEX IF EXISTS idx_song_artist_name;
    DROP INDEX IF EXISTS idx_song_album_name;
    ALTER TABLE song ADD COLUMN artist_key TEXT NOT NULL DEFAULT '';
    ALTER TABLE song ADD COLUMN album_key TEXT NOT NULL DEFAULT '';
    UPDATE song SET {SONG_KEYS};
    CREATE INDEX idx_song_artist_key ON song(artist_key, sort_name);
    CREATE INDEX idx_song_album_key ON song(album_key, album_id, disc, track);
    {}", older_name_triggers()),
    // a song of a two-way playlist whose file was missing on the server at the last sync.
    "ALTER TABLE playlist_sync_base ADD COLUMN away INTEGER NOT NULL DEFAULT 0;".to_string(),
    // without it every look at the favorites reads the whole song table.
    "CREATE INDEX idx_song_starred ON song(starred DESC, rowid) WHERE starred IS NOT NULL;".to_string(),
    "CREATE TABLE listenbrainz_queue (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        destination BLOB NOT NULL,
        payload TEXT NOT NULL
    );".to_string(),
    // Saved queues use u32 row ids. Reserve the upper half for songs outside the library.
    "CREATE TABLE external_song (
        rowid INTEGER PRIMARY KEY AUTOINCREMENT CHECK(rowid BETWEEN 2147483648 AND 4294967295),
        id TEXT NOT NULL UNIQUE,
        data TEXT NOT NULL
    );
    INSERT INTO sqlite_sequence(name, seq) VALUES('external_song', 2147483647);".to_string()]
}

const SONG_KEYS: &str = "artist_key = navia_sort_key(coalesce(json_extract(data, '$.displayArtist'), json_extract(data, '$.artist'), '')), album_key = navia_sort_key(coalesce(json_extract(data, '$.album'), ''))";
const NAMED: [&str; 4] = ["artist", "album", "song", "playlist"];
/// every sort key has this character and no plain name does.
const PLAIN_NAME: &str = "instr(sort_name, char(1)) = 0";
pub(crate) const OLDER_NAMES: &str = "older_names";

fn older_name_triggers() -> String {
    let note = format!("BEGIN INSERT INTO meta(key, value) SELECT '{OLDER_NAMES}', '1' WHERE NOT EXISTS (SELECT 1 FROM meta WHERE key = '{OLDER_NAMES}'); END;");
    NAMED
        .iter()
        .flat_map(|table| [("add", "INSERT"), ("change", "UPDATE OF sort_name")].map(|(name, on)| format!("CREATE TRIGGER {table}_plain_name_{name} AFTER {on} ON {table} WHEN instr(NEW.sort_name, char(1)) = 0 {note}")))
        .collect()
}

/// gives what an older version wrote here since its sort keys, and its hidden songs their version key.
fn key_older_names(conn: &mut Connection) -> Result<()> {
    conn.execute("UPDATE not_recommended SET version = navia_version_key(name, artist) WHERE kind = 'song' AND version <> navia_version_key(name, artist)", [])?;
    if !conn.query_row("SELECT EXISTS (SELECT 1 FROM meta WHERE key = ?1)", [OLDER_NAMES], |r| r.get(0))? {
        return Ok(());
    }
    let tx = conn.transaction()?;
    tx.execute(&format!("UPDATE song SET {SONG_KEYS} WHERE {PLAIN_NAME}"), [])?;
    for table in NAMED {
        tx.execute(&format!("UPDATE {table} SET sort_name = navia_sort_key(sort_name) WHERE {PLAIN_NAME}"), [])?;
    }
    tx.execute("DELETE FROM meta WHERE key = ?1", [OLDER_NAMES])?;
    Ok(tx.commit()?)
}

/// the functions migrations and orders use: `navia_sort_key` (the natural name key), `navia_version_key` (a song's
/// version key) and `navia_new_id` (the id an older one became, or null). no index or trigger may call them: an older version has neither and couldn't write its library.
pub(crate) fn register_functions(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("navia_sort_key", 1, flags, |ctx| Ok(super::text::sort_key(&ctx.get::<Option<String>>(0)?.unwrap_or_default())))?;
    conn.create_scalar_function("navia_version_key", 2, flags, |ctx| Ok(crate::autoplay::version_key(&ctx.get::<String>(0)?, &ctx.get::<String>(1)?)))?;
    conn.create_scalar_function("navia_new_id", 1, flags, |ctx| Ok(ctx.get_raw(0).as_str_or_null()?.and_then(crate::client::account_id::renewed)))?;
    Ok(())
}

/// Apply any migrations that haven't run. Each runs in its own transaction with its version
/// bump, so an interrupted upgrade leaves a clean earlier version.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    register_functions(conn)?;
    let applied: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in migrations().iter().enumerate().skip(applied as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    key_older_names(conn)
}

#[cfg(test)]
pub(crate) fn current_version() -> usize {
    migrations().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_16(path: &std::path::Path, with_dev_revision: bool) {
        let mut conn = Connection::open(path).unwrap();
        for (i, sql) in migrations().iter().take(16).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64).unwrap();
            tx.commit().unwrap();
        }
        if with_dev_revision {
            conn.execute_batch("ALTER TABLE playlist_source ADD COLUMN revision TEXT").unwrap();
        }
        conn.execute_batch(
            "INSERT INTO playlist (id, name, sort_name, data) VALUES ('p1', 'Road', 'road', '{}');
             INSERT INTO playlist_source (playlist_id, service, source_id, name, sync, two_way, reviewed) VALUES ('p1', 'spotify', 'abc', 'Road', 1, 1, 1);
             INSERT INTO playlist_source (playlist_id, service, source_id, name, sync) VALUES ('p2', 'spotify', 'liked', 'Liked', 1);
             INSERT INTO playlist_sync_base (playlist_id, position, remote_id, song_id) VALUES ('p1', 0, 'r1', 's1');",
        )
        .unwrap();
        if with_dev_revision {
            conn.execute_batch("UPDATE playlist_source SET revision = 'AAAAAw' WHERE playlist_id = 'p1'").unwrap();
        }
    }

    #[test]
    fn a_v16_library_with_imports_upgrades_and_opens() {
        for dev in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("l.sqlite");
            at_16(&path, dev);
            let db = crate::library::Library::open(&crate::library::LibraryConfig { path: path.clone() }).unwrap();
            drop(db);
            let conn = Connection::open(&path).unwrap();
            let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(version as usize, current_version());
            let row: (String, bool, bool, Option<i64>) = conn.query_row("SELECT source_id, sync, two_way, source_revision FROM playlist_source WHERE playlist_id = 'p1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
            assert_eq!(row, ("abc".into(), true, true, None));
            let liked: (bool, bool) = conn.query_row("SELECT sync, two_way FROM playlist_source WHERE playlist_id = 'p2'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!(liked, (false, false), "an old Liked Songs import is a plain playlist now");
            assert!(conn.prepare("SELECT reviewed FROM playlist_source").is_err(), "reviewed is gone");
            let base: i64 = conn.query_row("SELECT count(*) FROM playlist_sync_base", [], |r| r.get(0)).unwrap();
            assert_eq!(base, 1);
        }
    }

    #[test]
    fn stored_names_sort_with_their_numbers_by_value() {
        let mut conn = Connection::open_in_memory().unwrap();
        register_functions(&conn).unwrap();
        let all = migrations();
        let before = all.iter().position(|m| m.contains("SET sort_name = navia_sort_key(sort_name)")).unwrap();
        for sql in &all[..before] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", before as i64).unwrap();
        for (id, name) in [("a", "Vol. 10"), ("b", "Vol. 9"), ("c", "vol. 09")] {
            conn.execute("INSERT INTO artist (id, name, sort_name, content_hash, data) VALUES (?1, ?2, lower(?2), '', '{}')", [id, name]).unwrap();
        }
        migrate(&mut conn).unwrap();
        let order: Vec<String> = conn.prepare("SELECT name FROM artist ORDER BY sort_name").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(order, ["vol. 09", "Vol. 9", "Vol. 10"]);
    }

    #[test]
    fn an_older_version_can_write_here_and_its_names_are_keyed_after() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite");
        let mut conn = Connection::open(&path).unwrap();
        migrate(&mut conn).unwrap();
        let noted = |c: &Connection| c.query_row("SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'older_names')", [], |r| r.get::<_, bool>(0)).unwrap();
        conn.execute_batch("INSERT INTO library VALUES ('l', 'l'); INSERT INTO song(id, library_id, title, sort_name, generation, content_hash, data) VALUES ('s0', 'l', 'x', 'x' || char(1) || 'x', 0, '', '{}')").unwrap();
        assert!(!noted(&conn), "names with their keys are no older version's");

        // what 0.4.1 runs, without any function of ours.
        let older = Connection::open(&path).unwrap();
        for (id, title, artist, album) in [("s1", "track 10", "Zed 10", "B"), ("s2", "track 9", "Zed 9", "A"), ("s3", "gone", "Y", "Y")] {
            let data = serde_json::json!({ "id": id, "title": title, "artist": artist, "album": album }).to_string();
            older.execute("INSERT INTO song(id, library_id, title, sort_name, generation, content_hash, data) VALUES (?1, 'l', ?2, ?2, 0, '', ?3)", [id, title, &data]).unwrap();
        }
        older.execute("UPDATE song SET title = 'track 11', sort_name = 'track 11', data = json_set(data, '$.title', 'track 11') WHERE id = 's1'", []).unwrap();
        older.execute("DELETE FROM song WHERE id = 's3'", []).unwrap();
        older.execute_batch("INSERT INTO artist(id, name, sort_name, content_hash, data) VALUES ('a', 'Vol. 2', 'vol. 2', '', '{}'); INSERT INTO playlist(id, name, sort_name, data) VALUES ('p', 'Mix 2', 'mix 2', '{}'); INSERT INTO not_recommended(kind, id, name, artist, version, added_at) VALUES ('song', 's1', 'Halo', 'Beyoncé', 'halo|beyoncé', 1)").unwrap();
        assert!(noted(&older));

        migrate(&mut conn).unwrap();
        let list = |sql: &str| conn.prepare(sql).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect::<Vec<_>>();
        assert_eq!(list("SELECT id FROM song WHERE id <> 's0' ORDER BY sort_name"), ["s2", "s1"]);
        assert_eq!(list("SELECT id FROM song WHERE id <> 's0' ORDER BY artist_key, sort_name"), ["s2", "s1"]);
        assert_eq!(list("SELECT id FROM song WHERE id <> 's0' ORDER BY album_key"), ["s2", "s1"]);
        let key = |text: &str| super::super::text::sort_key(text);
        assert_eq!((list("SELECT sort_name FROM artist"), list("SELECT sort_name FROM playlist")), (vec![key("Vol. 2")], vec![key("Mix 2")]));
        assert_eq!(list("SELECT version FROM not_recommended"), [crate::autoplay::version_key("Halo", "Beyoncé")]);
        assert!(!noted(&conn));
    }

    #[test]
    fn hidden_songs_are_keyed_again_and_stay_hidden() {
        let mut conn = Connection::open_in_memory().unwrap();
        register_functions(&conn).unwrap();
        let all = migrations();
        let before = all.iter().position(|m| m.contains("navia_version_key(name, artist)")).unwrap();
        for sql in &all[..before] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", before as i64).unwrap();
        conn.execute_batch("INSERT INTO not_recommended(kind, id, name, artist, version, added_at) VALUES ('song', 's1', 'Halo (Live)', 'Beyoncé feat. Jay-Z', 'halo|beyoncé feat. jay-z', 1), ('artist', 'a1', 'X', '', '', 2)").unwrap();
        migrate(&mut conn).unwrap();
        let version: String = conn.query_row("SELECT version FROM not_recommended WHERE id = 's1'", [], |r| r.get(0)).unwrap();
        assert_eq!(version, crate::autoplay::version_key("Halo", "Beyonce"));
        let artist: String = conn.query_row("SELECT version FROM not_recommended WHERE id = 'a1'", [], |r| r.get(0)).unwrap();
        assert_eq!(artist, "");
    }
}
