//! A small view-model interface that knows nothing about Navidrome. `core_library.rs`
//! implements it over `navia-core`, and `sample.rs` provides sample data.

use std::sync::Arc;

use gpui::SharedString;

pub use navia_core::library::discography::ReleaseSection;
pub use navia_core::library::top::TopRange;

/// an artist's albums by section and the Latest Release, as indexes into `Library::albums`.
#[derive(Clone, Debug, Default)]
pub struct Discography {
    pub sections: Vec<(ReleaseSection, Vec<u32>)>,
    /// every album of every section in one list, newest first.
    pub newest: Vec<u32>,
    pub latest: Option<u32>,
}

/// "More by <album artist>" under an album. The artist and their other albums, newest first, as indexes.
#[derive(Clone, Debug)]
pub struct MoreBy {
    pub artist: u32,
    pub albums: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Song {
    pub id: SharedString,
    pub title: SharedString,
    pub artist: SharedString,
    pub album: SharedString,
    pub album_id: SharedString,
    pub genre: SharedString,
    pub year: u32,
    pub duration_s: u32,
    pub plays: u32,
    pub starred: bool,
    /// Whether the song is downloaded, which highlights its row.
    pub downloaded: bool,
    pub has_lyrics: bool,
    pub artists: Vec<SharedString>,
    /// the server's ids of `artists`, in the same order. empty when it names none.
    pub artist_ids: Vec<SharedString>,
    /// Cover ids of artist photos, in the same order as `artists`. Empty without photos.
    pub artist_art: Vec<SharedString>,
    /// The server flags it explicit (OpenSubsonic `explicitStatus`).
    pub explicit: bool,
    /// When it was added to the library, in Unix seconds. 0 when unknown.
    pub added: i64,
    /// Its disc on the album. 0 when the server doesn't say.
    pub disc: u32,
}

#[derive(Clone, Debug)]
pub struct LyricLine {
    pub start_ms: u32,
    pub text: SharedString,
    /// False when the server's lyrics have no timing, so every line has `start_ms` 0.
    pub synced: bool,
    pub end_ms: Option<u32>,
    pub timed: Option<std::sync::Arc<navia_core::lyrics::LyricLine>>,
    /// the line's bracketed backing vocals, shown smaller under it while current.
    pub backing: Option<SharedString>,
    pub backing_timed: Option<std::sync::Arc<navia_core::lyrics::LyricLine>>,
    pub voice: u32,
    /// the bracketed part comes before the main words, so it's sung, and filled, first.
    pub backing_first: bool,
    pub rtl: bool,
    pub layers: std::sync::Arc<[LyricLayer]>,
    pub seconds: Vec<Option<SharedString>>,
}

pub use navia_core::lyrics::LayerKind;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct LyricLayer {
    pub kind: LayerKind,
    pub lang: SharedString,
}

impl LyricLayer {
    pub fn key(&self) -> String {
        let kind = match self.kind {
            LayerKind::Translation => "translation",
            LayerKind::Pronunciation => "pronunciation",
        };
        format!("{kind}:{}", self.lang)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let (kind, lang) = key.split_once(':').unwrap_or((key, ""));
        let kind = match kind {
            "translation" => LayerKind::Translation,
            "pronunciation" => LayerKind::Pronunciation,
            _ => return None,
        };
        Some(Self { kind, lang: lang.to_string().into() })
    }

    pub fn in_lines(lines: &[LyricLine]) -> Vec<Self> {
        lines.iter().find(|l| !l.layers.is_empty()).map(|l| l.layers.to_vec()).unwrap_or_default()
    }

    pub fn language(&self) -> Option<String> {
        navia_core::lyrics::language_code(&self.lang)
    }

    pub fn native_name(&self) -> Option<&'static str> {
        navia_core::lyrics::native_language_name(&self.lang)
    }
}

impl LyricLine {
    pub fn second(&self, layer: Option<&LyricLayer>) -> Option<&SharedString> {
        let at = self.layers.iter().position(|l| Some(l) == layer)?;
        self.seconds.get(at)?.as_ref()
    }

    pub fn right(&self) -> bool {
        self.rtl != (self.voice > 0)
    }
}

#[derive(Clone, Debug)]
pub struct PlaylistSummary {
    pub id: SharedString,
    pub name: SharedString,
    /// The owner's username, empty when unknown.
    pub owner: SharedString,
    /// The server says this user can't change it, because it isn't theirs or it's smart.
    pub readonly: bool,
    /// A smart playlist, whose contents the server computes.
    pub smart: bool,
    /// Others on the server can see it.
    pub public: bool,
    /// The signed-in user owns it, or the owner is unknown. Admin rights don't count.
    pub mine: bool,
    /// the server's cover id, empty when it has none. it changes with the image.
    pub cover: SharedString,
}

/// Where a playlist is listed, by its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Yours, private or public, or a playlist whose owner is unknown.
    Mine,
    /// Someone else's public playlist.
    Shared,
    /// Someone else's private playlist, which only an admin sees. Listed only under All.
    Other,
}

impl Section {
    pub fn of(mine: bool, public: bool) -> Self {
        if mine {
            Section::Mine
        } else if public {
            Section::Shared
        } else {
            Section::Other
        }
    }
}

impl PlaylistSummary {
    pub fn section(&self) -> Section {
        Section::of(self.mine, self.public)
    }
}

/// Who is signed in, so the UI can show edit controls only where they'd work.
#[derive(Clone, Debug)]
pub struct Account {
    pub username: SharedString,
    /// Admins can edit playlists they don't own. `None` until the server answers.
    pub admin: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct Album {
    pub id: SharedString,
    pub name: SharedString,
    pub artist: SharedString,
    pub artist_id: Option<SharedString>,
    /// each album artist's name and id, for an album with more than one.
    pub credits: Vec<(SharedString, SharedString)>,
    pub year: u32,
    pub song_count: u32,
    pub duration_s: u32,
    pub genre: SharedString,
    /// When it was added to the library, in Unix seconds.
    pub added: i64,
    pub plays: u32,
    /// Last play by anyone, in Unix seconds. 0 if never played.
    pub last_played: i64,
    pub starred: bool,
    /// The server flags it explicit (OpenSubsonic `explicitStatus`).
    pub explicit: bool,
    /// Discs with their own names, from OpenSubsonic `discTitles`. Unnamed discs are left out.
    pub disc_titles: Vec<(u32, SharedString)>,
    /// The album's version as a label, like "Deluxe Edition". Never explicit or clean.
    pub edition: Option<SharedString>,
    /// Another album by the same artist has the same name, so cards show the edition to tell them apart.
    pub edition_on_card: bool,
    /// days since 1970, full dates only.
    pub release_day: Option<i64>,
}

impl Album {
    /// `today` in days since 1970.
    pub fn is_new_release(&self, today: i64) -> bool {
        self.release_day.is_some_and(|day| (0..navia_core::upcoming::NEW_RELEASE_DAYS).contains(&(today - day)))
    }
}

/// `navia_core::upcoming::UpcomingAlbum` for the shell.
#[derive(Clone, Debug, PartialEq)]
pub struct Upcoming {
    /// Deezer's album id.
    pub id: u64,
    pub title: SharedString,
    pub artist: SharedString,
    /// the library artist it was found for.
    pub artist_id: SharedString,
    /// the cover's key for `album_thumbnail`.
    pub cover: SharedString,
    /// `YYYY-MM-DD`.
    pub release_date: SharedString,
    /// local midnight of the release day, Unix seconds.
    pub release_moment: i64,
    /// songs announced in all.
    pub total: u32,
    pub explicit: bool,
}

/// `song` is the library's copy; without one it can't play.
#[derive(Clone, Debug, PartialEq)]
pub struct UpcomingTrack {
    pub title: SharedString,
    pub artist: SharedString,
    pub duration_s: u32,
    pub explicit: bool,
    pub song: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpcomingView {
    Loading,
    Missing,
    Upcoming(Upcoming, Vec<UpcomingTrack>),
    /// the server has it now: this library album's id.
    OnServer(SharedString),
}

#[derive(Clone, Debug)]
pub struct Artist {
    pub id: SharedString,
    pub name: SharedString,
    /// Cover id of the artist's own photo, for `album_thumbnail`. `None` shows the plain fallback.
    pub image: Option<SharedString>,
    pub plays: u32,
    pub starred: bool,
    pub performer: bool,
}

#[derive(Clone, Debug)]
pub struct ArtistInfo {
    pub biography: SharedString,
    pub similar: Vec<SharedString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Genre {
    pub name: SharedString,
    pub song_count: u32,
}

/// A genre on the Genres page. Its name as the server has it, its album count, and its covers
/// as indexes into `Library::albums`.
#[derive(Clone, Debug, Default)]
pub struct GenreEntry {
    pub name: SharedString,
    pub albums: u32,
    pub covers: Vec<u32>,
}

/// The Genres page. Top genres with up to three unrepeated covers each, every genre as a row,
/// and the remaining genres by album count for Search's tiles.
#[derive(Clone, Debug, Default)]
pub struct GenrePage {
    pub top: Vec<GenreEntry>,
    pub all: Vec<GenreEntry>,
    pub browse: Vec<GenreEntry>,
}

impl GenrePage {
    /// Builds the page from the core's, mapping covers to album indexes with `index` and dropping
    /// any it can't map.
    pub fn from_core(page: navia_core::library::genres::GenrePage, index: impl Fn(&navia_core::library::genres::GenreCover) -> Option<u32>) -> Self {
        let entry = |g: navia_core::library::genres::GenreEntry| GenreEntry { name: g.name.into(), albums: g.albums, covers: g.covers.iter().filter_map(&index).collect() };
        Self { top: page.top.into_iter().map(&entry).collect(), all: page.all.into_iter().map(&entry).collect(), browse: page.browse.into_iter().map(&entry).collect() }
    }
}

#[derive(Clone, Debug)]
pub struct AlbumTrack {
    /// Index into `songs`.
    pub song: u32,
    pub number: Option<u32>,
    pub disc: u32,
    pub hi_res: bool,
}

#[derive(Clone, Debug)]
pub struct PlaylistDetails {
    pub id: SharedString,
    pub name: SharedString,
    pub song_count: u32,
    pub duration_s: u32,
    pub description: SharedString,
    pub smart: bool,
    pub public: bool,
    /// Whether this user can edit the playlist or add to it. True for owners and admins.
    pub owned: bool,
    /// The signed-in user owns it, or the owner is unknown. Used for sections and Add to Playlist.
    pub mine: bool,
    /// The owner's name, for playlists that aren't yours. Empty when unknown.
    pub owner: SharedString,
    /// The smart playlist's rules, as Navidrome stores them.
    pub rules: Option<String>,
    /// The server says this user can't change its songs, or didn't say.
    pub readonly: bool,
}

impl PlaylistDetails {
    pub fn section(&self) -> Section {
        Section::of(self.mine, self.public)
    }
}

/// A playlist's default cover. The server's, either uploaded or its own grid, or a grid of the
/// playlist's album covers when the server has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistCover {
    /// Encoded image from the server.
    Server(Vec<u8>),
    /// Up to 4 distinct album ids to tile.
    Albums(Vec<SharedString>),
    /// Nothing to show, so a plain placeholder.
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RadioStation {
    pub id: SharedString,
    pub name: SharedString,
    pub url: SharedString,
    pub home_page_url: Option<SharedString>,
    /// the homepage's host without `www.`.
    pub home_host: Option<SharedString>,
    /// the server's cover id for it.
    pub cover_art: Option<SharedString>,
}

impl RadioStation {
    /// the thumb key of its picture: the server's cover, else its homepage's icon.
    pub fn art(&self) -> Option<SharedString> {
        (self.cover_art.is_some() || self.home_page_url.is_some()).then(|| format!("{}{}", crate::core_library::STATION_ART, self.id).into())
    }
}

/// The Home rows that follow recent taste. Artists and albums are indexes into the library's
/// lists, and songs are row ids.
#[derive(Clone, Debug, Default)]
pub struct HomeTaste {
    /// Artists with real plays, best first.
    pub artists: Vec<u32>,
    /// Albums with real plays, best first.
    pub albums: Vec<u32>,
    /// Today's "World of" artist.
    pub world_of: Option<u32>,
    pub on_repeat: Vec<u32>,
    pub back_in_rotation: Vec<u32>,
    /// "Because you've been playing <seed>", with the seed and similar artists.
    pub because: Option<(u32, Vec<u32>)>,
    /// Artist Radio stations, each a seed and its neighbors with photos, best seed first.
    pub stations: Vec<(u32, Vec<u32>)>,
    /// Essentials: played artists with enough top songs, best lately first.
    pub essentials: Vec<u32>,
    pub inspired: Vec<u32>,
}

/// One of today's mixes on For You.
#[derive(Clone, Debug, Default)]
pub struct MixInfo {
    /// The mix page's address, `artist:<id>` or `genre:<name>`.
    pub id: SharedString,
    pub genre: bool,
    /// The artist's or genre's name. The title is "<name> Mix".
    pub name: SharedString,
    /// Song row ids, in order.
    pub songs: Vec<u32>,
    pub duration_s: u32,
    /// Main artists in order of first appearance, for the "A, B, C and more" line.
    pub artists: Vec<SharedString>,
    pub covers: Vec<SharedString>,
    pub seed: Option<u32>,
}

/// Discover's For You. Albums are indexes into `Library::albums` and songs are row ids. Rows are
/// empty when the server has no data for them.
#[derive(Clone, Debug, Default)]
pub struct ForYouPage {
    pub mixes: Vec<MixInfo>,
    pub new_to_you: Vec<u32>,
    pub unplayed: Vec<u32>,
    pub forgotten: Vec<u32>,
    pub on_this_day: Vec<u32>,
    pub not_played_recently: Vec<u32>,
    pub top: Vec<TopRows>,
    /// today's mixes are still being made, so an empty page isn't final.
    pub loading: bool,
}

#[derive(Clone, Debug)]
pub struct TopRows {
    pub range: TopRange,
    pub songs: Vec<u32>,
    pub albums: Vec<u32>,
    pub artists: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct RoundupItem {
    pub id: SharedString,
    pub title: SharedString,
    pub sub: SharedString,
    pub art: Option<SharedString>,
    pub plays: u32,
    pub minutes: u32,
    pub duration: u32,
}

#[derive(Clone, Debug)]
pub struct RoundupPage {
    pub year: i32,
    pub banner: bool,
    pub complete: bool,
    pub plays: u32,
    pub minutes: u32,
    pub songs: u32,
    pub artists: u32,
    pub cards: Vec<navia_core::library::roundup::RoundupCard>,
    pub top_songs: Vec<RoundupItem>,
    pub top_artists: Vec<RoundupItem>,
    pub top_albums: Vec<RoundupItem>,
    pub months: Vec<(u32, RoundupItem)>,
    pub biggest_day: Option<(i64, u32, u32, RoundupItem)>,
    pub first: Option<(RoundupItem, i64)>,
    pub last: Option<(RoundupItem, i64)>,
    pub genres: Vec<(SharedString, f64)>,
    pub new_artists: u32,
    pub top_new_artists: Vec<RoundupItem>,
    pub streak: (u32, i64, i64, u32),
    pub active_days: u32,
    pub laps: u32,
    pub top_artist_song: Option<RoundupItem>,
    pub top_album_song: Option<RoundupItem>,
    pub top_genre_song: Option<RoundupItem>,
    pub top_new_artist_song: Option<RoundupItem>,
}

pub trait Library: Send + Sync + 'static {
    /// All songs, most played first.
    fn songs(&self) -> Arc<Vec<Song>>;
    /// Index into `songs` of the song to restore as now playing.
    fn now_playing(&self) -> Option<usize>;
    fn playlists(&self) -> Vec<PlaylistSummary>;
    /// The signed-in account, when there is one.
    fn account(&self) -> Option<Account> {
        None
    }
    /// The key that separates this account's local data from another's.
    fn account_key(&self) -> String {
        "local".to_string()
    }
    /// Encoded cover art for an album.
    fn album_artwork(&self, album_id: &str) -> Option<Vec<u8>>;
    /// Encoded art about `px` pixels on its long side. `id` is an album id or an artist photo id.
    fn album_thumbnail(&self, id: &str, px: u32) -> Option<Vec<u8>> {
        let _ = px;
        self.album_artwork(id)
    }
    fn artwork_is_placeholder(&self, id: &str) -> bool {
        let _ = id;
        false
    }
    /// the field of colors an artist's photo fills its page with. `None` for a placeholder.
    fn photo_field(&self, id: &str) -> Option<navia_core::artwork::PhotoField> {
        let bytes = self.album_thumbnail(id, navia_core::artwork::COVER_STEPS[0]).filter(|_| !self.artwork_is_placeholder(id))?;
        navia_core::artwork::page::photo_field(&image::load_from_memory(&bytes).ok()?.into_rgba8())
    }

    /// the frames of an animated cover; `key` is an album id or `pl:<playlist id>`. `None` for a still cover.
    fn animated_cover(&self, key: &str, px: u32) -> Option<navia_core::artwork::AnimatedArt> {
        let _ = (key, px);
        None
    }

    /// the window was put away: the search and filter indexes go and the database hands back its caches.
    fn release_hidden(&self) {}

    /// builds the search index ahead of a search, off the caller's thread.
    fn warm_search(&self) {}
    /// The cover for a playlist, about `px` pixels square.
    fn playlist_cover(&self, id: &str, _px: u32) -> PlaylistCover {
        let details = self.playlist_details();
        if !details.iter().any(|p| p.id.as_ref() == id) {
            return PlaylistCover::Empty;
        }
        let songs = self.songs();
        let songs: Vec<&Song> = self.playlist_songs(id).into_iter().filter_map(|i| songs.get(i as usize)).collect();
        match crate::art::first_distinct(songs.iter().map(|s| s.album_id.clone())) {
            albums if albums.is_empty() => PlaylistCover::Empty,
            albums => PlaylistCover::Albums(albums),
        }
    }
    /// Lyric lines in order, empty if the song has none. Every line at 0 means unsynced.
    fn lyrics(&self, song_id: &str) -> Vec<LyricLine>;
    fn chorus_ms(&self, _song_id: &str) -> Option<u32> {
        None
    }
    fn refreshed_lyrics(&self, _song_id: &str) -> Option<Vec<LyricLine>> {
        None
    }
    /// lyricists, else composers (OpenSubsonic `contributors`); empty when the server credits neither.
    fn lyrics_writers(&self, _song_id: &str) -> Vec<String> {
        Vec::new()
    }
    /// Every album, most played first. Empty until the library can answer.
    fn albums(&self) -> Arc<Vec<Album>> {
        Arc::default()
    }
    /// Every artist, most played first.
    fn artists(&self) -> Arc<Vec<Artist>> {
        Arc::default()
    }
    fn playlist_details(&self) -> Arc<Vec<PlaylistDetails>> {
        Arc::default()
    }
    /// Genres with the most songs first.
    fn genres(&self) -> Arc<Vec<Genre>> {
        Arc::default()
    }
    /// The Genres page, laid out by the core's rules. Sample data uses each album's genre and
    /// plays in place of recent taste.
    fn genre_page(&self) -> Arc<GenrePage> {
        use navia_core::library::genres::{GenreCover, GenreOverview, genre_page_of, sort_genres};
        let albums = self.albums();
        let mut by_name: std::collections::HashMap<SharedString, GenreOverview> = std::collections::HashMap::new();
        for (i, album) in albums.iter().enumerate() {
            if album.genre.trim().is_empty() {
                continue;
            }
            let g = by_name.entry(album.genre.clone()).or_insert_with(|| GenreOverview { name: album.genre.to_string(), albums: 0, taste: 0.0, taste_fallback: 0.0, played: false, covers: Vec::new() });
            g.albums += 1;
            g.taste += f64::from(album.plays);
            g.played |= album.plays > 0;
            g.covers.push(GenreCover { rowid: i as u32, id: album.id.to_string(), cover_art: album.id.to_string() });
        }
        let mut all: Vec<GenreOverview> = by_name.into_values().collect();
        for g in &mut all {
            g.covers.sort_by_key(|c| { let a = &albums[c.rowid as usize]; (std::cmp::Reverse(a.plays), std::cmp::Reverse(a.added)) });
        }
        sort_genres(&mut all);
        Arc::new(GenrePage::from_core(genre_page_of(&all), |c| Some(c.rowid)))
    }
    fn radio_stations(&self) -> Arc<Vec<RadioStation>> {
        Arc::default()
    }
    /// An album's tracks in disc and track order.
    fn album_tracks(&self, _album_id: &str) -> Vec<AlbumTrack> {
        Vec::new()
    }
    fn album_description(&self, _album_id: &str) -> SharedString {
        SharedString::default()
    }
    /// How many songs the stored copy of a playlist holds, including any not in the library.
    fn playlist_entry_count(&self, _playlist_id: &str) -> usize {
        0
    }
    fn playlist_loading(&self, _playlist_id: &str) -> bool {
        false
    }
    fn playlist_songs(&self, _playlist_id: &str) -> Vec<u32> {
        Vec::new()
    }
    /// the songs this device already has for a playlist, without asking the server.
    fn stored_playlist_songs(&self, playlist_id: &str) -> Vec<u32> {
        self.playlist_songs(playlist_id)
    }
    /// An artist's albums, as indexes into `albums`, newest first.
    fn artist_albums(&self, _artist_id: &str) -> Vec<u32> {
        Vec::new()
    }
    /// The artist's albums by release type as indexes into `albums`, newest first, without empty
    /// sections. `None` while it's being worked out. Sample data puts everything under Albums.
    fn artist_discography(&self, artist_id: &str, _external: bool, _albums: &mut Arc<Vec<Album>>) -> Option<Discography> {
        let own = self.artist_albums(artist_id);
        let latest = own.first().copied();
        Some(Discography { sections: if own.is_empty() { Vec::new() } else { vec![(ReleaseSection::Albums, own.clone())] }, newest: own, latest })
    }
    /// the artist's best-known songs, with duplicates removed, as indexes into `songs`. `None` while they're asked.
    fn artist_top_songs(&self, _artist_id: &str) -> Option<Vec<u32>> {
        Some(Vec::new())
    }
    /// asks for an artist's top songs ahead and keeps them for the day, for an artist about to be opened.
    fn artist_top_prefetch(&self, _artist_id: &str) {}
    fn essential_songs(&self, artist_id: &str) -> Vec<u32> {
        self.artist_top_songs(artist_id).unwrap_or_default()
    }
    /// All the artist's songs, when there are no top songs to play.
    fn artist_songs(&self, _artist_id: &str) -> Vec<u32> {
        Vec::new()
    }
    fn similar_songs(&self, _artist_id: &str) -> Vec<u32> {
        Vec::new()
    }
    fn artist_info(&self, _artist_id: &str) -> ArtistInfo {
        ArtistInfo { biography: SharedString::default(), similar: Vec::new() }
    }
    /// The artist page's Similar Artists as indexes into `artists`. Empty until the answer lands,
    /// or when there is none.
    fn similar_artists(&self, _artist_id: &str) -> Vec<u32> {
        Vec::new()
    }
    /// "More by <album artist>" under an album, or `None` to hide it.
    fn more_by(&self, _album_id: &str) -> Option<MoreBy> {
        None
    }
    /// Deezer's `rank` for an album's songs (song index to rank), only with the Deezer switch on; empty until the answer lands, and songs Deezer has no match for are left out.
    fn album_heat(&self, _album_id: &str) -> std::collections::HashMap<u32, u64> {
        std::collections::HashMap::new()
    }
    /// an empty answer (offline, or no match) is asked again each time the album opens, not kept for the session
    fn reask_missing_heat(&self, _album_id: &str) {}
    /// copyright lines or record labels, empty until the answer lands.
    fn album_footer(&self, _album_id: &str) -> Vec<SharedString> {
        Vec::new()
    }
    /// Apple Music's art for an artist or album at a size (`navia_core::apple_music::art`), asked for in the background.
    /// `None` until the answer lands, and when there's none to show.
    fn apple_art(&self, _ask: &navia_core::apple_music::art::ArtAsk) -> Option<navia_core::apple_music::art::AppleArt> {
        None
    }
    /// what shows for an artist or album, from memory only, for a page's first frame. `None` when nothing is known
    /// yet.
    fn apple_art_known(&self, _kind: navia_core::apple_music::art::ArtKind, _id: &str, _motion: bool, _tall: bool) -> Option<navia_core::apple_music::art::KnownArt> {
        None
    }
    /// looks an artist or album up in the background, without images, if nothing is known of it. the page is drawn
    /// again when it's done.
    fn apple_art_look_up(&self, _kind: navia_core::apple_music::art::ArtKind, _id: &str) {}
    fn apple_art_looking_up(&self, _kind: navia_core::apple_music::art::ArtKind, _id: &str) -> bool {
        false
    }
    /// keeps an artist's or album's record ready, without images, behind lookups someone is waiting for.
    fn apple_art_record_prefetch(&self, _kind: navia_core::apple_music::art::ArtKind, _id: &str) {}
    /// looks the art up and keeps its stills on disk in the background, behind lookups someone is waiting for.
    fn apple_art_prefetch(&self, _ask: &navia_core::apple_music::art::ArtAsk) {}
    /// keeps the records and playlists of the playing song's album and the next one's ready. a newer call replaces the
    /// ones still waiting.
    fn apple_art_ready_albums(&self, _playing: &str, _next: Option<&str>) {}
    /// `ask` has come back empty.
    fn apple_art_missed(&self, _ask: &navia_core::apple_music::art::ArtAsk) -> bool {
        false
    }
    /// whether Apple has the artist's own picture, from memory only, with its tone once read.
    fn apple_portrait_known(&self, _id: &str) -> Option<navia_core::apple_music::art::Portrait> {
        None
    }
    /// the artist's own picture filling a square `side` pixels a side, asked for in the background. `None` until it lands.
    fn apple_portrait(&self, _id: &str, _side: u32) -> Option<navia_core::apple_music::art::Portrait> {
        None
    }
    /// the artist's logo for a page without a banner, asked for in the background. `None` until it lands.
    fn apple_logo(&self, _id: &str, _side: u32) -> Option<navia_core::apple_music::art::ArtImage> {
        None
    }
    /// a motion video's kept file, or the download that keeps it, started when there's neither. ask when it starts
    /// playing, so only the variant played is kept. `None` until the download has begun.
    fn apple_motion_file(&self, _video: &navia_core::apple_music::art::MotionVideo) -> Option<navia_core::apple_music::motion::MotionFile> {
        None
    }
    /// empty until the answer lands.
    fn upcoming_for_artist(&self, _artist_id: &str) -> Vec<Upcoming> {
        Vec::new()
    }
    fn upcoming_home(&self) -> Vec<Upcoming> {
        Vec::new()
    }
    /// never asks Deezer.
    fn upcoming_matching(&self, _query: &str) -> Vec<Upcoming> {
        Vec::new()
    }
    fn upcoming_page(&self, _id: u64) -> UpcomingView {
        UpcomingView::Missing
    }
    /// Whether the server has sharing turned on.
    fn can_share(&self) -> bool {
        false
    }
    fn roundup_years(&self) -> Vec<i32> {
        Vec::new()
    }
    fn roundup_year(&self, _year: i32) -> Option<Arc<RoundupPage>> {
        None
    }
    fn roundup(&self) -> Option<Arc<RoundupPage>> {
        None
    }
    fn artist_picks(&self) -> Option<Arc<Vec<u32>>> {
        None
    }
    fn save_artist_picks(&self, _ids: &[String]) {}
    fn artist_picks_later(&self) {}
    fn for_you(&self) -> Arc<ForYouPage> {
        let albums = self.albums();
        let now = navia_core::library::taste::now_unix();
        let mut stale: Vec<u32> = (0..albums.len() as u32).filter(|i| { let a = &albums[*i as usize]; a.plays >= 3 && a.last_played > 0 && a.last_played < now - 90 * 86_400 }).collect();
        stale.sort_by_key(|i| albums[*i as usize].last_played);
        stale.truncate(20);
        Arc::new(ForYouPage { not_played_recently: stale, ..Default::default() })
    }
    fn set_home_on_screen(&self, _on: bool) {}
    fn recommendations_changed(&self) {}
    fn home_taste(&self) -> HomeTaste {
        let (artists, albums) = (self.artists(), self.albums());
        let played_artists: Vec<u32> = (0..artists.len() as u32).filter(|i| artists[*i as usize].plays > 0).collect();
        let world_of = played_artists.iter().copied().find(|i| self.artist_albums(&artists[*i as usize].id).len() >= 4);
        // Artist Radio from the sample's similar artists by name, by the core's rule.
        let by_name: std::collections::HashMap<&str, u32> = artists.iter().enumerate().map(|(i, a)| (a.name.as_ref(), i as u32)).collect();
        let stations = played_artists
            .iter()
            .take(navia_core::stations::CANDIDATES)
            .filter_map(|seed| {
                let mut neighbors: Vec<u32> = Vec::new();
                for name in self.artist_info(&artists[*seed as usize].id).similar {
                    if let Some(i) = by_name.get(name.as_ref()).copied().filter(|i| i != seed && artists[*i as usize].image.is_some() && !neighbors.contains(i)) {
                        neighbors.push(i);
                    }
                }
                (neighbors.len() >= navia_core::stations::MIN_NEIGHBORS).then_some((*seed, neighbors))
            })
            .take(navia_core::stations::STATIONS_MAX)
            .collect();
        let essentials = played_artists
            .iter()
            .copied()
            .take(navia_core::library::essentials::LOOK_AT)
            .filter(|i| self.artist_top_songs(&artists[*i as usize].id).unwrap_or_default().len() >= navia_core::library::essentials::ESSENTIALS_MIN)
            .take(navia_core::library::essentials::ESSENTIALS)
            .collect();
        HomeTaste { albums: (0..albums.len() as u32).filter(|i| albums[*i as usize].plays > 0).collect(), artists: played_artists, world_of, stations, essentials, ..Default::default() }
    }
}
