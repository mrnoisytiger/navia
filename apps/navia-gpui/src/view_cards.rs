//! Album, artist, playlist and tile cards, the shelves that hold them, and grid rows.

use crate::ui::FullTextTip;
use crate::i18n::{tr, trf, trn};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use crate::ui::LinkCursor;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, RenderImage, ScrollHandle, SharedString, div, point, px, relative};

use crate::color::Srgb;
use crate::pages::{Block, CardItem, PageMetrics, Route, Shelf};
use crate::shell::{Layout, Shell};
use crate::theme::motion;
use crate::theme::size::*;
use crate::ui::icon;
use crate::row_drag::{Carried, DragCollection};
use crate::view_menu::{SongList, SongMenuFor};

/// A square artwork, or a placeholder when there's none.
#[derive(Clone, Copy, PartialEq)]
pub enum ArtShape {
    Rounded(f32),
    Circle,
}

impl Shell {
    pub fn artwork(&mut self, id: Option<&SharedString>, kind: &'static str, size: f32, shape: ArtShape, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let device = (f32::from(t.s(size)) * layout.scale).round() as u32;
        let image = id.filter(|i| !i.is_empty()).and_then(|i| self.thumb_faded(i, device));
        self.artwork_el(image, kind, size, shape)
    }

    /// large artwork (a page's header): the still cover, replaced by its frames when it moves.
    pub fn hero_artwork(&mut self, id: &SharedString, kind: &'static str, size: f32, radius: f32, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let device = (f32::from(t.s(size)) * layout.scale).round() as u32;
        match self.moving_cover(id, device, "hero", Some(t.s(radius)), cx) {
            Some(view) => div().size(t.s(size)).flex_none().child(view).into_any_element(),
            None => self.artwork(Some(id), kind, size, ArtShape::Rounded(radius), layout),
        }
    }

    pub fn artwork_el(&self, image: Option<(Arc<RenderImage>, f32)>, kind: &'static str, size: f32, shape: ArtShape) -> AnyElement {
        let t = self.theme;
        let dim = t.s(size);
        let round = |d: gpui::Div| match shape {
            ArtShape::Circle => d.rounded_full(),
            ArtShape::Rounded(r) => d.rounded(t.s(r)),
        };
        let placeholder = || round(div().size(dim).flex_none().bg(gpui::rgb(crate::theme::PANEL_2)).flex().items_center().justify_center()).child(icon(&t, kind, size * ART_GLYPH, t.t3()));
        match image {
            Some((image, fade)) => {
                let el = crate::ui::image(image).size(dim).flex_none();
                let el = match shape {
                    ArtShape::Circle => el.rounded_full(),
                    ArtShape::Rounded(r) => el.rounded(t.s(r)),
                };
                crate::ui::fade_in(el, placeholder(), fade)
            }
            None => placeholder().into_any_element(),
        }
    }

    pub fn card_text_lines(subtitle: bool, sub_lines: u32) -> f32 {
        let title = CARD_TEXT_GAP + CARD_TEXT * CARD_LINE_HEIGHT;
        if subtitle { title + CARD_TEXT * CARD_LINE_HEIGHT * sub_lines as f32 } else { title }
    }

    /// A card's column: its art, then whatever the caller adds. `under` is drawn beneath the whole card, for a drop
    /// highlight.
    fn card_shell(&self, id: (&'static str, usize), width: f32, group: SharedString, under: Option<AnyElement>, children: impl IntoElement) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        crate::ui::press_dim(div().id(id))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(t.s(width))
            .text_size(t.text(CARD_TEXT))
            .line_height(relative(CARD_LINE_HEIGHT))
            .children(under)
            .child(children)
            .child(crate::ui::card_track(&group))
    }

    /// the artwork of a card; it stays still on hover.
    fn lift(&self, _group: SharedString, art: AnyElement) -> AnyElement {
        art
    }

    pub fn render_card(&mut self, item: &CardItem, width: f32, ix: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let group = SharedString::from(format!("card-{ix}"));
        match item {
            CardItem::Album { index, by_artist, released } => {
                let Some(album) = self.albums.get(*index as usize).cloned() else { return div().into_any_element() };
                let art = self.artwork(Some(&album.id), "music-notes-fill", width, ArtShape::Rounded(R_MD), layout);
                let today = navia_core::library::taste::local_day(navia_core::library::taste::now_unix());
                let art = if album.is_new_release(today) { labeled_art(&t, art, tr("New||release")) } else { art };
                let art = self.lift(group.clone(), art);
                // Artist names are links. A click anywhere else opens the album.
                let download = self.download_mark(navia_core::library::collections::CollectionKind::Album, &album.id).map(|m| div().flex_none().mr(t.s(DOWNLOAD_MARK_GAP)).child(m));
                let when = match album.release_day.filter(|_| *released) {
                    Some(day) => Some(crate::i18n::fmt_day(day)),
                    None => (album.year > 0).then(|| album.year.to_string()),
                };
                let sub: AnyElement = if *by_artist {
                    // Two albums with the same name in one discography are told apart by edition.
                    let edition = album.edition.clone().filter(|_| album.edition_on_card).map(|e| e.to_string());
                    let text = div().min_w(px(0.0)).line_clamp(2).text_ellipsis().child([when, edition, Some(song_count(album.song_count).to_string())].into_iter().flatten().collect::<Vec<_>>().join(" • "));
                    div().flex().flex_row().items_center().text_color(t.t2()).children(download).child(text).into_any_element()
                } else {
                    let names = self.album_artist_links(("card-artist", ix), &album, t.t2().into(), cx);
                    let edition = album.edition.clone().filter(|_| album.edition_on_card);
                    div().flex().flex_row().items_center().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().text_color(t.t2()).children(download).child(names).when_some(when, |d, when| d.child(div().flex_none().child(format!("\u{00a0}• {when}")))).when_some(edition, |d, e| d.child(div().flex_none().child(format!("\u{00a0}• {e}")))).into_any_element()
                };
                let route = Route::Album(album.id.clone());
                let (album_id, menu_id) = (album.id.clone(), album.id.clone());
                let carried = album_drag(&album);
                self.card_shell(("card", ix), width, group, None, art)
                    .child(crate::ui::titled(&t, div().id("name").truncate().font_weight(CARD_TITLE_WEIGHT).child(album.name.clone()).full_text_tip(&t, album.name.clone()), album.explicit, CARD_TEXT).mt(t.s(CARD_TEXT_GAP)).children(crate::ui::provider_tag(&t, &album.id, self.prefs.external_album_tags)))
                    .child(sub)
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.collection_press(carried.clone(), event, cx)))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.take_card_click() {
                            return;
                        }
                        this.opened_from_search(navia_core::library::search_history::OpenedKind::Album, &album_id, cx);
                        this.navigate(route.clone(), cx)
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_album_menu(menu_id.clone(), event.position, cx)))
                    .into_any_element()
            }
            CardItem::Artist(index) => {
                let Some(artist) = self.artists.get(*index as usize).cloned() else { return div().into_any_element() };
                let art = self.artwork(artist.image.as_ref(), "user-fill", width, ArtShape::Circle, layout);
                let art = self.lift(group.clone(), art);
                let route = Route::Artist(artist.id.clone());
                let (artist_id, menu_id, hovered_id) = (artist.id.clone(), artist.id.clone(), artist.id.clone());
                self.card_shell(("card", ix), width, group, None, art)
                    .items_center()
                    // a pointer resting on the card is the best sign the page opens next.
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        let layout = this.layout_ref(window);
                        let ids = if *hovered { vec![hovered_id.clone()] } else { Vec::new() };
                        this.prefetch_after(crate::view_artist::PrefetchSlot::Hover, ids, crate::theme::size::HOVER_PREFETCH_WAIT, &layout, cx);
                    }))
                    .child(div().flex().items_center().justify_center().mt(t.s(CARD_TEXT_GAP)).child(div().id("name").truncate().font_weight(CARD_TITLE_WEIGHT).child(artist.name.clone()).full_text_tip(&t, artist.name.clone())).children(crate::ui::provider_tag(&t, &artist.id, self.prefs.external_artist_tags)))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                        this.opened_from_search(navia_core::library::search_history::OpenedKind::Artist, &artist_id, cx);
                        this.navigate(route.clone(), cx)
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_artist_menu(menu_id.clone(), event.position, cx)))
                    .into_any_element()
            }
            CardItem::Playlist(index) => {
                let Some(p) = self.playlists_full.get(*index as usize).cloned() else { return div().into_any_element() };
                let cover_id = self.playlist_art_key(&p.id);
                let art = self.artwork(Some(&cover_id), "playlist-regular", width, ArtShape::Rounded(R_MD), layout);
                let art = self.lift(group.clone(), art);
                let route = Route::Playlist(p.id.clone());
                let menu_id = p.id.clone();
                // Songs carried onto your own regular playlist's card are added to it.
                let drop = self.drop_mark(format!("card:{}", p.id), self.playlist_drop(&p.id, &p.name), R_MD, DROP_PAD_CARD);
                let carried = self.playlist_drag(&p);
                self.card_shell(("card", ix), width, group, drop, art)
                    .child(div().id("name").mt(t.s(CARD_TEXT_GAP)).truncate().font_weight(CARD_TITLE_WEIGHT).child(p.name.clone()).full_text_tip(&t, p.name.clone()))
                    .child(div().flex().flex_row().items_center().min_w(px(0.0)).text_color(t.t2()).children(self.download_mark(navia_core::library::collections::CollectionKind::Playlist, &p.id).map(|m| div().flex_none().mr(t.s(DOWNLOAD_MARK_GAP)).child(m))).child(div().min_w(px(0.0)).truncate().child(playlist_subtitle(&p))))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.collection_press(carried.clone(), event, cx)))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                        if this.take_card_click() {
                            this.navigate(route.clone(), cx)
                        }
                    }))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_playlist_menu(menu_id.clone(), event.position, cx)))
                    .into_any_element()
            }
            CardItem::Placeholder => crate::ui::placeholder_card(&t, width).into_any_element(),
            CardItem::SpotifyPlaylist(p) => {
                let cover = p.picture.as_deref().map(crate::view_spotify_public::spotify_picture_key);
                let art = self.artwork(cover.as_ref(), "playlist-regular", width, ArtShape::Rounded(R_MD), layout);
                let art = self.lift(group.clone(), art);
                let route = Route::SpotifyPlaylist(p.id.clone().into());
                let menu = p.clone();
                let by = SharedString::from(trf("By {name}", &[("name", &p.owner_name)]));
                self.card_shell(("card", ix), width, group, None, art)
                    .child(div().id("name").mt(t.s(CARD_TEXT_GAP)).truncate().font_weight(CARD_TITLE_WEIGHT).child(p.name.clone()).full_text_tip(&t, p.name.clone()))
                    .child(div().id("sub").text_color(t.t2()).truncate().child(by.clone()).full_text_tip(&t, by))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_public_playlist_menu(&menu, event.position, cx)))
                    .into_any_element()
            }
            CardItem::Essentials(index) => {
                let Some(artist) = self.artists.get(*index as usize).cloned() else { return div().into_any_element() };
                let tint = self.artist_tint(&artist.id);
                let artist_id = artist.id.clone();
                let art = self.render_band_tile(&artist.name, artist.image.as_ref(), tr("Essentials"), tint, width, layout);
                let art = self.lift(group.clone(), art);
                let genre = self.top_genre(&artist.id);
                let title = SharedString::from(trf("{name} Essentials", &[("name", &artist.name)]));
                let sub = if genre.is_empty() { SharedString::from(tr("Music")) } else { genre };
                self.card_shell(("card", ix), width, group, None, art)
                    .child(div().id("name").mt(t.s(CARD_TEXT_GAP)).truncate().font_weight(CARD_TITLE_WEIGHT).child(title.clone()).full_text_tip(&t, title))
                    .child(div().id("sub").text_color(t.t2()).truncate().child(sub.clone()).full_text_tip(&t, sub))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| this.play_essentials(&artist_id, cx)))
                    .into_any_element()
            }
            CardItem::GenreFan(list, index) => self.render_genre_tile(*list, *index, width, group, ix, layout, cx),
            CardItem::Mix(index) => self.render_mix_card(*index, width, group, ix, layout, cx),
            CardItem::ArtistStation { seed, neighbors } => self.render_artist_station_card(*seed, neighbors, width, group, ix, layout, cx),
            CardItem::WideSong(song_ix) => self.render_wide_song_row(*song_ix, width, group, ix, cx),
            CardItem::RoundupYear(year) => {
                let year = *year;
                let pad = t.s(width * MIX_TILE_PAD);
                let field = self.roundup_year_field(year, t.s(width), layout.scale);
                let label = year.to_string();
                let full = t.text(ROUNDUP_YEAR_TILE);
                let natural = crate::ui::text_width_app(cx, &label, full, DISPLAY_WEIGHT);
                let size = full * (f32::from(t.s(width) - pad * 2.0) / f32::from(natural).max(1.0)).clamp(ROUNDUP_FIT_MIN, 1.0);
                let tile = div()
                    .relative()
                    .w(t.s(width))
                    .h(t.s(width))
                    .rounded(t.s(R_MD))
                    .overflow_hidden()
                    .child(crate::ui::image(field).absolute().inset_0().size_full())
                    .child(
                        div()
                            .absolute()
                            .left(pad)
                            .bottom(pad)
                            .flex()
                            .flex_col()
                            .text_color(gpui::white())
                            .child(div().text_size(t.text(TEXT_MD)).font_weight(LABEL_WEIGHT).opacity(0.85).child(tr("Roundup")))
                            .child(div().text_size(size).font_weight(DISPLAY_WEIGHT).line_height(relative(1.0)).whitespace_nowrap().child(label)),
                    );
                let art = self.lift(group.clone(), tile.into_any_element());
                let title = SharedString::from(trf("Your {year} Roundup", &[("year", &year.to_string())]));
                self.card_shell(("card", ix), width, group, None, art)
                    .child(div().id("name").mt(t.s(CARD_TEXT_GAP)).truncate().text_color(t.t2()).child(title))
                    .stop(&t)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_roundup_year(year, cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_menu(Shell::roundup_rows(year), event.position, false, cx)))
                    .into_any_element()
            }
            CardItem::Upcoming { album, tag } => {
                self.page_countdown = true;
                let left = crate::view_upcoming::TimeLeft::of(album);
                let label = if *tag { left.tag() } else { left.short() };
                let art = self.artwork(Some(&album.cover), "music-notes-fill", width, ArtShape::Rounded(R_MD), layout);
                let art = self.lift(group.clone(), labeled_art(&t, art, label));
                let route = Route::Upcoming(album.id);
                let sub = crate::view_upcoming::release_line(album, &left, true);
                let menu = album.clone();
                self.card_shell(("card", ix), width, group, None, art)
                    .child(crate::ui::titled(&t, div().id("name").truncate().font_weight(CARD_TITLE_WEIGHT).child(album.title.clone()).full_text_tip(&t, album.title.clone()), album.explicit, CARD_TEXT).mt(t.s(CARD_TEXT_GAP)))
                    .child(div().id("sub").text_color(t.t2()).truncate().child(sub))
                    .stop(&t).on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_menu_rows(this.upcoming_rows(&menu), event.position, cx)))
                    .into_any_element()
            }
        }
    }

    fn render_wide_song_row(&mut self, song_ix: u32, width: f32, group: SharedString, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(song) = self.song_at(song_ix) else { return div().into_any_element() };
        let thumb_px = (f32::from(t.s(WIDE_ROW_THUMB)) * self.window_scale).round() as u32;
        let art = crate::view_rows::row_thumb_sized(&t, self.thumb_faded(&song.album_id, thumb_px), WIDE_ROW_THUMB);
        let play = div().absolute().inset_0().flex().items_center().justify_center().opacity(0.0).group_hover(group.clone(), |s| s.opacity(1.0)).child(icon(&t, "play-fill", 16.0, t.t_on_art()));
        let artists = self.artist_links(("wide-artist", ix), &song, t.t2().into(), cx);
        div()
            .id(("wide-row", ix))
            .group(group)
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(12.0))
            .w(t.s(width))
            .h(t.s(WIDE_ROW_H))
            .px(t.s(WIDE_ROW_PAD))
            .rounded(t.s(R_MD))
            .bg(t.row())
            .hover(|s| s.bg(t.hover()))
            .opacity(self.offline_row_opacity(song_ix))
            .child(div().relative().flex_none().size(t.s(WIDE_ROW_THUMB)).child(art).child(play))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .line_height(relative(1.32))
                    .text_size(t.text(TEXT_MD))
                    .child(crate::ui::titled(&t, div().id("title").truncate().font_weight(ROW_TITLE_WEIGHT).text_color(t.t_em()).child(song.title.clone()).full_text_tip(&t, song.title.clone()), song.explicit, TEXT_MD).children(crate::ui::provider_tag(&t, &song.id, self.prefs.external_song_tags)))
                    .child(artists),
            )
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| this.start_song_radio(song_ix, cx)))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                let rows = this.song_rows(&[song_ix], Some(Shell::play_songs_row(&[song_ix])), None);
                this.open_menu(rows, event.position, false, cx);
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_artist_station_card(&mut self, seed: u32, neighbors: &Rc<Vec<u32>>, width: f32, group: SharedString, ix: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(artist) = self.artists.get(seed as usize).cloned() else { return div().into_any_element() };
        let named: Vec<crate::model::Artist> = neighbors.iter().filter_map(|i| self.artists.get(*i as usize).cloned()).collect();
        let tint = match &artist.image {
            Some(image) => match self.playlist_cover_tint(&crate::art::grid_tint_key(std::slice::from_ref(image))) {
                crate::shell_data::CoverTint::Ready(tint) => tint,
                crate::shell_data::CoverTint::Loading => None,
            },
            None => None,
        };
        let (hover, ticker) = crate::ui::card_hover(&group, motion::MED);
        let hover = if crate::low_power::on() { 0.0 } else { hover };
        let inset = t.s(width * STATION_INSET) * hover;
        let radius = t.s(R_MD) + (t.s(width * STATION_INSET) - t.s(R_MD)) * hover;
        let framed = |d: gpui::Stateful<gpui::Div>| d.absolute().top(inset).bottom(inset).left(inset).right(inset).rounded(radius);
        let device = (f32::from(t.s(width)) * layout.scale).round() as u32;
        let image = artist.image.as_ref().filter(|i| !i.is_empty()).and_then(|i| self.thumb_faded(i, device));
        let placeholder = div().id("station-blank").size_full().rounded(radius).bg(gpui::rgb(crate::theme::PANEL_2)).flex().items_center().justify_center().child(icon(&t, "user-fill", width * ART_GLYPH, t.t3()));
        let mut photo = framed(div().id("station-photo")).child(placeholder);
        if let Some((image, fade)) = image {
            photo = photo.child(crate::ui::image(image).id("station-image").absolute().inset_0().size_full().rounded(radius).opacity(fade));
        }
        let ink = tint.map_or(Srgb::hex(crate::theme::PANEL_2), |c| crate::color::tile_fill(c).0).mix(Srgb::hex(0x000000), STATION_SHADE);
        let shade = framed(div().id("station-shade")).bg(gpui::linear_gradient(0.0, gpui::linear_color_stop(ink.hsla(1.0), 0.0), gpui::linear_color_stop(ink.hsla(0.0), STATION_SHADE_END)));
        let mark_shade = framed(div().id("station-mark-shade")).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(t.scrim(), 0.0), gpui::linear_color_stop(gpui::Rgba { a: 0.0, ..t.scrim() }, STATION_MARK_SHADE_END)));
        let face = width * STATION_FACE;
        let grown = face * STATION_FACE_HOVER;
        // each face grows from its bottom-left corner; a later one also shifts right by its place times the spread.
        let mut faces = div().absolute().left(t.s(width * STATION_PAD)).bottom(t.s(width * STATION_FACES_BOTTOM)).h(t.s(face));
        for (k, n) in named.iter().take(3).enumerate() {
            let rest = k as f32 * (face + width * STATION_FACE_GAP);
            let spread = rest + k as f32 * width * STATION_FACE_SPREAD;
            let device = (f32::from(t.s(grown)) * layout.scale).round() as u32;
            let image = n.image.as_ref().filter(|i| !i.is_empty()).and_then(|i| self.thumb_faded(i, device));
            let size = t.s(face + (grown - face) * hover);
            let mut el = div()
                .relative()
                .size(size)
                .rounded_full()
                .bg(gpui::rgb(crate::theme::PANEL_2))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(&t, "user-fill", face * ART_GLYPH, t.t3()));
            if let Some((image, fade)) = image {
                el = el.child(crate::ui::image(image).absolute().inset_0().size_full().rounded_full().opacity(fade));
            }
            faces = faces.child(
                div()
                    .id(("station-face", k))
                    .absolute()
                    .bottom_0()
                    .left(t.s(rest + (spread - rest) * hover))
                    .child(el),
            );
        }
        let pad = t.s(width * STATION_PAD);
        let name = div()
            .absolute()
            .left(pad)
            .right(pad)
            .bottom(t.s(width * STATION_NAME_BOTTOM))
            .text_size(t.s(width * STATION_NAME))
            .font_weight(TITLE_WEIGHT)
            .line_height(relative(1.05))
            .text_color(t.t_em())
            .truncate()
            .id("station-name")
            .child(artist.name.clone())
            .full_text_tip(&t, artist.name.clone());
        let tile = div()
            .relative()
            .size(t.s(width))
            .rounded(t.s(R_MD))
            .overflow_hidden()
            .bg(crate::ui::tile_fill_bg(&t, tint))
            .child(ticker)
            .child(photo)
            .child(shade)
            .child(mark_shade)
            .child(crate::ui::cover_label(&t, tr("Radio"), crate::ui::LabelAt::Top, crate::ui::LabelStyle::Mark { glyph: "broadcast-regular", width }))
            .child(crate::ui::brand_corner(&t, width, t.t_on_art()))
            .when(!named.is_empty(), |d| d.child(faces))
            .child(name);
        let tile = self.lift(group.clone(), tile.into_any_element());
        let line = station_pieces(&named);
        let line = (!line.is_empty()).then(|| div().mt(t.s(CARD_TEXT_GAP)).child(self.wrapped_links(("station-line", ix), line, t.t2().into(), TILE_LINES as usize, cx)));
        let (artist_id, menu_id) = (artist.id.clone(), artist.id.clone());
        self.card_shell(("card", ix), width, group, None, tile)
            .children(line)
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| this.start_artist_radio(&artist_id, cx)))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                let rows = this.artist_radio_rows(menu_id.clone());
                this.open_menu(rows, event.position, false, cx);
            }))
            .into_any_element()
    }

    /// up to three covers fanned in a tile `width` tokens wide, each with its shadow, turned about its bottom middle
    /// and moved from the rest pose toward the spread one by `hover`, drawn turned by the GPU each frame. covers fade
    /// in as they load. a lone cover keeps its own pose.
    pub(crate) fn cover_fan(&mut self, mix: bool, ids: &[SharedString], hover: f32, width: f32, layout: &Layout) -> Option<AnyElement> {
        let t = self.theme;
        let ids = &ids[..ids.len().min(GENRE_FAN.len())];
        if ids.is_empty() {
            return None;
        }
        let w = f32::from(t.s(width));
        let h = if mix { w } else { w / GENRE_TILE_RATIO };
        let side = w * if mix { MIX_FAN_SIZE } else { GENRE_FAN_SIZE };
        let px_per_token = f32::from(t.s(1.0)) * layout.scale;
        let side_px = (side * layout.scale).round().max(1.0) as u32;
        let (reach, drop) = crate::art::card_shadow_reach(px_per_token);
        let shadow = self.thumb_faded(&crate::art::card_shadow_key(side_px, px_per_token), side_px + 2 * reach as u32);
        let covers: Vec<_> = ids.iter().map(|id| self.thumb_faded(id, side_px)).collect();
        let (rest, spread, single) = if mix { (MIX_FAN, MIX_FAN_HOVER, MIX_FAN_SINGLE) } else { (GENRE_FAN, GENRE_FAN_HOVER, GENRE_FAN_SINGLE) };
        let pivot = if mix { (w / 2.0, h * MIX_FAN_MID + side / 2.0) } else { (w * (1.0 - GENRE_FAN_RIGHT) - side / 2.0, h * (1.0 - GENRE_FAN_BOTTOM)) };
        let between = |a: f32, b: f32| a + (b - a) * hover;
        let cards: Vec<FanCard> = (0..covers.len())
            .map(|i| if covers.len() == 1 { single } else { FanCard { x: between(rest[i].x, spread[i].x), y: between(rest[i].y, spread[i].y), deg: between(rest[i].deg, spread[i].deg) } })
            .collect();
        let radius = t.s(R_SM);
        let fan = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let scale = window.scale_factor();
                let (reach, drop) = (px(reach / scale), px(drop / scale));
                let side = px(side);
                for (card, cover) in cards.iter().zip(&covers).rev() {
                    let Some((image, fade)) = cover else { continue };
                    let foot = bounds.origin + point(px(pivot.0) + side * card.x, px(pivot.1) + side * card.y);
                    let (fx, fy) = (f32::from(foot.x) * scale, f32::from(foot.y) * scale);
                    let at = |x: f32, y: f32| gpui::point(gpui::ScaledPixels(x), gpui::ScaledPixels(y));
                    let turn = gpui::TransformationMatrix::unit().translate(at(fx, fy)).rotate(gpui::radians(card.deg.to_radians())).translate(at(-fx, -fy));
                    let face = gpui::Bounds::new(point(foot.x - side / 2.0, foot.y - side), gpui::size(side, side));
                    if let Some((shadow, shadow_fade)) = &shadow {
                        let around = gpui::Bounds::new(face.origin + point(-reach, drop - reach), gpui::size(side + reach * 2.0, side + reach * 2.0));
                        let _ = window.paint_image_transformed(around, gpui::Corners::default(), shadow.clone(), 0, fade * shadow_fade, turn);
                    }
                    let _ = window.paint_image_transformed(face, gpui::Corners::all(radius), image.clone(), 0, *fade, turn);
                }
            },
        );
        Some(fan.absolute().top(px(0.0)).left(px(0.0)).size_full().into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_mix_card(&mut self, index: u32, width: f32, group: SharedString, ix: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(mix) = self.for_you.mixes.get(index as usize).cloned() else { return div().into_any_element() };
        let photo = mix.seed.and_then(|i| self.artists.get(i as usize).cloned()).and_then(|a| a.image).filter(|i| !i.is_empty());
        let picture = photo.clone().or_else(|| mix.covers.first().cloned());
        let drag_art = picture.clone();
        let bottom = picture.and_then(|p| match self.playlist_cover_tint(&crate::art::vivid_key(&p)) {
            crate::shell_data::CoverTint::Ready(color) => color,
            crate::shell_data::CoverTint::Loading => None,
        });
        let (hover, ticker) = crate::ui::card_hover(&group, motion::MED);
        let hover = if crate::low_power::on() { 0.0 } else { hover };
        let mut tile = div().relative().size(t.s(width)).rounded(t.s(R_MD)).overflow_hidden().bg(crate::ui::vivid_bg(&t, bottom)).child(ticker);
        if let Some(photo) = photo {
            let inset = t.s(width * STATION_INSET) * hover;
            let radius = t.s(R_MD) + (t.s(width * STATION_INSET) - t.s(R_MD)) * hover;
            let framed = |d: gpui::Stateful<gpui::Div>| d.absolute().top(inset).bottom(inset).left(inset).right(inset).rounded(radius);
            let device = (f32::from(t.s(width)) * layout.scale).round() as u32;
            let wash = bottom.and_then(|bottom| self.thumb_faded(&crate::art::mix_wash_key(bottom, &photo), device));
            let mut washed = framed(div().id("mix-wash")).overflow_hidden();
            if let Some((image, fade)) = wash {
                washed = washed.child(crate::ui::image(image).absolute().inset_0().size_full().rounded(radius).opacity(fade));
            }
            let clear = |c: gpui::Rgba| gpui::Rgba { a: 0.0, ..c };
            let top_scrim = framed(div().id("mix-top-scrim")).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(t.scrim(), 0.0), gpui::linear_color_stop(clear(t.scrim()), STATION_MARK_SHADE_END)));
            let bottom_scrim = framed(div().id("mix-bottom-scrim")).bg(gpui::linear_gradient(0.0, gpui::linear_color_stop(t.scrim(), 0.0), gpui::linear_color_stop(clear(t.scrim()), MIX_WASH_SHADE_END)));
            tile = tile.child(washed).child(top_scrim).child(bottom_scrim);
        } else {
            let spread = if motion::reduced() { 0.0 } else { hover };
            tile = tile.children(self.cover_fan(true, &mix.covers, spread, width, layout));
        }
        let pad = t.s(width * STATION_PAD);
        let title = crate::view_for_you::mix_title(&mix);
        let name = div()
            .absolute()
            .left(pad)
            .right(pad)
            .bottom(t.s(width * STATION_NAME_BOTTOM))
            .text_size(t.s(width * STATION_NAME))
            .font_weight(TITLE_WEIGHT)
            .line_height(relative(1.05))
            .text_color(t.t_em())
            .truncate()
            .id("mix-name")
            .child(mix.name.clone())
            .full_text_tip(&t, title.clone());
        let tile = tile
            .child(name)
            .child(crate::ui::cover_label(&t, tr("Mix"), crate::ui::LabelAt::Top, crate::ui::LabelStyle::Mark { glyph: "shuffle-regular", width }))
            .child(crate::ui::brand_corner(&t, width, t.t_on_art()));
        let tile = self.lift(group.clone(), tile.into_any_element());
        let line = self.mix_artist_pieces(&mix);
        let line = self.wrapped_links(("mix-line", ix), line, t.t2().into(), TILE_LINES as usize, cx);
        let route = Route::Mix(mix.id.clone());
        let source = navia_core::queue_order::QueueSource { name: title.to_string(), radio: false, link: Some(navia_core::queue_order::SourceLink::Mix(mix.id.to_string())) };
        let (kind, songs) = (SongMenuFor::List(SongList { saves: true, ..SongList::new(source) }), mix.songs.clone());
        let carried = DragCollection { carried: Carried::Mix(Rc::new(mix.songs.clone())), name: title.clone().into(), line: tr("Mix").into(), art: drag_art, count: mix.songs.len() };
        self.card_shell(("card", ix), width, group, None, tile)
            .child(div().mt(t.s(CARD_TEXT_GAP)).child(line))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.collection_press(carried.clone(), event, cx)))
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.take_card_click() {
                    this.navigate(route.clone(), cx)
                }
            }))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                let rows = this.song_rows_with(&songs, None, None, kind.clone());
                this.open_menu(rows, event.position, false, cx);
            }))
            .into_any_element()
    }

    /// The Essentials and Song Radio tile: a tinted band with the name over the artist's photo.
    fn render_band_tile(&mut self, name: &SharedString, photo: Option<&SharedString>, band: &'static str, tint: Srgb, width: f32, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let device = (f32::from(t.s(width)) * layout.scale).round() as u32;
        let image = photo.filter(|p| !p.is_empty()).and_then(|p| self.thumb_faded(p, device));
        let band_color = tint.mix(t.essentials_paper(), 0.32);
        let _ = name;
        let photo_in = image.as_ref().is_some_and(|(_, fade)| *fade >= 1.0);
        div()
            .relative()
            .size(t.s(width))
            .rounded(t.s(R_MD))
            .overflow_hidden()
            .when(!photo_in, |d| d.bg(tint.hsla(1.0)))
            .when_some(image, |d, (image, fade)| {
                d.child(crate::ui::image(image).absolute().left(px(0.0)).top(relative(0.31)).w_full().h(relative(0.69)).opacity(fade))
            })
            .child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(px(0.0))
                    .h(relative(0.31))
                    .flex()
                    .items_end()
                    .pl(relative(0.036))
                    .pb(relative(0.03))
                    .bg(band_color.hsla(1.0))
                    .text_size(t.s(width * 0.136))
                    .font_weight(LABEL_WEIGHT)
                    .line_height(relative(1.0))
                    .text_color(t.essentials_ink())
                    .child(band),
            )
            .child(crate::ui::brand_corner(&t, width, t.essentials_ink()))
            .into_any_element()
    }

    pub fn shelf_block(&mut self, title: impl Into<SharedString>, link: Option<Route>, items: Vec<CardItem>, tiles: bool, sub_lines: u32) -> Vec<Block> {
        self.shelf_block_sorted(title, link, None, items, tiles, sub_lines)
    }

    /// A shelf whose title link opens Albums on a given sort.
    pub fn shelf_block_sorted(&mut self, title: impl Into<SharedString>, link: Option<Route>, link_sort: Option<crate::view_albums::AlbumSort>, items: Vec<CardItem>, tiles: bool, sub_lines: u32) -> Vec<Block> {
        if items.is_empty() {
            return Vec::new();
        }
        let id = self.next_shelf_id();
        vec![Block::Shelf(Rc::new(Shelf { id, title: title.into(), link, link_sort, items: Rc::new(items), tiles, scroll: ScrollHandle::new(), sub_lines, note: None, more: None, head: true, paged: false, pick: None }))]
    }

    /// a shelf with a `more` button at its heading's right. `link_sort` is for the title's link and the button's page.
    pub fn shelf_block_more(&mut self, title: impl Into<SharedString>, link: Option<Route>, more: Option<(&'static str, Route)>, link_sort: Option<crate::view_albums::AlbumSort>, items: Vec<CardItem>, sub_lines: u32) -> Vec<Block> {
        let mut blocks = self.shelf_block_sorted(title, link, link_sort, items, false, sub_lines);
        if let Some(Block::Shelf(shelf)) = blocks.first_mut()
            && let Some(shelf) = Rc::get_mut(shelf)
        {
            shelf.more = more;
        }
        blocks
    }

    pub fn section_title(&mut self, title: SharedString, link: Option<Route>, cx: &mut Context<Self>) -> AnyElement {
        self.section_title_sorted(title, link, None, cx)
    }

    /// A section title whose link opens Albums on a given sort.
    pub fn section_title_sorted(&mut self, title: SharedString, link: Option<Route>, sort: Option<crate::view_albums::AlbumSort>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        match link {
            Some(route) => Self::linked_title(&t, &title)
                .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                    this.albums_sort_on_open = sort;
                    this.navigate(route.clone(), cx);
                    this.albums_sort_on_open = None;
                }))
                .into_any_element(),
            None => Self::title_row(&t, &title).into_any_element(),
        }
    }

    pub fn section_title_pick(&mut self, title: SharedString, pick: crate::pages::ShelfPick, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        Self::linked_title(&t, &title).stop(&t).on_click(cx.listener(move |this, _, _, cx| pick(this, cx))).into_any_element()
    }

    fn title_row(t: &crate::theme::Theme, title: &SharedString) -> gpui::Div {
        div().flex().flex_row().items_center().gap(t.s(6.0)).text_size(t.text(TEXT_SECTION)).font_weight(SECTION_WEIGHT).line_height(relative(1.2)).child(title.clone())
    }

    fn linked_title(t: &crate::theme::Theme, title: &SharedString) -> gpui::Stateful<gpui::Div> {
        Self::title_row(t, title).id(SharedString::from(format!("section-{title}"))).link_cursor().child(icon(t, "caret-right-bold", SECTION_CHEVRON_GLYPH, t.t2()))
    }

    pub fn render_shelf(&mut self, shelf: &Rc<Shelf>, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let gliding = shelf_glide_frame(shelf.id, &shelf.scroll);
        let m = PageMetrics::of(layout);
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        // the row stops just before the dock and fades out.
        let (fade, fade_gap) = (SHELF_FADE * layout.dock_shown, SHELF_GAP * layout.dock_shown);
        let under_px = self.sidebar_under(layout);
        let under = f32::from(under_px) / t.token_scale();
        let left_pad = under + m.gutter;
        let right_pad = m.gutter + fade;
        let count = shelf.items.len();
        let offset = (-f32::from(shelf.scroll.offset().x)) / t.token_scale();
        let view = main_tokens + under;
        // a paged grid lays out for the panels at rest, so its tiles reflow once, not with every frame of a slide.
        let docked = if layout.player && layout.mode == crate::persist::PlayerMode::Dock { 1.0 } else { 0.0 };
        let settled_view = f32::from(layout.settled_width) / t.token_scale() + under;
        let grid = shelf.paged.then(|| ShelfPage::of(settled_view - left_pad - m.gutter - SHELF_FADE * docked, m.tile_gap));
        let (card, gap, height) = match grid {
            Some(g) => (g.cell, m.tile_gap, g.height),
            None => Self::shelf_card(shelf, &m),
        };
        let place = |i: usize| match grid {
            Some(g) => g.place(left_pad, i),
            None => (left_pad + i as f32 * (card + gap), 0.0),
        };
        let content = match grid {
            Some(g) => left_pad + right_pad + g.pages(count) as f32 * (g.step - gap) + g.pages(count).saturating_sub(1) as f32 * gap,
            None => left_pad + right_pad + count as f32 * card + count.saturating_sub(1) as f32 * gap,
        };
        let (first, last) = match grid {
            Some(g) => {
                let page = |x: f32| ((x - left_pad) / g.step).floor().max(0.0) as usize;
                ((page(offset).saturating_sub(1)) * g.per, ((page(offset + view) + 2) * g.per).min(count))
            }
            None => {
                let step = card + gap;
                ((((offset - left_pad) / step).floor() as isize - 1).max(0) as usize, (((offset + view - left_pad) / step).ceil() as usize + 1).min(count))
            }
        };
        let mut track = div().relative().h(t.s(height)).w(t.s(content)).flex_none();
        for i in first..last {
            let (x, y) = place(i);
            let el = self.render_card(&shelf.items[i], card, shelf.id * 100_000 + i, layout, cx);
            track = track.child(div().absolute().top(t.s(y)).left(t.s(x)).child(el));
        }
        let scroll_h = t.s(height);
        let handle = shelf.scroll.clone();
        let more_left = offset > 2.0;
        let more_right = offset + view < content - 2.0;
        let scroller = div()
            .id(("shelf", shelf.id))
            .w_full()
            .h(scroll_h)
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&shelf.scroll)
            .child(track);
        let group = format!("shelf-{}", shelf.id);
        let bar_top = t.s(if grid.is_some() { (height - SCROLL_ARROW_H) / 2.0 } else { height * 0.42 - SCROLL_ARROW_H / 2.0 });
        let shelf_id = shelf.id;
        let arrow = |dir: f32, cx: &mut Context<Self>| {
            let h = handle.clone();
            let page = t.s(main_tokens * 0.8);
            let page_step = grid.map(|g| t.s(g.step));
            let arrow_id = SharedString::from(format!("{group}-{}", if dir < 0.0 { "left" } else { "right" }));
            crate::ui_controls::scroll_arrow(&t, arrow_id, if dir < 0.0 { tr("Scroll left") } else { tr("Scroll right") }, dir)
                .absolute()
                .top(bar_top)
                .opacity(0.0)
                .group_hover(SharedString::from(group.clone()), |s| s.opacity(1.0))
                .hover(|s| s.opacity(1.0))
                // otherwise the card under the arrow gets the hover and click, wheel still passes so the page scrolls.
                .block_mouse_except_scroll()
                .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                    let current = h.offset();
                    let max = h.max_offset().x;
                    let x = match page_step {
                        Some(step) => -(step * (((-current.x) / step).round() + dir)),
                        None => current.x - page * dir,
                    };
                    shelf_glide_to(shelf_id, current.x, x.clamp(-max, px(0.0)));
                    this.invalidate_nothing(cx);
                }))
        };
        // the clip stays at 0 too, so the row keeps its shape while the dock slides.
        let mut row = div().relative().ml(-under_px).w(layout.main_width + under_px).child(crate::ui::fade_right(scroller.into_any_element(), t.s(fade), t.s(fade_gap), SHELF_FADE_STOPS));
        if more_left {
            let a = arrow(-1.0, cx).left(under_px + t.s(10.0));
            row = row.child(a);
        }
        if more_right {
            let a = arrow(1.0, cx).right(t.s(10.0 + fade_gap));
            row = row.child(a);
        }
        if gliding {
            row = row.child(gpui::canvas(|_, _, _| {}, |_, _, window, _| window.request_animation_frame()).absolute().size_0());
        }
        let title = match shelf.pick.clone() {
            Some(pick) => self.section_title_pick(shelf.title.clone(), pick, cx),
            None => self.section_title_sorted(shelf.title.clone(), shelf.link.clone(), shelf.link_sort, cx),
        };
        let more = shelf.more.clone().map(|(label, route)| {
            let sort = shelf.link_sort;
            crate::ui_controls::small_glass_action(&t, ("shelf-more", shelf.id)).flex_none().child(label).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                this.albums_sort_on_open = sort;
                this.navigate(route.clone(), cx);
                this.albums_sort_on_open = None;
            }))
        });
        let head = div().flex().flex_row().items_center().justify_between().gap(t.s(SHELF_HEAD_GAP)).child(div().min_w(px(0.0)).child(title)).children(more);
        div()
            .group(SharedString::from(group.clone()))
            .w(layout.main_width)
            .when(shelf.head, |d| d.child(div().pl(t.s(m.gutter)).pr(t.s(m.gutter)).mb(t.s(SHELF_HEAD_GAP)).child(head).when_some(shelf.note.clone(), |d, note| d.child(div().mt(t.s(2.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(note)))))
            .child(row)
            .into_any_element()
    }

    /// A shelf's card width, gap and row height in tokens. Genre tiles carry their text inside.
    fn shelf_card(shelf: &Shelf, m: &PageMetrics) -> (f32, f32, f32) {
        if matches!(shelf.items.first(), Some(CardItem::GenreFan(..))) {
            return (m.grid_card, m.tile_gap, m.grid_card / GENRE_TILE_RATIO);
        }
        if matches!(shelf.items.first(), Some(CardItem::ArtistStation { .. } | CardItem::Mix(_))) {
            return (m.card_w, m.card_gap, m.card_w + CARD_TEXT_GAP + CARD_TEXT * CARD_LINE_HEIGHT * TILE_LINES as f32);
        }
        let gap = if shelf.tiles { m.tile_gap } else { m.card_gap };
        let card = if shelf.tiles { m.grid_card.min(m.card_w) } else { m.card_w };
        (card, gap, card + Shell::card_text_lines(shelf.sub_lines > 0 || !matches!(shelf.items.first(), Some(CardItem::Artist(_))), shelf.sub_lines.max(1)))
    }

    /// a row of a card grid: cards stretched to fill the width; height follows the tallest card.
    pub fn render_grid_row(&mut self, items: &Rc<Vec<CardItem>>, start: usize, count: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let (_, card) = crate::pages::grid_fit(self.grid_width(layout), m.grid_card, m.card_gap);
        let mut row = div().flex().flex_row().gap(t.s(m.card_gap)).pl(t.s(m.gutter)).pb(t.s(34.0)).w(layout.main_width);
        for i in start..(start + count).min(items.len()) {
            row = row.child(self.render_card(&items[i], card, i, layout, cx));
        }
        row.into_any_element()
    }

    /// The shared empty state for pages built from the whole library. Before the first sync finishes the library is
    /// unknown, not empty.
    pub fn library_empty_state(&self, icon_name: &'static str, title: impl Into<SharedString>, hint: impl Into<SharedString>, compact: bool) -> gpui::Div {
        use crate::shell::LibraryState::*;
        let (icon_name, title, hint): (&'static str, SharedString, SharedString) = match self.library_state {
            Ready => (icon_name, title.into(), hint.into()),
            Opening => ("music-notes-regular", tr("Opening library").into(), SharedString::default()),
            Syncing => ("music-notes-regular", tr("Syncing library").into(), SharedString::default()),
            NoServer => ("music-notes-regular", tr("No server connected").into(), tr("Navia plays music from a Navidrome server. Sign in from Settings.").into()),
            Unreachable => ("warning-fill", tr("Can't reach the server").into(), tr("Check the address and your connection.").into()),
            SyncFailed => ("warning-fill", tr("Couldn't finish syncing").into(), tr("Part of the library may be missing. Navia will try again.").into()),
        };
        let state = self.empty_state(icon_name, title, hint, compact);
        match self.library_state {
            Syncing => state.children(self.render_sync_meter()),
            _ => state,
        }
    }

    pub fn loading_state(&self, compact: bool) -> AnyElement {
        use gpui::{Animation, AnimationExt};
        use motion::{PAGE_FADE, PAGE_SPINNER_DELAY};
        let t = self.theme;
        let wait = PAGE_SPINNER_DELAY / (PAGE_SPINNER_DELAY + PAGE_FADE);
        div()
            .w_full()
            .flex()
            .justify_center()
            .py(t.s(if compact { 36.0 } else { 80.0 }))
            .child(crate::ui::spinner(&t, "page-loading", PAGE_SPINNER, t.t3()))
            .with_animation("page-loading-in", Animation::new(std::time::Duration::from_secs_f32(PAGE_SPINNER_DELAY + PAGE_FADE)), move |d, delta| {
                d.opacity(((delta - wait) / (1.0 - wait)).clamp(0.0, 1.0))
            })
            .into_any_element()
    }

    pub fn empty_state(&self, icon_name: &'static str, title: impl Into<SharedString>, hint: impl Into<SharedString>, compact: bool) -> gpui::Div {
        let t = self.theme;
        let (title, hint): (SharedString, SharedString) = (title.into(), hint.into());
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(t.s(8.0))
            .py(t.s(if compact { 36.0 } else { 80.0 }))
            .px(t.s(GUTTER))
            .text_center()
            .text_color(t.t2())
            .child(icon(&t, icon_name, if compact { 26.0 } else { 34.0 }, t.t3()))
            .child(div().text_size(t.text(TEXT_LG)).font_weight(HEADING_WEIGHT).text_color(t.t1()).child(title))
            .when(!hint.is_empty(), |d| d.child(div().max_w(t.s(440.0)).line_height(relative(1.45)).child(hint)))
    }
}

pub fn song_count(n: u32) -> SharedString {
    trn("{count} Song", "{count} Songs", n as usize).into()
}

pub fn long_duration(seconds: u32) -> String {
    let m = (seconds as f32 / 60.0).round() as u32;
    let m = m.max(u32::from(seconds > 0));
    if m >= 60 {
        trf("{hours} hr {minutes} min", &[("hours", &(m / 60).to_string()), ("minutes", &(m % 60).to_string())])
    } else {
        trn("{count} minute", "{count} minutes", m as usize)
    }
}

pub fn songs_and_length(n: u32, seconds: u32) -> String {
    if n == 0 { tr("No songs").to_string() } else { format!("{}, {}", song_count(n), long_duration(seconds)) }
}

/// A playlist's song count, plus its owner when it isn't yours.
pub fn playlist_subtitle(p: &crate::model::PlaylistDetails) -> SharedString {
    if p.mine || p.owner.is_empty() {
        song_count(p.song_count)
    } else {
        format!("{} • {}", song_count(p.song_count), crate::i18n::trf("By {owner}", &[("owner", &p.owner)])).into()
    }
}

#[derive(Clone, Copy)]
struct ShelfPage {
    cell: f32,
    height: f32,
    step: f32,
    gap: f32,
    columns: usize,
    per: usize,
}

impl ShelfPage {
    fn of(width: f32, gap: f32) -> Self {
        let (columns, cell) = crate::pages::grid_fit(width, WIDE_ROW_MIN_W, gap);
        let height = WIDE_ROW_ROWS as f32 * WIDE_ROW_H + (WIDE_ROW_ROWS as f32 - 1.0) * WIDE_ROW_GAP;
        Self { cell: cell.max(0.0), height, step: width + gap, gap, columns, per: columns * WIDE_ROW_ROWS }
    }

    fn pages(&self, count: usize) -> usize {
        count.div_ceil(self.per)
    }

    fn place(&self, left: f32, i: usize) -> (f32, f32) {
        let (page, at) = (i / self.per, i % self.per);
        let (col, row) = (at % self.columns, at / self.columns);
        (left + page as f32 * self.step + col as f32 * (self.cell + self.gap), row as f32 * (WIDE_ROW_H + WIDE_ROW_GAP))
    }
}

/// "With A, B, C and more", each neighbor a link to its page.
fn station_pieces(neighbors: &[crate::model::Artist]) -> Vec<crate::song_links::LinkPiece> {
    crate::song_links::names_pieces(neighbors, tr("With {names}"), tr("With {names} and more"), |a| (a.name.clone(), Some(crate::song_links::LinkTarget::Artist(a.id.clone()))))
}

fn labeled_art(t: &crate::theme::Theme, art: AnyElement, label: impl Into<SharedString>) -> AnyElement {
    div().relative().child(art).child(crate::ui::cover_label(t, label, crate::ui::LabelAt::Bottom, crate::ui::LabelStyle::Chip).font_features(crate::ui::tabular_figures())).into_any_element()
}

struct ShelfGlide {
    from: gpui::Pixels,
    to: gpui::Pixels,
    start: std::time::Instant,
    set: gpui::Pixels,
}

thread_local! {
    static SHELF_GLIDES: std::cell::RefCell<std::collections::HashMap<usize, ShelfGlide>> = Default::default();
}

fn shelf_glide_to(shelf: usize, from: gpui::Pixels, to: gpui::Pixels) {
    SHELF_GLIDES.with_borrow_mut(|g| g.insert(shelf, ShelfGlide { from, to, start: std::time::Instant::now(), set: from }));
}

fn shelf_glide_frame(shelf: usize, handle: &ScrollHandle) -> bool {
    SHELF_GLIDES.with_borrow_mut(|glides| {
        let Some(glide) = glides.get_mut(&shelf) else { return false };
        let now = handle.offset();
        if (f32::from(now.x) - f32::from(glide.set)).abs() > 0.5 {
            glides.remove(&shelf);
            return false;
        }
        let p = motion::progress(glide.start.elapsed().as_secs_f32(), motion::SHELF_SCROLL);
        let x = glide.from + (glide.to - glide.from) * motion::cubic_bezier(motion::EASE_OUT, p);
        handle.set_offset(point(x, now.y));
        glide.set = x;
        if p >= 1.0 {
            glides.remove(&shelf);
        }
        p < 1.0
    })
}

pub fn album_drag(album: &crate::model::Album) -> DragCollection {
    DragCollection { carried: Carried::Album(album.id.clone()), name: album.name.clone(), line: album.artist.clone(), art: Some(album.id.clone()), count: album.song_count as usize }
}

impl Shell {
    pub fn playlist_drag(&self, p: &crate::model::PlaylistDetails) -> DragCollection {
        DragCollection { carried: Carried::Playlist(p.id.clone()), name: p.name.clone(), line: tr("Playlist").into(), art: Some(self.playlist_art_key(&p.id)), count: p.song_count as usize }
    }
}
