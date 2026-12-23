//! Source labels for proxy media. The complete ID is still the server's lookup key.

use crate::client::{Album, Artist, ArtistRef, Client, Song};
use crate::error::Result;
use std::collections::HashSet;

const PROVIDERS: &[(&str, &str)] = &[
    ("applemusic", "Apple Music"),
    ("deezer", "Deezer"),
    ("qobuz", "Qobuz"),
    ("tidal", "Tidal"),
    ("yandex", "Yandex Music"),
    ("youtubemusic", "YouTube Music"),
];

/// Provider keys can contain hyphens, and older song IDs omit the kind.
pub fn provider(id: &str) -> Option<&'static str> {
    let (prefix, rest) = id.split_once('-')?;
    if !matches!(prefix, "ext" | "pl") { return None; }
    let (source, key) = rest.split_once('-')?;
    if key.trim().is_empty() || matches!(key, "song-" | "album-" | "artist-" | "playlist-") { return None; }
    PROVIDERS.iter().find(|(name, _)| source.eq_ignore_ascii_case(name)).map(|(_, label)| *label)
}

/// Artwork requests take the proxy's ID, not a library cover ID constructed from it.
pub fn cover_id(key: &str) -> Option<&str> {
    let id = key.strip_prefix("ar-").or_else(|| key.strip_prefix("al-")).unwrap_or(key);
    provider(id).map(|_| id)
}

/// A playlist entry can carry `artistId` without a structured list of artist credits.
pub fn song_artist_credit(song: &Song) -> Option<ArtistRef> {
    provider(&song.id)?;
    if song.artists.iter().any(|a| !a.id.trim().is_empty() && !a.name.trim().is_empty()) { return None; }
    let id = song.artist_id.as_deref().filter(|id| !id.trim().is_empty())?;
    let name = song.artist.as_deref().filter(|name| !name.trim().is_empty())
        .or_else(|| song.display_artist.as_deref().filter(|name| !name.trim().is_empty()))?;
    Some(ArtistRef { id: id.to_owned(), name: name.to_owned() })
}

impl Client {
    /// Supplement local search without admitting remote results into library sync.
    pub async fn external_search(&self, query: &str, limit: u32, folder: Option<&str>) -> Result<(Vec<Artist>, Vec<Album>, Vec<Song>)> {
        if query.trim().is_empty() || limit == 0 { return Ok(Default::default()); }
        let (mut artists, mut albums, mut songs) = self.search3(query, limit, limit, limit, folder).await?;
        let mut seen = HashSet::new();
        let mut unique = |id: &str| provider(id).is_some() && seen.insert(id.to_owned());
        artists.retain(|a| unique(&a.id));
        albums.retain(|a| unique(&a.id));
        songs.retain(|s| unique(&s.id));
        Ok((artists, albums, songs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn artist_photo_uses_the_external_id_and_is_cached() {
        use crate::artwork::{ArtworkCache, ArtworkConfig};
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::{path, query_param}};
        let server = MockServer::start().await;
        let client = Client::new(crate::client::ClientConfig::new(server.uri(), crate::client::Credentials::new("tester", "pw")).read_only()).unwrap();
        let id = "ext-tidal-artist-123";
        let image = image::RgbaImage::from_pixel(32, 32, image::Rgba([20, 80, 200, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        Mock::given(path("/rest/getCoverArt")).and(query_param("id", id))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png.into_inner()).insert_header("Content-Type", "image/png"))
            .expect(1).mount(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let cache = ArtworkCache::new(client, ArtworkConfig { dir: dir.path().to_owned(), max_bytes: 1_000_000 }).unwrap();
        let photo = cache.cover(cover_id(&format!("ar-{id}")).unwrap(), Some(256)).await.unwrap();
        assert!(!photo.placeholder);
        assert!(photo.path.is_file());
        assert_eq!(cache.cover(cover_id(id).unwrap(), Some(256)).await.unwrap().path, photo.path);
    }

    #[tokio::test]
    async fn search_only_supplements_the_local_results() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::query_param};
        let server = MockServer::start().await;
        let client = Client::new(crate::client::ClientConfig::new(server.uri(), crate::client::Credentials::new("tester", "pw")).read_only()).unwrap();
        let body = serde_json::json!({"subsonic-response": {"status":"ok", "version":"1.16.1", "searchResult3": {
            "artist":[{"id":"ext-deezer-artist-1", "name":"A"}],
            "album":[{"id":"ext-deezer-album-2", "name":"B"}],
            "song":[{"id":"local", "title":"L"}, {"id":"ext-deezer-3", "title":"C"}, {"id":"ext-deezer-3", "title":"C"}]
        }}});
        Mock::given(query_param("query", "abc")).respond_with(ResponseTemplate::new(200).set_body_json(body)).expect(1).mount(&server).await;
        assert!(client.external_search(" ", 10, None).await.unwrap().2.is_empty());
        let (artists, albums, songs) = client.external_search("abc", 10, None).await.unwrap();
        assert_eq!((artists.len(), albums.len(), songs.len()), (1, 1, 1));
        assert_eq!(songs[0].id, "ext-deezer-3");
    }

    #[test]
    fn sources_preserve_opaque_keys() {
        for &(source, label) in PROVIDERS {
            for key in ["a-b-c", "artist-32", "album-25", "playlist-99"] {
                assert_eq!(provider(&format!("ext-{source}-{key}")), Some(label));
            }
            assert_eq!(provider(&format!("pl-{source}-90")), Some(label));
        }
        for id in ["", "123", "ext-", "pl-local-12", "ext-deezer-", "ext-tidal-album-", "ext-tidal-song-", "local-ext-qobuz-42"] {
            assert_eq!(provider(id), None);
        }
    }

    #[test]
    fn covers_use_the_proxy_key_without_a_library_prefix() {
        let id = "ext-tidal-artist-123";
        assert_eq!(cover_id(id), Some(id));
        assert_eq!(cover_id(&format!("ar-{id}")), Some(id));
        assert_eq!(cover_id("ar-123"), None);
        assert_eq!(cover_id("al-ext-tidal-album-321"), Some("ext-tidal-album-321"));
        assert_eq!(cover_id("ext-tidal-playlist-789"), Some("ext-tidal-playlist-789"));
    }

    #[test]
    fn playlist_track_uses_primary_artist_when_structured_credits_are_missing() {
        let mut song: Song = serde_json::from_value(serde_json::json!({
            "id":"ext-tidal-song-123", "title":"Song", "artist":"An Artist", "artistId":"ext-tidal-artist-321",
            "artists":[{"id":"", "name":"An Artist"}]
        })).unwrap();
        let credit = song_artist_credit(&song).unwrap();
        assert_eq!(credit.id, "ext-tidal-artist-321");
        assert_eq!(credit.name, "An Artist");
        song.artists = vec![credit];
        assert!(song_artist_credit(&song).is_none());
        song.artists.clear();
        song.artist_id = Some(String::new());
        assert!(song_artist_credit(&song).is_none());
    }
}
