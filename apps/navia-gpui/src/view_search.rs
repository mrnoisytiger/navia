
use crate::ui::FullTextTip;
use crate::i18n::{tr, trf};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, SharedString, div, relative};

use navia_core::library::SearchKind;
use navia_core::library::search_history::OpenedKind;

use crate::pages::{Block, CardItem, PageMetrics, Route};
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::{glass_pill, icon_button};
use crate::view_cards::ArtShape;
use crate::song_links::plain_piece;
use crate::view_menu::MenuRow;
use crate::view_search_history::Opened;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchSort {
    Relevance,
    Name,
    Year,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchScope {
    All,
    Artists,
    Albums,
    Songs,
    Playlists,
}

impl SearchScope {
    pub const ALL: [SearchScope; 5] = [SearchScope::All, SearchScope::Artists, SearchScope::Albums, SearchScope::Songs, SearchScope::Playlists];

    pub fn label(self) -> &'static str {
        match self {
            SearchScope::All => tr("All Results"),
            SearchScope::Artists => tr("Artists"),
            SearchScope::Albums => tr("Albums"),
            SearchScope::Songs => tr("Songs"),
            SearchScope::Playlists => tr("Playlists"),
        }
    }
}

/// Results requested from the core for each kind. The page shows fewer.
const SEARCH_LIMIT: u32 = 40;

/// The core's search results as rows of the shell's lists.
struct CoreSearch {
    artists: Vec<u32>,
    albums: Vec<u32>,
    songs: Vec<u32>,
    playlists: Vec<u32>,
    best: Option<SearchKind>,
    full: [bool; 4],
}

#[derive(Clone, Default, PartialEq)]
pub struct Grown {
    under: String,
    pages: usize,
    online: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum GrowPart {
    Library,
    Online,
}

pub struct SearchView {
    pub sort: SearchSort,
    pub descending: bool,
    pub favorites: bool,
    pub scope: SearchScope,
    pub scope_row: bool,
    pub grown: Grown,
}

impl Default for SearchView {
    fn default() -> Self {
        Self { sort: SearchSort::Relevance, descending: false, favorites: false, scope: SearchScope::All, scope_row: false, grown: Grown::default() }
    }
}

impl Shell {
    fn core_search(&self, query: &str, limit: u32) -> Option<CoreSearch> {
        let core = self.core.as_ref()?;
        let found = core.lib.db.search(query, limit, None).unwrap_or_default();
        let at_limit = |n: usize| n >= limit as usize;
        let full = [at_limit(found.artists.len()), at_limit(found.albums.len()), at_limit(found.songs.len()), at_limit(found.playlists.len())];
        let index_of = |ids: Vec<&str>, all: &[(&str, u32)]| -> Vec<u32> {
            let map: std::collections::HashMap<&str, u32> = all.iter().copied().collect();
            ids.into_iter().filter_map(|id| map.get(id).copied()).collect()
        };
        let artist_ids: Vec<(&str, u32)> = self.artists.iter().enumerate().map(|(i, a)| (a.id.as_ref(), i as u32)).collect();
        let album_ids: Vec<(&str, u32)> = self.albums.iter().enumerate().map(|(i, a)| (a.id.as_ref(), i as u32)).collect();
        let song_ids: Vec<String> = found.songs.iter().map(|s| s.id.clone()).collect();
        Some(CoreSearch {
            artists: index_of(found.artists.iter().map(|a| a.id.as_str()).collect(), &artist_ids),
            albums: index_of(found.albums.iter().map(|a| a.id.as_str()).collect(), &album_ids),
            songs: core.lib.db.song_rowids(&song_ids).unwrap_or_default(),
            playlists: found.playlists.iter().filter_map(|p| self.playlists_full.iter().position(|q| q.id.as_ref() == p.id).map(|i| i as u32)).collect(),
            best: found.best,
            full,
        })
    }

    pub fn search_artists(&self, query: &str) -> Vec<u32> {
        self.core_search(query, SEARCH_LIMIT).map(|found| found.artists).unwrap_or_default()
    }

    fn pick_search_scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        self.search_view.scope = scope;
        self.page.state.scroll_to(gpui::ListOffset { item_ix: 0, offset_in_item: gpui::px(0.0) });
        self.invalidate_page();
        cx.notify();
    }

    fn search_grown(&self, under: &str) -> Grown {
        match &self.search_view.grown {
            g if g.under == under => g.clone(),
            _ => Grown { under: under.to_string(), pages: 1, online: 1 },
        }
    }

    fn grow_block(part: GrowPart, from: Grown) -> Block {
        Shell::plain_block(move |_, _, window, cx| {
            let from = from.clone();
            cx.defer_in(window, move |this, _, cx| {
                let mut next = this.search_grown(&from.under);
                if next != from {
                    return;
                }
                match part {
                    GrowPart::Library => next.pages += 1,
                    GrowPart::Online => next.online += 1,
                }
                this.search_view.grown = next;
                this.invalidate_page();
                cx.notify();
            });
            div().into_any_element()
        })
    }

    fn scope_shelf(&mut self, scope: SearchScope, items: Vec<CardItem>, sub_lines: u32) -> Vec<Block> {
        let mut blocks = self.shelf_block(scope.label(), None, items, false, sub_lines);
        if let Some(Block::Shelf(shelf)) = blocks.first_mut()
            && let Some(shelf) = std::rc::Rc::get_mut(shelf)
        {
            shelf.pick = Some(std::rc::Rc::new(move |this, cx| this.pick_search_scope(scope, cx)));
        }
        blocks
    }

    pub fn build_search(&mut self, layout: &Layout) -> Vec<Block> {
        let m = PageMetrics::of(layout);
        let needle = self.search_query.trim().to_lowercase();
        let v = &self.search_view;
        let (scope, fav_only, sort, descending) = (v.scope, v.favorites, v.sort, v.descending);
        let all = scope == SearchScope::All;
        self.search_view.scope_row = false;
        if needle.is_empty() {
            return vec![Shell::plain_block(|this, _, _, _| this.empty_state("magnifying-glass-regular", tr("Search the library"), "", false).into_any_element())];
        }
        let grown = self.search_grown(&format!("{needle}\u{1}{scope:?}\u{1}{fav_only}"));
        let limit = if all { SEARCH_LIMIT } else { (SEARCH_SCOPE_PAGE * grown.pages) as u32 };
        let mut core = self.core_search(&self.search_query, limit);
        if self.prefs.external_media && !self.is_offline() && !fav_only && scope != SearchScope::Playlists {
            if let Some(found) = &mut core {
                if let Some((artists, albums, songs)) = self.core.as_ref().and_then(|c| c.lib.external_search(self.search_query.trim(), limit)) {
                    for a in artists {
                        let i = self.artists.iter().position(|item| item.id == a.id).unwrap_or_else(|| {
                            std::sync::Arc::make_mut(&mut self.artists).push(a);
                            self.artists.len() - 1
                        });
                        self.artist_ids.insert(self.artists[i].id.clone(), i as u32);
                        found.artists.push(i as u32);
                    }
                    for a in albums {
                        let i = self.albums.iter().position(|item| item.id == a.id).unwrap_or_else(|| {
                            std::sync::Arc::make_mut(&mut self.albums).push(a);
                            self.albums.len() - 1
                        });
                        found.albums.push(i as u32);
                    }
                    found.songs.extend(songs);
                }
            }
        }
        let artists_data = self.artists.clone();
        let albums_data = self.albums.clone();
        let sample = navia_core::library::text::Needle::new(&needle);
        let full = core.as_ref().map_or([false; 4], |found| found.full);
        let core_playlists = core.as_ref().map(|found| found.playlists.clone()).unwrap_or_default();
        let (artists, mut albums, best): (Vec<u32>, Vec<u32>, Option<SearchKind>) = match &core {
            Some(found) => (found.artists.clone(), found.albums.clone(), found.best),
            None => (
                (0..artists_data.len() as u32).filter(|i| sample.matches(&artists_data[*i as usize].name)).collect(),
                (0..albums_data.len() as u32).filter(|i| { let a = &albums_data[*i as usize]; sample.matches_any([a.name.as_ref(), a.artist.as_ref()]) }).collect(),
                Some(SearchKind::Artist),
            ),
        };
        let top: Option<Opened> = match best.filter(|_| all) {
            Some(SearchKind::Artist) => artists.first().filter(|i| !fav_only || artists_data[**i as usize].starred).map(|i| Opened::Artist(*i)),
            Some(SearchKind::Album) => albums.first().filter(|i| !fav_only || albums_data[**i as usize].starred).map(|i| Opened::Album(*i)),
            Some(SearchKind::Song) => core.as_ref().and_then(|found| found.songs.first()).filter(|i| !fav_only || self.is_starred(**i)).map(|i| Opened::Song(*i)),
            _ => None,
        };
        let artists: Vec<u32> = artists.into_iter().filter(|i| !fav_only || artists_data[*i as usize].starred).collect();
        albums.retain(|i| !fav_only || albums_data[*i as usize].starred);
        match sort {
            SearchSort::Name => albums.sort_by_cached_key(|i| navia_core::library::text::sort_key(&albums_data[*i as usize].name)),
            SearchSort::Year => albums.sort_by_key(|i| std::cmp::Reverse(albums_data[*i as usize].year)),
            SearchSort::Relevance => {}
        }
        if sort != SearchSort::Relevance && descending != (sort == SearchSort::Year) {
            albums.reverse();
        }
        if all {
            albums.truncate(navia_core::library::home::SEARCH_ALBUMS_SHOWN);
        }
        // the top artist and the artists in view are likely next, looked up once typing stops.
        let (columns, _) = crate::pages::grid_fit(self.grid_width(layout), m.grid_card, m.card_gap);
        let top_artist = match &top {
            Some(Opened::Artist(i)) => Some(*i),
            _ => None,
        };
        self.search_prefetch = Some(top_artist.into_iter().chain(artists.iter().copied().take(columns)).map(|i| artists_data[i as usize].id.clone()).fold(Vec::new(), |mut ids, id| {
            if !ids.contains(&id) {
                ids.push(id);
            }
            ids
        }));
        let show_top = top.is_some();
        let top_tracks: Vec<u32> = match &top {
            Some(Opened::Artist(i)) => self.top_songs(&artists_data[*i as usize].id),
            Some(Opened::Album(i)) => self.album_tracks_cached(&albums_data[*i as usize].id),
            _ => Vec::new(),
        };
        let top_card: Vec<u32> = top_tracks.iter().filter(|s| !fav_only || self.is_starred(**s)).take(TOP_RESULT_SONGS).copied().collect();
        let mut top_in_card = top_card.clone();
        if let Some(Opened::Song(i)) = &top {
            top_in_card.push(*i);
        }
        let (matches, title_hits): (Vec<u32>, std::collections::HashSet<u32>) = if let Some(found) = core {
            (found.songs.clone(), found.songs.into_iter().collect())
        } else {
            let songs = self.songs.clone();
            let rows: Vec<u32> = (0..songs.len() as u32).filter(|i| { let s = &songs[*i as usize]; sample.matches_any([s.title.as_ref(), s.artist.as_ref()]) }).collect();
            let hits = rows.iter().copied().filter(|i| sample.matches(&songs[*i as usize].title)).collect();
            (rows, hits)
        };
        let any_songs = matches.iter().any(|i| !fav_only || self.is_starred(*i));
        let matches: Vec<u32> = matches.into_iter().filter(|i| !fav_only || self.is_starred(*i)).collect();
        let mut title_first: Vec<u32> = matches.iter().copied().filter(|i| title_hits.contains(i)).collect();
        title_first.extend(matches.iter().copied().filter(|i| !title_hits.contains(i)));
        let title_first: Vec<u32> = navia_core::library::home::search_songs_shown(&title_first, &top_in_card, all).into_iter().map(|i| title_first[i]).collect();
        let upcoming = if fav_only { Vec::new() } else { self.upcoming_search_cards(&needle) };
        let online_pages = if all { 1 } else { grown.online };
        let mut online_more = false;
        let online: Option<Vec<CardItem>> = self.core.as_ref().map(|c| c.lib.clone()).filter(|_| !fav_only && self.spotify_connected()).map(|lib| {
            lib.search_spotify_playlists(&self.search_query, online_pages);
            online_more = !all && lib.spotify_playlists_more(&self.search_query, online_pages);
            let Some(found) = lib.spotify_playlists_found(&self.search_query) else {
                let waiting = lib.spotify_playlists_pending(&self.search_query);
                return if waiting { vec![CardItem::Placeholder; LATE_SHELF_PLACEHOLDERS] } else { Vec::new() };
            };
            let shown = if all { navia_core::playlist_import::public::SEARCH_PAGE } else { found.len() };
            found.into_iter().take(shown).map(|p| CardItem::SpotifyPlaylist(std::rc::Rc::new(p))).collect()
        });
        let online_waiting = online.as_ref().is_some_and(|cards| cards.iter().any(|c| matches!(c, CardItem::Placeholder)));
        let has_online = !online_waiting && online.as_ref().is_some_and(|found| !found.is_empty());
        let has = |s: SearchScope| match s {
            SearchScope::All => true,
            SearchScope::Artists => !artists.is_empty(),
            SearchScope::Albums => !albums.is_empty() || !upcoming.is_empty(),
            SearchScope::Songs => any_songs,
            SearchScope::Playlists => !fav_only && (!core_playlists.is_empty() || has_online),
        };
        let listed: Vec<SearchScope> = SearchScope::ALL.into_iter().filter(|s| *s == scope || has(*s)).collect();
        let mut sections: Vec<Vec<Block>> = Vec::new();
        if let Some(top) = top {
            let list = self.add_list(top_card);
            self.page_mini_artist = false;
            sections.push(vec![Shell::plain_block(move |this, layout, _, cx| this.render_top_result(&top, list, layout, cx))]);
        }
        let online_note = || -> SharedString { tr("Only the songs in the library play").into() };
        if all {
            if !title_first.is_empty() {
                self.page_mini_artist = false;
                let mut block = Vec::new();
                if show_top {
                    block.push(Shell::plain_block(|this, layout, _, cx| {
                        let t = this.theme;
                        let m = PageMetrics::of(layout);
                        let heading = this.section_title_pick(SearchScope::Songs.label().into(), std::rc::Rc::new(|this, cx| this.pick_search_scope(SearchScope::Songs, cx)), cx);
                        div().px(t.s(m.gutter)).pb(t.s(SHELF_HEAD_GAP)).child(heading).into_any_element()
                    }));
                }
                block.extend(self.mini_blocks(title_first, layout, false, None));
                sections.push(block);
            }
            if !artists.is_empty() {
                sections.push(self.scope_shelf(SearchScope::Artists, artists.into_iter().map(CardItem::Artist).collect(), 0));
            }
            if !albums.is_empty() || !upcoming.is_empty() {
                let mut cards: Vec<CardItem> = albums.into_iter().map(|index| CardItem::Album { index, by_artist: false, released: false }).collect();
                cards.extend(upcoming);
                sections.push(self.scope_shelf(SearchScope::Albums, cards, 2));
            }
            if !fav_only {
                sections.push(self.scope_shelf(SearchScope::Playlists, core_playlists.into_iter().map(CardItem::Playlist).collect(), 1));
                if let Some(found) = online {
                    let mut shelf = self.shelf_block(tr("Playlists on Spotify"), None, found, false, 1);
                    if let Some(Block::Shelf(shelf)) = shelf.first_mut()
                        && let Some(shelf) = std::rc::Rc::get_mut(shelf)
                    {
                        shelf.note = Some(online_note());
                        shelf.pick = Some(std::rc::Rc::new(|this, cx| this.pick_search_scope(SearchScope::Playlists, cx)));
                    }
                    sections.push(shelf);
                }
            }
        } else {
            let grow = |more: bool, part: GrowPart, blocks: &mut Vec<Block>| {
                if more {
                    blocks.push(Shell::grow_block(part, grown.clone()));
                }
            };
            if scope == SearchScope::Songs && !title_first.is_empty() {
                self.page_mini_artist = false;
                let mut block = self.mini_blocks(title_first, layout, false, None);
                grow(full[2], GrowPart::Library, &mut block);
                sections.push(block);
            }
            if scope == SearchScope::Artists && !artists.is_empty() {
                let mut block = crate::view_albums::grid_blocks(artists.into_iter().map(CardItem::Artist).collect(), columns);
                grow(full[0], GrowPart::Library, &mut block);
                sections.push(block);
            }
            if scope == SearchScope::Albums && (!albums.is_empty() || !upcoming.is_empty()) {
                let mut cards: Vec<CardItem> = albums.into_iter().map(|index| CardItem::Album { index, by_artist: false, released: false }).collect();
                cards.extend(upcoming);
                let mut block = crate::view_albums::grid_blocks(cards, columns);
                grow(full[1], GrowPart::Library, &mut block);
                sections.push(block);
            }
            if scope == SearchScope::Playlists && !fav_only {
                if !core_playlists.is_empty() {
                    let mut block = if online.as_ref().is_some_and(|found| !found.is_empty()) { vec![Self::section_heading(tr("Playlists").into())] } else { Vec::new() };
                    block.extend(crate::view_albums::grid_blocks(core_playlists.into_iter().map(CardItem::Playlist).collect(), columns));
                    grow(full[3], GrowPart::Library, &mut block);
                    sections.push(block);
                }
                if let Some(found) = online.filter(|found| !found.is_empty()) {
                    let mut block = vec![Self::section_heading_with_note(tr("Playlists on Spotify").into(), online_note())];
                    block.extend(crate::view_albums::grid_blocks(found, columns));
                    grow(online_more, GrowPart::Online, &mut block);
                    sections.push(block);
                }
            }
        }
        let page = Shell::sections(m.section_gap, sections);
        let mut row = Vec::new();
        if listed.len() > 1 {
            self.search_view.scope_row = true;
            row.push(Shell::plain_block(move |this, layout, window, cx| {
                let chosen = listed.iter().position(|s| *s == this.search_view.scope);
                let picked = listed.clone();
                let pick: crate::view_filters::ChoicePick = std::rc::Rc::new(move |this, i, cx| this.pick_search_scope(picked[i], cx));
                this.render_choice_row("search-scope", listed.iter().map(|s| s.label()).collect(), chosen, pick, layout, window, cx).into_any_element()
            }));
            row.push(Block::Spacer(FILTER_ROW_GAP));
        }
        row.extend(self.search_body(page, scope, fav_only));
        row
    }

    fn search_body(&mut self, page: Vec<Block>, scope: SearchScope, fav_only: bool) -> Vec<Block> {
        let show = |what: SearchScope| scope == SearchScope::All || scope == what;
        let asking = show(SearchScope::Playlists) && !fav_only && self.spotify_connected() && self.core.as_ref().is_some_and(|c| c.lib.spotify_playlists_pending(&self.search_query));
        if page.is_empty() && asking {
            return vec![Shell::plain_block(|this, _, _, _| this.loading_state(false))];
        }
        if page.is_empty() {
            let (scope_word, q) = (scope, self.search_query.clone());
            return vec![Shell::plain_block(move |this, _, _, cx| {
                let title = match (scope_word, fav_only) {
                    (SearchScope::Artists, false) => tr("No artists"),
                    (SearchScope::Artists, true) => tr("No favorite artists"),
                    (SearchScope::Albums, false) => tr("No albums"),
                    (SearchScope::Albums, true) => tr("No favorite albums"),
                    (SearchScope::Songs, false) => tr("No songs"),
                    (SearchScope::Songs, true) => tr("No favorite songs"),
                    (SearchScope::Playlists, _) => tr("No playlists"),
                    (SearchScope::All, false) => tr("No results"),
                    (SearchScope::All, true) => tr("No favorite results"),
                };
                let narrowed = scope_word != SearchScope::All || fav_only;
                let hint = if narrowed {
                    trf("Nothing here for \u{201c}{query}\u{201d}. Try a wider filter.", &[("query", &q)])
                } else {
                    trf("Nothing matches \u{201c}{query}\u{201d}. Check the spelling, or try an artist or album name.", &[("query", &q)])
                };
                let t = this.theme;
                this.empty_state("magnifying-glass-regular", title, hint, false)
                    .when(narrowed, |d| {
                        d.child(crate::ui_controls::empty_action(&t, "search-show-all").child(tr("Show All Results")).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                            this.search_view.scope = SearchScope::All;
                            this.search_view.favorites = false;
                            this.invalidate_page();
                            cx.notify();
                        })))
                    })
                    .into_any_element()
            })];
        }
        page
    }

    fn render_top_result(&mut self, top: &Opened, list: usize, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let rounded = ArtShape::Rounded(R_SM);
        let (name, line, art, has_play): (SharedString, Option<AnyElement>, AnyElement, bool) = match top {
            Opened::Artist(i) => {
                let Some(a) = self.artists.get(*i as usize).cloned() else { return div().into_any_element() };
                let has_play = !self.artist_playable(&a.id).is_empty();
                (a.name.clone(), None, self.artwork(a.image.as_ref(), "user-fill", TOP_RESULT_ART, ArtShape::Circle, layout), has_play)
            }
            Opened::Album(i) => {
                let Some(a) = self.albums.get(*i as usize).cloned() else { return div().into_any_element() };
                let has_play = !self.album_tracks_cached(&a.id).is_empty();
                let artists = self.album_artist_pieces(&a);
                let line = self.joined_links(("top-line", 0), vec![plain_piece(tr("Album")), artists], t.t2().into(), cx);
                (a.name.clone(), Some(line), self.artwork(Some(&a.id), "music-notes-fill", TOP_RESULT_ART, rounded, layout), has_play)
            }
            Opened::Song(i) => {
                let Some(s) = self.song_at(*i) else { return div().into_any_element() };
                let artists = self.song_artist_pieces(&s);
                let line = self.joined_links(("top-line", 0), vec![plain_piece(tr("Song")), artists], t.t2().into(), cx);
                (s.title.clone(), Some(line), self.artwork(Some(&s.album_id), "music-notes-fill", TOP_RESULT_ART, rounded, layout), true)
            }
            Opened::Playlist(_) | Opened::Genre(_) => return div().into_any_element(),
        };
        let count = self.page.lists.get(list).map_or(0, |l| l.len());
        let (open, menu, more, play) = (top.clone(), top.clone(), top.clone(), top.clone());
        let title = div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(div().id("name").truncate().text_size(t.text(TOP_RESULT_NAME)).font_weight(STRONG_WEIGHT).child(name.clone()).full_text_tip(&t, name))
            .when_some(line, |d, line| d.child(div().min_w_0().text_size(t.text(TEXT_MD)).child(line)));
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .pl(t.s(TOP_RESULT_INSET))
            .pr(t.s(TOP_RESULT_INSET_END))
            .when(count > 0, |d| d.pb(t.s(TOP_RESULT_SPACE)))
            .child(
                crate::ui::press_dim(div().id("top-result"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .min_w_0()
                    .gap(t.s(TOP_RESULT_ART_GAP))
                    .stop(&t)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_top_result(&open, cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        let rows = this.top_result_menu(&menu, false);
                        this.open_menu(rows, event.position, false, cx);
                    }))
                    .child(div().flex_none().child(art))
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap(t.s(TOP_RESULT_SPACE))
                    .child(glass_pill(&t).child(crate::view_album::text_button(&t, "top-play", "play-fill", tr("Play"), has_play).when(has_play, |d| {
                        d.stop(&t).on_click(cx.listener(move |this, _, _, cx| this.play_top_result(&play, cx)))
                    })))
                    .child(glass_pill(&t).child(icon_button(&t, "top-more", tr("More"), "dots-three-bold", false).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        let rows = this.top_result_menu(&more, true);
                        this.open_toolbar_menu(rows, event, cx);
                    })))),
            );
        let mut card = div().mx(t.s(m.gutter)).pt(t.s(TOP_RESULT_INSET)).pb(t.s(TOP_RESULT_SPACE)).rounded(t.s(R_LG)).bg(gpui::rgb(crate::theme::PANEL_2)).line_height(relative(CARD_LINE_HEIGHT)).child(header);
        let width = f32::from(layout.main_width) / t.token_scale() - m.gutter * 2.0 - TOP_RESULT_SPACE * 2.0;
        let columns = self.mini_columns(layout);
        for pos in (0..count).step_by(if columns { 2 } else { 1 }) {
            card = card.child(div().pl(t.s(TOP_RESULT_SPACE)).child(self.render_mini_line(list, pos, columns, width, cx)));
        }
        card.into_any_element()
    }

    fn open_top_result(&mut self, top: &Opened, cx: &mut Context<Self>) {
        match top {
            Opened::Artist(i) => {
                let Some(id) = self.artists.get(*i as usize).map(|a| a.id.clone()) else { return };
                self.opened_from_search(OpenedKind::Artist, &id, cx);
                self.navigate(Route::Artist(id), cx);
            }
            Opened::Album(i) => {
                let Some(id) = self.albums.get(*i as usize).map(|a| a.id.clone()) else { return };
                self.opened_from_search(OpenedKind::Album, &id, cx);
                self.navigate(Route::Album(id), cx);
            }
            Opened::Song(_) => self.play_top_result(top, cx),
            Opened::Playlist(_) | Opened::Genre(_) => {}
        }
    }

    fn play_top_result(&mut self, top: &Opened, cx: &mut Context<Self>) {
        match top {
            Opened::Artist(i) => {
                let Some(id) = self.artists.get(*i as usize).map(|a| a.id.clone()) else { return };
                let songs = self.artist_playable(&id);
                self.play_songs(songs, 0, false, cx);
            }
            Opened::Album(i) => {
                let Some(id) = self.albums.get(*i as usize).map(|a| a.id.clone()) else { return };
                let songs = self.album_tracks_cached(&id);
                self.play_songs(songs, 0, false, cx);
            }
            Opened::Song(i) => {
                if let Some(id) = self.song_at(*i).map(|s| s.id.clone()) {
                    self.opened_from_search(OpenedKind::Song, &id, cx);
                }
                self.play_alone(*i, cx);
            }
            Opened::Playlist(_) | Opened::Genre(_) => {}
        }
    }

    /// `toolbar` is the More button's short artist menu, the right click shows the full one.
    fn top_result_menu(&mut self, top: &Opened, toolbar: bool) -> Vec<MenuRow> {
        match top {
            Opened::Artist(i) => {
                let Some(a) = self.artists.get(*i as usize).cloned() else { return Vec::new() };
                if !toolbar {
                    return self.artist_menu_rows(&a.id);
                }
                let radio = self.similar_songs(&a.id);
                let (go, radio_id) = (a.id.clone(), a.id.clone());
                let mut rows = vec![MenuRow::item(tr("Go to Artist"), "microphone-stage-regular", move |this, cx| this.navigate(Route::Artist(go.clone()), cx))];
                rows.push(if radio.is_empty() {
                    MenuRow::disabled(tr("Artist Radio"), "radio-regular", tr("Needs similar-artist data from the server"))
                } else {
                    MenuRow::item(tr("Artist Radio"), "radio-regular", move |this, cx| this.start_artist_radio(&radio_id, cx))
                });
                rows.extend(self.not_recommended_artist_row(a.id.clone(), a.name.clone()));
                rows.push(self.share_row(navia_core::shares::ShareKind::Artist, a.id.clone()));
                rows.push(self.artist_info_row(a.id.clone()));
                rows
            }
            Opened::Album(i) => self.albums.get(*i as usize).map(|a| a.id.clone()).map(|id| self.album_menu_rows(&id)).unwrap_or_default(),
            Opened::Song(i) => {
                let song = top.clone();
                let play = Self::play_row_item(move |this, cx| this.play_top_result(&song, cx));
                self.song_rows(&[*i], Some(play), None)
            }
            Opened::Playlist(_) | Opened::Genre(_) => Vec::new(),
        }
    }
}
