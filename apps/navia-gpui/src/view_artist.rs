//! The Artist page: photo and name, top songs and albums. The biography is in the About sheet (`view_about`).

use crate::ui::FullTextTip;
use crate::i18n::{tr, trf};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, SharedString, div, px, relative};

use crate::art::BakeKind;
use crate::color::Srgb;
use crate::model::{Artist, ReleaseSection};
use gpui::Pixels;
use std::collections::HashMap;
use crate::theme::motion;
use gpui::{Animation, AnimationExt};
use navia_core::apple_music::art::{AppleArt, ArtAsk, ArtKind, KnownArt};
use crate::pages::{Block, CardItem, PageMetrics, Route, RowVariant};
use crate::song_links::LinkTarget;
use crate::shell::{Layout, Shell};
use crate::shell_data::CoverTint;
use crate::theme::size::*;
use crate::ui::icon_button;
use crate::view_album::pill_group;
use crate::view_cards::{ArtShape, song_count, songs_and_length};

#[derive(Default)]
pub struct ArtistDetail {
    pub query: String,
    /// this visit's header, chosen on the page's first build and moved on as Apple answers.
    pub head: Option<(SharedString, HeadPhase)>,
    /// wakes the page when its wait for Apple's answer, or the banner's arrival, is over.
    pub head_wake: Option<gpui::Task<()>>,
    /// the photo header's height as last drawn, where the banner header grows from.
    pub today_height: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    /// where the logo or name sits in the window, for a letterboxed motion frame placed by it. written as it paints.
    pub title: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<Pixels>>>>,
    /// a motion frame's art inside black bars, by the frame's file: x, y, width, height as shares of the frame.
    /// `None` inside for a frame with no bars. missing until read.
    pub bands: HashMap<std::path::PathBuf, crate::art::BannerRead>,
    pub bands_reading: std::collections::HashSet<std::path::PathBuf>,
    /// the backdrop layer's place in the window, to turn the title's place into the backdrop's.
    pub backdrop_origin: std::rc::Rc<std::cell::Cell<Option<gpui::Point<Pixels>>>>,
    /// redraws the banner when its video's fade-in ends.
    pub reveal_wait: Option<gpui::Task<()>>,
    pub banner_shown: Option<BannerShown>,
    /// where the art of the artist's last banner sits inside black bars, `None` inside when it fills the picture.
    pub banner_band: Option<(SharedString, Option<[f32; 4]>)>,
    /// the artist whose still is kept ready while its video plays, so motion stopping swaps to it without a gap.
    pub still_warmed: Option<SharedString>,
}

/// an artist page's header for this visit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeadPhase {
    /// nothing is known of the artist yet: the page waits up to `BANNER_WAIT` for Apple's answer.
    Waiting(std::time::Instant),
    Today,
    /// the banner answered after the page was drawn: the photo header gives way to it over `BANNER_ARRIVE`.
    Arriving(std::time::Instant),
    Banner,
}

/// `BANNER_ARRIVE`, slowed for check runs.
fn arrive_secs() -> f32 {
    motion::BANNER_ARRIVE * crate::testing::slow_motion()
}

/// the banner picture last drawn on this artist's page, and the one before it, which stays under it while it fades in
/// or while it isn't ready, so a swap between the still and the motion frame never shows the bare tone.
pub struct BannerShown {
    pub artist: SharedString,
    pub key: String,
    pub since: std::time::Instant,
    /// it fades in over something, at the motion pace.
    pub slow: bool,
    pub under: Option<String>,
}

/// the delayed prefetches running at once, one each.
#[derive(Clone, Copy)]
pub enum PrefetchSlot {
    Home,
    Hover,
    /// search results once typing stops: their records only.
    Search,
}

impl Shell {
    /// the page beside the sidebar, under the side player too, so the banner holds still while the player slides.
    pub fn banner_width(layout: &Layout) -> Pixels {
        layout.viewport.width - layout.sidebar_room
    }

    /// the header grows with the page, so its title and buttons keep their place over the art.
    pub fn banner_height(&self, layout: &Layout) -> Pixels {
        (Self::banner_width(layout) * APPLE_BANNER_HEAD_SHARE + self.theme.s(APPLE_BANNER_HEAD_BASE)).round()
    }

    /// the ask for an artist's banner at this window's size.
    pub fn banner_ask(&self, id: &str, layout: &Layout) -> ArtAsk {
        let step = |v: Pixels| ((f32::from(v) * layout.scale / APPLE_ART_SIZE_STEP).ceil() * APPLE_ART_SIZE_STEP) as u32;
        ArtAsk {
            kind: ArtKind::Artist,
            id: id.to_string(),
            width: step(Self::banner_width(layout)),
            height: step(Self::banner_width(layout) * APPLE_BANNER_ASPECT),
            logo_px: step(self.theme.s(APPLE_LOGO_MAX_W.max(APPLE_LOGO_MAX_H))),
            motion: crate::motion_video::motion_allowed(),
            hevc_in_hardware: crate::motion_video::hevc_in_hardware(),
            tall: false,
            video_alone: false,
        }
    }


    /// what's known of an artist's banner, from memory, when the switch is on.
    pub fn banner_known(&self, id: &str) -> Option<KnownArt> {
        self.banner_known_as(id, crate::motion_video::motion_allowed())
    }

    /// [`Self::banner_known`] for one motion choice, whatever the page shows.
    pub fn banner_known_as(&self, id: &str, motion: bool) -> Option<KnownArt> {
        self.prefs.artist_art.then(|| self.library.as_ref()?.apple_art_known(ArtKind::Artist, id, motion, false)).flatten()
    }

    /// this visit's header phase, once the page has chosen it.
    pub fn head_phase(&self, id: &str) -> Option<HeadPhase> {
        self.artist_detail.head.as_ref().filter(|(seen, _)| seen.as_ref() == id).map(|(_, phase)| *phase)
    }

    /// this visit shows Apple's banner, or is growing into it.
    pub fn banner_shows(&self, id: &str) -> bool {
        if !self.prefs.artist_art {
            return false;
        }
        match self.head_phase(id) {
            Some(phase) => matches!(phase, HeadPhase::Arriving(_) | HeadPhase::Banner),
            None => self.banner_known(id).is_some_and(|known| known.shows),
        }
    }

    /// moves this visit's header on: a known artist opens straight into its header, one nothing is known of waits up
    /// to `BANNER_WAIT` while it's looked up, and a banner answering later grows in once the page is at its top.
    fn settle_head(&mut self, id: &SharedString, layout: &Layout) -> HeadPhase {
        let known = self.banner_known(id);
        let chosen = |known: &KnownArt| if known.shows { HeadPhase::Banner } else { HeadPhase::Today };
        let phase = match self.head_phase(id) {
            None => match (&known, self.library.as_ref().filter(|_| self.prefs.artist_art)) {
                (Some(known), _) => chosen(known),
                (None, Some(library)) => {
                    library.apple_art_look_up(ArtKind::Artist, id);
                    HeadPhase::Waiting(std::time::Instant::now())
                }
                (None, None) => HeadPhase::Today,
            },
            Some(HeadPhase::Waiting(since)) => match &known {
                Some(known) => chosen(known),
                None if since.elapsed().as_secs_f32() >= BANNER_WAIT || !self.library.as_ref().is_some_and(|l| l.apple_art_looking_up(ArtKind::Artist, id)) => HeadPhase::Today,
                None => HeadPhase::Waiting(since),
            },
            Some(HeadPhase::Today) if known.as_ref().is_some_and(|k| k.shows) && !self.page_scrolled() && self.banner_art(id, layout).is_some() => {
                if motion::reduced() { HeadPhase::Banner } else { HeadPhase::Arriving(std::time::Instant::now()) }
            }
            Some(HeadPhase::Arriving(since)) if since.elapsed().as_secs_f32() >= arrive_secs() => HeadPhase::Banner,
            Some(phase) => phase,
        };
        self.artist_detail.head = Some((id.clone(), phase));
        phase
    }

    /// wakes the page when the header's wait or arrival is over, and when a banner that answered while the page was
    /// scrolled can grow in at its top. called as the backdrop draws.
    pub fn tend_artist_head(&mut self, layout: &Layout, cx: &mut Context<Self>) {
        let Route::Artist(id) = &self.route else { return };
        let left = match self.head_phase(id) {
            Some(HeadPhase::Waiting(since)) => BANNER_WAIT - since.elapsed().as_secs_f32(),
            Some(HeadPhase::Arriving(since)) => arrive_secs() - since.elapsed().as_secs_f32(),
            Some(HeadPhase::Today) => {
                if self.banner_known(id).is_some_and(|k| k.shows) && !self.page_scrolled() && self.banner_art(id, layout).is_some() {
                    self.invalidate_page();
                    cx.notify();
                }
                return;
            }
            _ => return,
        };
        if self.artist_detail.head_wake.is_some() {
            return;
        }
        self.artist_detail.head_wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs_f32(left.max(0.0))).await;
            let _ = this.update(cx, |this, cx| {
                this.artist_detail.head_wake = None;
                this.invalidate_page();
                cx.notify();
            });
        }));
    }

    /// the banner's files once they're on disk, `None` until then (the tone shows meanwhile): the still, or the motion
    /// video's frame with the video. an artist with motion and no still keeps the frame alone while motion is off.
    pub fn artist_banner(&self, id: &str, layout: &Layout) -> Option<AppleArt> {
        if !self.banner_shows(id) {
            return None;
        }
        self.banner_art(id, layout)
    }

    /// [`Self::artist_banner`] whatever this visit shows, asking for it when it isn't on disk yet.
    fn banner_art(&self, id: &str, layout: &Layout) -> Option<AppleArt> {
        let ask = self.banner_ask(id, layout);
        let art = self.library.as_ref()?.apple_art(&ask).filter(|art| art.still.is_some() || art.frame.is_some());
        if art.is_none() && !ask.motion && !self.banner_known_as(id, false).is_some_and(|k| k.shows) {
            return self.banner_known_as(id, true).and_then(|k| k.art).filter(|a| a.frame.is_some()).map(|a| AppleArt { video: None, ..a });
        }
        art
    }

    /// the motion banner's still, kept ready once per visit while the video plays.
    pub fn warm_banner_still(&mut self, id: &SharedString, layout: &Layout) {
        if self.artist_detail.still_warmed.as_ref() == Some(id) {
            return;
        }
        self.artist_detail.still_warmed = Some(id.clone());
        let mut ask = self.banner_ask(id, layout);
        ask.motion = false;
        if let Some(library) = self.library.as_ref() {
            library.apple_art_prefetch(&ask);
        }
    }

    /// keeps track of the banner picture drawn, `key` once its bake is `ready`. gives the picture to draw under it, and
    /// whether it fades in at the motion pace. `over` says something else (a leaving video) is under it.
    pub fn banner_shown(&mut self, artist: &SharedString, key: Option<&str>, ready: bool, over: bool) -> (Option<String>, bool) {
        let shown = &mut self.artist_detail.banner_shown;
        if shown.as_ref().is_some_and(|s| s.artist != *artist) {
            *shown = None;
        }
        if let Some(key) = key.filter(|_| ready)
            && shown.as_ref().is_none_or(|s| s.key != key)
        {
            let under = shown.take().map(|s| s.key);
            let slow = under.is_some() || over;
            *shown = Some(BannerShown { artist: artist.clone(), key: key.to_string(), since: std::time::Instant::now(), slow, under });
        }
        let Some(s) = shown.as_mut() else { return (None, false) };
        if key != Some(s.key.as_str()) || !ready {
            return (Some(s.key.clone()), false);
        }
        let fade = if s.slow { motion::MOTION_REVEAL } else { motion::ART_FADE };
        if s.since.elapsed() >= motion::duration(fade) {
            s.under = None;
        }
        (s.under.clone(), s.slow)
    }

    /// keeps an artist's banner and top songs ready on disk, for an artist about to be opened.
    pub fn prefetch_artist(&self, id: &str, layout: &Layout) {
        let ask = self.prefs.artist_art.then(|| self.banner_ask(id, layout));
        self.prefetch_asked(id, ask.as_ref());
    }

    fn prefetch_asked(&self, id: &str, ask: Option<&ArtAsk>) {
        let Some(library) = self.library.as_ref() else { return };
        if let Some(ask) = ask {
            library.apple_art_prefetch(ask);
        }
        library.artist_top_prefetch(id);
    }

    /// prefetches these artists once `wait` seconds have passed without another ask in the same `slot`: Home after it
    /// settles, a card once the pointer rests on it. an empty list calls the slot off.
    pub fn prefetch_after(&mut self, slot: PrefetchSlot, ids: Vec<SharedString>, wait: f32, layout: &Layout, cx: &mut Context<Self>) {
        let at = slot as usize;
        if self.prefetch_wanted[at] == ids {
            return;
        }
        self.prefetch_wanted[at] = ids.clone();
        let records = matches!(slot, PrefetchSlot::Search);
        let asks: Vec<(SharedString, Option<ArtAsk>)> = ids.into_iter().map(|id| {
            let ask = (self.prefs.artist_art && !records).then(|| self.banner_ask(&id, layout));
            (id, ask)
        }).collect();
        self.prefetch_timers[at] = (!asks.is_empty()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs_f32(wait)).await;
                let _ = this.update(cx, |this, _| {
                    for (id, ask) in &asks {
                        match this.library.as_ref() {
                            Some(library) if records => {
                                if this.prefs.artist_art {
                                    library.apple_art_record_prefetch(ArtKind::Artist, id);
                                }
                            }
                            _ => this.prefetch_asked(id, ask.as_ref()),
                        }
                    }
                });
            })
        });
    }

    /// the playing song's artists are likely next, so their pages are kept ready, once per song.
    pub fn prefetch_playing_artists(&self, layout: &Layout) {
        thread_local! {
            static DONE: std::cell::RefCell<Option<SharedString>> = const { std::cell::RefCell::new(None) };
        }
        let Some(song) = self.player.current.as_ref() else { return };
        // a song restored before the artist list is read is tried again once it is.
        if self.artists.is_empty() || DONE.with(|done| done.borrow().as_ref() == Some(&song.id)) {
            return;
        }
        DONE.with(|done| *done.borrow_mut() = Some(song.id.clone()));
        // the artists the player's links open.
        for (_, target) in self.song_artist_pieces(song) {
            if let Some(LinkTarget::Artist(id)) = target {
                self.prefetch_artist(&id, layout);
            }
        }
    }

    /// how far an artist page's banner has gone into the page color as the page scrolls: 0 until `APPLE_COLLAPSE_FROM` of
    /// the art's height, 1 from `APPLE_COLLAPSE_TO` on.
    pub fn banner_fade(&self, layout: &Layout) -> f32 {
        if !matches!(&self.route, Route::Artist(id) if self.banner_shows(id)) || self.page.route.as_ref() != Some(&self.route) {
            return 0.0;
        }
        let height = f32::from(Self::banner_width(layout) * APPLE_BANNER_ASPECT).max(1.0);
        ((-f32::from(self.page_scroll_y()) / height - APPLE_COLLAPSE_FROM) / (APPLE_COLLAPSE_TO - APPLE_COLLAPSE_FROM)).clamp(0.0, 1.0)
    }
}

impl Shell {
    pub fn build_artist(&mut self, id: &SharedString, layout: &Layout) -> Vec<Block> {
        let loading_artist = self.prefs.external_media && !self.is_offline() && !self.artist_ids.contains_key(id)
            && navia_core::external::provider(id).is_some() && self.core.as_ref().is_some_and(|c| c.lib.fetch_external_artist(id));
        let Some(artist) = self.artist_for_page(id) else {
            return vec![if loading_artist { Shell::plain_block(|this, _, _, _| this.loading_state(true)) } else { Self::not_found(tr("This artist isn't in the library")) }];
        };
        let m = PageMetrics::of(layout);
        let needle = navia_core::library::text::Needle::new(&self.artist_detail.query);
        // None while the server's list is loading, so no albums and no empty state yet.
        let discography = self.artist_discography(id);
        let loading = discography.is_none();
        let discography = discography.unwrap_or_default();
        let albums = self.albums.clone();
        let known_top = self.top_songs_known(id);
        // while they're asked, quiet rows hold the section's room so nothing below jumps when they land.
        let top_placeholders = if known_top.is_none() && needle.is_empty() { ARTIST_TOP_ROWS } else { 0 };
        let top = known_top.unwrap_or_default();
        let all_songs = self.library.as_ref().map(|l| l.artist_songs(id)).unwrap_or_default();
        let shown_sections: Vec<(ReleaseSection, Vec<u32>)> = discography
            .sections
            .iter()
            .map(|(section, list)| (*section, list.iter().filter(|i| needle.matches(&albums[**i as usize].name)).copied().collect::<Vec<u32>>()))
            .filter(|(_, list)| !list.is_empty())
            .collect();
        let shown_songs: Vec<u32> = if needle.is_empty() {
            top.iter().take(ARTIST_TOP_ROWS).copied().collect()
        } else {
            all_songs
                .iter()
                .filter(|i| self.song_peek(**i).is_some_and(|s| needle.matches_any([s.title.as_ref(), s.album.as_ref()])))
                .take(12)
                .copied()
                .collect()
        };
        let playable: Vec<u32> = if !top.is_empty() {
            top.clone()
        } else if !all_songs.is_empty() {
            all_songs
        } else {
            Vec::new()
        };
        let list = self.add_list(playable);
        let songs_list = self.add_list(shown_songs.clone());
        let latest = discography.latest.filter(|_| needle.is_empty());
        let artist_for_head = artist.clone();
        // the page beside the split list keeps the photo header, as it has no backdrop to draw a banner on.
        let phase = (!layout.embedded).then(|| self.settle_head(id, layout));
        match phase {
            // the page lays out whole once Apple answers or the wait is over, so nothing moves under it.
            Some(HeadPhase::Waiting(_)) => return Vec::new(),
            // a banner answering later grows in.
            Some(HeadPhase::Today) if self.prefs.artist_art => {
                let _ = self.banner_art(id, layout);
            }
            _ => {}
        }
        let head = match phase {
            Some(HeadPhase::Banner) => Shell::plain_block(move |this, layout, _, cx| this.render_artist_banner_head(&artist_for_head, list, layout, cx)),
            Some(HeadPhase::Arriving(since)) => Shell::plain_block(move |this, layout, _, cx| this.render_artist_arriving_head(&artist_for_head, list, since, layout, cx)),
            _ => Shell::plain_block(move |this, layout, _, cx| {
                let head = this.render_artist_head(&artist_for_head, list, layout, cx);
                this.measured_today(head)
            }),
        };
        let mut sections: Vec<Vec<Block>> = Vec::new();
        if !shown_songs.is_empty() || latest.is_some() || top_placeholders > 0 {
            let (title, link) = if needle.is_empty() { (tr("Top Songs"), Some(Route::ArtistTop(id.clone()))) } else { (tr("Songs"), None) };
            sections.push(vec![Shell::plain_block(move |this, layout, _, cx| this.render_artist_columns(songs_list, top_placeholders, title, link.clone(), latest, layout, cx))]);
        }
        if needle.is_empty() {
            let upcoming = self.upcoming_artist_cards(id);
            sections.push(self.shelf_block(tr("Upcoming"), None, upcoming, false, 1));
        }
        // one row per release type, in page order, its title opening that type. with more than one, the first row's
        // button opens them all.
        for (at, (section, list)) in shown_sections.iter().enumerate() {
            let cards: Vec<CardItem> = list.iter().map(|index| CardItem::Album { index: *index, by_artist: false, released: false }).collect();
            let link = needle.is_empty().then(|| Route::Albums(crate::pages::AlbumScope::Artist(id.clone(), Some(*section))));
            let all = (at == 0 && shown_sections.len() > 1 && needle.is_empty()).then(|| (tr("See Discography"), Route::Albums(crate::pages::AlbumScope::Artist(id.clone(), None))));
            sections.push(self.shelf_block_more(section_title(*section), link, all, Some(crate::view_albums::AlbumSort::Year), cards, 2));
        }
        // Similar Artists last, once the server and Deezer (if enabled) have answered. Hidden when empty.
        if needle.is_empty() {
            let similar: Vec<CardItem> = self.library.as_ref().map(|l| l.similar_artists(id)).unwrap_or_default().into_iter().map(CardItem::Artist).collect();
            sections.push(self.shelf_block(tr("Similar Artists"), None, similar, false, 0));
        }
        let any_albums = !discography.sections.is_empty();
        let empty_search = !needle.is_empty() && shown_songs.is_empty() && shown_sections.is_empty() && !loading;
        let empty_artist = needle.is_empty() && top.is_empty() && top_placeholders == 0 && !any_albums && !loading;
        let mut page = vec![head, Block::Spacer(m.section_gap)];
        page.extend(Shell::sections(m.section_gap, sections));
        if empty_search || empty_artist {
            let name = artist.name.clone();
            page.push(Shell::plain_block(move |this, _, _, _| {
                if empty_search {
                    this.empty_state("magnifying-glass-regular", tr("No matches"), trf("Nothing by {name} matches your search.", &[("name", &name)]), true).into_any_element()
                } else {
                    this.empty_state("microphone-stage-regular", tr("No songs or albums"), "", true).into_any_element()
                }
            }));
        }
        page
    }

    /// The header: the uncropped photo, name, actions and artist search.
    fn render_artist_head(&mut self, artist: &Artist, list: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        let art = self.artist_art(artist.image.as_ref(), m.hero_art, layout, cx);
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .when(main_tokens <= BREAK_WIDE, |d| d.flex_wrap())
            .gap(t.s(10.0))
            .children(self.artist_actions(artist, list, layout.embedded, cx))
            .when(main_tokens > BREAK_WIDE, |d| d.child(div().flex_1()))
            .child(self.detail_search(tr("Search Artist"), self.artist_detail.query.clone(), layout, cx));
        let stack = main_tokens <= BREAK_STACK;
        let beside = if stack { px(0.0) } else { t.s(m.hero_art + ARTIST_HEAD_GAP) };
        let title = self.photo_title(artist, layout.main_width - t.s(m.gutter) * 2.0 - beside, layout, cx);
        let info = div().flex().flex_col().flex_1().min_w(px(0.0)).gap(t.s(ARTIST_HEAD_TITLE_GAP)).child(title).child(bar);
        let mut head = div().flex().gap(t.s(ARTIST_HEAD_GAP)).px(t.s(m.gutter)).w(layout.main_width);
        head = if stack { head.flex_col().items_start() } else { head.flex_row().items_end() };
        head.child(art).child(info).into_any_element()
    }

    /// over Apple's banner, which the backdrop draws: the logo or the name, and the actions centered over its lower
    /// part, the banner's height from the window's top.
    fn render_artist_banner_head(&mut self, artist: &Artist, list: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        let title = self.banner_title(artist, layout, cx);
        let actions = div().flex().flex_row().items_center().gap(t.s(10.0)).children(self.artist_actions(artist, list, layout.embedded, cx));
        let search = self.search_pill(tr("Search Artist"), self.artist_detail.query.clone(), cx);
        let row = if main_tokens <= BREAK_WIDE {
            div().flex().flex_col().items_center().gap(t.s(10.0)).child(actions).child(search)
        } else {
            div().relative().w_full().flex().flex_row().justify_center().child(actions).child(div().absolute().right(px(0.0)).top(px(0.0)).bottom(px(0.0)).flex().items_center().child(search))
        };
        div()
            .w(layout.main_width)
            .h(self.banner_height(layout))
            .flex()
            .flex_col()
            .justify_end()
            .items_center()
            .gap(t.s(ARTIST_HEAD_TITLE_GAP))
            .px(t.s(m.gutter))
            .pb(t.s(APPLE_BANNER_CONTENT_BOTTOM))
            .child(self.measured_title(title))
            .child(row)
            .into_any_element()
    }

    /// the photo header giving way to the banner's: it fades out where it was while the banner header fades in at its
    /// place and the page below moves down to it, as `BANNER_ARRIVE` eases out.
    fn render_artist_arriving_head(&mut self, artist: &Artist, list: usize, since: std::time::Instant, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let p = motion::progress(since.elapsed().as_secs_f32(), arrive_secs());
        let shown = motion::cubic_bezier(motion::EASE_OUT, p);
        let top = t.s(TOPBAR_H + CONTENT_TOP);
        let banner_h = self.banner_height(layout);
        let from = self.artist_detail.today_height.get().map_or(banner_h, |h| top + h);
        let today = self.render_artist_head(artist, list, layout, cx);
        let banner = self.render_artist_banner_head(artist, list, layout, cx);
        let ticker = (p < 1.0).then(|| {
            gpui::canvas(|_, _, _| {}, |_, _, window, _| crate::animation::request_frame(window)).absolute().size_0()
        });
        div()
            .relative()
            .w(layout.main_width)
            .h(from + (banner_h - from) * shown)
            .child(div().id("head-today").absolute().top(top).left(px(0.0)).opacity(1.0 - shown).child(today))
            .child(div().id("head-banner").absolute().top(px(0.0)).left(px(0.0)).opacity(shown).child(banner))
            .children(ticker)
            .into_any_element()
    }

    /// the photo header, noting its height, where the banner header grows from if it answers late.
    fn measured_today(&self, head: AnyElement) -> AnyElement {
        let cell = self.artist_detail.today_height.clone();
        let mark = gpui::canvas(move |bounds, _, _| cell.set(Some(bounds.size.height)), |_, _, _, _| {}).absolute().inset_0();
        div().relative().child(head).child(mark).into_any_element()
    }

    /// how far the banner has come in while it arrives, eased. `None` when it isn't arriving.
    pub fn banner_arriving(&self, id: &str) -> Option<f32> {
        let Some(HeadPhase::Arriving(since)) = self.head_phase(id) else { return None };
        Some(motion::cubic_bezier(motion::EASE_OUT, motion::progress(since.elapsed().as_secs_f32(), arrive_secs())))
    }

    /// the title, noting where it paints, so a letterboxed motion frame can be placed by it.
    fn measured_title(&self, title: AnyElement) -> AnyElement {
        let cell = self.artist_detail.title.clone();
        let mark = gpui::canvas(
            move |bounds, window, _| {
                if cell.replace(Some(bounds)) != Some(bounds) {
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        div().relative().child(title).child(mark).into_any_element()
    }

    /// over a banner: the logo, or the name where Apple has none.
    fn banner_title(&mut self, artist: &Artist, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let known = self.banner_known(&artist.id);
        let Some(size) = known.as_ref().and_then(|k| k.logo) else { return self.artist_name(artist, true, layout) };
        let art = self.artist_banner(&artist.id, layout);
        let files = art.as_ref().and_then(|a| Some((a.logo.clone()?, a.still.clone().or_else(|| a.frame.clone())?)));
        let page = known.and_then(|k| k.tone).map_or(Srgb::hex(crate::theme::BG), |[r, g, b]| crate::page_tone::PageTone::of(Srgb::hex(u32::from_be_bytes([0, r, g, b])), crate::page_tone::PageToneColor::Own).page);
        let key = files.map(|(logo, still)| crate::art::apple_logo_key(&logo.path, &still.path, page));
        self.logo_box(size, f32::MAX, key, layout, cx)
    }

    /// beside the photo: the logo, or the name where Apple has none or a banner is about to show it.
    fn photo_title(&mut self, artist: &Artist, room: Pixels, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let known = self.banner_known(&artist.id).filter(|k| layout.embedded || !k.shows);
        let Some(size) = known.and_then(|k| k.logo) else { return self.artist_name(artist, false, layout) };
        let side = self.banner_ask(&artist.id, layout).logo_px;
        let file = self.library.as_ref().and_then(|l| l.apple_logo(&artist.id, side));
        // the page's color decides whether the logo keeps its own, so it's drawn once that is read.
        let page = match artist.image.as_ref().filter(|_| !layout.embedded) {
            Some(photo) => self.playlist_cover_tint(&crate::art::photo_mean_key(photo)),
            None => CoverTint::Ready(None),
        };
        let key = match (file, page) {
            (Some(file), CoverTint::Ready(page)) => Some(crate::art::apple_logo_key(&file.path, std::path::Path::new(""), page.unwrap_or(Srgb::hex(crate::theme::BG)))),
            _ => None,
        };
        self.logo_box(size, f32::from(room), key, layout, cx)
    }

    /// the logo fit inside its box and `room`. the box is known before the logo's file is, so nothing moves when it
    /// arrives.
    fn logo_box(&mut self, (logo_w, logo_h): (u32, u32), room: f32, key: Option<SharedString>, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (box_w, box_h) = (f32::from(t.s(APPLE_LOGO_MAX_W)).min(room), f32::from(t.s(APPLE_LOGO_MAX_H)));
        let fit = (box_w / logo_w.max(1) as f32).min(box_h / logo_h.max(1) as f32);
        let (w, h) = (logo_w as f32 * fit, logo_h as f32 * fit);
        let device = |v: f32| (v * layout.scale).round() as u32;
        match key.and_then(|key| self.bake_for(BakeKind::AppleLogo, &key, device(w), device(h), cx).map(|image| (key, image))) {
            Some((key, image)) => crate::ui::image(image).w(px(w)).h(px(h)).with_animation(SharedString::from(format!("logo-in:{key}")), Animation::new(motion::duration(motion::ART_FADE)), |el, delta| el.opacity(delta)).into_any_element(),
            None => div().w(px(w)).h(px(h)).into_any_element(),
        }
    }

    fn artist_name(&self, artist: &Artist, centered: bool, layout: &Layout) -> AnyElement {
        let t = self.theme;
        div()
            .text_size(t.text(PageMetrics::of(layout).hero))
            .text_color(t.t_em())
            .font_weight(TITLE_WEIGHT)
            .line_height(relative(1.1))
            .line_clamp(2)
            .text_ellipsis()
            .when(centered, |d| d.text_center())
            .min_w(px(0.0))
            .id("artist-name")
            .child(artist.name.clone())
            .full_text_tip(&t, artist.name.clone())
            .into_any_element()
    }

    /// Play and Shuffle, then the heart, About, the way to the whole page when it's `embedded` in a split view, and More.
    fn artist_actions(&mut self, artist: &Artist, list: usize, embedded: bool, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let t = self.theme;
        let starred = self.artist_starred(&artist.id);
        let id = artist.id.clone();
        let songs = self.page.lists.get(list).cloned().unwrap_or_default();
        let has_songs = !songs.is_empty();
        let menu_id = artist.id.clone();
        let mut actions = Vec::new();
        if self.favorites_on {
            actions.push(
                icon_button(&t, "artist-star", tr("Favorite"), if starred { "heart-fill" } else { "heart-regular" }, starred)
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                        if !starred {
                            crate::ui::pop("artist-star");
                        }
                        this.toggle_artist_star(&id, cx)
                    }))
                    .into_any_element(),
            );
        }
        if self.artist_about(&artist.id).is_some() {
            let about_id = artist.id.clone();
            actions.push(icon_button(&t, "artist-about", trf("About {name}", &[("name", &artist.name)]), "info-regular", false).stop(&t).on_click(cx.listener(move |this, _, _, cx| this.open_artist_about(about_id.clone(), cx))).into_any_element());
        }
        if embedded {
            let open = artist.id.clone();
            actions.push(icon_button(&t, "artist-open", tr("Go to Artist"), "arrow-up-right-regular", false).stop(&t).on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Artist(open.clone()), cx))).into_any_element());
        }
        actions.push(
            icon_button(&t, "artist-more", tr("More"), "dots-three-bold", false)
                .stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    let rows = this.artist_menu_rows(&menu_id);
                    this.open_toolbar_menu(rows, event, cx);
                }))
                .into_any_element(),
        );
        [self.render_play_actions(list, has_songs, None, cx).into_any_element(), pill_group(&t, actions).into_any_element()]
    }

    /// The artist's photo, uncropped and `size` tall, or the square placeholder while it loads.
    fn artist_art(&mut self, image: Option<&SharedString>, size: f32, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let h = t.s(size);
        let device_h = (f32::from(h) * layout.scale).round() as u32;
        let device_w = (device_h as f32 * ARTIST_ART_MAX_RATIO).round() as u32;
        let baked = image.filter(|i| !i.is_empty()).cloned().and_then(|i| self.bake_for(crate::art::BakeKind::ArtistArt, &i, device_w, device_h, cx));
        let art = match baked {
            Some(img) => {
                let shape = img.size(0);
                let w = h * (shape.width.0 as f32 / shape.height.0.max(1) as f32);
                crate::ui::image(img).w(w).h(h).rounded(t.s(R_LG)).into_any_element()
            }
            None => self.artwork_el(None, "user-fill", size, ArtShape::Rounded(R_LG)),
        };
        crate::ui::hero_art_frame(&t, R_LG, art).into_any_element()
    }

    fn render_artist_columns(&mut self, list: usize, placeholders: usize, title: &'static str, link: Option<Route>, latest: Option<u32>, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let main = f32::from(layout.main_width) / t.token_scale();
        let songs_count = self.page.lists.get(list).map_or(0, |l| l.len());
        let count = songs_count.max(placeholders);
        let two_columns = main > BREAK_WIDE && count > 0 && latest.is_some();
        let songs_width = if two_columns { (main - ARTIST_COLUMNS_GAP - m.gutter * 2.0) / 2.0 } else { main - m.gutter * 2.0 };
        let heading = self.section_title(title.into(), link, cx);
        let mut songs = div().flex().flex_col().min_w(px(0.0)).child(div().mb(t.s(12.0)).child(heading));
        for pos in 0..songs_count {
            songs = songs.child(self.render_mini_line(list, pos, false, songs_width, cx));
        }
        if songs_count == 0 {
            songs = songs.children((0..placeholders).map(|_| crate::view_rows::mini_row_placeholder(&t, songs_width)));
        }
        let latest_view = latest.and_then(|ix| self.albums.get(ix as usize).cloned()).map(|album| {
            let art = self.artwork(Some(&album.id), "music-notes-fill", CARD_W, ArtShape::Rounded(R_MD), layout);
            let route = Route::Album(album.id.clone());
            let menu_id = album.id.clone();
            let title = self.section_title(tr("Latest Release").into(), None, cx);
            div()
                .flex()
                .flex_col()
                .min_w(px(0.0))
                .child(title)
                .child(
                    crate::ui::press_dim(div().id("latest-release"))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(t.s(25.0))
                        .mt(t.s(14.0))
                        .stop(&t).on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                        .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_album_menu(menu_id.clone(), event.position, cx)))
                        .child(art)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w(px(0.0))
                                .pt(t.s(2.0))
                                .line_height(relative(1.35))
                                .when(album.year > 0, |d| d.child(div().mb(t.s(8.0)).text_size(t.text(LATEST_YEAR_TEXT)).font_weight(LATEST_YEAR_WEIGHT).text_color(t.t2()).child(album.year.to_string())))
                                .child(div().text_size(t.text(LATEST_TITLE_TEXT)).font_weight(LATEST_TITLE_WEIGHT).line_clamp(2).child(album.name.clone()))
                                .child(div().text_size(t.text(LATEST_COUNT_TEXT)).text_color(t.t2()).child(song_count(album.song_count))),
                        ),
                )
        });
        let mut row = div().flex().px(t.s(m.gutter)).w(layout.main_width).gap(t.s(ARTIST_COLUMNS_GAP));
        row = if two_columns { row.flex_row() } else { row.flex_col().gap(t.s(ARTIST_COLUMNS_STACK_GAP)) };
        row = row.child(div().flex_1().min_w(px(0.0)).when(count > 0, |d| d.child(songs)));
        if let Some(view) = latest_view {
            row = row.child(div().flex_1().min_w(px(0.0)).child(view));
        }
        row.into_any_element()
    }
}

/// The heading of a discography section.
pub fn section_title(section: ReleaseSection) -> &'static str {
    match section {
        ReleaseSection::Albums => tr("Albums"),
        ReleaseSection::SinglesAndEps => tr("Singles & EPs"),
        ReleaseSection::Compilations => tr("Compilations"),
        ReleaseSection::AppearsOn => tr("Appears On"),
    }
}

impl Shell {
    /// the server's top songs in its own order, so the table doesn't sort.
    pub fn build_artist_top(&mut self, id: &SharedString, _layout: &Layout) -> Vec<Block> {
        let Some(artist) = self.artist_for_page(id) else { return vec![Self::not_found(tr("This artist isn't in the library"))] };
        let top = self.top_songs(id);
        self.core_preload_rows(&top);
        let count = top.len();
        let list = self.add_list(top);
        let head = Shell::plain_block(move |this, layout, _, cx| this.render_artist_top_head(&artist, list, layout, cx));
        let actions = Shell::plain_block(move |this, layout, _, cx| {
            let t = this.theme;
            let m = PageMetrics::of(layout);
            div().flex().flex_row().items_center().px(t.s(m.gutter)).w(layout.main_width).child(this.render_play_actions(list, count > 0, None, cx)).into_any_element()
        });
        let mut blocks = vec![head, Block::Spacer(HEAD_ACTIONS_GAP), actions];
        if count > 0 {
            blocks.push(Block::Spacer(ACTIONS_LIST_GAP));
            blocks.push(Shell::plain_block(|this, layout, _, cx| this.render_table_header(layout, None, None, cx)));
            blocks.extend((0..count).map(|pos| Block::Table { list, pos, variant: RowVariant::Full }));
        }
        blocks
    }

    fn render_artist_top_head(&mut self, artist: &Artist, list: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let songs = self.page.lists.get(list).cloned().unwrap_or_default();
        let seconds: Option<u32> = songs.iter().map(|s| self.song_peek(*s).map(|song| song.duration_s)).sum();
        let summary = match seconds {
            Some(seconds) => songs_and_length(songs.len() as u32, seconds),
            None => song_count(songs.len() as u32).to_string(),
        };
        let name = self.link(("artist-top-name", 0), artist.name.clone(), Some(LinkTarget::Artist(artist.id.clone())), t.t1().into(), cx);
        let meta = div().mt(t.s(HEAD_META_GAP)).flex().flex_row().items_center().min_w(px(0.0)).child(name).child(format!(" • {summary}")).into_any_element();
        let art = self.artwork(artist.image.as_ref(), "user-fill", m.hero_art, ArtShape::Rounded(R_MD), layout);
        self.collection_head(art, tr("Top Songs").into(), meta, layout)
    }
}
