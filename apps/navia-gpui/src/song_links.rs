//! Artist, album and genre text in song rows as links. Hovering underlines the text and a
//! click opens that page. Ctrl or Shift clicks still extend the selection. Unresolved text stays plain.

use gpui::prelude::*;
use crate::ui::{FullTextTip, LinkCursor};
use gpui::{AnyElement, Context, Hsla, MouseButton, SharedString, div, px};

use crate::model::{Album, Song};
use crate::pages::Route;
use crate::shell::Shell;
use crate::i18n::tr;
use crate::view_menu::{MenuRow, Submenu};

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Artist(SharedString),
    ExternalArtist(SharedString, SharedString),
    ArtistTop(SharedString),
    Album(SharedString),
    Genre(SharedString),
    Playlist(SharedString),
    Mix(SharedString),
    Liked,
    Songs,
    PublicPlaylist(SharedString),
}

/// a run of text, a link when it has a target.
pub type LinkPiece = (SharedString, Option<LinkTarget>);

pub fn plain_piece(text: impl Into<SharedString>) -> Vec<LinkPiece> {
    let text = text.into();
    if text.is_empty() { Vec::new() } else { vec![(text, None)] }
}

/// how many names a line like "With A, B, C and more" shows.
pub const NAMES_SHOWN: usize = 3;

/// the first `NAMES_SHOWN` of `all`, joined by ", ", set into the translated sentence's `{names}`: `few`, or `many`
/// when some are left out. empty when `all` is.
pub fn names_pieces<T>(all: &[T], few: &str, many: &str, piece: impl Fn(&T) -> LinkPiece) -> Vec<LinkPiece> {
    if all.is_empty() {
        return Vec::new();
    }
    let sentence = if all.len() > NAMES_SHOWN { many } else { few };
    let (before, after) = sentence.split_once("{names}").unwrap_or(("", ""));
    let mut pieces = plain_piece(before.to_string());
    for (k, name) in all.iter().take(NAMES_SHOWN).enumerate() {
        if k > 0 {
            pieces.push((SharedString::from(", "), None));
        }
        pieces.push(piece(name));
    }
    pieces.extend(plain_piece(after.to_string()));
    pieces
}

pub fn pieces_text(pieces: &[LinkPiece]) -> SharedString {
    pieces.iter().map(|(text, _)| text.as_ref()).collect::<String>().into()
}

impl From<&navia_core::queue_order::SourceLink> for LinkTarget {
    fn from(link: &navia_core::queue_order::SourceLink) -> Self {
        use navia_core::queue_order::SourceLink as L;
        match link {
            L::Album(id) => Self::Album(id.clone().into()),
            L::Playlist(id) => Self::Playlist(id.clone().into()),
            L::Artist(id) => Self::Artist(id.clone().into()),
            L::ArtistTop(id) => Self::ArtistTop(id.clone().into()),
            L::Genre(name) => Self::Genre(name.clone().into()),
            L::Mix(id) => Self::Mix(id.clone().into()),
            L::Liked => Self::Liked,
            L::Songs => Self::Songs,
            L::PublicPlaylist(id) => Self::PublicPlaylist(id.clone().into()),
        }
    }
}

impl Shell {
    /// sized to its text so only the text reacts; cut short, its full text is its tip. `key` must be unique in the frame.
    pub fn link(&mut self, key: (&'static str, usize), text: SharedString, target: Option<LinkTarget>, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // room above and below, taken back with margins, so a short name is easy to hit without moving.
        let pad = t.s(3.0);
        let base = div().id(key).min_w(px(0.0)).truncate().text_color(color).py(pad).my(-pad).child(text.clone()).full_text_tip(&t, text);
        let Some(target) = target else { return base.into_any_element() };
        base
            .link_cursor()
            .hover(|s| s.underline())
            // The row underneath must not take this press as the start of a drag.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                let m = event.modifiers;
                if !(m.shift || m.control || m.platform) {
                    this.link_pressed = Some(std::time::Instant::now());
                }
            }))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let m = event.modifiers();
                // Ctrl or Shift on a link extends the selection, as anywhere else in the row.
                if m.secondary(cx) || m.shift {
                    return;
                }
                cx.stop_propagation();
                this.link_pressed = None;
                this.follow_link(target.clone(), cx);
            }))
            .into_any_element()
    }

    /// from the mini player, the full window comes back on that page.
    pub fn follow_link(&mut self, target: LinkTarget, cx: &mut Context<Self>) {
        match target {
            LinkTarget::Artist(id) => self.navigate(Route::Artist(id), cx),
            LinkTarget::ExternalArtist(id, name) => self.open_credited_artist(id, name, cx),
            LinkTarget::ArtistTop(id) => self.navigate(Route::ArtistTop(id), cx),
            LinkTarget::Album(id) => self.navigate(Route::Album(id), cx),
            LinkTarget::Genre(name) => self.open_genre(name, cx),
            LinkTarget::Playlist(id) => self.navigate(Route::Playlist(id), cx),
            LinkTarget::Mix(id) => self.navigate(Route::Mix(id), cx),
            LinkTarget::PublicPlaylist(id) => self.navigate(Route::SpotifyPlaylist(id), cx),
            LinkTarget::Liked => self.navigate(Route::Liked, cx),
            LinkTarget::Songs => self.open_all_songs(cx),
        }
        self.mini_follow_link(cx);
    }

    /// comma-separated, with links to known artists or provider IDs.
    pub fn artist_links(&mut self, key: (&'static str, usize), song: &Song, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let pieces = self.song_artist_pieces(song);
        self.link_list(key, pieces, color, 1, cx)
    }

    /// an album's artists: one is a link over the whole credit, several each their own.
    pub fn album_artist_links(&mut self, key: (&'static str, usize), album: &Album, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let pieces = self.album_artist_pieces(album);
        self.link_list(key, pieces, color, 1, cx)
    }

    pub fn album_artist_pieces(&self, album: &Album) -> Vec<LinkPiece> {
        if album.credits.is_empty() {
            return match album.artist_id.as_ref().filter(|id| self.artist_ids.contains_key(*id)) {
                Some(id) if !album.artist.is_empty() => vec![(album.artist.clone(), Some(LinkTarget::Artist(id.clone())))],
                _ => self.credit_pieces(&album.artist),
            };
        }
        let pieces = pieces_in(&album.artist, &album.credits, |id| self.artist_ids.contains_key(id));
        if pieces.iter().any(|(_, target)| target.is_some()) { pieces } else { self.credit_pieces(&album.artist) }
    }

    pub fn song_artist_pieces(&self, song: &Song) -> Vec<LinkPiece> {
        let names: Vec<SharedString> = if song.artists.len() > 1 { song.artists.clone() } else { vec![song.artist.clone()] };
        let mut pieces = Vec::new();
        for (k, name) in names.into_iter().enumerate() {
            if k > 0 {
                pieces.push((SharedString::from(", "), None));
            }
            let target = self.artist_credit_target(song.artist_ids.get(k), &name);
            pieces.push((name, target));
        }
        pieces
    }

    pub fn artist_credit_target(&self, id: Option<&SharedString>, name: &SharedString) -> Option<LinkTarget> {
        if let Some(id) = id.filter(|id| navia_core::external::provider(id).is_some()) {
            return self.prefs.external_media.then(|| LinkTarget::ExternalArtist(id.clone(), name.clone()));
        }
        self.artist_of(id, name).map(|a| LinkTarget::Artist(a.id.clone()))
    }

    fn open_credited_artist(&mut self, id: SharedString, name: SharedString, cx: &mut Context<Self>) {
        if self.prefs.external_media && !name.trim().is_empty() && navia_core::external::provider(&id).is_some()
            && let Some(core) = &self.core
        {
            core.lib.remember_external_artist_credit(&id, &name);
        }
        self.navigate(Route::Artist(id), cx);
    }

    /// an upcoming album's artist, the library's own it was found for.
    pub fn upcoming_artist_pieces(&self, album: &crate::model::Upcoming) -> Vec<LinkPiece> {
        match self.artist_of(Some(&album.artist_id), &album.artist) {
            Some(artist) => vec![(album.artist.clone(), Some(LinkTarget::Artist(artist.id.clone())))],
            None => self.credit_pieces(&album.artist),
        }
    }

    /// a credit known by its text alone: the library's artist of that name, else each name in it.
    pub fn credit_pieces(&self, credit: &SharedString) -> Vec<LinkPiece> {
        if let Some(a) = self.artist_named(credit) {
            return vec![(credit.clone(), Some(LinkTarget::Artist(a.id.clone())))];
        }
        split_credit(credit)
            .into_iter()
            .map(|(piece, is_name)| {
                let target = is_name.then(|| self.artist_named(&SharedString::from(piece.clone())).map(|a| LinkTarget::Artist(a.id.clone()))).flatten();
                (SharedString::from(piece), target)
            })
            .collect()
    }

    /// groups joined by " • " on one line, like "Song • A, B", with only the linked pieces reacting.
    pub fn joined_links(&mut self, key: (&'static str, usize), groups: Vec<Vec<LinkPiece>>, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let mut pieces = Vec::new();
        for group in groups.into_iter().filter(|g| !g.is_empty()) {
            if !pieces.is_empty() {
                pieces.push((SharedString::from(" • "), None));
            }
            pieces.extend(group);
        }
        self.link_list(key, pieces, color, 1, cx)
    }

    /// running text over up to `lines` lines, cut with an ellipsis, with only the linked pieces reacting.
    pub fn wrapped_links(&mut self, key: (&'static str, usize), pieces: Vec<LinkPiece>, color: Hsla, lines: usize, cx: &mut Context<Self>) -> AnyElement {
        self.link_list(key, pieces, color, lines, cx)
    }

    fn link_list(&mut self, key: (&'static str, usize), pieces: Vec<LinkPiece>, color: Hsla, lines: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = list_key(key);
        let mut text = String::new();
        let mut links: Vec<(std::ops::Range<usize>, LinkTarget)> = Vec::new();
        for (piece, target) in pieces {
            let start = text.len();
            text.push_str(&piece);
            if let Some(target) = target {
                links.push((start..text.len(), target));
            }
        }
        let text = SharedString::from(text);
        let hovered = self.hovered_link.as_ref().filter(|(at, _)| *at == id).map(|(_, range)| range.clone());
        let underline = gpui::HighlightStyle { underline: Some(gpui::UnderlineStyle { thickness: px(crate::theme::size::LINK_UNDERLINE), ..Default::default() }), ..Default::default() };
        let styled = gpui::StyledText::new(text.clone()).with_highlights(hovered.clone().map(|range| (range, underline)));
        let layout = styled.layout().clone();
        let links = std::rc::Rc::new(links);
        let link_at = move |position: gpui::Point<gpui::Pixels>| -> Option<(std::ops::Range<usize>, LinkTarget)> {
            let index = layout.index_for_position(position).ok()?;
            links.iter().find(|(range, _)| range.contains(&index)).cloned()
        };
        let link_at = std::rc::Rc::new(link_at);
        let pad = t.s(3.0);
        div()
            .id(id.clone())
            .min_w(px(0.0))
            .map(|d| if lines > 1 { d.line_clamp(lines).text_ellipsis() } else { d.truncate() })
            .text_color(color)
            .py(pad)
            .my(-pad)
            .child(styled)
            .full_text_tip(&t, text)
            .when(hovered.is_some(), |d| d.link_cursor())
            .on_mouse_move({
                let (id, link_at) = (id.clone(), link_at.clone());
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    let over = link_at(event.position).map(|(range, _)| (id.clone(), range));
                    let mine = this.hovered_link.as_ref().is_some_and(|(at, _)| *at == id);
                    if (over.is_some() || mine) && this.hovered_link != over {
                        this.hovered_link = over;
                        cx.notify();
                    }
                })
            })
            .on_hover({
                let id = id.clone();
                cx.listener(move |this, inside: &bool, _, cx| {
                    if !*inside && this.hovered_link.as_ref().is_some_and(|(at, _)| *at == id) {
                        this.hovered_link = None;
                        cx.notify();
                    }
                })
            })
            .on_mouse_down(MouseButton::Left, {
                let link_at = link_at.clone();
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                    let m = event.modifiers;
                    if !(m.shift || m.control || m.platform) && link_at(event.position).is_some() {
                        this.link_pressed = Some(std::time::Instant::now());
                    }
                })
            })
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let m = event.modifiers();
                if m.secondary(cx) || m.shift {
                    return;
                }
                let Some((_, target)) = event.mouse_position().and_then(|at| link_at(at)) else { return };
                cx.stop_propagation();
                this.link_pressed = None;
                this.follow_link(target, cx);
            }))
            .into_any_element()
    }

    pub fn album_link(&mut self, key: (&'static str, usize), song: &Song, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let target = (!song.album_id.is_empty()).then(|| LinkTarget::Album(song.album_id.clone()));
        self.link(key, song.album.clone(), target, color, cx)
    }

    pub fn genre_link(&mut self, key: (&'static str, usize), song: &Song, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let target = (!song.genre.trim().is_empty()).then(|| LinkTarget::Genre(song.genre.clone()));
        self.link(key, song.genre.clone(), target, color, cx)
    }
}

fn list_key(key: (&'static str, usize)) -> gpui::ElementId {
    gpui::ElementId::Name(format!("{}-list-{}", key.0, key.1).into())
}

/// a credit's names (true) and the separators between them (false), in order, by the core's rule.
pub fn split_credit(credit: &str) -> Vec<(String, bool)> {
    navia_core::lanyard::matching::credit_pieces(credit).into_iter().map(|(piece, name)| (piece.to_string(), name)).collect()
}

/// `text` with each credited artist found in it, in order and whatever its upper and lower case, linked by id when `known`.
fn pieces_in(text: &SharedString, credits: &[(SharedString, SharedString)], known: impl Fn(&SharedString) -> bool) -> Vec<LinkPiece> {
    // ascii lowercasing keeps every byte offset.
    let lower = text.to_ascii_lowercase();
    let (mut pieces, mut at) = (Vec::new(), 0);
    for (name, id) in credits.iter().filter(|(name, id)| !name.is_empty() && known(id)) {
        let Some(start) = lower[at..].find(&name.to_ascii_lowercase()).map(|i| at + i) else { continue };
        if at < start {
            pieces.push((SharedString::from(text[at..start].to_string()), None));
        }
        at = start + name.len();
        pieces.push((SharedString::from(text[start..at].to_string()), Some(LinkTarget::Artist(id.clone()))));
    }
    if at < text.len() {
        pieces.push((SharedString::from(text[at..].to_string()), None));
    }
    pieces
}

impl Shell {
    /// the artists a credit's pieces link to, each once, in order.
    pub fn linked_artists(&self, pieces: &[LinkPiece]) -> Vec<(SharedString, SharedString)> {
        let mut seen = std::collections::HashSet::new();
        pieces
            .iter()
            .filter_map(|(name, target)| match target {
                Some(LinkTarget::Artist(id)) if seen.insert(id.clone()) => Some((self.artist_of(Some(id), name).map_or_else(|| name.clone(), |a| a.name.clone()), id.clone())),
                Some(LinkTarget::ExternalArtist(id, name)) if seen.insert(id.clone()) => Some((name.clone(), id.clone())),
                _ => None,
            })
            .collect()
    }

    /// "Go to Artist": straight there for one artist, a submenu for several.
    pub fn go_to_artist_row(&self, credited: Vec<(SharedString, SharedString)>, fallback: Option<SharedString>) -> Option<MenuRow> {
        if credited.len() > 1 {
            let items = credited.into_iter().map(|(name, id)| MenuRow::plain(name.clone(), move |this, cx| this.open_credited_artist(id.clone(), name.clone(), cx))).collect();
            return Some(MenuRow::submenu(tr("Go to Artist"), "microphone-stage-regular", Submenu { lead: Vec::new(), items, find: None, empty: None }));
        }
        let (name, id) = credited.into_iter().next().or_else(|| fallback.map(|id| (SharedString::default(), id)))?;
        Some(MenuRow::item(tr("Go to Artist"), "microphone-stage-regular", move |this, cx| this.open_credited_artist(id.clone(), name.clone(), cx)))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn credits_split_into_names() {
        let parts = super::split_credit("A$AP Rocky, Imogen Heap & Clams Casino");
        let names: Vec<&str> = parts.iter().filter(|p| p.1).map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["A$AP Rocky", "Imogen Heap", "Clams Casino"]);
        assert_eq!(super::split_credit("Sade"), vec![("Sade".to_string(), true)]);
        let names: Vec<String> = super::split_credit("Dr. Dre Feat. Snoop Dogg • Kurupt").into_iter().filter(|p| p.1).map(|p| p.0).collect();
        assert_eq!(names, ["Dr. Dre", "Snoop Dogg", "Kurupt"]);
    }

    #[test]
    fn a_credit_links_by_id_however_its_names_are_written() {
        let credit = |name: &str, id: &str| (gpui::SharedString::from(name.to_string()), gpui::SharedString::from(id.to_string()));
        let pieces = super::pieces_in(&"TOTO & Tyler, The Creator • Nobody".into(), &[credit("Toto", "1"), credit("Tyler, The Creator", "2"), credit("Nobody", "3")], |id| id.as_ref() != "3");
        let linked: Vec<(&str, bool)> = pieces.iter().map(|(text, target)| (text.as_ref(), target.is_some())).collect();
        assert_eq!(linked, [("TOTO", true), (" & ", false), ("Tyler, The Creator", true), (" • Nobody", false)]);
    }

    #[test]
    fn names_sit_inside_the_translated_sentence() {
        let link = |n: &&str| (gpui::SharedString::from(n.to_string()), Some(super::LinkTarget::Artist(n.to_string().into())));
        let pieces = super::names_pieces(&["A", "B", "C", "D"], "Mit {names}", "Mit {names} und mehr", link);
        assert_eq!(super::pieces_text(&pieces).as_ref(), "Mit A, B, C und mehr");
        let linked: Vec<&str> = pieces.iter().filter(|p| p.1.is_some()).map(|p| p.0.as_ref()).collect();
        assert_eq!(linked, ["A", "B", "C"]);
        assert_eq!(super::pieces_text(&super::names_pieces(&["A"], "{names}", "{names} and more", link)).as_ref(), "A");
        assert!(super::names_pieces(&[] as &[&str], "Mit {names}", "Mit {names} und mehr", link).is_empty());
    }
}
