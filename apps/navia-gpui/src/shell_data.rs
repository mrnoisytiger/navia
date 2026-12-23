//! library data for pages, cached so a page never asks the library twice.

use crate::i18n::tr;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Animation, AnimationExt, AnyElement, Context, Pixels, RenderImage, SharedString, div, point, px};

use crate::art::{BakeKind, Job};
use crate::color::{Srgb, tint_vivid};
use crate::page_tone::{PageTone, PageToneColor};
use crate::theme::size::{APPLE_BAND_TITLE_REACH, APPLE_BANNER_ASPECT, APPLE_BANNER_FADE_FROM, APPLE_BANNER_FADE_TO, APPLE_BANNER_FOOT_BLUR, APPLE_BANNER_FOOT_BLUR_FROM, APPLE_BANNER_FOOT_BLUR_FULL, APPLE_BANNER_FOOT_BLUR_STEPS, APPLE_BANNER_PARALLAX, APPLE_COLLAPSE_BLUR, PAGE_TINT_H, PAGE_TINT_MID, PAGE_TINT_MID_AT, PAGE_TINT_TOP, PAGE_TONE_FADE, PAGE_TONE_FADE_OPACITY, PAGE_TONE_REACH, PAGE_TONE_REACH_WINDOW, PAGE_TONE_SOLID, SCROLL_EDGE_REACH, TOPBAR_H};
use crate::theme::motion;
use crate::model::{Artist, Library};
use crate::pages::{AlbumScope, DiscoverTab, Route};
use crate::model::ReleaseSection;
use crate::shell::{Layout, Shell};

const BAKE_DEBOUNCE: Duration = Duration::from_millis(140);
/// How many decoded bytes the page bakes may hold before the least recently drawn go. Each is
/// window-sized, around 13 MB on a 3:2 laptop at 150%, so the limit is in bytes.
const HERO_BAKE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub struct BakeCache {
    /// Width, height, the image, and the frame it was last requested in.
    pub items: HashMap<(BakeKind, SharedString), (u32, u32, Arc<RenderImage>, u64)>,
    pub generation: u64,
    /// each bake asked for and not back yet: its size and the ask's generation. a page asks for several at once.
    pub pending: HashMap<(BakeKind, SharedString), (u32, u32, u64)>,
}

impl BakeCache {
    /// Drops every bake and its pending request while the window is hidden, so the next draw asks again.
    pub fn release(&mut self) -> Vec<Arc<RenderImage>> {
        self.pending.clear();
        self.items.drain().map(|(_, (_, _, image, _))| image).collect()
    }
}

impl Shell {
    pub fn load_catalog(&mut self, library: &Arc<dyn Library>) {
        self.albums = library.albums();
        self.artists = library.artists();
        self.playlists_full = library.playlist_details();
        self.genres = library.genres();
        self.genres_view.page = library.genre_page();
        self.artist_index = self.artists.iter().enumerate().map(|(i, a)| (a.name.clone(), i as u32)).collect();
        self.artist_ids = self.artists.iter().enumerate().map(|(i, a)| (a.id.clone(), i as u32)).collect();
        self.album_stars = self.albums.iter().filter(|a| a.starred).map(|a| a.id.clone()).collect();
        self.album_filters.renew();
        self.artist_filters.renew();
        self.artist_stars = self.artists.iter().filter(|a| a.starred).map(|a| a.id.clone()).collect();
        self.smart_library_changed();
        self.invalidate_page();
    }

    pub fn artist_named(&self, name: &SharedString) -> Option<&Artist> {
        self.artist_index.get(name).and_then(|i| self.artists.get(*i as usize))
    }

    /// the artist with the server's `id`, else the one written like `name`: a tag often spells a name its own way.
    pub fn artist_of(&self, id: Option<&SharedString>, name: &SharedString) -> Option<&Artist> {
        id.and_then(|id| self.artist_ids.get(id)).and_then(|i| self.artists.get(*i as usize)).or_else(|| self.artist_named(name))
    }

    pub fn artist_for_page(&self, id: &str) -> Option<Artist> {
        self.artist_ids.get(id).and_then(|i| self.artists.get(*i as usize)).cloned().or_else(|| {
            self.core.as_ref().filter(|_| self.prefs.external_media && navia_core::external::provider(id).is_some())?.lib.external_artist(id)
        })
    }

    pub fn top_songs(&mut self, artist_id: &SharedString) -> Vec<u32> {
        self.top_songs_known(artist_id).unwrap_or_default()
    }

    /// `None` while they're asked.
    pub fn top_songs_known(&mut self, artist_id: &SharedString) -> Option<Vec<u32>> {
        if let Some(cached) = self.top_song_cache.get(artist_id) {
            return cached.clone();
        }
        let top = self.library.as_ref().map_or(Some(Vec::new()), |l| l.artist_top_songs(artist_id));
        self.top_song_cache.insert(artist_id.clone(), top.clone());
        top
    }

    pub fn similar_songs(&mut self, artist_id: &SharedString) -> Vec<u32> {
        if let Some(cached) = self.similar_cache.get(artist_id) {
            return cached.clone();
        }
        let found = self.library.as_ref().map(|l| l.similar_songs(artist_id)).unwrap_or_default();
        self.similar_cache.insert(artist_id.clone(), found.clone());
        found
    }

    pub fn artist_albums(&mut self, artist_id: &SharedString) -> Vec<u32> {
        self.library.as_ref().map(|l| l.artist_albums(artist_id)).unwrap_or_default()
    }

    /// The artist's albums by release type. `None` while the answer is on its way.
    pub fn artist_discography(&mut self, artist_id: &SharedString) -> Option<crate::model::Discography> {
        let external = self.prefs.external_media && !self.is_offline();
        self.library.as_ref()?.artist_discography(artist_id, external, &mut self.albums)
    }

    pub fn album_tracks_cached(&mut self, album_id: &SharedString) -> Vec<u32> {
        if let Some(cached) = self.album_track_cache.get(album_id) {
            return cached.clone();
        }
        let tracks: Vec<u32> = self.library.as_ref().map(|l| l.album_tracks(album_id).into_iter().map(|t| t.song).collect()).unwrap_or_default();
        self.album_track_cache.insert(album_id.clone(), tracks.clone());
        tracks
    }

    /// Top songs, or anything by the artist when the server has no top songs, which need Last.fm.
    pub fn artist_playable(&mut self, artist_id: &SharedString) -> Vec<u32> {
        let top = self.top_songs(artist_id);
        if !top.is_empty() {
            return top;
        }
        self.library.as_ref().map(|l| l.artist_songs(artist_id)).unwrap_or_default()
    }

    pub fn top_genre(&mut self, artist_id: &SharedString) -> SharedString {
        let top = self.top_songs(artist_id);
        top.first().and_then(|ix| self.song_peek(*ix)).map(|s| s.genre.clone()).unwrap_or_default()
    }

    pub fn play_essentials(&mut self, artist_id: &SharedString, cx: &mut Context<Self>) {
        let Some(library) = self.library.clone() else { return };
        self.play_songs(library.essential_songs(artist_id), 0, false, cx);
    }

    pub fn start_artist_radio(&mut self, artist_id: &SharedString, cx: &mut Context<Self>) {
        if self.core.is_some() {
            self.core_start_radio(crate::core_player::RadioSeed::Artist(artist_id.to_string()), cx);
            return;
        }
        let songs = self.similar_songs(artist_id);
        self.play_songs(songs, 0, false, cx);
    }

    /// Starts a queue of similar songs beginning with this one. Hides the option for this song if
    /// the server has nothing.
    pub fn start_song_radio(&mut self, song_ix: u32, cx: &mut Context<Self>) {
        if self.core.is_some() {
            self.play_as_radio(song_ix, cx);
            return;
        }
        let artist = self.song_peek(song_ix).and_then(|s| self.artist_of(s.artist_ids.first(), &s.artist).map(|a| a.id.clone()));
        let similar: Vec<u32> = artist.map(|id| self.similar_songs(&id)).unwrap_or_default();
        let mut queue = vec![song_ix];
        queue.extend(similar.iter().copied().filter(|s| *s != song_ix));
        if queue.len() > 1 {
            self.play_songs(queue, 0, false, cx);
        } else if let Some(song) = self.song_peek(song_ix) {
            self.no_song_radio.insert(song.id);
            self.show_toast(tr("The server has no similar songs for that one"), cx);
        }
    }

    pub fn play_alone(&mut self, song_ix: u32, cx: &mut Context<Self>) {
        self.play_source = None;
        self.play_songs(vec![song_ix], 0, false, cx);
    }

    fn play_as_radio(&mut self, song_ix: u32, cx: &mut Context<Self>) {
        if self.player.shuffle {
            self.toggle_shuffle(cx);
        }
        if self.core.is_none() {
            let artist = self.song_peek(song_ix).and_then(|s| self.artist_of(s.artist_ids.first(), &s.artist).map(|a| a.id.clone()));
            let mut queue = vec![song_ix];
            queue.extend(artist.map(|id| self.similar_songs(&id)).unwrap_or_default().into_iter().filter(|s| *s != song_ix));
            self.play_songs(queue, 0, false, cx);
            return;
        }
        let Some(song) = self.song_peek(song_ix) else { return };
        self.play_source = Some(navia_core::queue_order::QueueSource { name: song.title.to_string(), radio: true, link: None });
        self.play_songs(vec![song_ix], 0, false, cx);
        // Offline, a song that needs the server doesn't start, and there's no radio either.
        if self.player.song_ix != Some(song_ix as usize) {
            return;
        }
        self.radio_pending = Some(self.plays);
        self.core_start_radio(crate::core_player::RadioSeed::Song { id: song.id.to_string(), play: self.plays }, cx);
    }

    pub fn open_genre(&mut self, genre: SharedString, cx: &mut Context<Self>) {
        self.song_filters.state = crate::view_filters::LibraryFilters::for_genre(Some(&genre));
        self.rebuild_order();
        self.navigate(Route::Songs, cx);
    }

    /// Opens Songs with no genre filter.
    pub fn open_all_songs(&mut self, cx: &mut Context<Self>) {
        if self.song_filters.is_filtering() {
            self.song_filters.state.clear();
            self.rebuild_order();
        }
        self.navigate(Route::Songs, cx);
    }

    pub fn album_starred(&self, id: &SharedString) -> bool {
        self.album_stars.contains(id)
    }

    pub fn artist_starred(&self, id: &SharedString) -> bool {
        self.artist_stars.contains(id)
    }

    pub fn toggle_album_star(&mut self, id: &SharedString, cx: &mut Context<Self>) {
        if !self.favorites_on {
            return;
        }
        if self.is_offline() {
            self.show_toast(tr(crate::core_player::STARS_NEED_SERVER), cx);
            return;
        }
        let on = !self.album_stars.remove(id);
        if on {
            self.album_stars.insert(id.clone());
        }
        self.core_star_album(id, on);
        cx.notify();
    }

    pub fn toggle_artist_star(&mut self, id: &SharedString, cx: &mut Context<Self>) {
        if !self.favorites_on {
            return;
        }
        if self.is_offline() {
            self.show_toast(tr(crate::core_player::STARS_NEED_SERVER), cx);
            return;
        }
        let on = !self.artist_stars.remove(id);
        if on {
            self.artist_stars.insert(id.clone());
        }
        self.core_star_artist(id, on);
        cx.notify();
    }

    pub fn album_tint(&mut self, album_id: &SharedString) -> Srgb {
        if let Some(tint) = self.tints.get(album_id) {
            return *tint;
        }
        if self.tint_requested.insert(album_id.clone()) {
            self.art.request(Job::Tint { album_id: album_id.clone() });
        }
        Srgb::hex(crate::theme::TINT_FALLBACK)
    }

    /// An artist's tint, from their first album.
    pub fn artist_tint(&mut self, artist_id: &SharedString) -> Srgb {
        let first = self.artist_albums(artist_id).first().copied();
        match first.and_then(|i| self.albums.get(i as usize)).map(|a| a.id.clone()) {
            Some(id) => self.album_tint(&id),
            None => Srgb::hex(0x555555),
        }
    }

    pub fn advance_page_tone(&mut self, layout: &Layout) {
        let mut color = PageToneColor::Hue;
        let source = match self.route.clone() {
            Route::Album(id) => {
                let _ = self.album_tint(&id);
                let state = match self.tints.get(&id) {
                    Some(_) if self.artless.contains(&id) => CoverTint::Ready(None),
                    Some(tint) => CoverTint::Ready(Some(*tint)),
                    None => CoverTint::Loading,
                };
                Some((id, state))
            }
            Route::Playlist(id) => self.playlists_full.iter().any(|p| p.id == id).then(|| {
                let key = self.playlist_art_key(&id);
                (id, self.playlist_cover_tint(&key))
            }),
            Route::Mix(id) => self.for_you.mixes.iter().find(|m| m.id == id).map(|m| crate::art::grid_tint_key(&m.covers)).map(|key| (id, self.playlist_cover_tint(&key))),
            Route::SpotifyPlaylist(id) => {
                let picture = self.core.as_ref().and_then(|c| c.lib.spotify_playlist_seen(&id).or_else(|| c.lib.spotify_playlist_opened(&id).and_then(|o| o.ok()).map(|o| o.playlist))).and_then(|p| p.picture);
                picture.map(|url| (id, self.playlist_cover_tint(&crate::view_spotify_public::spotify_picture_key(&url))))
            }
            Route::Liked => Some((crate::art::LIKED_COVER.into(), self.playlist_cover_tint(&crate::art::LIKED_COVER.into()))),
            // the tone waits with the page for Apple's answer.
            Route::Artist(id) if matches!(self.head_phase(&id), Some(crate::view_artist::HeadPhase::Waiting(_))) => Some((id, CoverTint::Loading)),
            Route::Artist(id) => {
                let photo = self.artist_for_page(&id).and_then(|a| a.image);
                // a banner sets the page's tone.
                let tone = if self.banner_shows(&id) { self.banner_known(&id).and_then(|known| known.tone).or_else(|| self.artist_banner(&id, layout).and_then(|art| art.tone)) } else { None };
                color = PageToneColor::Own;
                let state = match (tone, photo) {
                    (Some([r, g, b]), _) => CoverTint::Ready(Some(Srgb::hex(u32::from_be_bytes([0, r, g, b])))),
                    (None, Some(photo)) => self.playlist_cover_tint(&crate::art::photo_tint_key(&photo)),
                    (None, None) => CoverTint::Ready(None),
                };
                Some((id, state))
            }
            _ => None,
        };
        let fade = &mut self.playlist_tints.fade;
        match source {
            Some((id, state)) => fade.advance(&id, state),
            None => fade.owner = None,
        }
        let toned = fade.owner.is_some() && !matches!(self.route, Route::Mix(_));
        self.page_tone = fade.shown.filter(|_| toned).map(|art| PageTone::of(art, color));
    }

    pub fn with_page_ink<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.with_ink(self.page_tone.map(|tone| tone.ink), f)
    }

    /// how much of a bright banner is under the top bar's right end, 0 to 1, less as the banner fades into the page.
    pub fn banner_over_bright(&self, layout: &Layout) -> f32 {
        let Route::Artist(id) = &self.route else { return 0.0 };
        let Some(art) = self.artist_banner(id, layout) else { return 0.0 };
        let Some(picture) = art.still.or(art.frame) else { return 0.0 };
        match self.artist_detail.bands.get(&picture.path) {
            Some(read) if read.band.is_none() && read.top >= crate::theme::BANNER_BRIGHT => 1.0 - self.banner_fade(layout),
            _ => 0.0,
        }
    }

    pub fn with_ink<R>(&mut self, ink: Option<crate::page_tone::PageInk>, f: impl FnOnce(&mut Self) -> R) -> R {
        let kept = std::mem::replace(&mut self.theme.ink, ink);
        let out = f(self);
        self.theme.ink = kept;
        out
    }

    pub fn render_page_backdrop(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let scroll = if self.page_uses_list() && self.page.route.is_some() { self.page_scroll_y() } else { px(0.0) };
        let width = layout.viewport.width;
        let reach = t.s(PAGE_TONE_REACH).max(layout.viewport.height * PAGE_TONE_REACH_WINDOW);
        let room = layout.sidebar_room;
        let mut layer = div().absolute().top(px(0.0)).bottom(px(0.0)).left(px(0.0)).w(width);
        if let Route::Upcoming(_) = self.route
            && let Some(cover) = self.upcoming_cover.clone()
        {
            let tint = self.album_tint(&cover);
            layer = layer.child(page_tint_gradient(tint_vivid(tint).mix(tint, 0.5), t.s(PAGE_TINT_H), width, scroll));
        }
        let header = matches!(self.route, Route::Album(_) | Route::Playlist(_) | Route::Liked);
        if let Route::Album(id) = &self.route
            && self.artless.contains(id)
        {
            let tint = Srgb::hex(crate::theme::TINT_FALLBACK);
            layer = layer.child(page_tint_gradient(tint_vivid(tint).mix(tint, 0.5), t.s(PAGE_TINT_H), width, scroll));
        }
        let mix = matches!(self.route, Route::Mix(_));
        let tone_reach = if matches!(self.route, Route::Artist(_)) { PageToneReach::Whole } else { PageToneReach::Fade };
        let tone_color = self.page_tone.map_or(PageToneColor::Hue, |tone| tone.color);
        let paint = |tint: Srgb| {
            if mix {
                return page_tint_gradient(tint_vivid(tint).mix(tint, 0.5), t.s(PAGE_TINT_H), width, scroll);
            }
            let tone = PageTone::of(tint, tone_color);
            let fill = page_tone_fill(&tone, tone_reach, reach, width, scroll);
            if header { fill.child(page_tint_gradient(tone.header, t.s(PAGE_TINT_H), width, px(0.0))) } else { fill }
        };
        let fade = &self.playlist_tints.fade;
        if fade.owner.is_some() {
            if fade.animating {
                let animation = || Animation::new(motion::duration(motion::TINT_FADE)).with_easing(gpui::ease_in_out);
                if let Some(old) = fade.previous {
                    layer = layer.child(paint(old).with_animation(("page-tint-out", fade.generation), animation(), |el, delta| el.opacity(1.0 - delta)));
                }
                if let Some(new) = fade.shown {
                    layer = layer.child(paint(new).with_animation(("page-tint-in", fade.generation), animation(), |el, delta| el.opacity(delta)));
                }
            } else if let Some(new) = fade.shown {
                layer = layer.child(paint(new));
            }
        }
        self.prefetch_playing_artists(layout);
        self.ready_albums();
        self.tend_artist_head(layout, cx);
        let banner = match &self.route {
            Route::Artist(id) if self.banner_shows(id) => Some((id.clone(), self.artist_banner(id, layout))),
            _ => None,
        };
        // while the banner arrives, the photo's field fades out under it.
        let arriving = banner.as_ref().and_then(|(id, _)| self.banner_arriving(id));
        let waiting = matches!(&self.route, Route::Artist(id) if matches!(self.head_phase(id), Some(crate::view_artist::HeadPhase::Waiting(_))));
        if (banner.is_none() || arriving.is_some()) && !waiting
            && let Route::Artist(id) | Route::ArtistTop(id) = self.route.clone()
        {
            if let Some(image) = self.artist_for_page(&id).and_then(|a| a.image) {
                let glow = matches!(self.route, Route::ArtistTop(_));
                // the field is smooth, so half the screen's pixels carry it.
                let (kind, top, height, scale) = if glow { (BakeKind::PageGlow, scroll, layout.viewport.height * 0.82, layout.scale) } else { (BakeKind::PhotoField, px(0.0), layout.viewport.height, layout.scale / 2.0) };
                let (w, h) = ((f32::from(width) * scale) as u32, (f32::from(height) * scale) as u32);
                if let Some(picture) = self.bake_for(kind, &image, w, h, cx) {
                    layer = layer.child(crate::ui::image(picture).absolute().left(px(0.0)).top(top).w(width).h(height).opacity(1.0 - arriving.unwrap_or(0.0)));
                }
            }
        }
        if let Some((id, art)) = banner {
            let art = self.render_banner_art(&id, art.as_ref(), layout, scroll, cx);
            layer = layer.child(match arriving {
                Some(shown) => div().absolute().inset_0().opacity(shown).child(art),
                None => art,
            });
        }
        let window = self.edge.corners;
        let backdrop = div().absolute().inset_0().overflow_hidden();
        let backdrop = backdrop.when(t.translucent, |d| {
            let inner = room > px(0.0);
            let corners = gpui::Corners { top_left: if inner { px(0.0) } else { window.top_left }, bottom_left: if inner { px(0.0) } else { window.bottom_left }, ..window };
            d.child(crate::chrome::round_corners(div().absolute().top(px(0.0)).bottom(px(0.0)).right(px(0.0)).left(room), corners).bg(t.bg()))
        });
        let docked = !layout.sidebar_overlay && room > px(0.0);
        let corners = gpui::Corners { top_left: window.top_left, bottom_left: window.bottom_left, top_right: px(0.0), bottom_right: px(0.0) };
        let edge = self.content_scrolled().then(|| div().absolute().top(px(0.0)).left(px(0.0)).right(px(0.0)).h(t.s(TOPBAR_H + SCROLL_EDGE_REACH)).child(crate::ui::scroll_edge_capture()));
        backdrop
            .when(docked, |d| d.child(crate::chrome::round_corners(div().absolute().top(px(0.0)).bottom(px(0.0)).left(px(0.0)).w(room), corners).bg(t.sidebar_underlay())))
            .child(layer)
            .children(edge)
            .into_any_element()
    }

    /// Apple's banner behind an artist page: the still, or the motion video over its frame. it scrolls slower than the
    /// page, and blurs and fades into the page color on its way. its video rests while none of it shows. it sits in the
    /// backdrop, so the blur reaches only the art, never the title or the buttons. until the picture is on disk and
    /// baked the page tone stands in, and the picture fades in over it. a letterboxed motion frame shows whole, only its
    /// band seen, placed by the title. the others go on under the sidebar, flipped at its edge.
    fn render_banner_art(&mut self, artist: &SharedString, art: Option<&navia_core::apple_music::art::AppleArt>, layout: &Layout, scroll: Pixels, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let width = Self::banner_width(layout);
        let height = (width * APPLE_BANNER_ASPECT).round();
        let device = |v: Pixels| (f32::from(v) * layout.scale).round() as u32;
        let faded = self.banner_fade(layout);
        let gone = faded >= 1.0;
        let page = self.page_tone.map_or(Srgb::hex(crate::theme::BG), |tone| tone.page);
        // the sidebar's glass lies over a translucent window's page, so the banner goes on under it.
        let beside = if t.translucent && !layout.sidebar_overlay { layout.sidebar_room } else { px(0.0) };
        let cover = (faded > 0.0).then(|| div().absolute().inset_0().left(-beside).bg(page.hsla(faded)));
        let blur = (faded > 0.0 && !gone).then(|| crate::ui::backdrop_blur(gpui::Corners::default(), t.s(APPLE_COLLAPSE_BLUR) * faded, 1.0, px(0.0)));
        let picture = art.and_then(|a| a.still.clone().or_else(|| a.frame.clone()));
        let framed = art.is_some_and(|a| a.still.is_none());
        let key = format!("artist:{artist}");
        // the video is placed as its picture is, so a frame waits until its bars have been read.
        let mut band = match (&picture, framed) {
            (Some(p), true) => self.read_banner(&p.path, cx).map(|read| read.band),
            _ => Some(None),
        };
        // a frame of another size is placed as the last one until then, so the video stays on through a resize.
        match band {
            Some(band) => self.artist_detail.banner_band = Some((artist.clone(), band)),
            None => band = self.artist_detail.banner_band.as_ref().filter(|(of, _)| of == artist).map(|(_, band)| *band),
        }
        let video = band.is_some().then(|| art.and_then(|a| a.video.clone())).flatten();
        if gone {
            self.motion.rest(&key, self.frame, cx);
        }
        if video.is_some() {
            self.warm_banner_still(artist, layout);
        }
        let video = video.filter(|_| !gone);
        let title = self.artist_detail.title.get();
        // a band waits for the title it's placed by, rather than showing filled for a frame.
        if matches!(band, Some(Some(_))) && title.is_none() {
            return div();
        }
        if let (Some(Some(band)), Some(picture), Some(title)) = (band, picture.as_ref(), title) {
            let aspect = picture.width as f32 / picture.height.max(1) as f32;
            let frame_h = (width / aspect.max(0.01)).round();
            let foot = title.origin.y + title.size.height * APPLE_BAND_TITLE_REACH;
            let (bx, by, bw, bh) = (width * band[0], frame_h * band[1], width * band[2], frame_h * band[3]);
            let mut whole = div().absolute().left(-bx).top(-by).w(width).h(frame_h);
            if let Some(image) = self.bake_for(BakeKind::AppleBannerBand, &picture.path.to_string_lossy().to_string().into(), device(width), device(frame_h), cx) {
                let fade = Animation::new(motion::duration(motion::ART_FADE));
                whole = whole.child(crate::ui::image(image).absolute().inset_0().size_full().with_animation(SharedString::from(format!("band-in:{}", picture.path.display())), fade, |el, delta| el.opacity(delta)));
            }
            if let Some(video) = video.as_ref().and_then(|v| self.motion_video(&key, v, crate::motion_video::MotionLook { reveal: true, ..Default::default() }, cx)) {
                whole = whole.child(div().absolute().inset_0().child(video));
            } else if let Some(video) = self.motion_leaving_faded(&key) {
                whole = whole.child(video);
            }
            let origin = self.artist_detail.backdrop_origin.clone();
            let top = foot - bh - origin.get().map_or(px(0.0), |o| o.y);
            let band_box = div().absolute().left(layout.sidebar_room + bx).top(top).w(bw).h(bh).overflow_hidden().child(whole).children(blur).children(cover);
            // the title is measured in the window, the band is placed in the backdrop.
            let mark = gpui::canvas(
                move |bounds, window, _| {
                    if origin.replace(Some(bounds.origin)) != Some(bounds.origin) {
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0();
            return div().absolute().inset_0().child(mark).child(band_box);
        }
        // the art and its stretched foot, as one picture.
        let total = (height * APPLE_BANNER_FADE_TO).round();
        let mut art_box = div().absolute().left(layout.sidebar_room).top(scroll * (1.0 - APPLE_BANNER_PARALLAX)).w(width).h(total);
        let look = crate::motion_video::MotionLook { fade_from: Some(APPLE_BANNER_FADE_FROM / APPLE_BANNER_FADE_TO), foot: 1.0 - height / total, reveal: true, with_song: false, mirror: beside };
        let video = video.as_ref().and_then(|v| self.motion_video(&key, v, look, cx));
        // once the video has faded in it hides its picture, or the two fades at the foot would show the picture through.
        let covered = video.is_some() && self.banner_video_covers(&key, cx);
        let bake_key = |path: &std::path::Path| crate::art::apple_banner_key(path, device(t.s(APPLE_BANNER_FOOT_BLUR)));
        let shown = picture.as_ref().map(|p| bake_key(&p.path));
        let image = shown.as_ref().and_then(|k| self.bake_for(BakeKind::AppleBanner, k, device(width), device(total), cx));
        // a video that stopped stays, held, until the still over it has faded in.
        let leaving = if video.is_none() { self.motion_leaving(&key, image.is_some()) } else { None };
        let (under, slow) = self.banner_shown(artist, shown.as_deref(), image.is_some(), leaving.is_some());
        if leaving.is_none()
            && let Some(under) = under.and_then(|k| self.bake_for(BakeKind::AppleBanner, &SharedString::from(k), device(width), device(total), cx))
        {
            art_box = art_box.child(crate::ui::image_mirrored(under, beside));
        }
        if let Some((element, _)) = leaving {
            art_box = self.banner_video(art_box, element, height);
        }
        if let (Some(image), Some(key)) = (image.filter(|_| !covered), shown) {
            let fade = Animation::new(motion::duration(if slow { motion::MOTION_REVEAL } else { motion::ART_FADE }));
            art_box = art_box.child(crate::ui::image_mirrored(image, beside).with_animation(SharedString::from(format!("banner-in:{key}")), fade, |el, delta| el.opacity(delta)));
        }
        if let Some(element) = video {
            art_box = self.banner_video(art_box, element, height);
        }
        let light = picture.as_ref().and_then(|p| self.read_banner(&p.path, cx)).unwrap_or_default();
        let shade = if beside > px(0.0) { t.sidebar_banner_shade(light.side) } else { 0.0 };
        let shade = (shade > 0.0).then(|| {
            let black = gpui::black();
            let whole = APPLE_BANNER_FADE_FROM / APPLE_BANNER_FADE_TO;
            div().absolute().top(px(0.0)).bottom(px(0.0)).left(-beside).w(beside).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(black.opacity(shade), whole), gpui::linear_color_stop(black.opacity(0.0), 1.0)))
        });
        // the blur has no fade of its own: a fading one mixes the sharp picture back in, and the art is gone at its foot.
        art_box.children(shade).children(blur).children(cover)
    }

    /// the banner video with the baked picture's foot treatment, live: faded out (in its own paint) and blurred toward
    /// its foot. `height` is the art's own, the box runs on over its stretched foot. a backdrop blur fades in by mixing
    /// with what's under it, which would let the stretched columns show through, so the radius grows instead: blurs
    /// stacked over the ramp, each fading in over its own part, each reading the one before.
    fn banner_video(&self, art_box: gpui::Div, element: AnyElement, height: Pixels) -> gpui::Div {
        let t = self.theme;
        let steps = APPLE_BANNER_FOOT_BLUR_STEPS as f32;
        let ramp = height * (APPLE_BANNER_FOOT_BLUR_FULL - APPLE_BANNER_FOOT_BLUR_FROM) / steps;
        // equal steps whose variances add up to the full radius's.
        let radius = t.s(APPLE_BANNER_FOOT_BLUR) / steps.sqrt();
        (0..APPLE_BANNER_FOOT_BLUR_STEPS).fold(art_box.child(div().absolute().inset_0().child(element)), |art_box, i| {
            art_box.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(height * APPLE_BANNER_FOOT_BLUR_FROM + ramp * i as f32)
                    .bottom(px(0.0))
                    // it fades out again at the foot, where the picture is all but clear: blurred there, the last row would
                    // keep some of the picture above and end in a faint line.
                    .child(crate::ui::backdrop_blur_faded(gpui::Corners::default(), radius, 1.0, gpui::Edges { top: ramp, bottom: radius, ..Default::default() })),
            )
        })
    }

    /// the banner video has painted and faded in, so nothing under it shows. redraws once when its fade-in ends.
    fn banner_video_covers(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(first) = self.motion_first_painted(key, cx) else { return false };
        let left = (first + motion::duration(motion::MOTION_REVEAL)).saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        if self.artist_detail.reveal_wait.is_none() {
            self.artist_detail.reveal_wait = Some(cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |this, cx| {
                    this.artist_detail.reveal_wait = None;
                    cx.notify();
                });
            }));
        }
        false
    }

    /// a banner picture's band and light, `None` until it's been read.
    fn read_banner(&mut self, path: &std::path::Path, cx: &mut Context<Self>) -> Option<crate::art::BannerRead> {
        if let Some(read) = self.artist_detail.bands.get(path) {
            return Some(*read);
        }
        if self.artist_detail.bands_reading.insert(path.to_path_buf()) {
            let path = path.to_path_buf();
            cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let read = path.clone();
                let found = cx.background_executor().spawn(async move { crate::art::read_banner(&read) }).await.unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    this.artist_detail.bands_reading.remove(&path);
                    this.artist_detail.bands.insert(path, found);
                    cx.notify();
                });
            })
            .detach();
        }
        None
    }

    /// The state of a playlist cover's tint. Failures and placeholders are retried with backoff,
    /// so a playlist whose songs arrive later still gets its tint.
    pub fn playlist_cover_tint(&mut self, key: &SharedString) -> CoverTint {
        let now = Instant::now();
        let tints = &mut self.playlist_tints;
        let entry = tints.entries.entry(key.clone()).or_insert_with(|| PlaylistTintEntry { tint: None, answered: false, generation: 0, retry_at: now, failures: 0 });
        if entry.tint.is_none() {
            if now >= entry.retry_at {
                tints.next_generation += 1;
                entry.generation = tints.next_generation;
                entry.retry_at = now + if entry.answered { retry_backoff(entry.failures) } else { LOST_TINT_JOB };
                self.art.request(Job::PlaylistTint { key: key.clone(), generation: entry.generation });
            }
            let due = entry.retry_at;
            self.next_thumb_retry = Some(self.next_thumb_retry.map_or(due, |at: Instant| at.min(due)));
        }
        let entry = &self.playlist_tints.entries[key];
        if entry.answered || entry.tint.is_some() { CoverTint::Ready(entry.tint) } else { CoverTint::Loading }
    }

    pub fn apply_playlist_tint(&mut self, key: SharedString, generation: u64, tint: Option<Srgb>) {
        let Some(entry) = self.playlist_tints.entries.get_mut(&key).filter(|e| e.generation == generation) else { return };
        entry.answered = true;
        entry.tint = tint;
        entry.failures = if tint.is_some() { 0 } else { entry.failures.saturating_add(1) };
        entry.retry_at = Instant::now() + retry_backoff(entry.failures);
    }

    /// Forgets the tint after a cover change so it's read again.
    pub fn forget_playlist_tint(&mut self, key: &str) {
        self.playlist_tints.entries.remove(key);
    }

    /// takes the library's playlist list, dropping the art of each one whose image changed on the server.
    pub fn set_playlists(&mut self, list: Vec<crate::model::PlaylistSummary>) {
        let before: HashMap<&SharedString, &SharedString> = self.playlists.iter().map(|p| (&p.id, &p.cover)).collect();
        let changed: Vec<SharedString> = list.iter().filter(|p| before.get(&p.id).is_some_and(|cover| **cover != p.cover)).map(|p| self.playlist_art_key(&p.id)).collect();
        for key in changed {
            self.thumbs.forget(&key);
            self.forget_playlist_tint(&key);
        }
        self.playlists = list;
    }

    /// A baked image at this size, or the last one while a new size waits for resizing to settle.
    pub fn bake_for(&mut self, kind: BakeKind, id: &SharedString, w: u32, h: u32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let key = (kind, id.clone());
        let frame = self.frame;
        let have = self.hero_bakes.items.get_mut(&key).map(|item| {
            item.3 = frame;
            (item.0, item.1, item.2.clone())
        });
        let matches = have.as_ref().is_some_and(|(hw, hh, _)| *hw == w && *hh == h);
        if !matches && !self.dock_resizing() {
            if self.hero_bakes.pending.get(&key).is_none_or(|p| (p.0, p.1) != (w, h)) {
                self.hero_bakes.generation += 1;
                let generation = self.hero_bakes.generation;
                self.hero_bakes.pending.insert(key, (w, h, generation));
                let art = self.art.clone();
                let (id2, debounce) = (id.clone(), have.is_some());
                cx.spawn(async move |this, cx| {
                    if debounce {
                        cx.background_executor().timer(BAKE_DEBOUNCE).await;
                    }
                    let _ = this.update(cx, |this, _| {
                        if this.hero_bakes.pending.get(&(kind, id2.clone())).is_some_and(|p| p.2 == generation) {
                            art.request(Job::Bake { kind, id: id2, width: w, height: h });
                        }
                    });
                })
                .detach();
            }
        }
        have.map(|(_, _, image)| image)
    }

    pub fn apply_bake(&mut self, kind: BakeKind, id: SharedString, width: u32, height: u32, image: Option<Arc<RenderImage>>) {
        if let Some(image) = image {
            if let Some((_, _, old, _)) = self.hero_bakes.items.insert((kind, id.clone()), (width, height, image, self.frame)) {
                self.lyrics_view.garbage.push(old);
            }
        }
        let key = (kind, id);
        if self.hero_bakes.pending.get(&key).is_some_and(|p| (p.0, p.1) == (width, height)) {
            self.hero_bakes.pending.remove(&key);
        }
        // Keep a few within HERO_BAKE_BYTES, since users go back and forth between artists. The least
        // recently drawn go first, but never one drawn in the last two frames.
        let bytes = |items: &HashMap<(BakeKind, SharedString), (u32, u32, Arc<RenderImage>, u64)>| items.values().map(|(w, h, _, _)| *w as usize * *h as usize * 4).sum::<usize>();
        while bytes(&self.hero_bakes.items) > HERO_BAKE_BYTES {
            let frame = self.frame;
            let Some(oldest) = self.hero_bakes.items.iter().filter(|(_, item)| item.3 + 2 < frame).min_by_key(|(_, item)| item.3).map(|(key, _)| key.clone()) else { break };
            if let Some((_, _, image, _)) = self.hero_bakes.items.remove(&oldest) {
                self.lyrics_view.garbage.push(image);
            }
        }
    }

    /// Resets filters and searches, which belong to one page visit.
    pub fn reset_page_state(&mut self) {
        self.albums_view.query.clear();
        self.albums_view.part = None;
        self.albums_view.pane.selected = None;
        self.artists_view.pane.selected = None;
        // A link can ask for a sort, like Home's Recently Added opening Albums by date added.
        self.albums_view.sort = self.albums_sort_on_open.take().unwrap_or(crate::view_albums::AlbumSort::MostPlayed);
        self.albums_view.descending = self.albums_view.sort.starts_descending();
        self.album_detail = Default::default();
        self.artist_detail = Default::default();
        self.playlist_detail = Default::default();
        self.liked_view = Default::default();
        self.playlists_view.query.clear();
        self.settings_query.clear();
        self.station_query.clear();
        self.artists_view = Default::default();
        self.album_filters.forget_visit();
        self.artist_filters.forget_visit();
        self.playlists_view.kind = crate::view_playlists::PlaylistKind::All;
        self.playlists_view.scope = crate::view_playlists::PlaylistScope::All;
        self.top_range = None;
        self.selection.clear();
        self.clear_control_bounds();
        self.reset_smart_editor();
        self.invalidate_page();
    }

    /// The text field the current page types into.
    fn active_field(&mut self) -> Option<&mut String> {
        match &self.route {
            Route::Songs => Some(&mut self.query),
            Route::Liked => Some(&mut self.liked_view.query),
            Route::Albums(_) => Some(&mut self.albums_view.query),
            Route::Album(_) => Some(&mut self.album_detail.query),
            Route::Artist(_) => Some(&mut self.artist_detail.query),
            Route::Playlists => Some(&mut self.playlists_view.query),
            Route::Genres => Some(&mut self.genres_view.query),
            Route::Artists => Some(&mut self.artists_view.query),
            Route::Playlist(_) => Some(&mut self.playlist_detail.query),
            Route::Browse | Route::Search => Some(&mut self.search_query),
            Route::Settings => Some(&mut self.settings_query),
            Route::Discover(crate::pages::DiscoverTab::Radio) => Some(&mut self.station_query),
            _ => None,
        }
    }

    pub fn page_has_field(&self) -> bool {
        matches!(self.route, Route::Songs | Route::Liked | Route::Albums(_) | Route::Album(_) | Route::Artists | Route::Artist(_) | Route::Playlists | Route::Genres | Route::Playlist(_) | Route::Browse | Route::Search | Route::Settings | Route::Discover(crate::pages::DiscoverTab::Radio))
    }

    pub fn page_field_value(&self) -> String {
        match &self.route {
            Route::Songs => self.query.clone(),
            Route::Liked => self.liked_view.query.clone(),
            Route::Albums(_) => self.albums_view.query.clone(),
            Route::Album(_) => self.album_detail.query.clone(),
            Route::Artist(_) => self.artist_detail.query.clone(),
            Route::Playlists => self.playlists_view.query.clone(),
            Route::Genres => self.genres_view.query.clone(),
            Route::Artists => self.artists_view.query.clone(),
            Route::Playlist(_) => self.playlist_detail.query.clone(),
            Route::Browse | Route::Search => self.search_query.clone(),
            Route::Settings => self.settings_query.clone(),
            Route::Discover(crate::pages::DiscoverTab::Radio) => self.station_query.clone(),
            _ => String::new(),
        }
    }

    /// the search text of the page beside a split view's list.
    fn beside_field(&mut self) -> &mut String {
        if matches!(self.route, Route::Artists) { &mut self.artist_detail.query } else { &mut self.album_detail.query }
    }

    pub fn beside_field_value(&self) -> String {
        if matches!(self.route, Route::Artists) { self.artist_detail.query.clone() } else { self.album_detail.query.clone() }
    }

    pub fn set_beside_field(&mut self, value: String, cx: &mut Context<Self>) {
        *self.beside_field() = value;
        self.invalidate_page();
        cx.notify();
    }

    /// Applies an edit to the current page's search field.
    pub fn set_page_field(&mut self, value: String, cx: &mut Context<Self>) {
        let route = self.route.clone();
        let Some(field) = self.active_field() else { return };
        *field = value;
        let now_empty = field.is_empty();
        if route == Route::Songs {
            self.rebuild_order();
            self.list_scroll.0.borrow().base_handle.set_offset(point(px(0.0), px(0.0)));
            cx.notify();
            return;
        }
        if matches!(route, Route::Browse | Route::Search)
            && let Some(key) = navia_core::playlist_import::public::link_key(field)
        {
            field.clear();
            let key = SharedString::from(key);
            self.link_page = Some(key.clone());
            if route == Route::Browse {
                self.navigate(Route::SpotifyPlaylist(key), cx);
            } else {
                self.replace_search_route(Route::SpotifyPlaylist(key));
                self.reset_page_state();
            }
            self.invalidate_page();
            cx.notify();
            return;
        }
        match (route, now_empty) {
            // The first letter is a real history step. Emptying the field goes back to Browse.
            (Route::Browse, false) => self.replace_search_route(Route::Search),
            (Route::Search, true) => self.replace_search_route(Route::Browse),
            (Route::Artists, _) => self.artists_query_changed(),
            _ => {}
        }
        self.invalidate_page();
        cx.notify();
    }

    fn replace_search_route(&mut self, route: Route) {
        self.route = route.clone();
        if let Some(slot) = self.history.get_mut(self.history_pos) {
            *slot = route;
        }
    }

    pub fn page_script(&mut self, op: &str, viewport: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) {
        match op {
            "albums-split" => self.prefs.album_split = true,
            "albums-grid" => self.prefs.album_split = false,
            "artists-split" => self.prefs.artist_split = true,
            "artists-grid" => self.prefs.artist_split = false,
            "playlists-list" => self.playlists_view.list = true,
            "focus" => self.search_active = true,
            // Dialogs for screenshots, an empty New Playlist and a confirmation.
            "new-playlist" => self.open_new_playlist(cx),
            op if op.starts_with("import") || op.starts_with("two-way") || op.starts_with("sync-menu") || op.starts_with("open-playlist") || op == "update-source" || op == "liked-menu" => self.import_script(op, cx),
            "confirm" => self.confirm = Some(crate::view_connect::Confirm::ClearCache),
            // The output device menu, as the player's output button opens it.
            "output-menu" => self.open_output_menu(point(px(600.0), px(300.0)), cx),
            // `menu-quick` focuses the quick row, `menu-quick-right` moves along, `menu-quick-open` presses as Enter would.
            "menu-quick" => self.script_menu_quick(cx),
            "menu-quick-right" => self.script_menu_quick_move(1, cx),
            "menu-quick-open" => self.menu_activate(cx),
            // sample receivers, for previews.
            op if op.starts_with("airplay-") => self.airplay_preview(&op["airplay-".len()..], cx),
            op if op.starts_with("spotify-") => self.spotify_search_script(&op["spotify-".len()..], cx),
            op if op.starts_with("filter-") => self.filter_script(&op["filter-".len()..], viewport, cx),
            op if op.starts_with("split-") => self.split_script(&op["split-".len()..], cx),
            // The open artist's About sheet.
            "about" => {
                if let crate::pages::Route::Artist(id) = self.route.clone() {
                    self.open_artist_about(id, cx);
                }
            }
            // the open playlist's description sheet, even when MORE isn't shown.
            "more" => {
                if let crate::pages::Route::Playlist(id) = self.route.clone()
                    && let Some(p) = self.playlists_full.iter().find(|p| p.id == id).cloned()
                {
                    let about = self.playlist_about(&p);
                    self.open_about_text(about, cx);
                }
            }
            // share links: needs `NAVIA_TEST_SHARE=1` in a test run, which otherwise refuses writes.
            "share-new" => {
                if let Some(album) = self.albums.first() {
                    let target = navia_core::shares::ShareTarget { kind: navia_core::shares::ShareKind::Album, ids: vec![album.id.to_string()] };
                    let subject = self.share_subject(&target, &[]);
                    self.open_share(target, subject, cx);
                }
            }
            "share-submit" => self.share_submit(cx),
            // The open playlist's Edit Details dialog and Public toggle. `edit-name:` types a name.
            "edit-details" | "public-toggle" => {
                if let crate::pages::Route::Playlist(id) = self.route.clone() {
                    if op == "edit-details" { self.open_edit_playlist(id, cx) } else { self.toggle_playlist_public(id, cx) }
                }
            }
            "edit-save" => self.edit_playlist_submit(cx),
            "share-delete-made" => {
                if let Some(id) = self.shares.dialog.as_ref().and_then(|d| d.made.as_ref()).map(|l| l.id.clone()) {
                    self.shares.dialog = None;
                    self.delete_share(id, cx);
                }
            }
            // Reports how many song rows are on screen, to check rows after a mode switch.
            "rows-report" => eprintln!("navia: rows visible {} on {:?} in {:?}", self.visible_song_rows(), self.route, self.prefs.mode),
            // Reports the open artist's discography sections, to check grouping against the server.
            "discography-report" => {
                if let Route::Artist(id) = self.route.clone() {
                    match self.artist_discography(&id) {
                        None => eprintln!("navia: discography of {id} still loading"),
                        Some(found) => {
                            for (section, list) in found.sections {
                                let names: Vec<String> = list.iter().filter_map(|i| self.albums.get(*i as usize)).map(|a| format!("{} [{}]", a.name, a.artist)).collect();
                                eprintln!("navia: discography {section:?} {}: {}", names.len(), names.join(" | "));
                            }
                        }
                    }
                }
            }
            // the open page's "…" menu, its rows printed, and `menu-run:Label` (`Share>Copy Share Link` in a submenu).
            "page-menu" => self.script_page_menu(cx),
            op if op.starts_with("menu-run:") => self.script_menu_run(&op["menu-run:".len()..].replace('_', " "), cx),
            "menu" => {
                let position = point(px(420.0), px(260.0));
                let songs: Vec<u32> = self.songs.iter().take(1).enumerate().map(|(i, _)| i as u32).collect();
                self.open_song_menu(songs.clone(), Some(Self::play_songs_row(&songs)), position, false, cx);
            }
            other => {
                if self.eq_script(other, cx) || self.smart_script(other, cx) || self.settings_script(other, cx) {
                    self.invalidate_page();
                    cx.notify();
                    return;
                }
                if let Some(name) = other.strip_prefix("new-name:") {
                    // the upload tile's slot presses it.
                    self.set_text_value(&crate::ui_controls::TextTarget::NewPlaylistName, name.replace('_', " "), cx);
                } else if let Some(slot) = other.strip_prefix("cover-slot:").and_then(|v| v.parse::<usize>().ok()) {
                    self.script_cover_slot(slot, cx);
                } else if other == "new-create" {
                    self.new_playlist_submit(cx);
                } else if let Some(name) = other.strip_prefix("edit-name:") {
                    self.set_edit_playlist_text(&crate::ui_controls::TextTarget::PlaylistName, name.to_string(), cx);
                } else if let Some(id) = other.strip_prefix("cover-upload:") {
                    self.pick_playlist_image(id.to_string(), cx);
                } else if let Some(id) = other.strip_prefix("cover-remove:") {
                    self.remove_playlist_image(id.to_string(), cx);
                } else if let Some(y) = other.strip_prefix("pagescroll+").and_then(|v| v.parse::<f32>().ok()) {
                    self.page.state.scroll_by(px(y));
                } else if let Some(q) = other.strip_prefix("search:") {
                    self.search_query = q.replace('_', " ");
                    if self.route == Route::Browse {
                        self.replace_search_route(Route::Search);
                    }
                } else if let Some(rest) = other.strip_prefix("scroll:") {
                    if let Ok(y) = rest.parse::<f32>() {
                        self.page.state.scroll_by(px(y));
                    }
                } else if let Some(rest) = other.strip_prefix("shelf:") {
                    let mut parts = rest.split('+');
                    let (ix, x): (usize, f32) = (parts.next().and_then(|v| v.parse().ok()).unwrap_or(0), parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0));
                    let shelf = self.page.blocks.iter().filter_map(|b| if let crate::pages::Block::Shelf(s) = b { Some(s.clone()) } else { None }).nth(ix);
                    if let Some(shelf) = shelf {
                        shelf.scroll.set_offset(point(px(-x), px(0.0)));
                    }
                    // A rebuild would drop the shelf's own scroll position.
                    cx.notify();
                    return;
                }
            }
        }
        self.invalidate_page();
        cx.notify();
    }

    pub fn script_route(&self, name: &str) -> Route {
        if let Some(id) = name.strip_prefix("Playlist:") {
            return Route::Playlist(id.to_string().into());
        }
        let first_album = self.albums.first().map(|a| a.id.clone()).unwrap_or_default();
        let first_artist = self.artists.iter().find(|a| a.image.is_some()).or(self.artists.first()).map(|a| a.id.clone()).unwrap_or_default();
        let first_playlist = self.playlists_full.first().map(|p| p.id.clone()).unwrap_or_default();
        if let Some(id) = name.strip_prefix("upcoming:").and_then(|id| id.parse().ok()) {
            return Route::Upcoming(id);
        }
        if let Some(album) = name.strip_prefix("album:").map(|p| p.replace('_', " ")) {
            let id = self.albums.iter().find(|a| a.name.starts_with(album.as_str())).map(|a| a.id.clone()).unwrap_or_default();
            return Route::Album(id);
        }
        // `artist-albums:Name[:singles|compilations|appears|all]` opens one section of an artist's albums, or all of them.
        if let Some(rest) = name.strip_prefix("artist-albums:") {
            let (artist, section) = rest.split_once(':').unwrap_or((rest, "albums"));
            let artist = artist.replace('_', " ");
            let section = match section {
                "singles" => Some(ReleaseSection::SinglesAndEps),
                "compilations" => Some(ReleaseSection::Compilations),
                "appears" => Some(ReleaseSection::AppearsOn),
                "all" => None,
                _ => Some(ReleaseSection::Albums),
            };
            let id = self.artists.iter().find(|a| a.name.starts_with(artist.as_str())).map(|a| a.id.clone()).unwrap_or_default();
            return Route::Albums(AlbumScope::Artist(id, section));
        }
        if let Some(artist) = name.strip_prefix("artist-top:").map(|p| p.replace('_', " ")) {
            let id = self.artists.iter().find(|a| a.name.starts_with(artist.as_str())).map(|a| a.id.clone()).unwrap_or_default();
            return Route::ArtistTop(id);
        }
        if let Some(artist) = name.strip_prefix("artist:").map(|p| p.replace('_', " ")) {
            let id = self.artists.iter().find(|a| a.name.starts_with(artist.as_str())).map(|a| a.id.clone()).unwrap_or_default();
            return Route::Artist(id);
        }
        match name {
            "Home" => Route::Home,
            "New" => Route::Discover(DiscoverTab::New),
            "ForYou" => Route::Discover(DiscoverTab::ForYou),
            "Radio" => Route::Discover(DiscoverTab::Radio),
            "Albums" => Route::Albums(AlbumScope::All),
            "Album" => Route::Album(first_album),
            "Artists" => Route::Artists,
            "Artist" => Route::Artist(first_artist),
            "Liked" => Route::Liked,
            "Playlists" => Route::Playlists,
            "Playlist" => Route::Playlist(first_playlist),
            "Browse" => Route::Browse,
            "Genres" => Route::Genres,
            "Search" => Route::Search,
            "Settings" => Route::Settings,
            "Equalizer" => Route::Equalizer,
            "Downloads" => Route::Downloads,
            "CachedSongs" => Route::CachedSongs,
            "Shares" => Route::Shares,
            "Smart" => Route::SmartEditor(None),
            "SmartOwn" => Route::SmartEditor(self.playlists_full.iter().find(|p| p.smart && p.owned).map(|p| p.id.clone())),
            "SmartOther" => Route::SmartEditor(self.playlists_full.iter().find(|p| p.smart && !p.owned).map(|p| p.id.clone())),
            _ => Route::Songs,
        }
    }
}


/// How long before a tint job counts as lost. The worker queue can drop it when thumbnails flood it.
const LOST_TINT_JOB: Duration = Duration::from_secs(20);

fn retry_backoff(failures: u32) -> Duration {
    Duration::from_secs((2u64 << failures.min(5)).min(60))
}

fn page_tint_gradient(color: Srgb, total: Pixels, width: Pixels, scroll: Pixels) -> gpui::Div {
    let top = total * PAGE_TINT_MID_AT;
    div()
        .absolute()
        .left(px(0.0))
        .w(width)
        .top(scroll)
        .h(total)
        .flex()
        .flex_col()
        .child(div().w_full().h(top).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(color.hsla(PAGE_TINT_TOP), 0.0), gpui::linear_color_stop(color.hsla(PAGE_TINT_MID), 1.0))))
        .child(div().w_full().h(total - top).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(color.hsla(PAGE_TINT_MID), 0.0), gpui::linear_color_stop(color.hsla(0.0), 1.0))))
}

/// how far down the page its tone goes: `Fade` gives way to the plain page, `Whole` keeps it to the page's end.
#[derive(Clone, Copy, PartialEq)]
enum PageToneReach {
    Fade,
    Whole,
}

fn page_tone_fill(tone: &PageTone, kind: PageToneReach, reach: Pixels, width: Pixels, scroll: Pixels) -> gpui::Div {
    let band = |from: gpui::Hsla, to: gpui::Hsla, h: f32| div().w_full().h(reach * h).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(from, 0.0), gpui::linear_color_stop(to, 1.0)));
    let page = |a: f32| tone.page.hsla(a);
    let fill = div().absolute().left(px(0.0)).w(width).top(scroll).flex().flex_col().child(band(tone.lift.hsla(1.0), page(1.0), PAGE_TONE_SOLID));
    match kind {
        PageToneReach::Fade => fill
            .h(reach)
            .child(band(page(1.0), page(PAGE_TONE_FADE_OPACITY), PAGE_TONE_FADE - PAGE_TONE_SOLID))
            .child(band(page(PAGE_TONE_FADE_OPACITY), page(0.0), 1.0 - PAGE_TONE_FADE)),
        // the backdrop holds still while the page scrolls, so the solid part reaches the window's foot at any scroll.
        PageToneReach::Whole => fill.bottom(px(0.0)).min_h(reach * PAGE_TONE_SOLID).child(div().w_full().flex_1().bg(page(1.0))),
    }
}

#[derive(Default)]
pub struct PlaylistTints {
    entries: HashMap<SharedString, PlaylistTintEntry>,
    next_generation: u64,
    pub fade: TintFade,
}

struct PlaylistTintEntry {
    tint: Option<Srgb>,
    /// Whether a worker has answered at least once, so `tint: None` means no art rather than unknown.
    answered: bool,
    /// counts uploads, so a read from before an upload can't land after it.
    generation: u64,
    retry_at: Instant,
    failures: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CoverTint {
    Loading,
    Ready(Option<Srgb>),
}

/// What the page shows, and what it's fading from.
#[derive(Default, Debug)]
pub struct TintFade {
    pub owner: Option<SharedString>,
    pub shown: Option<Srgb>,
    pub previous: Option<Srgb>,
    pub generation: u64,
    pub animating: bool,
}

impl TintFade {
    /// A new playlist starts from what's known with no fade. Within one playlist a new color fades
    /// in, and `Loading` keeps the last color so a cover change doesn't dip to neutral.
    pub fn advance(&mut self, playlist: &SharedString, state: CoverTint) {
        if self.owner.as_ref() != Some(playlist) {
            self.owner = Some(playlist.clone());
            self.shown = if let CoverTint::Ready(tint) = state { tint } else { None };
            self.previous = None;
            self.animating = false;
            self.generation += 1;
        } else if let CoverTint::Ready(tint) = state
            && tint != self.shown
        {
            self.previous = self.shown;
            self.shown = tint;
            self.animating = true;
            self.generation += 1;
        }
    }
}

#[cfg(test)]
mod tint_fade_tests {
    use super::*;

    const BLUE: Srgb = Srgb { r: 0.1, g: 0.2, b: 0.5 };
    const RED: Srgb = Srgb { r: 0.5, g: 0.1, b: 0.1 };

    #[test]
    fn a_page_opens_neutral_and_fades_in_when_the_tint_is_known() {
        let (mut fade, id) = (TintFade::default(), SharedString::from("a"));
        fade.advance(&id, CoverTint::Loading);
        assert_eq!((fade.shown, fade.animating), (None, false));
        fade.advance(&id, CoverTint::Ready(Some(BLUE)));
        assert_eq!((fade.shown, fade.previous, fade.animating), (Some(BLUE), None, true));
    }

    #[test]
    fn a_cover_change_holds_the_last_color_until_the_new_one_is_read() {
        let (mut fade, id) = (TintFade::default(), SharedString::from("a"));
        fade.advance(&id, CoverTint::Ready(Some(BLUE)));
        assert!(!fade.animating, "known on arrival: no fade");
        let generation = fade.generation;
        fade.advance(&id, CoverTint::Loading);
        assert_eq!((fade.shown, fade.generation), (Some(BLUE), generation));
        fade.advance(&id, CoverTint::Ready(Some(RED)));
        assert_eq!((fade.shown, fade.previous, fade.animating), (Some(RED), Some(BLUE), true));
    }

    #[test]
    fn removing_the_last_art_fades_back_to_neutral() {
        let (mut fade, id) = (TintFade::default(), SharedString::from("a"));
        fade.advance(&id, CoverTint::Ready(Some(BLUE)));
        fade.advance(&id, CoverTint::Ready(None));
        assert_eq!((fade.shown, fade.previous, fade.animating), (None, Some(BLUE), true));
    }

    #[test]
    fn another_playlist_starts_clean() {
        let (mut fade, a, b) = (TintFade::default(), SharedString::from("a"), SharedString::from("b"));
        fade.advance(&a, CoverTint::Ready(Some(BLUE)));
        fade.advance(&b, CoverTint::Loading);
        assert_eq!((fade.shown, fade.previous, fade.animating), (None, None, false));
    }
}
