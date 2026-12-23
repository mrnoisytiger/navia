//! Song lists by row: a list's order as cheap row ids, and the rows on demand, so a UI's memory
//! doesn't grow with the library.

use rusqlite::params_from_iter;

use super::Library;
use super::text::fts_query;
use crate::client::{Album, Artist, Song};
use super::browse::RankedArtist;
use crate::error::{Error, Result};

fn parse<T: serde::de::DeserializeOwned>(data: &str) -> Result<T> {
    serde_json::from_str(data).map_err(|e| Error::Sync(e.to_string()))
}

/// The order of a song list. Each has an index, so a full list never sorts the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SongOrder {
    MostPlayed,
    Title,
    Artist,
    Album,
    Year,
    Duration,
    /// Newest first, by the server's `created` date.
    Added,
}

impl SongOrder {
    pub(crate) fn clause(self) -> &'static str {
        match self {
            SongOrder::MostPlayed => "s.play_count DESC, s.sort_name",
            SongOrder::Title => "s.sort_name",
            SongOrder::Artist => "s.artist_key, s.sort_name",
            SongOrder::Album => "s.album_key, s.album_id, s.disc, s.track",
            SongOrder::Year => "s.year DESC, s.sort_name",
            SongOrder::Duration => "s.duration DESC, s.sort_name",
            SongOrder::Added => "s.created DESC, s.sort_name",
        }
    }

    /// whether the list comes back largest or newest first.
    pub fn descending(self) -> bool {
        matches!(self, SongOrder::MostPlayed | SongOrder::Year | SongOrder::Duration | SongOrder::Added)
    }
}

/// a song table's column, sorted the way the Songs page orders its songs: text by the server's
/// sort name, an album in track order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SongColumn {
    Title,
    Artist,
    Album,
    Genre,
    Year,
    Duration,
    Added,
    Plays,
}

impl SongColumn {
    /// the column's key, then what breaks ties, which stays ascending in both directions.
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            SongColumn::Title => ("s.sort_name", ""),
            SongColumn::Artist => ("s.artist_key", "s.sort_name"),
            SongColumn::Album => ("s.album_key", "s.album_id, s.disc, s.track"),
            SongColumn::Genre => ("navia_sort_key(coalesce(json_extract(s.data, '$.genre'), ''))", "s.sort_name"),
            SongColumn::Year => ("s.year", ""),
            SongColumn::Duration => ("s.duration", ""),
            SongColumn::Added => ("s.created", ""),
            SongColumn::Plays => ("s.play_count", ""),
        }
    }
}

/// how recently a song was heard: this session, its last play, or skipped lately, whichever is strongest.
fn recency_of(id: &str, played: Option<&str>, heard: &std::collections::HashSet<String>, tired: &std::collections::HashMap<String, crate::engine::fatigue::Fatigue>, now_ms: u64) -> f32 {
    crate::queue_order::recency(heard.contains(id), played.and_then(crate::dates::parse_iso8601_ms), now_ms).max(tired.get(id).map_or(0.0, |f| f.recency()))
}

// Reuse the same parameters for both tables, and keep local-only batches on the fast path.
fn song_rows_sql(column: &str, chunk: &[u32]) -> String {
    let holders = vec!["?"; chunk.len()].join(",");
    let mut sql = format!("SELECT rowid, {column} FROM song WHERE rowid IN ({holders})");
    if chunk.iter().any(|r| *r > i32::MAX as u32) {
        let keys = (1..=chunk.len()).map(|n| format!("?{n}")).collect::<Vec<_>>().join(",");
        sql.push_str(&format!(" UNION ALL SELECT rowid, {column} FROM external_song WHERE rowid IN ({keys})"));
    }
    sql
}

impl Library {
    /// Row ids of every song in order, filtered by a search string when given. Rows come from
    /// [`Self::songs_by_rowid`].
    pub fn song_order(&self, order: SongOrder, filter: Option<&str>) -> Result<Vec<u32>> {
        let clause = order.clause();
        let fts = filter.filter(|f| !f.trim().is_empty()).and_then(fts_query);
        self.read(|c| {
            let mut out = Vec::new();
            if let Some(fts) = &fts {
                let sql = format!("SELECT s.rowid FROM fts_song f JOIN song s ON s.rowid = f.rowid WHERE fts_song MATCH ?1 ORDER BY {clause}");
                let mut st = c.prepare_cached(&sql)?;
                let rows = st.query_map([fts], |r| r.get::<_, i64>(0))?;
                for row in rows {
                    out.push(row? as u32);
                }
            } else {
                let sql = format!("SELECT s.rowid FROM song s ORDER BY {clause}");
                let mut st = c.prepare_cached(&sql)?;
                let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
                for row in rows {
                    out.push(row? as u32);
                }
            }
            Ok(out)
        })
    }

    /// sorts a table's songs by a column: the places of `rowids` in sorted order. ties keep the
    /// order given, and songs the library doesn't have stay at the end in their order.
    pub fn sort_song_rows(&self, rowids: &[u32], column: SongColumn, ascending: bool) -> Result<Vec<usize>> {
        self.sorted_places("s.rowid = j.value", &serde_json::to_string(rowids).unwrap_or_default(), column, ascending)
    }

    /// [`Self::sort_song_rows`] for song ids.
    pub fn sort_song_ids(&self, ids: &[String], column: SongColumn, ascending: bool) -> Result<Vec<usize>> {
        self.sorted_places("s.id = j.value", &serde_json::to_string(ids).unwrap_or_default(), column, ascending)
    }

    fn sorted_places(&self, join: &str, list: &str, column: SongColumn, ascending: bool) -> Result<Vec<usize>> {
        let (key, ties) = column.keys();
        let direction = if ascending { "" } else { " DESC" };
        let ties = if ties.is_empty() { String::new() } else { format!("{ties}, ") };
        let sql = format!("SELECT j.key FROM json_each(?1) j LEFT JOIN song s ON {join} ORDER BY s.rowid IS NULL, {key}{direction}, {ties}j.key");
        self.read(|c| {
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map([list], |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row? as usize);
            }
            Ok(out)
        })
    }

    /// Songs whose title has every word of `words` as a prefix, at most `limit`, most played
    /// first. Candidates for [`crate::lanyard::matching`].
    pub fn songs_titled(&self, words: &str, limit: u32) -> Result<Vec<(u32, Song)>> {
        let Some(fts) = fts_query(words) else { return Ok(Vec::new()) };
        let rowids = self.read(|c| {
            let mut st = c.prepare_cached("SELECT s.rowid FROM fts_song f JOIN song s ON s.rowid = f.rowid WHERE fts_song MATCH ?1 ORDER BY s.play_count DESC, s.rowid LIMIT ?2")?;
            let rows = st.query_map(rusqlite::params![format!("title : ({fts})"), limit], |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row? as u32);
            }
            Ok(out)
        })?;
        self.songs_by_rowid(&rowids)
    }

    pub fn songs_titled_by(&self, title: &str, artist: &str, limit: u32) -> Result<Vec<(u32, Song)>> {
        let (Some(title), Some(artist)) = (fts_query(title), fts_query(artist)) else { return Ok(Vec::new()) };
        let rowids = self.read(|c| {
            let mut st = c.prepare_cached("SELECT s.rowid FROM fts_song f JOIN song s ON s.rowid = f.rowid WHERE fts_song MATCH ?1 ORDER BY s.play_count DESC, s.rowid LIMIT ?2")?;
            let rows = st.query_map(rusqlite::params![format!("title : ({title}) AND artist : ({artist})"), limit], |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row? as u32);
            }
            Ok(out)
        })?;
        self.songs_by_rowid(&rowids)
    }

    pub fn songs_with_isrc(&self, isrcs: &[String]) -> Result<Vec<(u32, Song, String)>> {
        let wanted: Vec<String> = isrcs.iter().map(|i| i.trim().to_ascii_uppercase()).filter(|i| !i.is_empty()).collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let found = self.read(|c| {
            let holders = vec!["?"; wanted.len()].join(",");
            let sql = format!(
                "SELECT s.rowid, s.data, i.isrc FROM song_isrc i JOIN song s ON s.rowid = i.song \
                 WHERE i.isrc IN ({holders}) ORDER BY s.play_count DESC, s.rowid"
            );
            let mut st = c.prepare(&sql)?;
            let rows = st.query_map(params_from_iter(wanted.iter()), |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })?;
        let mut out = Vec::with_capacity(found.len());
        for (rowid, data, isrc) in found {
            let song: Song = serde_json::from_str(&data).map_err(|e| Error::Sync(e.to_string()))?;
            out.push((rowid, song, isrc));
        }
        Ok(out)
    }

    /// songs carrying any of these recording MBIDs (`musicBrainzId` on the stored song), most played
    /// first, each with the MBID it matched in lowercase. one pass over the songs.
    pub fn songs_with_mbid(&self, mbids: &[String]) -> Result<Vec<(u32, Song, String)>> {
        let wanted: Vec<String> = mbids.iter().map(|m| m.trim().to_ascii_lowercase()).filter(|m| !m.is_empty()).collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let found = self.read(|c| {
            let holders = vec!["?"; wanted.len()].join(",");
            let sql = format!(
                "SELECT rowid, data, lower(json_extract(data, '$.musicBrainzId')) AS m FROM song \
                 WHERE m IN ({holders}) ORDER BY play_count DESC, rowid"
            );
            let mut st = c.prepare(&sql)?;
            let rows = st.query_map(params_from_iter(wanted.iter()), |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })?;
        let mut out = Vec::with_capacity(found.len());
        for (rowid, data, mbid) in found {
            let song: Song = serde_json::from_str(&data).map_err(|e| Error::Sync(e.to_string()))?;
            out.push((rowid, song, mbid));
        }
        Ok(out)
    }

    /// What the Songs filters read about every song, read once and kept until the library is written to again. Reads
    /// in chunks, so other readers wait at most one chunk.
    pub fn song_filters(&self) -> Result<std::sync::Arc<crate::song_filters::FilterIndex>> {
        let version = self.version();
        if let Some((v, index)) = self.inner.song_filters.lock().expect("song filters cache").as_ref()
            && *v == version
        {
            return Ok(index.clone());
        }
        let mut index = crate::song_filters::FilterIndex::default();
        let settings = crate::capabilities::ServerSettings::stored(self);
        index.ratings_off = settings.as_ref().is_some_and(|s| s.ratings_off());
        index.favorites_off = settings.as_ref().is_some_and(|s| s.favorites_off());
        self.each_row("song", |rowid, song: Song| index.add(rowid, &song))?;
        let index = std::sync::Arc::new(index);
        *self.inner.song_filters.lock().expect("song filters cache") = Some((version, index.clone()));
        Ok(index)
    }

    /// every row of a table, parsed. it reads in short steps, so nothing else waits for a whole library.
    fn each_row<T: serde::de::DeserializeOwned>(&self, table: &str, mut each: impl FnMut(u32, T)) -> Result<()> {
        let sql = format!("SELECT rowid, data FROM {table} WHERE rowid > ?1 ORDER BY rowid LIMIT 2000");
        let mut after = -1i64;
        loop {
            let chunk: Vec<(i64, String)> = self.read(|c| {
                let mut st = c.prepare_cached(&sql)?;
                let rows = st.query_map([after], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            })?;
            let Some(last) = chunk.last() else { return Ok(()) };
            after = last.0;
            for (rowid, data) in &chunk {
                each(*rowid as u32, parse(data)?);
            }
        }
    }

    pub fn release_filter_indexes(&self) {
        *self.inner.song_filters.lock().expect("song filters cache") = None;
        *self.inner.artist_filters.lock().expect("artist filters cache") = None;
        *self.inner.album_filters.lock().expect("album filters cache") = None;
    }

    pub fn album_filters(&self) -> Result<std::sync::Arc<crate::album_filters::AlbumFilterIndex>> {
        let version = self.version();
        if let Some((v, index)) = self.inner.album_filters.lock().expect("album filters cache").as_ref()
            && *v == version
        {
            return Ok(index.clone());
        }
        let mut index = crate::album_filters::AlbumFilterIndex::default();
        index.favorites_off = self.favorites_off();
        let mut names = std::collections::HashMap::new();
        self.each_row("album", |rowid, album: Album| index.add(rowid, &album, &mut names))?;
        let index = std::sync::Arc::new(index);
        *self.inner.album_filters.lock().expect("album filters cache") = Some((version, index.clone()));
        Ok(index)
    }

    /// reads each album's song qualities for its Quality filter, once per index.
    pub fn read_album_qualities(&self, index: &crate::album_filters::AlbumFilterIndex) -> Result<()> {
        if index.qualities.get().is_some() {
            return Ok(());
        }
        let albums: std::collections::HashMap<String, u32> = self.read(|c| {
            let mut st = c.prepare_cached("SELECT id, rowid FROM album")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u32)))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })?;
        let mut found = std::collections::HashMap::with_capacity(albums.len());
        self.each_row("song", |_, song: crate::album_filters::AlbumSong| {
            if let Some(&album) = song.album_id.as_ref().and_then(|id| albums.get(id)) {
                *found.entry(album).or_insert(0) |= song.tier();
            }
        })?;
        let _ = index.qualities.set(found);
        Ok(())
    }

    pub(crate) fn albums_fitting(&self, filters: &crate::song_filters::FilterState, now_ms: u64) -> Result<std::collections::HashSet<u32>> {
        use crate::song_filters::FilterId;
        let index = self.album_filters()?;
        if filters.is_set(FilterId::Quality) {
            self.read_album_qualities(&index)?;
        }
        let downloaded = if filters.is_set(FilterId::Downloaded) { self.downloaded_album_rowids()? } else { Default::default() };
        Ok(index.matching(filters, &crate::song_filters::MatchContext { downloaded: &downloaded, now_ms }))
    }

    pub fn artist_filters(&self) -> Result<std::sync::Arc<crate::artist_filters::ArtistFilterIndex>> {
        let version = self.version();
        if let Some((v, index)) = self.inner.artist_filters.lock().expect("artist filters cache").as_ref()
            && *v == version
        {
            return Ok(index.clone());
        }
        let mut b = crate::artist_filters::ArtistFilterBuilder::default();
        self.each_row("artist", |_, artist: Artist| b.add_artist(&artist))?;
        self.each_row("album", |_, album: Album| b.add_album(&album))?;
        self.each_row("song", |rowid, song: crate::artist_filters::SongCredits| b.add_song(rowid, &song))?;
        let mut index = b.finish();
        index.favorites_off = self.favorites_off();
        let index = std::sync::Arc::new(index);
        *self.inner.artist_filters.lock().expect("artist filters cache") = Some((version, index.clone()));
        Ok(index)
    }

    /// The Artists page, narrowed by the search text and the filters. Date Added counts back from
    /// `now_ms`.
    pub fn filtered_artists(&self, query: Option<&str>, filters: &crate::song_filters::FilterState, now_ms: u64) -> Result<Vec<RankedArtist>> {
        let mut artists = self.ranked_artists(query, None)?;
        if filters.is_empty() {
            return Ok(artists);
        }
        let index = self.artist_filters()?;
        let downloaded: std::collections::HashSet<u32> = if filters.is_set(crate::song_filters::FilterId::Downloaded) { self.downloaded_rowids()?.into_iter().collect() } else { Default::default() };
        let keep = index.matching(filters, &crate::song_filters::MatchContext { downloaded: &downloaded, now_ms });
        artists.retain(|a| keep.contains(&a.artist.id));
        Ok(artists)
    }

    /// The Songs list's row ids in order, narrowed by the search text and the filters. Date
    /// filters count back from `now_ms`.
    pub fn filtered_song_order(&self, order: SongOrder, query: Option<&str>, filters: &crate::song_filters::FilterState, now_ms: u64) -> Result<Vec<u32>> {
        let rowids = self.song_order(order, query)?;
        if filters.is_empty() {
            return Ok(rowids);
        }
        let index = self.song_filters()?;
        let downloaded: std::collections::HashSet<u32> = if filters.is_set(crate::song_filters::FilterId::Downloaded) { self.downloaded_rowids()?.into_iter().collect() } else { Default::default() };
        Ok(index.narrow(rowids, filters, &crate::song_filters::MatchContext { downloaded: &downloaded, now_ms }))
    }

    /// The songs for these row ids, in the order given. Unknown ids are left out.
    pub fn songs_by_rowid(&self, rowids: &[u32]) -> Result<Vec<(u32, Song)>> {
        let mut found = std::collections::HashMap::with_capacity(rowids.len());
        self.read(|c| {
            for chunk in rowids.chunks(500) {
                let mut st = c.prepare_cached(&song_rows_sql("data", chunk))?;
                let rows = st.query_map(params_from_iter(chunk.iter().map(|r| *r as i64)), |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?)))?;
                for row in rows {
                    let (rowid, data) = row?;
                    let song: Song = serde_json::from_str(&data).map_err(|e| Error::Sync(e.to_string()))?;
                    found.insert(rowid, song);
                }
            }
            Ok(())
        })?;
        Ok(rowids.iter().filter_map(|r| found.remove(r).map(|s| (*r, s))).collect())
    }

    /// Fewer Repeats' recency for each row id, in the order given. Songs in `heard` score 1, others
    /// go by their last-played date, raised a little for recent skips. Unknown rows count as never played.
    pub fn recency_by_rowid(&self, rowids: &[u32], heard: &std::collections::HashSet<String>, now_ms: u64) -> Result<Vec<f32>> {
        let mut found: std::collections::HashMap<u32, (String, Option<String>)> = std::collections::HashMap::with_capacity(rowids.len());
        self.read(|c| {
            for chunk in rowids.chunks(500) {
                let holders = vec!["?"; chunk.len()].join(",");
                let mut st = c.prepare_cached(&format!("SELECT rowid, id, played FROM song WHERE rowid IN ({holders})"))?;
                let rows = st.query_map(params_from_iter(chunk.iter().map(|r| *r as i64)), |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?;
                for row in rows {
                    let (rowid, id, played) = row?;
                    found.insert(rowid, (id, played));
                }
            }
            Ok(())
        })?;
        let tired = crate::engine::fatigue::load(self, now_ms as i64);
        Ok(rowids
            .iter()
            .map(|r| match found.get(r) {
                Some((id, played)) => recency_of(id, played.as_deref(), heard, &tired, now_ms),
                None => 0.0,
            })
            .collect())
    }

    /// [`Library::recency_by_rowid`] for song ids.
    pub fn recency_by_id(&self, ids: &[String], heard: &std::collections::HashSet<String>, now_ms: u64) -> Result<Vec<f32>> {
        let mut found: std::collections::HashMap<String, Option<String>> = std::collections::HashMap::with_capacity(ids.len());
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT played FROM song WHERE id = ?1")?;
            for id in ids {
                if !found.contains_key(id)
                    && let Some(played) = st.query_map([id], |r| r.get::<_, Option<String>>(0))?.next()
                {
                    found.insert(id.clone(), played?);
                }
            }
            Ok(())
        })?;
        let tired = crate::engine::fatigue::load(self, now_ms as i64);
        Ok(ids
            .iter()
            .map(|id| recency_of(id, found.get(id).cloned().flatten().as_deref(), heard, &tired, now_ms))
            .collect())
    }

    /// Row ids for song ids, in the order given. Unknown songs are left out.
    pub fn song_rowids(&self, ids: &[String]) -> Result<Vec<u32>> {
        self.read(|c| {
            let mut out = Vec::with_capacity(ids.len());
            let mut st = c.prepare_cached("SELECT rowid FROM song WHERE id = ?1 UNION ALL SELECT rowid FROM external_song WHERE id = ?1 LIMIT 1")?;
            for id in ids {
                if let Some(rowid) = st.query_map([id], |r| r.get::<_, i64>(0))?.next() {
                    out.push(rowid? as u32);
                }
            }
            Ok(out)
        })
    }

    /// Song ids for row ids, in the order given, repeats kept. Unknown rows are left out.
    pub fn song_ids_by_rowid(&self, rowids: &[u32]) -> Result<Vec<String>> {
        let mut found: std::collections::HashMap<u32, String> = std::collections::HashMap::with_capacity(rowids.len());
        self.read(|c| {
            for chunk in rowids.chunks(500) {
                let mut st = c.prepare_cached(&song_rows_sql("id", chunk))?;
                let rows = st.query_map(params_from_iter(chunk.iter().map(|r| *r as i64)), |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?)))?;
                for row in rows {
                    let (rowid, id) = row?;
                    found.insert(rowid, id);
                }
            }
            Ok(())
        })?;
        Ok(rowids.iter().filter_map(|r| found.get(r).cloned()).collect())
    }

    /// Durations in milliseconds for queued song IDs, including cached external tracks.
    pub fn durations_by_id(&self, ids: &[String]) -> Result<std::collections::HashMap<String, u64>> {
        let mut found = std::collections::HashMap::with_capacity(ids.len());
        self.read(|c| {
            for chunk in ids.chunks(500) {
                let holders = (1..=chunk.len()).map(|n| format!("?{n}")).collect::<Vec<_>>().join(",");
                let mut sql = format!("SELECT id, duration FROM song WHERE id IN ({holders})");
                if chunk.iter().any(|id| crate::external::provider(id).is_some()) {
                    sql.push_str(&format!(" UNION ALL SELECT e.id, json_extract(e.data, '$.duration')
                        FROM external_song e LEFT JOIN song s ON s.id = e.id
                        WHERE e.id IN ({holders}) AND coalesce(s.duration, 0) <= 0"));
                }
                let mut st = c.prepare_cached(&sql)?;
                let rows = st.query_map(params_from_iter(chunk.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))?;
                for row in rows {
                    let (id, duration) = row?;
                    if let Some(ms) = duration.filter(|d| *d > 0).and_then(|d| (d as u64).checked_mul(1000)) {
                        found.insert(id, ms);
                    }
                }
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// An album's songs with their row ids, in disc and track order.
    pub fn album_rows(&self, album_id: &str) -> Result<Vec<(u32, Song)>> {
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT rowid, data FROM song WHERE album_id = ?1 ORDER BY disc, track, sort_name")?;
            let rows = st.query_map([album_id], |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                let (rowid, data) = row?;
                out.push((rowid, serde_json::from_str(&data).map_err(|e| Error::Sync(e.to_string()))?));
            }
            Ok(out)
        })
    }

    /// Row ids of an artist's album songs, newest album first. A fallback for when the server's
    /// top songs are empty.
    pub fn artist_album_rowids(&self, artist_id: &str) -> Result<Vec<u32>> {
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT s.rowid FROM song s JOIN album a ON a.id = s.album_id WHERE a.artist_id = ?1
                 ORDER BY a.year DESC, a.sort_name, s.disc, s.track",
            )?;
            let rows = st.query_map([artist_id], |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row? as u32);
            }
            Ok(out)
        })
    }

    /// row ids of the songs whose main artist this is, on any album.
    pub fn main_artist_song_rowids(&self, artist_id: &str) -> Result<Vec<u32>> {
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT rowid FROM song WHERE artist_id = ?1 ORDER BY rowid")?;
            let rows = st.query_map([artist_id], |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row? as u32);
            }
            Ok(out)
        })
    }

    /// Row ids of the songs this user has starred, newest first when the server gave dates.
    pub fn starred_song_rowids(&self) -> Result<Vec<u32>> {
        self.read(|c| {
            let mut st = c.prepare_cached("SELECT rowid FROM song WHERE starred IS NOT NULL ORDER BY starred DESC, rowid")?;
            let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row? as u32);
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::MusicFolder;
    use crate::library::LibraryConfig;

    fn song(id: &str, title: &str, artist: &str, album: &str, plays: i64) -> Song {
        Song { id: id.into(), title: title.into(), artist: Some(artist.into()), album: Some(album.into()), album_id: Some(format!("al-{album}")), play_count: Some(plays), ..Default::default() }
    }

    #[test]
    fn order_filter_and_rows_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        lib.apply_songs("1", &cur, 3, &[song("a", "Zebra", "Bob", "Alpha", 1), song("b", "Apple", "Ann", "Beta", 5), song("c", "Mango", "Cal", "Gamma", 3)]).unwrap();

        let by_plays = lib.song_order(SongOrder::MostPlayed, None).unwrap();
        let songs = lib.songs_by_rowid(&by_plays).unwrap();
        assert_eq!(songs.iter().map(|(_, s)| s.id.as_str()).collect::<Vec<_>>(), ["b", "c", "a"]);

        let by_artist = lib.song_order(SongOrder::Artist, None).unwrap();
        let songs = lib.songs_by_rowid(&by_artist).unwrap();
        assert_eq!(songs[0].1.artist.as_deref(), Some("Ann"));

        let filtered = lib.song_order(SongOrder::Title, Some("mang")).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(lib.songs_by_rowid(&filtered).unwrap()[0].1.id, "c");
        assert!(lib.song_order(SongOrder::Title, Some("   ")).unwrap().len() == 3, "blank filter is no filter");

        let rowids = lib.song_rowids(&["c".to_string(), "missing".to_string(), "a".to_string()]).unwrap();
        assert_eq!(rowids.len(), 2);
        assert_eq!(lib.songs_by_rowid(&rowids).unwrap()[0].1.id, "c");
    }

    #[test]
    fn queue_lookups_keep_order_and_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&LibraryConfig { path: dir.path().join("lib.sqlite") }).unwrap();
        lib.replace_libraries(&[MusicFolder { id: "1".into(), name: "L".into() }]).unwrap();
        let cur = lib.begin_sync("1", None, false).unwrap();
        let timed = |id: &str, secs: Option<i64>| Song { duration: secs, ..song(id, id, "A", "B", 0) };
        lib.apply_songs("1", &cur, 3, &[timed("a", Some(200)), timed("b", None), timed("c", Some(61))]).unwrap();
        let rowids = lib.song_rowids(&["c".to_string(), "a".to_string()]).unwrap();
        let ids = lib.song_ids_by_rowid(&[rowids[0], 999_999, rowids[1], rowids[0]]).unwrap();
        assert_eq!(ids, ["c", "a", "c"], "unknown rows are left out, repeats kept");
        let durations = lib.durations_by_id(&["a".to_string(), "b".to_string(), "c".to_string(), "x".to_string()]).unwrap();
        assert_eq!(durations.get("a"), Some(&200_000));
        assert_eq!(durations.get("c"), Some(&61_000));
        assert!(!durations.contains_key("b") && !durations.contains_key("x"));
    }
}
