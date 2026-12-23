//! The top bar's page-specific parts: titles, the center pill, and page toolbars.

use crate::i18n::tr;
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, SharedString, div, px};

use crate::pages::{AlbumScope, DiscoverTab, Route};
use crate::shell::Shell;
use crate::theme::motion;
use crate::theme::size::*;
use crate::ui::{divider, glass_pill, icon_button};
use crate::ui_controls::TextTarget;
use crate::view_menu::MenuRow;
use crate::view_search::SearchSort;

pub struct SearchBarFit {
    pub field: f32,
    pub tools: f32,
}

impl Shell {
    pub fn page_title(&self) -> Option<SharedString> {
        match &self.route {
            Route::Albums(AlbumScope::All) => Some(tr("Albums").into()),
            Route::Albums(AlbumScope::Artist(_, section)) => Some(section.map_or_else(|| tr("Discography"), crate::view_artist::section_title).into()),
            Route::Artists => Some(tr("Artists").into()),
            Route::Playlists => Some(tr("Playlists").into()),
            Route::Genres => Some(tr("Genres").into()),
            Route::Equalizer => Some(tr("Equalizer").into()),
            Route::Downloads => Some(tr("Downloads").into()),
            Route::CachedSongs => Some(tr("Cached Songs").into()),
            Route::Shares => Some(tr("Share Links").into()),
            Route::SmartEditor(id) => Some(self.smart_page_title(id)),
            _ => None,
        }
    }

    /// Secondary text after the title, such as whose albums a "See all" page shows.
    pub fn page_title_detail(&self) -> Option<SharedString> {
        match &self.route {
            Route::Albums(AlbumScope::Artist(id, _)) => self.artist_for_page(id).map(|a| a.name),
            Route::Albums(AlbumScope::All) => self.albums_title_detail(),
            Route::Artists => self.artists_title_detail(),
            Route::Genres => self.genres_title_detail(),
            _ => None,
        }
    }

    pub fn search_bar_fit(&self, content: f32, own: f32, left: f32, fixed: f32) -> SearchBarFit {
        let tools = self.search_tools_width();
        let need = left.max(tools + BAR_TOOL_GAP + fixed);
        SearchBarFit { field: (content - 2.0 * (need + TOPBAR_GAP)).min(own).max(SEARCH_FIELD_MIN_W), tools }
    }

    fn search_tools_width(&self) -> f32 {
        2.0 * GLASS_PILL_PAD + 2.0 * ICON_W + 2.0 * GLASS_DIVIDER_GAP + 1.0 / self.theme.token_scale()
    }

    pub fn search_field_own(main_tokens: f32, tokens_w: f32) -> f32 {
        if main_tokens <= BREAK_STACK {
            SEARCH_FIELD_W_MID.min(main_tokens * 0.45)
        } else if main_tokens <= BREAK_FULL {
            SEARCH_FIELD_W_MID
        } else {
            SEARCH_FIELD_W.min(tokens_w * SEARCH_FIELD_MAX_SHARE)
        }
    }

    pub fn render_page_center(&mut self, main_tokens: f32, tokens_w: f32, search_w: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = match self.route {
            Route::Browse | Route::Search => 1u8,
            Route::Albums(_) | Route::Artists | Route::Playlists | Route::Genres | Route::Equalizer | Route::Downloads | Route::CachedSongs | Route::Shares | Route::SmartEditor(_) | Route::Songs | Route::Settings => 0,
            _ => 2,
        };
        let (fade, ticker) = crate::ui::swap("bar-center", &kind, crate::theme::motion::PAGE_FADE);
        if kind != 2 {
            crate::ui::glide_away(crate::view_topbar::NAV_GLIDE);
        }
        let pill_on = self.prefs.top_nav.pill_shown(self.sidebar_shown(tokens_w));
        let (pill, pill_ticker) = crate::ui::ease_to("bar-pill-shown", pill_on, motion::PANEL_SLIDE, motion::EASE);
        let center = match kind {
            0 => return None,
            1 => self.render_search_field(search_w, cx),
            _ if pill <= 0.0 && !pill_on => return None,
            _ => self.render_icon_nav_public(main_tokens, cx),
        };
        let pill = if kind == 2 { pill } else { 1.0 };
        let shown = fade.shown * pill;
        Some(
            center
                .child(div().absolute().child(ticker).child(pill_ticker))
                .when(shown < 1.0, |d| d.opacity(shown))
                .when(pill < 1.0, |d| d.paint_scale(motion::PILL_LEAVE_SCALE + (1.0 - motion::PILL_LEAVE_SCALE) * pill))
                .into_any_element(),
        )
    }

    fn render_search_field(&mut self, width: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let width = crate::ui::SearchWidth::Fixed(width);
        let query = self.search_query.clone();
        let active = self.search_active;
        let text = self.field_line(&TextTarget::Page, &query, tr("Search..."), "search-query", t.text(TEXT_LG));
        let clear = self.search_clear(TextTarget::Page, "search-field-clear", &query, crate::ui::SearchSize::Large.clear(), cx);
        crate::ui::search_field(&t, "search-field", crate::ui::SearchSize::Large, width, active, text, clear)
            .on_click(cx.listener(|this, _, _, cx| this.focus_field(TextTarget::Page, cx)))
    }

    pub fn render_page_tools(&mut self, main_tokens: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let search_w = crate::ui::pill_search_width(main_tokens);
        match self.route.clone() {
            Route::Albums(_) => {
                let query = self.albums_view.query.clone();
                let sort = icon_button(&t, "albums-sort", tr("Sort"), "arrows-down-up-regular", false).stop(&t).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    let rows = this.albums_sort_rows();
                    this.open_toolbar_menu(rows, event, cx);
                }));
                let views = self.layout_toggle(crate::view_split::SplitPage::Albums, cx);
                let search = self.toolbar_search(tr("Search Albums"), query, search_w, cx);
                self.toolbar(vec![glass_pill(&t).occlude().child(sort).into_any_element(), views, search])
            }
            Route::Playlists => {
                let query = self.playlists_view.query.clone();
                let list_mode = self.playlists_view.list;
                let sort = icon_button(&t, "playlists-sort", tr("Sort"), "arrows-down-up-regular", false).stop(&t).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    let rows = this.playlists_sort_rows();
                    this.open_toolbar_menu(rows, event, cx);
                }));
                let filter = icon_button(&t, "playlists-filter", tr("Filter"), "funnel-simple-regular", self.playlists_view.kind != crate::view_playlists::PlaylistKind::All).stop(&t).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    let rows = this.playlists_kind_rows();
                    this.open_toolbar_menu(rows, event, cx);
                }));
                let list_btn = icon_button(&t, "playlists-list-view", tr("List view"), if list_mode { "list-bullets-fill" } else { "list-bullets-regular" }, list_mode).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.playlists_view.list = true;
                    this.invalidate_page();
                    cx.notify();
                }));
                let grid_btn = icon_button(&t, "playlists-grid-view", tr("Grid view"), if list_mode { "grid-four-regular" } else { "grid-four-fill" }, !list_mode).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.playlists_view.list = false;
                    this.invalidate_page();
                    cx.notify();
                }));
                let search = self.toolbar_search(tr("Search Playlists"), query, search_w, cx);
                let new_button = crate::ui_controls::round_button(&t, "playlists-new", tr("New"), "plus-regular").occlude().stop(&t).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    let rows = this.new_playlist_rows();
                    this.open_toolbar_menu(rows, event, cx);
                }));
                self.toolbar(vec![glass_pill(&t).occlude().child(sort).child(divider(&t)).child(filter).into_any_element(), glass_pill(&t).occlude().child(list_btn).child(grid_btn).into_any_element(), search, new_button.into_any_element()])
            }
            Route::Artists if !self.artists.is_empty() => {
                let query = self.artists_view.query.clone();
                let views = self.layout_toggle(crate::view_split::SplitPage::Artists, cx);
                let search = self.toolbar_search(tr("Search Artists"), query, search_w, cx);
                self.toolbar(vec![views, search])
            }
            Route::Genres if !self.genres_view.page.all.is_empty() => {
                let query = self.genres_view.query.clone();
                self.toolbar_search(tr("Search Genres"), query, search_w, cx)
            }
            Route::SmartEditor(_) => self.render_smart_tools(cx),
            Route::Settings => {
                let query = self.settings_query.clone();
                self.toolbar_search(tr("Search Settings"), query, search_w, cx)
            }
            _ => div().into_any_element(),
        }
    }

    pub fn render_search_tools(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let v = &self.search_view;
        let (sort, favorites) = (v.sort, v.favorites);
        let sort_btn = icon_button(&t, "search-sort", tr("Sort"), "arrows-down-up-regular", false).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let mut rows: Vec<MenuRow> = [(SearchSort::Relevance, tr("Relevance")), (SearchSort::Name, tr("Name")), (SearchSort::Year, tr("Year"))]
                .into_iter()
                .map(|(s, label)| MenuRow::check(label, sort == s, move |this, cx| {
                    if this.search_view.sort != s {
                        this.search_view.sort = s;
                        this.search_view.descending = s == SearchSort::Year;
                    }
                    this.invalidate_page();
                    cx.notify();
                }))
                .collect();
            if sort != SearchSort::Relevance {
                rows.extend(MenuRow::directions(this.search_view.descending, |this, descending, cx| {
                    this.search_view.descending = descending;
                    this.invalidate_page();
                    cx.notify();
                }));
            }
            this.open_toolbar_menu(rows, event, cx);
        }));
        let filter_btn = icon_button(&t, "search-filter", tr("Filter"), "funnel-simple-regular", favorites).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let rows: Vec<MenuRow> = [(false, tr("Everything")), (true, tr("Favorites"))]
                .into_iter()
                .map(|(f, label)| MenuRow::check(label, favorites == f, move |this, cx| {
                    this.search_view.favorites = f;
                    this.invalidate_page();
                    cx.notify();
                }))
                .collect();
            this.open_toolbar_menu(rows, event, cx);
        }));
        let pill = glass_pill(&t).occlude().child(sort_btn).when(self.favorites_on, |d| d.child(divider(&t)).child(filter_btn)).into_any_element();
        self.toolbar(vec![pill])
    }

    pub fn render_refresh(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let library_page = match self.route {
            Route::Genres | Route::Albums(_) | Route::Artists | Route::Songs => true,
            Route::Home | Route::Discover(DiscoverTab::New | DiscoverTab::Radio) => false,
            _ => return None,
        };
        let t = self.chrome_theme();
        let busy = self.core.as_ref().is_some_and(|c| c.lib.is_refreshing(library_page));
        let refresh = crate::ui::refresh_button(&t, busy, cx.listener(|this, _, _, cx| {
            if let Some(core) = this.core.as_ref() {
                core.lib.refresh_now();
            }
            cx.notify();
        }));
        Some(refresh.into_any_element())
    }

    fn toolbar(&mut self, children: Vec<AnyElement>) -> AnyElement {
        let t = self.theme;
        div().flex().flex_row().items_center().justify_end().flex_shrink(1.0).min_w(px(0.0)).gap(t.s(BAR_TOOL_GAP)).children(children).into_any_element()
    }

    fn toolbar_search(&mut self, placeholder: &'static str, query: String, step: f32, cx: &mut Context<Self>) -> AnyElement {
        self.fitted_search(TextTarget::Page, ["toolbar-search", "toolbar-search-clear", "toolbar-query"], placeholder, query, step, cx)
    }

    /// a page's search field ([field, clear button, text line] ids): as wide as its placeholder, at least `step`;
    /// narrowed by a full bar, it says plain "Search" rather than a cut placeholder.
    pub fn fitted_search(&mut self, target: TextTarget, ids: [&'static str; 3], placeholder: &'static str, query: String, step: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let size = crate::ui::SearchSize::Toolbar;
        let fit = size.fit(&t, cx, placeholder).max(t.s(step));
        let store = self.bounds_store(ids[0]);
        let room = store.borrow().size.width;
        let fits = room <= px(0.0) || room + px(0.5) >= fit;
        let line = self.field_line(&target, &query, if fits { placeholder } else { tr("Search") }, ids[2], t.text(TEXT_MD));
        let clear = self.search_clear(target.clone(), ids[1], &query, size.clear(), cx);
        let focused = self.focused_target().as_ref() == Some(&target);
        crate::ui::search_field(&t, ids[0], size, crate::ui::SearchWidth::Fit { step, fit }, focused, line, clear)
            .child(crate::ui::watch_fit(store, fit, fits))
            .on_click(cx.listener(move |this, _, _, cx| this.focus_field(target.clone(), cx)))
            .into_any_element()
    }
}
