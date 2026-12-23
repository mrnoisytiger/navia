//! Optional direct reporting. Only counted listens survive a restart.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, CONTENT_TYPE};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::task::JoinHandle;

use crate::client::Song;
use crate::library::Library;
use crate::reporting::ReportSink;

const API: &str = "https://api.listenbrainz.org/1";

fn client(token: &str) -> Option<reqwest::Client> {
    if token.is_empty() || token.contains(char::is_whitespace) {
        return None;
    }
    let mut authorization = HeaderValue::from_str(&format!("Token {token}")).ok()?;
    authorization.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, authorization);
    reqwest::Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Navia/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build().ok()
}

/// Verify a user token without publishing activity.
pub async fn validate(token: &str) -> bool {
    let Some(http) = client(token) else { return false };
    let Ok(response) = http.get(format!("{API}/validate-token")).send().await else { return false };
    response.status().is_success() && response.json::<Value>().await.is_ok_and(|v| v["valid"] == true)
}

fn payload(song: &Song, at_ms: Option<u64>) -> Option<String> {
    let artist = [song.display_artist.as_deref(), song.artist.as_deref()].into_iter().flatten()
        .map(str::trim).find(|s| !s.is_empty())?;
    let title = song.title.trim();
    if title.is_empty() {
        return None;
    }
    let mut metadata = json!({"artist_name": artist, "track_name": title,
        "additional_info": {"media_player": "Navia", "submission_client": "Navia",
            "submission_client_version": env!("CARGO_PKG_VERSION")}});
    if let Some(album) = song.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        metadata["release_name"] = json!(album);
    }
    let mut listen = json!({"track_metadata": metadata});
    let kind = if let Some(at) = at_ms {
        listen["listened_at"] = json!(at / 1000);
        "single"
    } else {
        "playing_now"
    };
    Some(json!({"listen_type": kind, "payload": [listen]}).to_string())
}

pub(crate) struct Connection {
    sender: Arc<Sender>,
    playing: Option<JoinHandle<()>>,
    pending: Option<JoinHandle<()>>,
}

struct Sender {
    http: reqwest::Client,
    url: String,
    library: Library,
    sink: Arc<dyn ReportSink>,
    // A replacement token must never receive another account's offline history.
    destination: [u8; 32],
    retry_at: Mutex<Option<Instant>>,
    wake: tokio::sync::Notify,
}

impl Sender {
    fn ready(&self) -> bool {
        self.sink.reports_online() && self.retry_at.lock().expect("listen retry").is_none_or(|at| at <= Instant::now())
    }

    async fn send(&self, body: String, counted: bool) -> bool {
        if !self.ready() {
            return false;
        }
        let response = self.http.post(&self.url).header(CONTENT_TYPE, "application/json").body(body).send().await;
        let Ok(response) = response else {
            if counted {
                tracing::warn!("couldn't reach ListenBrainz; counted listens are still queued");
            }
            return false;
        };
        let status = response.status();
        if status.as_u16() == 429 || response.headers().get("x-ratelimit-remaining").is_some_and(|v| v == "0") {
            let seconds = ["retry-after", "x-ratelimit-reset-in"].into_iter()
                .find_map(|name| response.headers().get(name)?.to_str().ok()?.parse::<u64>().ok()).unwrap_or(60).max(1);
            *self.retry_at.lock().expect("listen retry") = Instant::now().checked_add(Duration::from_secs(seconds));
        }
        // A malformed listen must not block later plays.
        let rejected = matches!(status.as_u16(), 400 | 413 | 422);
        if counted {
            if status.is_success() {
                tracing::info!(%status, "ListenBrainz accepted a counted listen");
            } else if rejected {
                tracing::warn!(%status, "ListenBrainz rejected a counted listen; discarding it");
            } else {
                tracing::warn!(%status, "ListenBrainz did not accept a counted listen; it is still queued");
            }
        }
        status.is_success() || rejected
    }

    async fn drain(&self) {
        while let Ok(Some((seq, body))) = self.library.next_listen(&self.destination) {
            if !self.send(body, true).await || self.library.remove_listen(seq).is_err() {
                break;
            }
        }
    }
}

impl Connection {
    pub(crate) fn new(token: &str, library: Library, sink: Arc<dyn ReportSink>) -> Option<Self> {
        let sender = Sender { http: client(token)?, url: format!("{API}/submit-listens"), library, sink,
            destination: Sha256::digest(token.as_bytes()).into(), retry_at: Mutex::new(None), wake: Default::default() };
        sender.library.retain_listens(Some(&sender.destination)).ok()?;
        Some(Self { sender: Arc::new(sender), playing: None, pending: None })
    }

    pub(crate) fn report(&mut self, id: &str, at_ms: Option<u64>) -> bool {
        let sender = &self.sender;
        if !sender.sink.reports_allowed() || (at_ms.is_none() && !sender.ready()) {
            return false;
        }
        let Ok(Some(song)) = sender.library.song(id) else { return false };
        let Some(body) = payload(&song, at_ms) else { return false };
        if at_ms.is_some() {
            if let Err(e) = sender.library.queue_listen(&sender.destination, &body) {
                tracing::warn!("couldn't queue a listen: {e}");
                return false;
            }
        } else {
            self.stop_playing();
            let sender = self.sender.clone();
            self.playing = Some(tokio::spawn(async move { sender.send(body, false).await; }));
        }
        true
    }

    pub(crate) fn flush(&mut self) {
        if !self.sender.sink.reports_allowed() {
            return;
        }
        if self.pending.as_ref().is_none_or(JoinHandle::is_finished) {
            let sender = self.sender.clone();
            self.pending = Some(tokio::spawn(async move {
                loop {
                    sender.drain().await;
                    tokio::select! {
                        _ = sender.wake.notified() => {},
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {},
                    }
                }
            }));
        } else {
            self.sender.wake.notify_one();
        }
    }

    pub(crate) fn stop_playing(&mut self) {
        if let Some(task) = self.playing.take() {
            task.abort();
        }
    }

    pub(crate) fn pause(&mut self) {
        self.stop_playing();
        if let Some(task) = self.pending.take() {
            task.abort();
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.pause();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use crate::library::LibraryConfig;
    use crate::reporting::{LiveEvent, PlayReporter, ScrobbleMode, TrackPlay};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use wiremock::matchers::{header, method, path};

    struct Sink { allowed: bool, online: bool }

    #[derive(Default)]
    struct Server {
        now: Mutex<usize>,
        live: Mutex<Vec<crate::client::PlaybackState>>,
        submitted: Mutex<Vec<u64>>,
    }

    #[async_trait]
    impl ReportSink for Server {
        fn reports_allowed(&self) -> bool { true }
        fn reports_online(&self) -> bool { false }
        async fn now_playing(&self, _: &str) -> crate::Result<()> {
            *self.now.lock().unwrap() += 1;
            Ok(())
        }
        async fn playback(&self, _: &str, state: crate::client::PlaybackState, _: u64) -> crate::Result<()> {
            self.live.lock().unwrap().push(state);
            Ok(())
        }
        async fn submit(&self, _: &str, at: u64) -> crate::Result<()> {
            tokio::time::sleep(Duration::from_millis(5)).await;
            self.submitted.lock().unwrap().push(at);
            Ok(())
        }
    }

    struct Online(std::sync::atomic::AtomicBool);

    #[async_trait]
    impl ReportSink for Online {
        fn reports_allowed(&self) -> bool { true }
        fn reports_online(&self) -> bool { self.0.load(std::sync::atomic::Ordering::SeqCst) }
        async fn now_playing(&self, _: &str) -> crate::Result<()> { Ok(()) }
        async fn submit(&self, _: &str, _: u64) -> crate::Result<()> { Ok(()) }
    }

    #[async_trait]
    impl ReportSink for Sink {
        fn reports_allowed(&self) -> bool { self.allowed }
        fn reports_online(&self) -> bool { self.allowed && self.online }
        async fn now_playing(&self, _: &str) -> crate::Result<()> { Ok(()) }
        async fn submit(&self, _: &str, _: u64) -> crate::Result<()> { Ok(()) }
    }

    fn song() -> Song {
        serde_json::from_value(json!({"id": "s1", "title": "Track", "artist": "Artist", "album": "Album"})).unwrap()
    }

    fn library(path: std::path::PathBuf) -> Library {
        let db = Library::open(&LibraryConfig { path }).unwrap();
        let cursor = db.begin_sync("1", None, false).unwrap();
        db.apply_songs("1", &cursor, 1, &[song()]).unwrap();
        db
    }

    #[test]
    fn metadata_and_seconds() {
        let value: Value = serde_json::from_str(&payload(&song(), Some(1_700_000_000_999)).unwrap()).unwrap();
        assert_eq!(value["listen_type"], "single");
        assert_eq!(value["payload"][0]["listened_at"], 1_700_000_000);
        assert_eq!(value["payload"][0]["track_metadata"]["release_name"], "Album");
        let mut missing = song();
        missing.artist = None;
        assert!(payload(&missing, None).is_none());
        missing.display_artist = Some("Named Artist".into());
        let value: Value = serde_json::from_str(&payload(&missing, None).unwrap()).unwrap();
        assert_eq!(value["listen_type"], "playing_now");
        assert!(value["payload"][0].get("listened_at").is_none());
        assert_eq!(value["payload"][0]["track_metadata"]["artist_name"], "Named Artist");
    }

    #[tokio::test]
    async fn external_queue_survives_reopen_and_reports_without_a_library_row() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.sqlite");
        let db = library(file.clone());
        let mut track = Song { id: "ext-tidal-song-123".into(), duration: Some(200), ..song() };
        let row = db.remember_external(&track).unwrap();
        assert!(row > i32::MAX as u32);
        track.title = "Updated".into();
        assert_eq!(db.remember_external(&track).unwrap(), row);
        drop(db);
        let db = Library::open(&LibraryConfig { path: file }).unwrap();
        assert_eq!(db.counts().unwrap().songs, 1);
        let ids = vec![track.id.clone(), "s1".into(), track.id.clone()];
        let rows = db.song_rowids(&ids).unwrap();
        assert_eq!(db.song_ids_by_rowid(&rows).unwrap(), ids);
        assert_eq!(db.songs_by_rowid(&rows).unwrap()[0].1.title, "Updated");
        let lengths = db.durations_by_id(&ids).unwrap();
        let duration = Duration::from_millis(lengths.get(&track.id).copied().unwrap_or(0));
        let reporter = PlayReporter::with_store(Arc::new(Sink { allowed: true, online: false }), Arc::new(db.clone()));
        reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.set_listenbrainz(Some("test-token".into()));
        reporter.track_started(TrackPlay { song_id: track.id, duration, started_at_ms: 1_700_000_000_000 }).await;
        let destination = Sha256::digest(b"test-token");
        reporter.advance(Duration::from_secs(119)).await;
        assert!(db.next_listen(&destination).unwrap().is_none());
        reporter.advance(Duration::from_secs(1)).await;
        assert!(db.next_listen(&destination).unwrap().is_some(), "an external track restored by ID should count");
        reporter.advance(Duration::from_secs(1)).await;

        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/1/submit-listens")).and(header("authorization", "Token test-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "ok"}))).expect(1).mount(&server).await;
        let mut connection = Connection::new("test-token", db.clone(), Arc::new(Sink { allowed: true, online: true })).unwrap();
        Arc::get_mut(&mut connection.sender).unwrap().url = format!("{}/1/submit-listens", server.uri());
        connection.sender.drain().await;
        assert!(db.next_listen(&destination).unwrap().is_none());
        let requests = server.received_requests().await.unwrap();
        let body = requests[0].body_json::<Value>().unwrap();
        assert_eq!(body["listen_type"], "single");
        assert_eq!(body["payload"][0]["listened_at"], 1_700_000_000);
        assert_eq!(body["payload"][0]["track_metadata"]["track_name"], "Updated");
    }

    #[tokio::test]
    async fn counted_listen_retries_if_external_metadata_arrives_late() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let track = Song { id: "ext-tidal-song-456".into(), duration: Some(200), ..song() };
        let reporter = PlayReporter::with_store(Arc::new(Sink { allowed: true, online: false }), Arc::new(db.clone()));
        reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.set_listenbrainz(Some("test-token".into()));
        reporter.track_started(TrackPlay { song_id: track.id.clone(), duration: Duration::from_secs(200), started_at_ms: 1_700_000_000_000 }).await;
        reporter.advance(Duration::from_secs(120)).await;
        let destination = Sha256::digest(b"test-token");
        assert!(db.next_listen(&destination).unwrap().is_none());
        db.remember_external(&track).unwrap();
        reporter.advance(Duration::from_secs(1)).await;
        let (seq, body) = db.next_listen(&destination).unwrap().expect("persisted metadata should let the listen count");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["payload"][0]["listened_at"], 1_700_000_000);
        reporter.advance(Duration::from_secs(1)).await;
        db.remove_listen(seq).unwrap();
        assert!(db.next_listen(&destination).unwrap().is_none());
    }

    #[tokio::test]
    async fn offline_threshold_private_and_read_only() {
        for (allowed, private, counted) in [(true, false, true), (true, true, false), (false, false, false)] {
            let dir = tempfile::tempdir().unwrap();
            let db = library(dir.path().join("library.sqlite"));
            let reporter = PlayReporter::with_store(Arc::new(Sink { allowed, online: false }), Arc::new(db.clone()));
            reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
            reporter.set_listenbrainz(Some("test-token".into()));
            reporter.set_private(private).await;
            reporter.set_live_reports(true);
            reporter.track_started(TrackPlay { song_id: "s1".into(), duration: Duration::from_secs(200), started_at_ms: 1_700_000_000_000 }).await;
            reporter.advance(Duration::from_secs(119)).await;
            let destination = Sha256::digest(b"test-token");
            assert!(db.next_listen(&destination).unwrap().is_none());
            reporter.advance(Duration::from_secs(1)).await;
            reporter.advance(Duration::from_secs(1)).await;
            assert_eq!(db.next_listen(&destination).unwrap().is_some(), counted);
            if counted {
                let seq = db.next_listen(&destination).unwrap().unwrap().0;
                db.remove_listen(seq).unwrap();
                assert!(db.next_listen(&destination).unwrap().is_none());
            }
        }
    }

    #[tokio::test]
    async fn retry_survives_restart_and_preserves_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.sqlite");
        {
            let db = library(file.clone());
            let mut connection = Connection::new("test-token", db, Arc::new(Sink { allowed: true, online: false })).unwrap();
            connection.report("s1", Some(1_700_000_000_999));
        }
        let db = Library::open(&LibraryConfig { path: file }).unwrap();
        let destination = Sha256::digest(b"test-token");
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/1/submit-listens")).and(header("authorization", "Token test-token"))
            .respond_with(ResponseTemplate::new(503)).mount(&server).await;
        let sender = Sender { http: client("test-token").unwrap(), url: format!("{}/1/submit-listens", server.uri()),
            library: db.clone(), sink: Arc::new(Sink { allowed: true, online: true }), destination: destination.into(), retry_at: Mutex::new(None), wake: Default::default() };
        sender.drain().await;
        assert!(db.next_listen(&destination).unwrap().is_some());
        server.reset().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).expect(1).mount(&server).await;
        sender.drain().await;
        assert!(db.next_listen(&destination).unwrap().is_none());
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests[0].body_json::<Value>().unwrap()["payload"][0]["listened_at"], 1_700_000_000);
    }

    #[tokio::test]
    async fn playing_now_is_ephemeral_and_live_server_reports_stay_separate() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let server = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).expect(1).mount(&server).await;
        let mut connection = Connection::new("test-token", db.clone(), Arc::new(Sink { allowed: true, online: true })).unwrap();
        Arc::get_mut(&mut connection.sender).unwrap().url = server.uri();
        connection.report("s1", None);
        connection.playing.take().unwrap().await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let body = requests[0].body_json::<Value>().unwrap();
        assert_eq!(body["listen_type"], "playing_now");
        assert!(body["payload"][0].get("listened_at").is_none());
        assert!(db.next_listen(&connection.sender.destination).unwrap().is_none());
    }

    #[tokio::test]
    async fn playing_now_can_be_attempted_after_returning_online() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let server = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).expect(1).mount(&server).await;
        let online = Arc::new(Online(false.into()));
        let mut connection = Connection::new("test-token", db, online.clone()).unwrap();
        Arc::get_mut(&mut connection.sender).unwrap().url = server.uri();
        assert!(!connection.report("s1", None));
        online.0.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(connection.report("s1", None));
        connection.playing.take().unwrap().await.unwrap();
    }

    #[tokio::test]
    async fn idle_worker_retries_without_a_library_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let server = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).expect(1).mount(&server).await;
        let online = Arc::new(Online(false.into()));
        let mut connection = Connection::new("test-token", db.clone(), online.clone()).unwrap();
        Arc::get_mut(&mut connection.sender).unwrap().url = server.uri();
        assert!(connection.report("s1", Some(1_700_000_000_000)));
        connection.flush();
        tokio::task::yield_now().await;
        assert!(!connection.pending.as_ref().unwrap().is_finished());
        online.0.store(true, std::sync::atomic::Ordering::SeqCst);
        connection.sender.wake.notify_one();
        tokio::time::timeout(Duration::from_secs(3), async {
            while db.next_listen(&connection.sender.destination).unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        connection.pause();
        assert!(connection.pending.is_none());
    }

    #[tokio::test]
    async fn waking_direct_reports_does_not_flush_server_plays() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        db.push_unsent_play("s1", 1_700_000_000_000, 2000).unwrap();
        let reporter = PlayReporter::with_store(Arc::new(Sink { allowed: true, online: false }), Arc::new(db.clone()));
        reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.set_listenbrainz(Some("test-token".into()));
        reporter.flush_listenbrainz();
        tokio::task::yield_now().await;
        assert_eq!(reporter.queued(), 1);
        assert_eq!(db.unsent_plays().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn private_track_stays_suppressed_after_leaving_private_mode() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let reporter = PlayReporter::with_store(Arc::new(Sink { allowed: true, online: false }), Arc::new(db.clone()));
        reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.set_listenbrainz(Some("test-token".into()));
        reporter.track_started(TrackPlay { song_id: "s1".into(), duration: Duration::from_secs(200), started_at_ms: 1_700_000_000_000 }).await;
        reporter.advance(Duration::from_secs(60)).await;
        reporter.set_private(true).await;
        reporter.set_private(false).await;
        reporter.advance(Duration::from_secs(150)).await;
        assert!(db.next_listen(&Sha256::digest(b"test-token")).unwrap().is_none());
    }

    #[tokio::test]
    async fn rate_limit_retains_listens_without_repeated_requests() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let server = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "120"))
            .expect(1).mount(&server).await;
        let mut connection = Connection::new("test-token", db.clone(), Arc::new(Sink { allowed: true, online: true })).unwrap();
        Arc::get_mut(&mut connection.sender).unwrap().url = server.uri();
        connection.report("s1", Some(1_700_000_000_000));
        connection.sender.drain().await;
        connection.sender.drain().await;
        assert!(db.next_listen(&connection.sender.destination).unwrap().is_some());
        assert!(*connection.sender.retry_at.lock().unwrap() > Some(Instant::now()));
    }

    #[test]
    fn disconnect_and_replacement_discard_old_history() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let reporter = PlayReporter::with_store(Arc::new(Sink { allowed: true, online: false }), Arc::new(db.clone()));
        let old = Sha256::digest(b"old-token");
        db.queue_listen(&old, "{}").unwrap();
        reporter.set_listenbrainz(Some("old-token".into()));
        assert!(db.next_listen(&old).unwrap().is_some());
        reporter.suspend_listenbrainz();
        assert!(db.next_listen(&old).unwrap().is_some());
        reporter.set_listenbrainz(Some("new-token".into()));
        assert!(db.next_listen(&old).unwrap().is_none());
        let new = Sha256::digest(b"new-token");
        db.queue_listen(&new, "{}").unwrap();
        reporter.set_listenbrainz(None);
        assert!(db.next_listen(&new).unwrap().is_none());
    }

    #[tokio::test]
    async fn scrobbling_destinations_are_exclusive_for_listens_and_live_activity() {
        for mode in [ScrobbleMode::Off, ScrobbleMode::Server, ScrobbleMode::ListenBrainz] {
            for live in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let db = library(dir.path().join("library.sqlite"));
                let server = Arc::new(Server::default());
                let reporter = PlayReporter::with_store(server.clone(), Arc::new(db.clone()));
                reporter.set_scrobble_mode(mode);
                reporter.set_listenbrainz(Some("test-token".into()));
                reporter.set_live_reports(live);
                reporter.track_started(TrackPlay { song_id: "s1".into(), duration: Duration::from_secs(200), started_at_ms: 1_700_000_000_000 }).await;
                reporter.live_event(LiveEvent::Track(Some("s1".into()))).await;
                reporter.live_event(LiveEvent::Status(crate::audio::player::PlayerStatus::Playing)).await;
                reporter.advance(Duration::from_secs(120)).await;
                reporter.advance(Duration::from_secs(1)).await;
                reporter.set_private(true).await;
                assert_eq!(server.submitted.lock().unwrap().len(), usize::from(mode == ScrobbleMode::Server));
                assert_eq!(*server.now.lock().unwrap(), usize::from(mode == ScrobbleMode::Server && !live));
                assert_eq!(!server.live.lock().unwrap().is_empty(), mode == ScrobbleMode::Server && live);
                assert_eq!(db.next_listen(&Sha256::digest(b"test-token")).unwrap().is_some(), mode == ScrobbleMode::ListenBrainz);
                assert!(db.unsent_plays().unwrap().is_empty());
                assert_eq!(db.song("s1").unwrap().unwrap().play_count.unwrap_or(0), i64::from(mode == ScrobbleMode::Server));
            }
        }
    }

    #[tokio::test]
    async fn changing_destinations_retains_each_queue_without_rerouting_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        db.push_unsent_play("s1", 1_700_000_000_000, 2000).unwrap();
        let destination = Sha256::digest(b"test-token");
        db.queue_listen(&destination, &payload(&song(), Some(1_700_000_001_000)).unwrap()).unwrap();
        let server = Arc::new(Server::default());
        let reporter = PlayReporter::with_store(server.clone(), Arc::new(db.clone()));
        reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.set_listenbrainz(Some("test-token".into()));
        reporter.flush().await.unwrap();
        reporter.set_scrobble_mode(ScrobbleMode::Off);
        reporter.flush().await.unwrap();
        assert!(server.submitted.lock().unwrap().is_empty());
        assert_eq!(db.unsent_plays().unwrap().len(), 1);
        assert!(db.next_listen(&destination).unwrap().is_some());
        reporter.set_scrobble_mode(ScrobbleMode::Server);
        reporter.flush().await.unwrap();
        assert_eq!(*server.submitted.lock().unwrap(), [1_700_000_000_000]);
        assert!(db.unsent_plays().unwrap().is_empty());
        assert!(db.next_listen(&destination).unwrap().is_some());
        reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.flush_listenbrainz();
        assert!(db.next_listen(&destination).unwrap().is_some());
    }

    #[tokio::test]
    async fn concurrent_server_retries_do_not_duplicate_or_skip_plays() {
        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        db.push_unsent_play("s1", 1_700_000_000_000, 2000).unwrap();
        db.push_unsent_play("s1", 1_700_000_001_000, 2000).unwrap();
        let server = Arc::new(Server::default());
        let reporter = PlayReporter::with_store(server.clone(), Arc::new(db.clone()));
        let (a, b) = tokio::join!(reporter.flush(), reporter.flush());
        a.unwrap();
        b.unwrap();
        assert_eq!(*server.submitted.lock().unwrap(), [1_700_000_000_000, 1_700_000_001_000]);
        assert_eq!(db.song("s1").unwrap().unwrap().play_count, Some(2));
        assert!(db.unsent_plays().unwrap().is_empty());
    }

    #[tokio::test]
    async fn changing_destinations_stops_and_restarts_the_server_live_session() {
        use crate::audio::player::PlayerStatus;
        use crate::client::PlaybackState;

        let dir = tempfile::tempdir().unwrap();
        let db = library(dir.path().join("library.sqlite"));
        let server = Arc::new(Server::default());
        let reporter = PlayReporter::with_store(server.clone(), Arc::new(db));
        reporter.set_listenbrainz(Some("test-token".into()));
        reporter.set_live_reports(true);
        reporter.track_started(TrackPlay { song_id: "s1".into(), duration: Duration::from_secs(200), started_at_ms: 1_700_000_000_000 }).await;
        reporter.live_event(LiveEvent::Track(Some("s1".into()))).await;
        reporter.live_event(LiveEvent::Status(PlayerStatus::Playing)).await;
        reporter.advance(Duration::from_secs(1)).await;
        let previous = reporter.set_scrobble_mode(ScrobbleMode::ListenBrainz);
        reporter.scrobble_mode_changed(previous).await;
        assert_eq!(server.live.lock().unwrap().last(), Some(&PlaybackState::Stopped));
        let stopped = server.live.lock().unwrap().len();
        reporter.live_event(LiveEvent::Position(2000)).await;
        reporter.advance(Duration::from_secs(1)).await;
        assert_eq!(server.live.lock().unwrap().len(), stopped);
        let previous = reporter.set_scrobble_mode(ScrobbleMode::Server);
        reporter.scrobble_mode_changed(previous).await;
        assert_eq!(&server.live.lock().unwrap()[stopped..], [PlaybackState::Starting, PlaybackState::Playing]);
        let previous = reporter.set_scrobble_mode(ScrobbleMode::Off);
        reporter.set_private(true).await;
        reporter.scrobble_mode_changed(previous).await;
        assert_eq!(server.live.lock().unwrap().last(), Some(&PlaybackState::Stopped));
        assert_eq!(server.live.lock().unwrap().len(), stopped + 3);
    }
}
