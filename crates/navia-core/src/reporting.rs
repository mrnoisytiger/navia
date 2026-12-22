//! Reports plays to the account's selected destination.
//! Navidrome only counts a play on `scrobble` with `submission=true`. Plays are stored locally first, so none are lost.
//! Private mode blocks every report, and a track played while private is never reported.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use crate::audio::player::PlayerStatus;
use crate::client::account_id::renewed;
use crate::client::new_ids::IdOf;
use crate::client::{Client, PlaybackState};
use crate::error::{Error, Result};
use crate::library::Library;
use crate::listenbrainz::Connection;

const MIN_TRACK: Duration = Duration::from_secs(30);
const MAX_THRESHOLD: Duration = Duration::from_secs(240);

/// The account's scrobbling destination. Private mode suppresses every destination.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrobbleMode {
    Off,
    #[default]
    Server,
    ListenBrainz,
}

impl ScrobbleMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Server => "server",
            Self::ListenBrainz => "listenbrainz",
        }
    }

    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "server" => Some(Self::Server),
            "listenbrainz" => Some(Self::ListenBrainz),
            _ => None,
        }
    }
}

/// How much of a song must be heard before it counts as played. Saved per account.
///
/// A change applies to the playing song too, unless it has already counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayThreshold {
    /// Share of the song, one of [`PlayThreshold::PERCENT_CHOICES`].
    pub percent: u8,
    /// Also count once four minutes were heard, when that comes first.
    pub cap_at_four_minutes: bool,
}

impl Default for PlayThreshold {
    fn default() -> Self {
        Self { percent: 60, cap_at_four_minutes: true }
    }
}

impl PlayThreshold {
    pub const PERCENT_CHOICES: [u8; 5] = [25, 50, 60, 75, 90];

    /// A threshold, if `percent` is one of the choices.
    pub fn new(percent: u8, cap_at_four_minutes: bool) -> Option<Self> {
        Self::PERCENT_CHOICES.contains(&percent).then_some(Self { percent, cap_at_four_minutes })
    }

    /// How much of a song this long must be heard, or `None` for songs under 30 s, which never count.
    pub fn needed(self, duration: Duration) -> Option<Duration> {
        if duration < MIN_TRACK {
            return None;
        }
        let share = duration * u32::from(self.percent) / 100;
        Some(if self.cap_at_four_minutes { share.min(MAX_THRESHOLD) } else { share })
    }

    /// As kept in the library, such as "60 1".
    pub fn to_stored(self) -> String {
        format!("{} {}", self.percent, u8::from(self.cap_at_four_minutes))
    }

    pub fn from_stored(text: &str) -> Option<Self> {
        let (percent, cap) = text.trim().split_once(' ')?;
        let cap = match cap {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        Self::new(percent.parse().ok()?, cap)
    }
}
const MAX_QUEUED: usize = 2000;

/// Where reports go. Implemented by [`Client`], and tests use a recording fake.
#[async_trait]
pub trait ReportSink: Send + Sync {
    fn reports_allowed(&self) -> bool { false }
    fn reports_online(&self) -> bool { self.reports_allowed() }
    async fn now_playing(&self, song_id: &str) -> Result<()>;
    async fn submit(&self, song_id: &str, played_at_ms: u64) -> Result<()>;
    /// Sends a live playback state with `reportPlayback`.
    async fn playback(&self, _song_id: &str, _state: PlaybackState, _position_ms: u64) -> Result<()> {
        Ok(())
    }
    /// whether the playback reports that follow say that this player shares.
    fn set_shared(&self, _on: bool) {}
    /// the further listen-along flags: whether listeners may control this player, whether it follows someone, and
    /// whether it has a song queued for the listening session.
    fn set_listen_flags(&self, _control: bool, _following: bool, _queued: bool) {}
    /// the `playbackRate` live states go out with, where the sink sends one.
    fn report_rate(&self) -> Option<f64> {
        None
    }
    /// true once after the server turned out not to have the session reported last.
    fn take_lost(&self) -> bool {
        false
    }
}

#[async_trait]
impl ReportSink for Client {
    fn reports_allowed(&self) -> bool {
        self.write_policy() == crate::client::WritePolicy::Allowed
    }

    fn reports_online(&self) -> bool {
        self.reports_allowed() && !self.is_offline()
    }

    async fn playback(&self, song_id: &str, state: PlaybackState, position_ms: u64) -> Result<()> {
        self.report_playback(song_id, state, position_ms).await
    }

    async fn now_playing(&self, song_id: &str) -> Result<()> {
        self.scrobble(song_id, false, None).await
    }

    async fn submit(&self, song_id: &str, played_at_ms: u64) -> Result<()> {
        // a server that gave its songs new ids takes a play of an old one and drops it, so that's asked first. once known, the
        // id goes out as the server has it.
        let Some(new) = renewed(song_id) else { return self.scrobble(song_id, true, Some(played_at_ms)).await };
        self.ids_renewed(IdOf::Song, song_id).await?;
        self.scrobble(song_id, true, Some(played_at_ms)).await?;
        // it was updated right in between.
        if !self.ids_known() && self.ids_renewed(IdOf::Song, song_id).await? == Some(true) {
            return self.scrobble(&new, true, Some(played_at_ms)).await;
        }
        Ok(())
    }

    fn set_shared(&self, on: bool) {
        self.set_sharing(on);
    }

    fn set_listen_flags(&self, control: bool, following: bool, queued: bool) {
        Client::set_listen_flags(self, control, following, queued);
    }

    fn report_rate(&self) -> Option<f64> {
        Some(Client::report_rate(self))
    }

    fn take_lost(&self) -> bool {
        self.listen_channel().take_lost()
    }
}

#[derive(Clone, Debug)]
pub struct TrackPlay {
    pub song_id: String,
    pub duration: Duration,
    /// Wall-clock start of playback, in milliseconds since the Unix epoch.
    pub started_at_ms: u64,
}

struct Current {
    play: TrackPlay,
    /// Audio actually heard, excluding pauses and seeks.
    heard: Duration,
    /// Never report this track.
    suppressed: bool,
    submitted: bool,
    /// now-playing went out, once the track's audio was first heard.
    announced: bool,
    direct_announced: bool,
}

/// Durable storage for unsent plays. Implemented by [`crate::library::Library`].
pub trait PlayStore: Send + Sync {
    fn library(&self) -> Option<&Library> { None }
    /// Plays already waiting, oldest first, as (seq, song id, played-at ms).
    fn load(&self) -> Vec<(i64, String, u64)>;
    /// Persists a play. Returns its sequence number.
    fn add(&self, song_id: &str, played_at_ms: u64) -> Option<i64>;
    fn remove(&self, seq: i64);
    /// The server accepted this play.
    fn played(&self, song_id: &str, played_at_ms: u64);
    /// This account's saved threshold, if one was saved.
    fn play_threshold(&self) -> Option<PlayThreshold> {
        None
    }
    fn save_play_threshold(&self, _threshold: PlayThreshold) -> Result<()> {
        Ok(())
    }
}

struct Pending {
    seq: Option<i64>,
    song_id: String,
    played_at_ms: u64,
}

struct State {
    mode: ScrobbleMode,
    listenbrainz: Option<Connection>,
    private: bool,
    threshold: PlayThreshold,
    current: Option<Current>,
    queue: VecDeque<Pending>,
}

pub struct PlayReporter {
    sink: Arc<dyn ReportSink>,
    store: Option<Arc<dyn PlayStore>>,
    state: Mutex<State>,
    /// Whether the server takes live states through `playbackReport`. Off until told.
    live_enabled: AtomicBool,
    following: AtomicBool,
    live: Mutex<LiveTracker>,
    /// the rate the server last got. held while reports go out, so they reach the server in the order things
    /// happened.
    sent_rate: tokio::sync::Mutex<Option<f64>>,
    server_session: Mutex<Option<(String, u64)>>,
    flushing: tokio::sync::Mutex<()>,
}

/// What the player did, for live playback reports.
#[derive(Clone, Debug)]
pub enum LiveEvent {
    /// A song became current. `None` for something that isn't a server song, like a station, which isn't reported.
    Track(Option<String>),
    Status(PlayerStatus),
    Position(u64),
    /// The queue ran out.
    Ended,
}

/// seeks show up as a position this far from where playing would have taken it. under half the
/// listen-along resync drift, so a song started mid-way is reported where it really is.
const SEEK_JUMP_MS: u64 = 1000;

/// Turns player events into `reportPlayback` states, one per change and after a seek.
/// The server moves its own clock between reports. A song restored paused isn't reported until it plays.
#[derive(Debug, Default)]
pub struct LiveTracker {
    song: Option<String>,
    status: Option<PlayerStatus>,
    position_ms: u64,
    /// When `position_ms` was seen, for spotting seeks while playing.
    position_at: Option<Instant>,
    /// The server has been told about this song, with starting sent and no stop since.
    announced: bool,
}

impl LiveTracker {
    pub fn on_event(&mut self, event: LiveEvent, now: Instant) -> Vec<(String, PlaybackState, u64)> {
        let mut out = Vec::new();
        let playing = self.status == Some(PlayerStatus::Playing);
        match event {
            LiveEvent::Track(id) => {
                if id.is_none() && self.announced {
                    self.emit(&mut out, PlaybackState::Stopped);
                }
                self.song = id;
                self.position_ms = 0;
                self.position_at = Some(now);
                self.announced = false;
                if matches!(self.status, Some(PlayerStatus::Playing | PlayerStatus::Buffering)) {
                    self.announce(&mut out);
                    if playing {
                        self.emit(&mut out, PlaybackState::Playing);
                    }
                }
            }
            LiveEvent::Status(status) => {
                let was = self.status.replace(status);
                if was == Some(status) {
                    return out;
                }
                match status {
                    PlayerStatus::Playing => {
                        if !self.announced {
                            self.announce(&mut out);
                        }
                        self.position_at = Some(now);
                        self.emit(&mut out, PlaybackState::Playing);
                    }
                    PlayerStatus::Buffering => {
                        if !self.announced {
                            self.announce(&mut out);
                        }
                    }
                    PlayerStatus::Paused if self.announced => self.emit(&mut out, PlaybackState::Paused),
                    PlayerStatus::Stopped if self.announced => {
                        self.emit(&mut out, PlaybackState::Stopped);
                        self.announced = false;
                    }
                    _ => {}
                }
            }
            LiveEvent::Position(ms) => {
                let expected = match (playing, self.position_at) {
                    (true, Some(at)) => self.position_ms + now.saturating_duration_since(at).as_millis() as u64,
                    _ => self.position_ms,
                };
                let jumped = ms.abs_diff(expected) > SEEK_JUMP_MS;
                self.position_ms = ms;
                self.position_at = Some(now);
                if jumped && self.announced {
                    match self.status {
                        Some(PlayerStatus::Playing) => self.emit(&mut out, PlaybackState::Playing),
                        Some(PlayerStatus::Paused) => self.emit(&mut out, PlaybackState::Paused),
                        _ => {}
                    }
                }
            }
            LiveEvent::Ended => {
                if self.announced {
                    self.emit(&mut out, PlaybackState::Stopped);
                    self.announced = false;
                }
            }
        }
        out
    }

    /// the current song's state again from `starting`, for a session that begins mid-song.
    pub fn restart(&mut self) -> Vec<(String, PlaybackState, u64)> {
        let mut out = Vec::new();
        match self.status {
            Some(PlayerStatus::Playing) => {
                self.announce(&mut out);
                self.emit(&mut out, PlaybackState::Playing);
            }
            Some(PlayerStatus::Paused) => {
                self.announce(&mut out);
                self.emit(&mut out, PlaybackState::Paused);
            }
            Some(PlayerStatus::Buffering) => self.announce(&mut out),
            _ => {}
        }
        out
    }

    /// the state the server has already, to send again with a new rate: it takes one for a song it knows only
    /// with a playing or paused state, so a song still opening goes out as playing.
    pub fn in_place(&self) -> Vec<(String, PlaybackState, u64)> {
        let mut out = Vec::new();
        if self.announced {
            self.emit(&mut out, if self.status == Some(PlayerStatus::Paused) { PlaybackState::Paused } else { PlaybackState::Playing });
        }
        out
    }

    /// Ends the server's session for this song, for quitting, private mode or reporting off.
    pub fn stop(&mut self) -> Option<(String, PlaybackState, u64)> {
        if !self.announced {
            return None;
        }
        self.announced = false;
        Some((self.song.clone()?, PlaybackState::Stopped, self.position_ms))
    }

    fn announce(&mut self, out: &mut Vec<(String, PlaybackState, u64)>) {
        if self.song.is_some() {
            self.announced = true;
            self.emit(out, PlaybackState::Starting);
        }
    }

    fn emit(&self, out: &mut Vec<(String, PlaybackState, u64)>, state: PlaybackState) {
        if let Some(id) = &self.song {
            out.push((id.clone(), state, self.position_ms));
        }
    }
}

/// True once enough of the track was heard for it to count as a play.
pub fn play_counts(duration: Duration, heard: Duration, threshold: PlayThreshold) -> bool {
    threshold.needed(duration).is_some_and(|needed| heard >= needed)
}

impl PlayReporter {
    pub fn new(sink: Arc<dyn ReportSink>) -> Self {
        Self { sink, store: None, state: Mutex::new(State { mode: ScrobbleMode::Server, listenbrainz: None, private: false, threshold: PlayThreshold::default(), current: None, queue: VecDeque::new() }), live_enabled: AtomicBool::new(false), following: AtomicBool::new(false), live: Mutex::default(), sent_rate: Default::default(), server_session: Mutex::default(), flushing: Default::default() }
    }

    /// Turns live playback reports on where the server has `playbackReport`.
    pub fn set_live_reports(&self, on: bool) {
        self.live_enabled.store(on, AtomicOrdering::Release);
    }

    /// [`Self::live_event_at`] for something that happened just now.
    pub async fn live_event(&self, event: LiveEvent) {
        self.live_event_at(event, Instant::now()).await;
    }

    /// feeds one player event from `at` to the live reports and sends what it gives, in order.
    /// Nothing goes out while private or without the extension. A lost report isn't retried.
    pub async fn live_event_at(&self, event: LiveEvent, at: Instant) {
        let mut sent_rate = self.sent_rate.lock().await;
        let reports = self.live.lock().expect("live reports").on_event(event, at);
        self.send(&mut sent_rate, reports, at).await;
    }

    /// Tells the server this player stopped, if it was told something is playing.
    pub async fn stop_live(&self) {
        let _sending = self.sent_rate.lock().await;
        let report = self.stop_report();
        if let Some((id, state, position)) = report
            && self.live_enabled.load(AtomicOrdering::Acquire)
        {
            let _ = self.sink.playback(&id, state, position).await;
        }
    }

    fn stop_report(&self) -> Option<(String, PlaybackState, u64)> {
        let tracked = self.live.lock().expect("live reports").stop();
        let (id, last_position) = self.server_session.lock().expect("server session").take()?;
        let position = tracked.filter(|(song, _, _)| song == &id).map_or(last_position, |(_, _, position)| position);
        Some((id, PlaybackState::Stopped, position))
    }

    /// "Share what I'm playing". reports go on either way, their rate says whether this player shares.
    pub async fn set_sharing(&self, on: bool) {
        self.change_rate(|sink| sink.set_shared(on)).await;
    }

    /// the listen-along flags changed: "Let listeners control playback", following someone, a song queued for
    /// the session.
    pub async fn set_listen_flags(&self, control: bool, following: bool, queued: bool) {
        self.following.store(following, AtomicOrdering::Release);
        self.change_rate(|sink| sink.set_listen_flags(control, following, queued)).await;
    }

    async fn change_rate(&self, change: impl FnOnce(&dyn ReportSink)) {
        let mut sent_rate = self.sent_rate.lock().await;
        change(&*self.sink);
        if self.sink.report_rate() != *sent_rate {
            let reports = self.live.lock().expect("live reports").in_place();
            self.send(&mut sent_rate, reports, Instant::now()).await;
        }
    }

    /// tells a session again that the server turned out not to have: it restarted, or a report never got there.
    pub async fn restore_lost(&self) {
        let mut sent_rate = self.sent_rate.lock().await;
        if !self.sink.take_lost() {
            return;
        }
        let reports = {
            let mut live = self.live.lock().expect("live reports");
            if live.announced { live.restart() } else { Vec::new() }
        };
        self.send(&mut sent_rate, reports, Instant::now()).await;
    }

    /// this player listens along with someone on the server.
    pub fn following(&self) -> bool {
        self.following.load(AtomicOrdering::Acquire)
    }

    fn live_now(&self) -> bool {
        let st = self.state.lock().expect("reporter state");
        self.live_enabled.load(AtomicOrdering::Acquire) && !st.private && st.mode == ScrobbleMode::Server
    }

    /// sends states computed at `at`, with playing positions moved on to now.
    async fn send(&self, sent_rate: &mut Option<f64>, reports: Vec<(String, PlaybackState, u64)>, at: Instant) {
        for (id, state, position) in reports {
            // private mode may have come on since the one before
            if !self.live_now() {
                return;
            }
            let moved = if state == PlaybackState::Playing { at.elapsed().as_millis() as u64 } else { 0 };
            *sent_rate = self.sink.report_rate();
            if self.sink.playback(&id, state, position + moved).await.is_ok() {
                *self.server_session.lock().expect("server session") = (state != PlaybackState::Stopped).then_some((id, position + moved));
            }
        }
    }

    /// A reporter that keeps unsent plays in `store` across restarts. Call [`Self::flush`] to retry them.
    pub fn with_store(sink: Arc<dyn ReportSink>, store: Arc<dyn PlayStore>) -> Self {
        let queue = store.load().into_iter().map(|(seq, song_id, played_at_ms)| Pending { seq: Some(seq), song_id, played_at_ms }).collect();
        let threshold = store.play_threshold().unwrap_or_default();
        Self { sink, store: Some(store), state: Mutex::new(State { mode: ScrobbleMode::Server, listenbrainz: None, private: false, threshold, current: None, queue }), live_enabled: AtomicBool::new(false), following: AtomicBool::new(false), live: Mutex::default(), sent_rate: Default::default(), server_session: Mutex::default(), flushing: Default::default() }
    }

    pub fn scrobble_mode(&self) -> ScrobbleMode {
        self.state.lock().expect("reporter state").mode
    }

    /// Change destinations without moving or discarding either destination's pending plays.
    /// Pass the returned choice to [`Self::scrobble_mode_changed`] on the async runtime.
    pub fn set_scrobble_mode(&self, mode: ScrobbleMode) -> ScrobbleMode {
        let mut st = self.state.lock().expect("reporter state");
        let previous = st.mode;
        if st.mode == mode {
            return previous;
        }
        st.mode = mode;
        if mode != ScrobbleMode::ListenBrainz && let Some(direct) = &mut st.listenbrainz {
            direct.pause();
        }
        if let Some(cur) = &mut st.current {
            cur.announced = false;
            cur.direct_announced = false;
            cur.suppressed |= mode == ScrobbleMode::Off;
        }
        previous
    }

    /// Close a previously reported server session, or start one at the current position.
    pub async fn scrobble_mode_changed(&self, previous: ScrobbleMode) {
        let mut sent_rate = self.sent_rate.lock().await;
        if previous == self.scrobble_mode() {
            return;
        }
        if previous == ScrobbleMode::Server {
            if let Some((id, state, position)) = self.stop_report()
                && self.live_enabled.load(AtomicOrdering::Acquire)
            {
                let _ = self.sink.playback(&id, state, position).await;
            }
            *sent_rate = None;
        }
        if self.live_now() {
            let reports = self.live.lock().expect("live reports").restart();
            self.send(&mut sent_rate, reports, Instant::now()).await;
        }
    }

    /// Restore a verified token from the account's settings. Disconnect discards unsent listens.
    pub fn set_listenbrainz(&self, token: Option<String>) {
        let Some(library) = self.store.as_ref().and_then(|s| s.library()) else { return };
        let mut st = self.state.lock().expect("reporter state");
        st.listenbrainz = None;
        if let Some(cur) = &mut st.current {
            cur.direct_announced = false;
        }
        if let Some(token) = token {
            st.listenbrainz = Connection::new(&token, library.clone(), self.sink.clone());
        } else if let Err(e) = library.retain_listens(None) {
            tracing::warn!("couldn't clear queued listens: {e}");
        }
    }

    /// Stop this account's requests without discarding its offline listens.
    pub fn suspend_listenbrainz(&self) {
        self.state.lock().expect("reporter state").listenbrainz = None;
    }

    /// When a play counts, for this account.
    pub fn play_threshold(&self) -> PlayThreshold {
        self.state.lock().expect("reporter state").threshold
    }

    /// Changes when a play counts and saves it with the account.
    /// Applies to the playing song too if it hasn't counted yet.
    pub fn set_play_threshold(&self, threshold: PlayThreshold) -> Result<()> {
        self.state.lock().expect("reporter state").threshold = threshold;
        match &self.store {
            Some(store) => store.save_play_threshold(threshold),
            None => Ok(()),
        }
    }

    pub fn is_private(&self) -> bool {
        self.state.lock().expect("reporter state").private
    }

    /// Plays waiting to be submitted after a network failure or private mode.
    pub fn queued(&self) -> usize {
        self.state.lock().expect("reporter state").queue.len()
    }

    /// Turns private mode on or off. Turning it off flushes queued plays.
    pub async fn set_private(&self, private: bool) {
        let leaving_private = {
            let mut st = self.state.lock().expect("reporter state");
            let was = st.private;
            st.private = private;
            if private && let Some(direct) = &mut st.listenbrainz {
                direct.pause();
            }
            if private && let Some(cur) = st.current.as_mut() {
                cur.suppressed = true;
            }
            (was && !private, private && !was)
        };
        let (leaving_private, entering_private) = leaving_private;
        // The server's now-playing entry ends as the player goes quiet.
        if entering_private {
            self.stop_live().await;
        }
        if leaving_private {
            let _ = self.flush().await;
        }
    }

    /// a new track became current. now-playing waits until its audio is heard, so a song
    /// restored or loaded paused never shows as playing.
    pub async fn track_started(&self, play: TrackPlay) {
        let mut st = self.state.lock().expect("reporter state");
        if let Some(direct) = &mut st.listenbrainz {
            direct.stop_playing();
        }
        let suppressed = st.private || st.mode == ScrobbleMode::Off;
        st.current = Some(Current { play, heard: Duration::ZERO, suppressed, submitted: false, announced: false, direct_announced: false });
    }

    /// Adds audio heard since the last call, and queues the play once it crosses the threshold.
    pub async fn advance(&self, heard_since_last: Duration) {
        let (announce, submit) = {
            let mut st = self.state.lock().expect("reporter state");
            let threshold = st.threshold;
            let mode = st.mode;
            let ready = mode == ScrobbleMode::Server || (mode == ScrobbleMode::ListenBrainz && st.listenbrainz.is_some() && self.sink.reports_allowed());
            let Some(cur) = st.current.as_mut() else { return };
            cur.heard += heard_since_last;
            // where the server takes live states, those already tell it what plays.
            let legacy = mode == ScrobbleMode::Server && !self.live_enabled.load(AtomicOrdering::Acquire);
            let announce = (legacy && !cur.suppressed && !cur.announced && !heard_since_last.is_zero()).then(|| {
                cur.announced = true;
                cur.play.song_id.clone()
            });
            let submit = if ready && !cur.suppressed && !cur.submitted && play_counts(cur.play.duration, cur.heard, threshold) {
                cur.submitted = true;
                let song_id = cur.play.song_id.clone();
                let played_at_ms = cur.play.started_at_ms;
                if mode == ScrobbleMode::Server {
                    let seq = self.store.as_ref().and_then(|s| s.add(&song_id, played_at_ms));
                    push_bounded(&mut st.queue, Pending { seq, song_id, played_at_ms });
                }
                !st.private
            } else {
                false
            };
            if let State { mode: ScrobbleMode::ListenBrainz, listenbrainz: Some(direct), current: Some(cur), .. } = &mut *st {
                if !cur.suppressed && !cur.direct_announced && !heard_since_last.is_zero() {
                    cur.direct_announced = direct.report(&cur.play.song_id, None);
                }
                if submit {
                    direct.report(&cur.play.song_id, Some(cur.play.started_at_ms));
                }
            }
            (announce, submit)
        };
        if let Some(song_id) = announce {
            // a lost now-playing report isn't worth retrying
            if self.scrobble_mode() == ScrobbleMode::Server && !self.is_private() {
                let _ = self.sink.now_playing(&song_id).await;
            }
        }
        if submit {
            let _ = self.flush().await;
        }
    }

    /// The current track ended or was replaced.
    pub fn track_ended(&self) {
        let mut st = self.state.lock().expect("reporter state");
        st.current = None;
        if let Some(direct) = &mut st.listenbrainz {
            direct.stop_playing();
        }
    }

    /// plays stored meanwhile by something else, as when an older set of this account was joined.
    fn take_stored(&self) {
        let Some(store) = &self.store else { return };
        let mut st = self.state.lock().expect("reporter state");
        let queued: std::collections::HashSet<i64> = st.queue.iter().filter_map(|p| p.seq).collect();
        for (seq, song_id, played_at_ms) in store.load().into_iter().filter(|(seq, _, _)| !queued.contains(seq)) {
            push_bounded(&mut st.queue, Pending { seq: Some(seq), song_id, played_at_ms });
        }
    }

    /// Tries to send queued plays, stopping at the first failure so order is kept.
    /// Does nothing in private mode.
    pub async fn flush(&self) -> Result<()> {
        self.flush_listenbrainz();
        let _sending = self.flushing.lock().await;
        self.take_stored();
        loop {
            let next = {
                let st = self.state.lock().expect("reporter state");
                if st.private || st.mode != ScrobbleMode::Server {
                    return Ok(());
                }
                st.queue.front().map(|p| (p.seq, p.song_id.clone(), p.played_at_ms))
            };
            let Some((seq, id, at)) = next else { return Ok(()) };
            match self.sink.submit(&id, at).await {
                Ok(()) => {
                    self.forget(seq);
                    if let Some(store) = &self.store {
                        store.played(&id, at);
                    }
                }
                Err(e @ Error::Subsonic { .. }) if !e.is_auth_failure() => self.forget(seq),
                Err(e) => return Err(e),
            }
        }
    }

    /// Wake only the direct-report worker. Call within the app's async runtime.
    pub fn flush_listenbrainz(&self) {
        if let State { mode: ScrobbleMode::ListenBrainz, private: false, listenbrainz: Some(direct), .. } = &mut *self.state.lock().expect("reporter state") {
            direct.flush();
        }
    }

    fn forget(&self, seq: Option<i64>) {
        self.state.lock().expect("reporter state").queue.pop_front();
        if let (Some(store), Some(seq)) = (&self.store, seq) {
            store.remove(seq);
        }
    }
}

fn push_bounded(queue: &mut VecDeque<Pending>, item: Pending) {
    if queue.len() >= MAX_QUEUED {
        queue.pop_front();
    }
    queue.push_back(item);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        now_playing: Mutex<Vec<String>>,
        submitted: Mutex<Vec<(String, u64)>>,
        fail: Mutex<bool>,
    }

    #[async_trait]
    impl ReportSink for Fake {
        async fn now_playing(&self, id: &str) -> Result<()> {
            self.now_playing.lock().unwrap().push(id.to_string());
            Ok(())
        }
        async fn submit(&self, id: &str, at: u64) -> Result<()> {
            if *self.fail.lock().unwrap() {
                return Err(Error::Network("offline".into()));
            }
            self.submitted.lock().unwrap().push((id.to_string(), at));
            Ok(())
        }
    }

    /// keeps live reports with the flags they went out with, as bits: shared 1, control 2. its first report can
    /// take as long as to a far server.
    #[derive(Default)]
    struct LiveFake {
        flags: std::sync::atomic::AtomicU8,
        lost: AtomicBool,
        first_ms: std::sync::atomic::AtomicU64,
        sent: Mutex<Vec<(u8, PlaybackState)>>,
    }

    impl LiveFake {
        fn set(&self, bit: u8, on: bool) {
            if on { self.flags.fetch_or(bit, AtomicOrdering::AcqRel) } else { self.flags.fetch_and(!bit, AtomicOrdering::AcqRel) };
        }

        fn take(&self) -> Vec<(u8, PlaybackState)> {
            std::mem::take(&mut self.sent.lock().unwrap())
        }
    }

    #[async_trait]
    impl ReportSink for LiveFake {
        async fn now_playing(&self, _: &str) -> Result<()> {
            Ok(())
        }
        async fn submit(&self, _: &str, _: u64) -> Result<()> {
            Ok(())
        }
        async fn playback(&self, _: &str, state: PlaybackState, _: u64) -> Result<()> {
            let flags = self.flags.load(AtomicOrdering::Acquire);
            tokio::time::sleep(Duration::from_millis(self.first_ms.swap(0, AtomicOrdering::AcqRel))).await;
            self.sent.lock().unwrap().push((flags, state));
            Ok(())
        }
        fn set_shared(&self, on: bool) {
            self.set(1, on);
        }
        fn set_listen_flags(&self, control: bool, _: bool, _: bool) {
            self.set(2, control);
        }
        fn report_rate(&self) -> Option<f64> {
            Some(1.0 + f64::from(self.flags.load(AtomicOrdering::Acquire)) * 1e-9)
        }
        fn take_lost(&self) -> bool {
            self.lost.swap(false, AtomicOrdering::AcqRel)
        }
    }

    fn live() -> (Arc<LiveFake>, Arc<PlayReporter>) {
        let sink = Arc::new(LiveFake::default());
        let r = Arc::new(PlayReporter::new(sink.clone()));
        r.set_live_reports(true);
        (sink, r)
    }

    /// one session all along: never a second start, never a stop. and sharing turned off leaves at once, whatever
    /// the player is doing then.
    #[tokio::test]
    async fn sharing_and_flags_change_in_place_while_the_song_opens_plays_or_is_paused() {
        use PlaybackState::*;
        let (sink, r) = live();
        r.live_event(LiveEvent::Track(Some("s".into()))).await;
        r.set_sharing(true).await;
        assert!(sink.take().is_empty(), "nothing plays yet");
        for (status, known, again) in [(PlayerStatus::Buffering, Starting, Playing), (PlayerStatus::Playing, Playing, Playing), (PlayerStatus::Paused, Paused, Paused)] {
            r.live_event(LiveEvent::Status(status)).await;
            assert_eq!(sink.take(), [(1, known)]);
            r.set_listen_flags(true, false, false).await;
            r.set_listen_flags(true, false, false).await;
            r.set_sharing(false).await;
            r.set_listen_flags(false, false, false).await;
            r.set_sharing(true).await;
            assert_eq!(sink.take(), [(3, again), (2, again), (0, again), (1, again)]);
        }
        r.set_private(true).await;
        assert_eq!(sink.take(), [(1, Stopped)]);
        r.set_sharing(false).await;
        r.set_sharing(true).await;
        r.live_event(LiveEvent::Status(PlayerStatus::Playing)).await;
        assert!(sink.take().is_empty());
    }

    /// a flag's report still on its way can't land after the stop and leave a private listener showing.
    #[tokio::test]
    async fn private_mode_is_the_last_word_whatever_is_still_on_its_way() {
        let (sink, r) = live();
        r.live_event(LiveEvent::Track(Some("s".into()))).await;
        r.live_event(LiveEvent::Status(PlayerStatus::Playing)).await;
        sink.first_ms.store(100, AtomicOrdering::Release);
        let flag = tokio::spawn({
            let r = r.clone();
            async move { r.set_sharing(true).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        r.set_private(true).await;
        flag.await.unwrap();
        assert_eq!(sink.take().last(), Some(&(1, PlaybackState::Stopped)));
    }

    /// player events that waited behind a slow report aren't seeks: each is placed by when it happened.
    #[tokio::test]
    async fn a_slow_server_hears_no_seeks_that_didnt_happen() {
        let (sink, r) = live();
        let start = Instant::now();
        r.live_event_at(LiveEvent::Track(Some("s".into())), start).await;
        sink.first_ms.store(1300, AtomicOrdering::Release);
        r.live_event_at(LiveEvent::Status(PlayerStatus::Playing), start).await;
        for quarter in 1..=8u64 {
            let ms = quarter * 250;
            r.live_event_at(LiveEvent::Position(ms), start + Duration::from_millis(ms)).await;
        }
        assert_eq!(sink.take(), [(0, PlaybackState::Starting), (0, PlaybackState::Playing)]);
    }

    #[tokio::test]
    async fn a_session_the_server_lost_is_told_again_once() {
        let (sink, r) = live();
        r.live_event(LiveEvent::Track(Some("s".into()))).await;
        r.live_event(LiveEvent::Status(PlayerStatus::Playing)).await;
        sink.take();
        sink.lost.store(true, AtomicOrdering::Release);
        r.restore_lost().await;
        r.restore_lost().await;
        assert_eq!(sink.take(), [(0, PlaybackState::Starting), (0, PlaybackState::Playing)]);
    }

    fn play(id: &str, secs: u64) -> TrackPlay {
        TrackPlay { song_id: id.into(), duration: Duration::from_secs(secs), started_at_ms: 1_700_000_000_000 }
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn default_is_sixty_percent_or_four_minutes() {
        let t = PlayThreshold::default();
        assert_eq!(t, PlayThreshold { percent: 60, cap_at_four_minutes: true });
        assert!(!play_counts(secs(20), secs(20), t), "too short");
        assert!(!play_counts(secs(29), secs(29), t), "just under 30 s");
        assert!(play_counts(secs(30), secs(18), t), "30 s counts");
        assert!(!play_counts(secs(200), secs(119), t));
        assert!(play_counts(secs(200), secs(120), t));
        assert!(!play_counts(secs(3600), secs(239), t));
        assert!(play_counts(secs(3600), secs(240), t), "four minutes on a long track");
    }

    #[test]
    fn each_share_counts_at_its_own_point() {
        for (percent, needed) in [(25, 75), (50, 150), (60, 180), (75, 225), (90, 270)] {
            let t = PlayThreshold::new(percent, false).unwrap();
            assert!(!play_counts(secs(300), secs(needed - 1), t), "{percent}% one second early");
            assert!(play_counts(secs(300), secs(needed), t), "{percent}% at {needed} s");
            assert_eq!(t.needed(secs(10)), None, "{percent}%: under 30 s never counts");
        }
        assert_eq!(PlayThreshold::new(40, true), None, "not a choice");
        assert_eq!(PlayThreshold::new(0, true), None);
    }

    #[test]
    fn four_minute_cap_only_when_on() {
        let on = PlayThreshold::new(90, true).unwrap();
        let off = PlayThreshold::new(90, false).unwrap();
        // For a 10 min song, 90% is 9 min.
        assert!(play_counts(secs(600), secs(240), on));
        assert!(!play_counts(secs(600), secs(240), off));
        assert!(play_counts(secs(600), secs(540), off));
        // A short song reaches its share before four minutes either way.
        assert_eq!(on.needed(secs(100)), Some(secs(90)));
        assert_eq!(off.needed(secs(100)), Some(secs(90)));
        // 25% of 20 minutes is 5 min, so the cap still wins.
        assert_eq!(PlayThreshold::new(25, true).unwrap().needed(secs(1200)), Some(secs(240)));
    }

    #[test]
    fn stored_form_round_trips_and_refuses_junk() {
        for percent in PlayThreshold::PERCENT_CHOICES {
            for cap in [true, false] {
                let t = PlayThreshold::new(percent, cap).unwrap();
                assert_eq!(PlayThreshold::from_stored(&t.to_stored()), Some(t));
            }
        }
        for junk in ["", "60", "61 1", "60 2", "sixty 1", "60 1 1"] {
            assert_eq!(PlayThreshold::from_stored(junk), None, "{junk:?}");
        }
    }

    #[tokio::test]
    async fn a_change_applies_to_the_song_playing_until_it_counts() {
        let fake = Arc::new(Fake::default());
        let r = PlayReporter::new(fake.clone());
        r.track_started(play("a", 300)).await;
        r.advance(secs(100)).await;
        assert!(fake.submitted.lock().unwrap().is_empty(), "100 of 300 s is under 60%");
        // Lowering it below what was already heard counts at the next bit of audio.
        r.set_play_threshold(PlayThreshold::new(25, true).unwrap()).unwrap();
        r.advance(Duration::from_millis(10)).await;
        assert_eq!(fake.submitted.lock().unwrap().len(), 1);
        // Raising it after it counted doesn't take the play back or send it twice.
        r.set_play_threshold(PlayThreshold::new(90, false).unwrap()).unwrap();
        r.advance(secs(200)).await;
        assert_eq!(fake.submitted.lock().unwrap().len(), 1);
        r.track_ended();

        // Raised before the next song crosses, so that song waits for the new point.
        r.track_started(play("b", 300)).await;
        r.advance(secs(240)).await;
        assert_eq!(fake.submitted.lock().unwrap().len(), 1, "90% with no cap needs 270 s");
        r.advance(secs(30)).await;
        assert_eq!(fake.submitted.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn submits_once_at_threshold_with_start_time() {
        let fake = Arc::new(Fake::default());
        let r = PlayReporter::new(fake.clone());
        r.track_started(play("a", 200)).await;
        r.advance(Duration::from_secs(60)).await;
        assert_eq!(*fake.now_playing.lock().unwrap(), ["a"]);
        r.advance(Duration::from_secs(59)).await;
        assert!(fake.submitted.lock().unwrap().is_empty(), "119 s of 200 is under 60%");
        r.advance(Duration::from_secs(1)).await;
        r.advance(Duration::from_secs(60)).await;
        assert_eq!(*fake.submitted.lock().unwrap(), [("a".to_string(), 1_700_000_000_000)]);
    }

    #[tokio::test]
    async fn private_mode_reports_nothing() {
        let fake = Arc::new(Fake::default());
        let r = PlayReporter::new(fake.clone());
        r.set_private(true).await;
        r.track_started(play("a", 200)).await;
        r.advance(Duration::from_secs(200)).await;
        r.track_ended();
        assert!(fake.now_playing.lock().unwrap().is_empty());
        assert!(fake.submitted.lock().unwrap().is_empty());
        assert_eq!(r.queued(), 0);
    }

    #[tokio::test]
    async fn turning_private_on_mid_track_cancels_it_and_off_does_not_revive_it() {
        let fake = Arc::new(Fake::default());
        let r = PlayReporter::new(fake.clone());
        r.track_started(play("a", 200)).await;
        r.advance(Duration::from_secs(10)).await;
        r.set_private(true).await;
        r.advance(Duration::from_secs(150)).await;
        r.set_private(false).await;
        r.advance(Duration::from_secs(50)).await;
        assert!(fake.submitted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn track_started_while_private_stays_private_after_mode_ends() {
        let fake = Arc::new(Fake::default());
        let r = PlayReporter::new(fake.clone());
        r.set_private(true).await;
        r.track_started(play("a", 200)).await;
        r.set_private(false).await;
        r.advance(Duration::from_secs(200)).await;
        assert!(fake.submitted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn queued_plays_wait_through_private_mode_and_failures_keep_order() {
        let fake = Arc::new(Fake::default());
        let r = PlayReporter::new(fake.clone());
        *fake.fail.lock().unwrap() = true;
        r.track_started(play("a", 200)).await;
        r.advance(Duration::from_secs(150)).await;
        r.track_ended();
        r.track_started(play("b", 200)).await;
        r.advance(Duration::from_secs(150)).await;
        r.track_ended();
        assert_eq!(r.queued(), 2, "network failure keeps plays queued");
        r.set_private(true).await;
        *fake.fail.lock().unwrap() = false;
        r.flush().await.unwrap();
        assert!(fake.submitted.lock().unwrap().is_empty(), "no flush in private mode");
        r.set_private(false).await;
        let submitted = fake.submitted.lock().unwrap().clone();
        assert_eq!(submitted.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(r.queued(), 0);
    }

    #[derive(Default)]
    struct MemStore {
        rows: Mutex<Vec<(i64, String, u64)>>,
        played: Mutex<Vec<String>>,
        next: Mutex<i64>,
    }

    impl PlayStore for MemStore {
        fn load(&self) -> Vec<(i64, String, u64)> {
            self.rows.lock().unwrap().clone()
        }
        fn add(&self, song_id: &str, at: u64) -> Option<i64> {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            self.rows.lock().unwrap().push((*n, song_id.to_string(), at));
            Some(*n)
        }
        fn remove(&self, seq: i64) {
            self.rows.lock().unwrap().retain(|(s, _, _)| *s != seq);
        }
        fn played(&self, song_id: &str, _: u64) {
            self.played.lock().unwrap().push(song_id.to_string());
        }
    }

    #[tokio::test]
    async fn unsent_plays_survive_a_restart_and_are_counted_locally() {
        let fake = Arc::new(Fake::default());
        *fake.fail.lock().unwrap() = true;
        let store = Arc::new(MemStore::default());
        {
            let r = PlayReporter::with_store(fake.clone(), store.clone());
            r.track_started(play("a", 200)).await;
            r.advance(Duration::from_secs(150)).await;
            r.track_ended();
            assert_eq!(r.queued(), 1);
        }
        assert_eq!(store.rows.lock().unwrap().len(), 1, "persisted before sending");

        // A new reporter after a crash picks it up and delivers it.
        *fake.fail.lock().unwrap() = false;
        let r = PlayReporter::with_store(fake.clone(), store.clone());
        assert_eq!(r.queued(), 1);
        r.flush().await.unwrap();
        assert_eq!(fake.submitted.lock().unwrap().iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(store.rows.lock().unwrap().is_empty());
        assert_eq!(*store.played.lock().unwrap(), ["a"]);
    }

    #[tokio::test]
    async fn server_rejection_drops_the_play_without_retrying() {
        struct Reject;
        #[async_trait]
        impl ReportSink for Reject {
            async fn now_playing(&self, _: &str) -> Result<()> { Ok(()) }
            async fn submit(&self, _: &str, _: u64) -> Result<()> {
                Err(Error::Subsonic { code: 70, endpoint: "scrobble".into(), message: "not found".into() })
            }
        }
        let r = PlayReporter::new(Arc::new(Reject));
        r.track_started(play("a", 200)).await;
        r.advance(Duration::from_secs(200)).await;
        assert_eq!(r.queued(), 0);
    }
}
