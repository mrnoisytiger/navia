//! The right dock: baked background and artwork, Featured Artists, and transport controls.

use crate::ui::Tipped;
use crate::ui::FullTextTip;
use crate::i18n::{tr, trf};
use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, FontWeight, MouseButton, SharedString, div, point, px, relative};

use crate::color::{Srgb, player_fg, player_fg_dim, player_vivid};
use crate::persist::{DockView, PlayerMode};
use crate::shell::{Drag, Layout, Shell};
use crate::song_links::LinkTarget;
use crate::theme::size::*;
use crate::theme::motion;
use crate::ui::{clock, icon};
use crate::view_topbar::track_bounds;
use crate::view_window_buttons::Side;

/// The seek bar's forms. `Stacked` (dock, expanded) has the times under it, `Inline` (bar) beside it, and `Thin` (mini
/// player) is a hairline with a time chip over the playhead on hover.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScrubVariant {
    Stacked,
    Inline,
    Thin,
}

/// the side player's cover-first handoff for the song shown: when Artwork showed it, and whether the video has
/// taken over.
pub struct DockHandoff {
    pub song: gpui::SharedString,
    pub shown: std::time::Instant,
    /// the shell frame that last drew the side player on it, so a song shown again later starts over.
    pub seen: u64,
    /// the video began to dissolve in, so Lyrics and Queue keep it and a return to Artwork shows it at once.
    pub began: bool,
    pub done: bool,
    pub timer: Option<gpui::Task<()>>,
}

/// "Live" where a station's times would be.
pub fn live_tag(t: &crate::theme::Theme, color: gpui::Hsla) -> gpui::Div {
    div().flex_none().whitespace_nowrap().font_weight(LABEL_WEIGHT).text_size(t.text(TEXT_SM)).text_color(color).child(tr("Live"))
}

const SWITCHER_MARGIN: f32 = 8.0;
const DOCK_HEAD_PAD: f32 = 12.0;
const DOCK_HEAD_GAP: f32 = 4.0;
const DOCK_HEAD_GLYPH: f32 = 22.0;
const SWITCHER_GLIDE: &str = "switcher-glide";

impl Shell {
    /// a station's line where a song's progress would be, in `line` at `LIVE_LINE`. the bar's sits in the progress
    /// line's slot and its "Live" tag rides the title row (`live_tag`).
    fn render_live_scrub(&mut self, variant: ScrubVariant, line: gpui::Hsla, color: gpui::Hsla, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let line_ink = line.opacity(LIVE_LINE);
        match variant {
            ScrubVariant::Stacked => {
                let sleep = self.sleep_badge("sleep-badge-live", color, cx);
                div()
                    .w_full()
                    .child(div().h(t.s(SCRUB_LINE)).my(t.s((SCRUB_SLOT - SCRUB_LINE) / 2.0)).rounded(t.s(SCRUB_LINE / 2.0)).bg(line_ink))
                    .child(div().flex().flex_row().justify_between().items_center().mt(t.s(4.0)).text_size(t.text(TEXT_SM)).text_color(color).child(live_tag(&t, color)).child(div().flex().flex_row().items_center().gap(t.s(10.0)).children(self.private_badge()).children(sleep)).child(div().child(clock(self.player.position as u32))))
                    .into_any_element()
            }
            ScrubVariant::Inline => div().w_full().h(t.s(SCRUB_SLOT)).flex().items_center().child(div().w_full().h(t.s(BAR_SCRUB_REST)).rounded(t.s(BAR_SCRUB_REST / 2.0)).bg(line_ink)).into_any_element(),
            ScrubVariant::Thin => div().w_full().h(t.s(SCRUB_SLOT)).flex().items_center().child(div().w_full().h(t.s(SCRUB_THIN)).rounded(t.s(SCRUB_THIN / 2.0)).bg(line_ink)).into_any_element(),
        }
    }

    /// The quiet mark while Private mode is on.
    pub fn private_badge(&self) -> Option<AnyElement> {
        if !self.private_mode {
            return None;
        }
        let t = self.theme;
        Some(crate::ui::player_badge(&t, "eye-slash-regular", t.t_on_art().into()).opacity(PLAYER_BADGE_REST).child(tr("Private")).into_any_element())
    }

    /// `color` fills the played part (`--player-fg`); `text` is the times (`--player-fg-dim`, opaque).
    pub fn render_scrubber(&mut self, variant: ScrubVariant, rest: gpui::Rgba, color: gpui::Hsla, text: gpui::Hsla, feel: crate::ui::Feel, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if self.player.station.is_some() {
            // the bar's line takes its dimmer ink, as its tag does.
            let line = if variant == ScrubVariant::Inline { text } else { color };
            return self.render_live_scrub(variant, line, text, cx);
        }
        let (pos, dur) = match self.current_song() {
            Some(s) => (self.player.position, s.duration_s.max(1) as f32),
            None => (0.0, 1.0),
        };
        let frac = (pos / dur).clamp(0.0, 1.0);
        let waiting = self.player.waiting_for_server && self.player.status == navia_core::audio::player::PlayerStatus::Buffering;
        let waiting_label = move || div().flex_none().font_weight(EMPHASIS_WEIGHT).text_size(t.text(TEXT_SM)).child(tr("Waiting for server"));
        let thin = variant == ScrubVariant::Thin;
        // The thumb, and the thin bar's time chip, fade in on hover and stay while dragging.
        let dragging = matches!(self.dragging, Some(Drag::Seek));
        let hover = crate::ui::ink(if thin { "seek-thin" } else { "seek" }).amount.max(if dragging { 1.0 } else { 0.0 });
        let (rest_h, hover_h, shown) = match variant {
            ScrubVariant::Thin => (SCRUB_THIN, SCRUB_THIN_HOVER, hover),
            ScrubVariant::Inline => (BAR_SCRUB_REST, BAR_SCRUB_HOVER, self.bar_raise.shown.max(if dragging { 1.0 } else { 0.0 })),
            ScrubVariant::Stacked => (SCRUB_LINE, SCRUB_LINE_HOVER, hover),
        };
        let h = rest_h + (hover_h - rest_h) * shown;
        let (bar_h, radius) = (t.s(h), t.s(h / 2.0));
        let track = div()
            .id(if thin { "seek-thin" } else { "seek" })
            .group("seek")
            .relative()
            .h(t.s(SCRUB_SLOT))
            .flex()
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                this.dragging = Some(Drag::Seek);
                this.seek_to(event.position.x, cx);
            }))
            .when(thin, |d| d.occlude().child(crate::ui::hover_track("seek-thin")))
            .when(!thin, |d| d.child(crate::ui::hover_track("seek")))
            .child(track_bounds(self.seek_bounds.clone()))
            .child(
                div()
                    .relative()
                    .h(bar_h)
                    .w_full()
                    .rounded(radius)
                    .bg(rest)
                    .child(div().absolute().left(px(0.0)).top(px(0.0)).bottom(px(0.0)).w(relative(frac)).rounded(radius).bg(color)),
            )
            .when(thin && hover > 0.0, |d| {
                // The times in a floating chip above the playhead, kept clear of the bar's ends.
                let width = f32::from(self.seek_bounds.borrow().size.width);
                let edge = f32::from(t.s(SCRUB_CHIP_EDGE)).min(width / 2.0);
                let at = (frac * width).clamp(edge, (width - edge).max(edge));
                let chip_w = t.s(SCRUB_CHIP_EDGE * 2.0);
                d.child(
                        div()
                            .absolute()
                            .bottom(t.s(SCRUB_SLOT) - (t.s(SCRUB_SLOT) - bar_h) / 2.0 + px(2.0))
                            .left(px(at) - chip_w / 2.0)
                            .w(chip_w)
                            .flex()
                            .justify_center()
                            .opacity(hover)
                            .child(
                                crate::ui::float_chip(&t)
                                    .child(format!("{} / {}", clock(pos as u32), self.time_end(pos, dur))),
                            ),
                    )
            });
        match variant {
            ScrubVariant::Thin => track.into_any_element(),
            ScrubVariant::Stacked => {
                self.position_drawn.set(self.position_shown());
                // Between the times: the Private mode mark and the quality badge.
                let middle: AnyElement = if waiting {
                    waiting_label().into_any_element()
                } else {
                    let sleep = self.sleep_badge("sleep-badge-dock", text, cx);
                    div().flex().flex_row().items_center().gap(t.s(10.0)).children(self.private_badge()).children(sleep).children(self.quality_badge(false, false, text, cx)).into_any_element()
                };
                div()
                    .w_full()
                    .child(track)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .mt(t.s(4.0))
                            .text_size(t.text(TEXT_SM))
                            .text_color(text)
                            .child(div().child(clock(pos as u32)))
                            .child(middle)
                            .child(self.time_toggle("time-end", pos, dur, feel, cx)),
                    )
                    .into_any_element()
            }
            // the bar's times appear over the title while hovered (`bar_times`).
            ScrubVariant::Inline => div().flex().w_full().child(track).into_any_element(),
        }
    }

    /// the length, or what's left (`-1:23`) once the user chose that.
    pub fn time_end(&self, pos: f32, dur: f32) -> SharedString {
        if self.prefs.time_remaining { format!("\u{2212}{}", clock((dur as u32).saturating_sub(pos as u32))).into() } else { clock(dur as u32) }
    }

    /// `reveal` is 0 to 1. the caller places the row.
    pub fn bar_times(&mut self, reveal: f32, text: gpui::Hsla, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let t = self.theme;
        if reveal <= 0.0 || self.player.station.is_some() {
            return None;
        }
        let (pos, dur) = match self.current_song() {
            Some(s) => (self.player.position, s.duration_s.max(1) as f32),
            None => (0.0, 1.0),
        };
        let waiting = self.player.waiting_for_server && self.player.status == navia_core::audio::player::PlayerStatus::Buffering;
        let middle: Option<AnyElement> = if waiting {
            Some(div().font_weight(EMPHASIS_WEIGHT).child(tr("Waiting for server")).into_any_element())
        } else {
            let sleep = self.sleep_badge("sleep-badge-times", text, cx);
            let quality = self.quality_badge(true, false, text, cx);
            (sleep.is_some() || quality.is_some()).then(|| div().flex().flex_row().items_center().gap(t.s(10.0)).children(sleep).children(quality).into_any_element())
        };
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .text_size(t.text(TEXT_SM))
                .text_color(text)
                .opacity(reveal)
                .child(div().child(clock(pos as u32)))
                .children(middle)
                .child(self.time_toggle("bar-time-end", pos, dur, crate::ui::Feel::BAR, cx)),
        )
    }

    /// a click switches length and time left, remembered.
    fn time_toggle(&mut self, id: &'static str, pos: f32, dur: f32, feel: crate::ui::Feel, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let label = self.time_end(pos, dur);
        let ink = crate::ui::ink(id);
        let hint = if self.prefs.time_remaining { tr("Show song length") } else { tr("Show remaining time") };
        crate::ui::pressable_in(div().id(id).relative().child(crate::ui::active_pill(&t, ink, feel)), id, feel).stop(&t).tip(&t, hint).on_click(cx.listener(|this, _, _, cx| {
            this.prefs.time_remaining = !this.prefs.time_remaining;
            this.prefs.save();
            cx.notify();
        })).child(label)
    }

    /// links, or plain text for a station. `sizes` are in tokens, `line` a line-height factor.
    #[allow(clippy::too_many_arguments)]
    pub fn player_names(&mut self, song: &crate::model::Song, keys: (&'static str, &'static str), host: crate::marquee::Host, sizes: (f32, f32), title_weight: FontWeight, line: f32, colors: (gpui::Hsla, gpui::Hsla), look: crate::marquee::Look, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        let (title_color, artist_color) = colors;
        use crate::marquee::Spec;
        let t = self.theme;
        let station = self.player.station.is_some();
        let linked = !station && look.links;
        let title_target = (linked && !song.album_id.is_empty()).then(|| crate::song_links::LinkTarget::Album(song.album_id.clone()));
        let mut artists = if station { crate::song_links::plain_piece(song.artist.clone()) } else { self.song_artist_pieces(song) };
        if !linked {
            artists.iter_mut().for_each(|(_, target)| *target = None);
        }
        let spec = |pieces, size: f32, weight, color| Spec { pieces, color, size: t.text(size), weight, line_height: t.text(size) * line };
        let title = self.marquee(keys.0, host, spec(vec![(song.title.clone(), title_target)], sizes.0, title_weight, title_color), look, cx);
        let artists = self.marquee(keys.1, host, spec(artists, sizes.1, BODY_WEIGHT, artist_color), look, cx);
        if station || self.recommended_at(self.player.queue_pos).is_none() {
            return (title, artists);
        }
        let marked = div().flex().flex_row().items_center().min_w(px(0.0)).text_size(t.text(sizes.1)).child(crate::ui::recommended_mark(&t).opacity(look.opacity)).child(div().flex().min_w(px(0.0)).overflow_hidden().child(artists));
        (title, marked.into_any_element())
    }

    /// the player's song as a cross-fade key (`SONG_FADE`): the one it replaces is kept whole to draw while it fades out.
    pub fn song_swap(&self, id: &'static str, song: &crate::model::Song) -> (crate::ui::Swapping<SongById>, AnyElement) {
        crate::ui::swap(id, &SongById(song.clone()), motion::SONG_FADE)
    }

    /// a leaving song's title and artists, plain, for the moment it fades out over the new one's.
    pub fn leaving_names(&self, song: &crate::model::Song, sizes: (f32, f32), title_weight: FontWeight, line: f32, colors: (gpui::Hsla, gpui::Hsla), opacity: f32) -> AnyElement {
        let t = self.theme;
        let line_of = |text: SharedString, size: f32, weight, color| div().min_w(px(0.0)).truncate().text_size(t.text(size)).line_height(t.text(size) * line).font_weight(weight).text_color(color).child(text);
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .justify_center()
            .opacity(opacity)
            .child(line_of(song.title.clone(), sizes.0, title_weight, colors.0))
            .child(line_of(song.artist.clone(), sizes.1, BODY_WEIGHT, colors.1))
            .into_any_element()
    }

    pub fn volume_icon(&self) -> &'static str {
        let volume = self.volume_percent();
        // four steps, so the waves follow the level; the button cross-fades between them
        if self.prefs.muted || volume == 0.0 {
            "speaker-slash-fill"
        } else if volume < 100.0 / 3.0 {
            "speaker-none-fill"
        } else if volume < 200.0 / 3.0 {
            "speaker-low-fill"
        } else {
            "speaker-high-fill"
        }
    }

    /// `color` is the icons (`--player-fg-dim`), `fill` the slider's level (`--player-fg`).
    pub fn render_volume_row(&mut self, color: gpui::Hsla, fill: gpui::Hsla, feel: crate::ui::Feel, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let name = self.volume_icon();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(6.0))
            .mt(t.s(PLAYER_VOLUME_GAP))
            .mx(t.s(-8.0))
            .child(
                crate::ui::player_button_fading(&t, "mute", if self.prefs.muted { tr("Unmute") } else { tr("Mute") }, name, 19.0, color, fill, feel).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_mute(cx);
                })),
            )
            .child(self.render_volume_slider(fill, t.player_track(), cx))
            // Output sits at the end of the volume row.
            .child(
                // in the accent once it plays.
                {
                    let (glyph, accent) = self.output_glyph();
                    let (rest, hover) = if accent { (t.accent_hsla(), t.accent_hsla()) } else { (color, fill) };
                    crate::ui::menu_on_press(crate::ui::player_menu_button(&t, "output", tr("Output"), glyph, 19.0, rest, hover, feel).stop(&t), cx, |this, at, cx| this.open_output_menu(at - point(px(0.0), this.theme.s(70.0)), cx))
                },
            )
            .into_any_element()
    }

    /// The volume slider. Drag, click or scroll on it. `color` fills it over `rest`. Only one is on screen at a time.
    pub fn render_volume_slider(&mut self, color: gpui::Hsla, rest: gpui::Rgba, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let frac = if self.prefs.muted { 0.0 } else { self.volume_percent() / 100.0 };
        let hover = crate::ui::ink("volume").amount.max(if matches!(self.dragging, Some(Drag::Volume)) { 1.0 } else { 0.0 });
        let h = SCRUB_LINE + (SCRUB_LINE_HOVER - SCRUB_LINE) * hover;
        // on AirPlay it drives the receiver's volume, and says so.
        let receiver_tip = self.active_airplay().map(|o| SharedString::from(crate::i18n::trf("Volume on {device}", &[("device", o.name.as_str())])));
        div()
                    .id("volume")
                    .when_some(receiver_tip, |d, tip| d.tip(&t, tip))
                    .relative()
                    .flex_1()
                    .h(t.s(SCRUB_SLOT))
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        this.dragging = Some(Drag::Volume);
                        this.set_volume_at(event.position.x, cx);
                    }))
                    .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                        let dy = f32::from(event.delta.pixel_delta(gpui::WHEEL_LINE).y);
                        let steps = match event.wheel_notches {
                            Some(notches) => this.volume_wheel.turn(notches.y),
                            None if dy != 0.0 => dy.signum(),
                            None => 0.0,
                        };
                        if steps != 0.0 {
                            this.change_volume(steps * crate::shell::VOLUME_STEP, cx);
                        }
                    }))
                    .child(crate::ui::hover_track("volume"))
                    .child(track_bounds(self.volume_bounds.clone()))
                    .child(
                        div()
                            .relative()
                            .h(t.s(h))
                            .w_full()
                            .rounded(t.s(h / 2.0))
                            .bg(rest)
                            .child(div().absolute().left(px(0.0)).top(px(0.0)).bottom(px(0.0)).w(relative(frac)).rounded(t.s(h / 2.0)).bg(color)),
                    )
            .into_any_element()
    }
}

/// The player's plain icon buttons: shuffle and repeat, plus the queue headings' one-shot actions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModeButton {
    Shuffle,
    /// `Shuffle` in the queue's Next from heading, live during a station since it orders the waiting list.
    ShuffleList,
    Repeat,
    /// Shuffles Next in Queue once. Disabled with fewer than two songs.
    ShuffleQueue,
    /// Clear Queue (Next in Queue) and Clear <source> (Next from).
    ClearQueue,
    ClearList,
    RefreshAutoplay,
}

impl Shell {
    /// shared by the dock and the expanded player.
    pub fn render_transport(&mut self, icon_color: gpui::Hsla, feel: crate::ui::Feel, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let playing = self.player.playing;
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .mt(t.s(PLAYER_TRANSPORT_GAP))
            .mx(t.s(-8.0))
            .child(self.render_mode_button(ModeButton::Shuffle, "shuffle", 24.0, None, icon_color, feel, cx))
            .child(self.skip_button("prev", false, DOCK_SKIP, icon_color, feel, cx))
            .child(
                crate::ui::play_button(&t, "play", playing, 44.0, icon_color, feel).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_play(cx);
                })),
            )
            .child(self.skip_button("next", true, DOCK_SKIP, icon_color, feel, cx))
            .child(self.render_mode_button(ModeButton::Repeat, "repeat", 24.0, None, icon_color, feel, cx))
            .into_any_element()
    }

    /// the Previous or Next button. during a station it stays dimmed and says why when clicked.
    pub fn skip_button(&mut self, id: &'static str, forward: bool, size: f32, color: gpui::Hsla, feel: crate::ui::Feel, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let station = self.player.station.is_some();
        let (label, glyph) = if forward { (tr("Next"), "fast-forward-fill") } else { (tr("Previous"), "rewind-fill") };
        let button = crate::ui::transport_button(&t, id, if station { tr(crate::ui::STATION_NO_SKIP) } else { label }, glyph, size, color, !station, feel);
        if station {
            return crate::ui::locked(button).on_click(cx.listener(|this, _, _, cx| this.show_toast(tr(crate::ui::STATION_NO_SKIP), cx)));
        }
        button.stop(&t).on_click(cx.listener(move |this, _, _, cx| if forward { this.next(cx) } else { this.previous(cx) }))
    }

    /// `box_size`: the button's square when it differs from the glyph plus margin (the bottom bar).
    pub fn render_mode_button(&mut self, which: ModeButton, id: &'static str, glyph: f32, box_size: Option<f32>, color: gpui::Hsla, feel: crate::ui::Feel, cx: &mut Context<Self>) -> AnyElement {
        use navia_core::audio::player::Repeat;
        let t = self.theme;
        let station = self.player.station.is_some();
        let mode = self.shuffle_mode();
        let smart = matches!(which, ModeButton::Shuffle | ModeButton::ShuffleList) && mode == crate::queue_bridge::ShuffleMode::Smart;
        let (on, one, name) = match which {
            ModeButton::Shuffle | ModeButton::ShuffleList => (self.player.shuffle, false, "shuffle-bold"),
            ModeButton::Repeat => (self.player.repeat != Repeat::Off, self.player.repeat == Repeat::One, "repeat-bold"),
            ModeButton::ShuffleQueue => (false, false, "shuffle-bold"),
            ModeButton::ClearQueue | ModeButton::ClearList => (false, false, "broom-bold"),
            ModeButton::RefreshAutoplay => (false, false, "arrows-clockwise-bold"),
        };
        let lit = which == ModeButton::RefreshAutoplay && self.autoplay_stale;
        let modes = matches!(which, ModeButton::Shuffle | ModeButton::Repeat);
        let disabled = match which {
            ModeButton::ShuffleQueue => self.player.queued_run.min(self.up_next_len()) < 2,
            _ => false,
        };
        let label: SharedString = match which {
            _ if station && modes => tr(crate::ui::STATION_NO_MODES).into(),
            ModeButton::Shuffle | ModeButton::ShuffleList => mode.label().into(),
            ModeButton::Repeat => tr(match self.player.repeat {
                Repeat::Off => "Repeat",
                Repeat::All => "Repeat all",
                Repeat::One => "Repeat one",
            })
            .into(),
            ModeButton::ShuffleQueue => tr("Shuffle Queue").into(),
            ModeButton::ClearQueue => tr("Clear Queue").into(),
            ModeButton::RefreshAutoplay => tr("Refresh Autoplay").into(),
            ModeButton::ClearList => match self.player.source.as_ref() {
                Some(s) => trf("Clear {name}", &[("name", &crate::view_queue::source_title(s))]).into(),
                None => tr("Clear Up Next").into(),
            },
        };
        let box_size = box_size.unwrap_or(glyph + 12.0);
        let (shown, ticker) = crate::ui::toggle_ease(id, on || lit);
        let tint = crate::ui::mix_hsla(color, t.accent_soft_hsla(), shown);
        let ink = crate::ui::ink(id);
        let live = !(station && modes) && !disabled;
        div()
            .id(id)
            .child(ticker)
            .tip(&t, label)
            .relative()
            .flex_none()
            .size(t.s(box_size))
            .flex()
            .items_center()
            .justify_center()
            .when(station && modes, |d| d.opacity(MODE_DISABLED).on_click(cx.listener(|this, _, _, cx| this.show_toast(tr(crate::ui::STATION_NO_MODES), cx))))
            .when(disabled, |d| d.opacity(MODE_DISABLED))
            .when(live, |d| {
                d.child(crate::ui::press_track(id, feel))
                    .opacity(ink.opacity(MODE_REST + (1.0 - MODE_REST) * shown))
                    .paint_scale(ink.press_scale_in(feel))
                    .stop(&t)
                    .on_click(cx.listener(move |this, _, _, cx| match which {
                        ModeButton::Shuffle | ModeButton::ShuffleList => this.cycle_shuffle(cx),
                        ModeButton::Repeat => this.toggle_repeat(cx),
                        ModeButton::ShuffleQueue => this.shuffle_queued(cx),
                        ModeButton::ClearQueue => this.clear_queued(cx),
                        ModeButton::ClearList => this.clear_list(cx),
                        ModeButton::RefreshAutoplay => this.autoplay_refresh(cx),
                    }))
            })
            .when(live, |d| d.child(crate::ui::active_fill(&t, ink, feel, glyph)))
            .child(if matches!(which, ModeButton::Shuffle | ModeButton::ShuffleList) { crate::ui::shuffle_glyph(&t, name, glyph, tint, smart) } else { icon(&t, name, glyph, tint).into_any_element() })
            .when(shown > 0.0 && !lit, |d| d.child(div().absolute().bottom(px(0.0)).left(t.s((box_size - MODE_DOT) / 2.0)).size(t.s(MODE_DOT)).rounded_full().bg(tint.opacity(shown))))
            .when(one, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(t.s(1.0))
                        .right(px(0.0))
                        .min_w(t.s(13.0))
                        .h(t.s(13.0))
                        .px(t.s(2.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(t.s(7.0))
                        .bg(t.accent_soft_hsla())
                        .text_color(t.on_accent.hsla(1.0))
                        .text_size(t.text(MODE_BADGE_TEXT))
                        .font_weight(GLYPH_WEIGHT)
                        .line_height(relative(1.0))
                        .child("1"),
                )
            })
            .into_any_element()
    }

    pub fn render_lyric_layer_button(&mut self, round: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let layers = self.lyric_layers();
        if layers.is_empty() {
            return None;
        }
        use crate::model::LayerKind;
        let t = self.theme;
        let shown = self.shown_lyric_layer();
        let kind = shown.clone().or_else(|| self.next_lyric_layer()).map(|l| l.kind);
        let label = match (shown.is_some(), kind) {
            (true, Some(LayerKind::Pronunciation)) => tr("Hide Pronunciation"),
            (true, _) => tr("Hide Translation"),
            (false, Some(LayerKind::Pronunciation)) => tr("Show Pronunciation"),
            (false, _) => tr("Show Translation"),
        };
        let on = shown.is_some();
        let (lit, ticker) = crate::ui::toggle_ease("lyric-layer-on", on);
        let ink_state = crate::ui::ink("lyric-layer");
        let rest: gpui::Hsla = t.t_on_art().into();
        let glyph = icon(&t, "translate-regular", if round { 17.0 } else { 18.0 }, crate::ui::mix_hsla(rest, t.accent_soft_hsla(), lit));
        let (w, h) = if round { (SWITCHER_H, SWITCHER_H) } else { (ICON_W, ICON_BUTTON_H) };
        let open_menu = move |this: &mut Self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>| {
            let shown = this.shown_lyric_layer();
            let mut rows = vec![crate::view_menu::MenuRow::check(tr("Off"), shown.is_none(), |this, cx| {
                this.choose_lyric_layer(None);
                cx.notify();
            })];
            let layers = this.lyric_layers();
            let pronunciations = layers.iter().filter(|l| l.kind == LayerKind::Pronunciation).count();
            for layer in layers {
                let title: SharedString = match layer.kind {
                    LayerKind::Translation => layer.native_name().unwrap_or(tr("Translation")).into(),
                    LayerKind::Pronunciation => match layer.native_name().filter(|_| pronunciations > 1) {
                        Some(name) => format!("{} ({name})", tr("Pronunciation")).into(),
                        None => tr("Pronunciation").into(),
                    },
                };
                let checked = shown.as_ref() == Some(&layer);
                rows.push(crate::view_menu::MenuRow::check(title, checked, move |this, cx| {
                    this.choose_lyric_layer(Some(layer.clone()));
                    cx.notify();
                }));
            }
            this.open_menu(rows, at, false, cx);
        };
        let button = div()
            .id("lyric-layer")
            .tip(&t, label)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(t.s(w))
            .h(t.s(h))
            .rounded_full()
            .when(round, |d| d.map(|d| crate::ui::system_glass_on(d, &t, crate::ui::GlassGround::Player, crate::ui::ROUND_FULL, Vec::new())))
            .child(ticker)
            .child(crate::ui::hover_track("lyric-layer"))
            .child(div().absolute().inset_0().rounded_full().bg(t.glass_on()).opacity(lit))
            .when(!round, |d| d.opacity({ let rest = ink_state.opacity(ICON_REST); rest + (1.0 - rest) * lit }))
            .paint_scale(ink_state.press_scale())
            .child(glyph)
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.lyric_layer_press = (this.lyric_layer_press.0 + 1, true);
                let (press, at) = (this.lyric_layer_press.0, event.position);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs_f32(motion::MENU_HOLD)).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.lyric_layer_press == (press, true) {
                            this.lyric_layer_press.1 = false;
                            open_menu(this, at, cx);
                        }
                    });
                })
                .detach();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if std::mem::take(&mut this.lyric_layer_press.1) {
                    this.toggle_lyric_layer();
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.lyric_layer_press.1 = false;
                open_menu(this, event.position, cx);
            }));
        Some(div().occlude().child(button).into_any_element())
    }

    pub fn render_view_switcher(&mut self, item_w: f32, ink: gpui::Hsla, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let shown = self.shown_view();
        let has_lyrics = self.may_have_lyrics();
        let items = [
            (DockView::Lyrics, "Lyrics", "nv-lyrics", "nv-lyrics"),
            (DockView::Artwork, "Artwork", "music-note-regular", "music-note-fill"),
            (DockView::Queue, "Queue", "list-bullets-regular", "list-bullets-regular"),
        ];
        let mut pill = div()
            .relative()
            .flex()
            .flex_row()
            .p(t.s(SWITCHER_INSET))
            .rounded_full()
            .map(|d| crate::ui::system_glass_on(d, &t, crate::ui::GlassGround::Player, crate::ui::ROUND_FULL, Vec::new()));
        let lit = items.iter().position(|(view, ..)| *view == shown);
        let held = lit.is_some_and(|i| crate::ui::ink(("dock-view", i)).pressed);
        let cells = crate::ui::GlideCells { width: t.s(item_w), height: t.s(SWITCHER_CELL_H), pad: t.s(SWITCHER_INSET) };
        pill = pill.children(crate::ui::glide_capsule(SWITCHER_GLIDE, lit, cells, t.switcher_on(), held, true));
        for (i, (view, label, regular, filled)) in items.into_iter().enumerate() {
            let on = shown == view;
            let disabled = view == DockView::Lyrics && !has_lyrics;
            let (lit, ticker) = crate::ui::toggle_ease(("dock-view-on", i), on);
            let ink_state = crate::ui::ink(("dock-view", i));
            // they join the end of Next in Queue.
            let drop = (view == DockView::Queue).then(|| self.drop_mark("queue-tab", crate::song_drop::SongTarget::QueueEnd, R_MD, 0.0)).flatten();
            pill = pill.child(
                div()
                    .id(("dock-view", i))
                    .tip(&t, if disabled { tr("No lyrics for this song") } else { tr(label) })
                    .relative()
                    .children(drop)
                    .w(t.s(item_w))
                    .h(t.s(SWITCHER_CELL_H))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .child(ticker)
                    .opacity(if disabled { 0.3 } else { let rest = ink_state.opacity(SWITCHER_REST); rest + (1.0 - rest) * lit })
                    .when(!disabled, |d| d.child(crate::ui::hover_track(("dock-view", i))).paint_scale(ink_state.press_scale()))
                    .when(!disabled, |d| {
                        d.stop(&t).on_click(cx.listener(move |this, _, _, cx| this.set_view(view, cx)))
                    })
                    .child(icon(&t, if on { filled } else { regular }, 21.0, crate::ui::mix_hsla(ink, t.t_em(), lit))),
            );
        }
        pill.into_any_element()
    }

    pub fn render_dock(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(song) = self.current_song().cloned() else {
            return div().w(layout.dock_width).into_any_element();
        };
        let tint = self.tint();
        let vivid = player_vivid(tint);
        let fg: gpui::Hsla = player_fg(tint).hsla(1.0);
        let dim: gpui::Hsla = player_fg_dim(tint).hsla(1.0);
        let geometry = self.dock_geometry(layout);
        let radius = self.dock_radius();
        let bake = self.dock_bake.clone().filter(|(id, _)| *id == song.album_id);
        let scale = layout.scale;
        let mut art_logical = px(geometry.art_h as f32 / scale);
        let mut stack_logical = px((geometry.reflect_top + geometry.reflect_h).max(geometry.art_h) as f32 / scale);
        // during a drag the last bake keeps its proportions instead of stretching.
        if let Some((_, baked)) = bake.as_ref().filter(|_| self.dock_resizing()) {
            let k = geometry.width as f32 / baked.geometry.width.max(1) as f32;
            art_logical = px(baked.geometry.art_h as f32 * k / scale);
            stack_logical = px((baked.geometry.reflect_top + baked.geometry.reflect_h).max(baked.geometry.art_h) as f32 * k / scale);
        }

        // The baked gradient, or a fallback fill until the first bake arrives.
        let background: AnyElement = match bake.as_ref() {
            Some((_, b)) => crate::ui::image(b.background.clone()).absolute().left(px(0.0)).top(px(0.0)).w(px(geometry.width as f32 / scale)).h(px(geometry.height as f32 / scale)).into_any_element(),
            None => div()
                .absolute()
                .inset_0()
                .bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(vivid.hsla(1.0), 0.35),
                    gpui::linear_color_stop(vivid.mix(Srgb::hex(crate::theme::DOCK_SHADE), crate::theme::PLAYER_SHADE_MIX).hsla(1.0), 1.0),
                ))
                .into_any_element(),
        };

        let head_extra = bake.as_ref().filter(|_| self.shown_view() == DockView::Artwork).map_or(0.0, |(_, b)| {
            // fingers take the offset past its ends until the next layout.
            let scrolled = -f32::from(self.dock_art_scroll.offset().y);
            let top = scrolled.clamp(0.0, f32::from(self.dock_art_scroll.max_offset().y).max(0.0)) * scale;
            let peak = b.art_peaks.max_in(0.0, top, b.geometry.width as f32, top + f32::from(t.s(TOPBAR_H)) * scale);
            let under = (crate::theme::DOCK_HEAD_SHADE & 0xff) as f32 / 255.0 * (1.0 - HEAD_SHADE_HOLD);
            crate::color::head_shade_alpha(peak, t.t_on_art(), under)
        });
        let corner_buttons = self.has_window_buttons(Side::Right);
        let head = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .h(t.s(76.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(t.s(DOCK_HEAD_PAD))
            .map(|d| Shell::drag_area(d, cx))
            .child(crate::ui::head_shade(&t, Some(crate::theme::DOCK_HEAD_SHADE), head_extra));
        let expand = crate::ui::player_button(&t, "expand", tr("Expand player"), "nv-expand", DOCK_HEAD_GLYPH, t.t_on_art(), t.t_on_art(), crate::ui::Feel::PLAYER)
            .relative()
            .occlude()
            .stop(&t).on_click(cx.listener(|this, _, _, cx| {
                this.expanded = true;
                cx.notify();
            }));
        let mini = crate::ui::player_button(&t, "dock-mini", tr("Mini Player"), "nv-mini-player", DOCK_HEAD_GLYPH, t.t_on_art(), t.t_on_art(), crate::ui::Feel::PLAYER)
            .relative()
            .occlude()
            .stop(&t).on_click(cx.listener(|this, _, _, cx| this.open_mini_player(cx)));
        let to_bar = crate::ui::player_button(&t, "to-bar", tr("Move player to the bottom"), "nv-bar", DOCK_HEAD_GLYPH, t.t_on_art(), t.t_on_art(), crate::ui::Feel::PLAYER)
            .relative()
            .occlude()
            .stop(&t).on_click(cx.listener(|this, _, _, cx| this.set_mode(PlayerMode::Bar, cx)));
        let left = div().relative().flex().flex_row().items_center().gap(t.s(DOCK_HEAD_GAP)).child(expand).child(mini);
        let layer_button = if self.shown_view() == DockView::Lyrics { self.render_lyric_layer_button(false, cx) } else { None };
        let layer_shown = layer_button.is_some();
        let head = if corner_buttons {
            head.child(left.child(to_bar)).child(div().h_full().flex().flex_row().items_center().gap(t.s(DOCK_HEAD_GAP)).children(layer_button).child(self.render_window_buttons(Side::Right, true)))
        } else {
            head.child(left).child(div().flex().flex_row().items_center().children(layer_button).child(to_bar))
        };
        let glyph_inset = (ICON_W - DOCK_HEAD_GLYPH) / 2.0;
        let (left_group, right_group) = if corner_buttons {
            let windows = self.window_buttons_width(Side::Right);
            let right = if layer_shown { ICON_W + DOCK_HEAD_GAP + windows } else { windows };
            (DOCK_HEAD_PAD + ICON_W * 3.0 + DOCK_HEAD_GAP * 2.0 - glyph_inset, DOCK_HEAD_PAD + right)
        } else {
            let right = if layer_shown { ICON_W * 2.0 } else { ICON_W - glyph_inset };
            (DOCK_HEAD_PAD + ICON_W * 2.0 + DOCK_HEAD_GAP - glyph_inset, DOCK_HEAD_PAD + right)
        };
        // Centered in the dock when it fits. On a narrow dock with window buttons in the corner, it sits between the
        // two groups with narrower buttons.
        let dock_tokens = f32::from(layout.dock_width) / t.token_scale();
        let pill_w = |tab: f32| tab * 3.0 + SWITCHER_INSET * 2.0;
        let fits_centered = dock_tokens / 2.0 - left_group.max(right_group) - SWITCHER_MARGIN >= pill_w(SWITCHER_CELL_W) / 2.0;
        let room = dock_tokens - left_group - right_group - SWITCHER_MARGIN * 2.0;
        let item_w = if fits_centered { SWITCHER_CELL_W } else { ((room - SWITCHER_INSET * 2.0) / 3.0).clamp(SWITCHER_CELL_MIN_W, SWITCHER_CELL_W) };
        let switcher = self.render_view_switcher(item_w, t.t_on_art().into(), cx);
        let total = pill_w(item_w);
        let left_tokens = if fits_centered { (dock_tokens - total) / 2.0 } else { left_group + SWITCHER_MARGIN + (room - total).max(0.0) / 2.0 };
        let head = head.child(div().absolute().top(px(0.0)).bottom(px(0.0)).left(t.s(left_tokens)).flex().items_center().child(div().occlude().child(switcher)));

        if self.shown_view() != DockView::Artwork
            && let Some(h) = self.dock_handoff.as_mut().filter(|h| h.song == song.id && h.began)
        {
            h.seen = self.frame;
            h.done = true;
        }
        let art_stack = bake.as_ref().map(|(_, b)| b.art_stack.clone());
        let mut body_of = |this: &mut Self, view: DockView| -> AnyElement {
            match view {
                DockView::Artwork => {
                    let (video, reveal) = this.dock_motion(&song, layout, geometry.height as f32 / scale, cx);
                    let pane = this.render_dock_artwork(art_stack.clone(), art_logical, stack_logical, geometry.width as f32 / scale, 1.0 - reveal, &song, layout, cx);
                    match video {
                        Some(video) => div().absolute().inset_0().child(video).child(pane).into_any_element(),
                        None => pane,
                    }
                }
                // under the expanded player only one of them may lay out the lyrics and queue.
                DockView::Lyrics | DockView::Queue if this.expanded => div().into_any_element(),
                DockView::Lyrics => this.render_lyrics_panel(false, layout.dock_width, t.s(76.0), layout, cx),
                DockView::Queue => this.render_queue_panel(t.s(76.0), layout.scale, cx),
            }
        };
        let view = self.shown_view();
        let (swap, swap_ticker) = crate::ui::view_swap("dock-view", &view);
        let mut body = div().relative().flex_1().min_h(px(0.0)).child(swap_ticker);
        if let Some(old) = swap.leaving {
            body = body.child(crate::ui::swap_layer(body_of(self, old), swap.shown, false));
        }
        body = body.child(crate::ui::swap_layer(body_of(self, view), swap.shown, true));

        let foot = div()
            .relative()
            .flex_none()
            .pt(t.s(12.0))
            .px(t.s(32.0))
            .pb(t.s(28.0))
            .when_some(self.render_player_chip(false, dim, fg, cx), |d, offer| d.child(offer))
            .child(self.render_meta_row(&song, fg, dim, crate::ui::Feel::PLAYER, cx))
            .child(self.render_scrubber(crate::view_dock::ScrubVariant::Stacked, t.player_track(), fg, dim, crate::ui::Feel::PLAYER, cx))
            .child(self.render_transport(fg, crate::ui::Feel::PLAYER, cx))
            .child(self.render_volume_row(dim, fg, crate::ui::Feel::PLAYER, cx));

        let dock_size = gpui::size(layout.dock_width, px(geometry.height as f32 / scale));
        let wash = self.render_duet_wash(true, dock_size, gpui::Corners::all(radius));
        div()
            .id("dock")
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(layout.dock_width)
            .mr(t.panel_gap())
            .my(t.panel_gap())
            .rounded(radius)
            .overflow_hidden()
            .text_color(fg)
            .shadow(vec![crate::ui::shadow_dock(&t)])
            .children(self.drop_mark("dock", crate::song_drop::SongTarget::Surface, f32::from(radius) / t.token_scale(), 0.0))
            .child(background)
            .children(wash)
            .child(body)
            .child(foot)
            .child(head)
            .child(
                // The 1px light edge goes on top of the artwork because inset shadows draw under children.
                div().absolute().inset_0().rounded(radius).shadow(vec![crate::ui::inset_ring(gpui::rgba(crate::theme::GLASS_EDGE))]),
            )
            .into_any_element()
    }

    pub fn dock_radius(&self) -> gpui::Pixels {
        let window = self.edge.corners.top_right.max(self.edge.corners.bottom_right);
        // windows' 8 px window corner minus the gap would be nearly square
        if cfg!(target_os = "windows") && window > px(0.0) {
            return window;
        }
        if self.edge.drawn && window > px(0.0) { (window - self.theme.panel_gap()).max(px(0.0)) } else { self.theme.s(R_LG) }
    }

    pub fn render_dock_grab(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let width = t.s(DOCK_GRAB_W);
        let dock_left = layout.viewport.width - t.panel_gap() - layout.dock_width;
        div()
            .id("dock-grab")
            .absolute()
            .left(dock_left - width / 2.0)
            .top(t.panel_gap())
            .bottom(t.panel_gap())
            .w(width)
            .cursor(gpui::CursorStyle::ResizeColumn)
            .tip(&t, tr("Drag to resize. Double-click to reset."))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if event.click_count >= 2 {
                    this.dragging = None;
                    this.reset_dock_width(cx);
                } else {
                    this.begin_dock_drag(event.position.x - this.edge.left, this.edge.content_size(window.viewport_size()), window.scale_factor());
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// Edge fades on the Featured Artists row where there's more to scroll, and the shelf arrows on hover.
    fn featured_edges(&mut self, people: gpui::Stateful<gpui::Div>, handle: &gpui::ScrollHandle, color: Srgb, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let offset = -f32::from(handle.offset().x);
        let max = f32::from(handle.max_offset().x);
        let (more_left, more_right) = (offset > 2.0, offset < max - 2.0);
        // 10 tokens fully covered at the edge, then 30 to fade out.
        let fade = |left: bool| {
            let (solid, ramp) = (t.s(10.0), t.s(30.0));
            let gradient = |from: f32, to: f32| gpui::linear_gradient(90.0, gpui::linear_color_stop(color.hsla(from), 0.0), gpui::linear_color_stop(color.hsla(to), 1.0));
            let row = div().absolute().top(px(0.0)).bottom(px(0.0)).flex().flex_row();
            if left {
                row.left(px(0.0)).child(div().h_full().w(solid).bg(color.hsla(1.0))).child(div().h_full().w(ramp).bg(gradient(1.0, 0.0)))
            } else {
                row.right(px(0.0)).child(div().h_full().w(ramp).bg(gradient(0.0, 1.0))).child(div().h_full().w(solid).bg(color.hsla(1.0)))
            }
        };
        let arrow = |name: &'static str, dir: f32, cx: &mut Context<Self>| {
            let h = handle.clone();
            crate::ui_controls::scroll_arrow(&t, name, if dir < 0.0 { tr("Scroll left") } else { tr("Scroll right") }, dir)
                .absolute()
                .top(t.s(60.0 - SCROLL_ARROW_H / 2.0))
                .opacity(0.0)
                .group_hover("featured-row", |s| s.opacity(1.0))
                .hover(|s| s.opacity(1.0))
                .block_mouse_except_scroll()
                .on_click(cx.listener(move |_, _, window, _| {
                    let current = h.offset();
                    let max = h.max_offset().x;
                    let page = h.bounds().size.width * 0.8;
                    h.set_offset(point((current.x - page * dir).clamp(-max, px(0.0)), current.y));
                    window.refresh();
                }))
        };
        div()
            .relative()
            .group("featured-row")
            .child(people)
            .when(more_left, |d| d.child(fade(true)))
            .when(more_right, |d| d.child(fade(false)))
            .when(more_left, |d| d.child(arrow("featured-left", -1.0, cx).left(t.s(10.0))))
            .when(more_right, |d| d.child(arrow("featured-right", 1.0, cx).right(t.s(10.0))))
            .into_any_element()
    }

    /// the album's tall motion video behind the artwork view, and how far it has taken the cover's place: the cover
    /// shows first on every song change, then the video dissolves in over it, as on the Mac.
    fn dock_motion(&mut self, song: &crate::model::Song, layout: &Layout, dock_h: f32, cx: &mut Context<Self>) -> (Option<AnyElement>, f32) {
        let frame = self.frame;
        let fresh = self.dock_handoff.as_ref().is_none_or(|h| h.song != song.id || h.seen + 1 < frame);
        if fresh {
            self.dock_handoff = Some(DockHandoff { song: song.id.clone(), shown: std::time::Instant::now(), seen: frame, began: false, done: false, timer: None });
        }
        if let Some(h) = self.dock_handoff.as_mut() {
            h.seen = frame;
        }
        if self.expanded || !self.prefs.album_art || song.album_id.is_empty() {
            return (None, 0.0);
        }
        let key = format!("dock:{}", song.album_id);
        if !crate::motion_video::motion_allowed() {
            // the video stopped: it fades out over the cover, and comes back cover first.
            if let Some((element, done)) = self.motion_leaving(&key, true) {
                let reveal = 1.0 - motion::cubic_bezier(motion::EASE, done);
                self.dock_handoff_tick(false, cx);
                return (Some(self.dock_motion_layer(element, reveal)), reveal);
            }
            self.dock_handoff = None;
            return (None, 0.0);
        }
        let Some(video) = self.album_motion(&song.album_id, f32::from(layout.dock_width) * layout.scale, dock_h * layout.scale, true) else { return (None, 0.0) };
        // one player per album, so it carries on across the album's songs.
        let Some(element) = self.motion_video(&key, &video, crate::motion_video::MotionLook { fade_from: Some(MOTION_FADE_FROM), with_song: true, ..Default::default() }, cx) else { return (None, 0.0) };
        let reveal = match (self.dock_handoff.as_ref(), self.motion_first_painted(&key, cx)) {
            (Some(h), _) if h.done => 1.0,
            (Some(h), Some(first)) => {
                let start = (h.shown + motion::duration(motion::MOTION_HANDOFF_WAIT)).max(first);
                let now = std::time::Instant::now();
                if now < start { 0.0 } else { (now - start).as_secs_f32() / motion::MOTION_HANDOFF_FADE }
            }
            _ => 0.0,
        };
        let reveal = motion::cubic_bezier(motion::EASE, reveal.clamp(0.0, 1.0));
        if let Some(h) = self.dock_handoff.as_mut() {
            h.began |= reveal > 0.0;
        }
        self.dock_handoff_tick(reveal >= 1.0, cx);
        (Some(self.dock_motion_layer(element, reveal)), reveal)
    }

    /// the side player's video under its shade, at `reveal`.
    fn dock_motion_layer(&self, element: AnyElement, reveal: f32) -> AnyElement {
        let black = Srgb::hex(0);
        let shade_at_fade = MOTION_SHADE_TOP + (MOTION_SHADE - MOTION_SHADE_TOP) * MOTION_FADE_FROM;
        div()
            .absolute()
            .inset_0()
            .opacity(reveal)
            .child(element)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .child(div().w_full().flex_1().bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(black.hsla(MOTION_SHADE_TOP), 0.0), gpui::linear_color_stop(black.hsla(shade_at_fade), 1.0))))
                    .child(div().w_full().h(relative(1.0 - MOTION_FADE_FROM)).bg(gpui::linear_gradient(180.0, gpui::linear_color_stop(black.hsla(shade_at_fade), 0.0), gpui::linear_color_stop(black.hsla(0.0), 1.0)))),
            )
            .into_any_element()
    }

    /// redraws through the handoff until `settled`: once when the cover's wait ends, then every frame of a dissolve.
    fn dock_handoff_tick(&mut self, settled: bool, cx: &mut Context<Self>) {
        let Some(h) = self.dock_handoff.as_mut() else { return };
        if settled {
            h.done = true;
            h.timer = None;
            return;
        }
        if h.timer.is_some() {
            return;
        }
        h.timer = Some(cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(h) = this.dock_handoff.as_mut() {
                    h.timer = None;
                }
                // the dissolve is the side player's alone
                if this.window_shown {
                    this.slots.notify_player(cx);
                }
            });
        }));
    }

    fn render_dock_artwork(&mut self, art: Option<std::sync::Arc<gpui::RenderImage>>, art_h: gpui::Pixels, stack_h: gpui::Pixels, width: f32, cover_opacity: f32, song: &crate::model::Song, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let radius = self.dock_radius();
        // the artwork cross-fades as the next song's arrives; the old one stays in the last bake until then.
        let shown_album = art.as_ref().map(|_| song.album_id.clone());
        let (swap, swap_ticker) = crate::ui::swap("dock-art", &shown_album, motion::SONG_FADE);
        let old_art = swap.leaving.flatten().and_then(|old| self.dock_bake.as_ref().filter(|(id, _)| *id == old).map(|(_, b)| b.art_stack.clone()));
        let layer = |image: std::sync::Arc<gpui::RenderImage>, opacity: f32| crate::ui::image(image).absolute().left(px(0.0)).top(px(0.0)).w(px(width)).h(stack_h).rounded_t(radius).opacity(opacity);
        let stack = div()
            .relative()
            .h(art_h)
            .w_full()
            .child(swap_ticker)
            .when_some(old_art, |d, image| d.child(layer(image, 1.0 - swap.shown)))
            .when_some(art, |d, image| d.child(layer(image, swap.shown)));

        // A vertical scroll moves the row while it can, then the dock takes over.
        let row_handle = self.featured_scroll.clone();
        let wheel_handle = row_handle.clone();
        let mut people = div()
            .id("featured")
            .flex()
            .flex_row()
            .gap(t.s(20.0))
            .px(t.s(32.0))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&row_handle)
            .pb(t.s(4.0))
            .on_scroll(move |event: &gpui::ScrollEvent, window, cx| {
                let delta = event.delta.pixel_delta(gpui::WHEEL_LINE);
                if delta.y.abs() > delta.x.abs() && window.scroll_place(wheel_handle.place(), point(delta.y, px(0.0)), event, cx) {
                    cx.stop_propagation();
                }
            });
        let avatar_px = (f32::from(t.s(116.0)) * layout.scale).round() as u32;
        let avatar_image = self.thumb_faded(&song.album_id, avatar_px);
        for (i, artist) in song.artists.iter().enumerate() {
            // The artist's photo when the server has one, otherwise the album cover.
            let image = match song.artist_art.get(i).cloned() {
                Some(art) => self.thumb_faded(&art, avatar_px).or_else(|| avatar_image.clone()),
                None => avatar_image.clone(),
            };
            let photo: AnyElement = match image {
                Some((image, fade)) => crate::ui::fade_in(crate::ui::image(image).size(t.s(116.0)).rounded_full(), div().size(t.s(116.0)).rounded_full().bg(t.on_art_placeholder()), fade),
                None => div().size(t.s(116.0)).rounded_full().bg(t.on_art_placeholder()).into_any_element(),
            };
            let target = self.artist_credit_target(song.artist_ids.get(i), artist);
            let menu_id = match &target {
                Some(LinkTarget::Artist(id) | LinkTarget::ExternalArtist(id, _)) => Some(id.clone()),
                _ => None,
            };
            let group = gpui::SharedString::from(format!("featured-{i}"));
            let person = crate::ui::press_dim(div().id(("featured", i)))
                .group(group.clone())
                .flex()
                .flex_col()
                .items_center()
                .flex_none()
                .gap(t.s(8.0))
                .w(t.s(116.0))
                .text_color(t.t_on_art())
                .text_center()
                .line_height(relative(1.25))
                .child(photo)
                .child(div().id("name").w_full().line_clamp(2).when(target.is_some(), |d| d.group_hover(group, |s| s.underline())).child(artist.clone()).full_text_tip(&t, artist.clone()))
                .when_some(target, |d, target| d.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.follow_link(target.clone(), cx);
                })))
                .when_some(menu_id, |d, id| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_artist_menu(id.clone(), event.position, cx);
                })));
            people = people.child(person);
        }
        let station_playing = self.player.station.clone();
        // The dock color around the row, for its edge fades. GPUI has no masks.
        let vivid = player_vivid(self.tint());
        let end = vivid.mix(Srgb::hex(crate::theme::DOCK_SHADE), crate::theme::PLAYER_SHADE_MIX);
        let dock_h = f32::from(layout.viewport.height - t.panel_gap() * 2.0);
        let at = ((1.0 - f32::from(t.s(252.0)) / dock_h - 0.35) / 0.65).clamp(0.0, 1.0);
        let fade_color = end.mix(vivid, at);
        let people = self.featured_edges(people, &row_handle, fade_color, cx);
        let featured = div()
            .relative()
            .pb(t.s(44.0))
            .child(
                div()
                    .px(t.s(32.0))
                    .mb(t.s(14.0))
                    .text_size(t.text(TEXT_SECTION))
                    .font_weight(SECTION_WEIGHT)
                    .text_color(t.t_on_art())
                    .line_height(relative(1.2))
                    .child(tr("Featured Artists")),
            )
            .child(people);

        // GPUI has no masks, so the bottom fades to the dock color sampled where the scroller ends. Once scrolled, the
        // top fades to the dock's top color too.
        let scrolled = f32::from(self.dock_art_scroll.offset().y) < -0.5;
        div()
            .absolute()
            .inset_0()
            .child(div().id("dock-art-scroll").absolute().inset_0().overflow_y_scroll().track_scroll(&self.dock_art_scroll).child(stack.opacity(cover_opacity)).when(station_playing.is_none(), |d| d.child(div().mt(t.s(-8.0)).opacity(cover_opacity).child(featured))))
            .child(self.render_scrollbar("dock-art", crate::ui_scroll::ScrollSource::Handle(self.dock_art_scroll.clone()), t.s(76.0), t.s(8.0), cx))
            .child(
                div().absolute().left(px(0.0)).right(px(0.0)).bottom(px(0.0)).h(t.s(28.0)).bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(fade_color.hsla(0.0), 0.0),
                    gpui::linear_color_stop(fade_color.hsla(1.0), 1.0),
                )),
            )
            .when(scrolled, |d| {
                d.child(div().absolute().left(px(0.0)).right(px(0.0)).top(px(0.0)).h(t.s(28.0)).bg(gpui::linear_gradient(
                    180.0,
                    gpui::linear_color_stop(vivid.hsla(1.0), 0.0),
                    gpui::linear_color_stop(vivid.hsla(0.0), 1.0),
                )))
            })
            .into_any_element()
    }

    /// The title, the artists in `dim`, then the heart and More in `fg`.
    pub fn render_meta_row(&mut self, song: &crate::model::Song, fg: gpui::Hsla, dim: gpui::Hsla, feel: crate::ui::Feel, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let song_ix = self.player.song_ix.unwrap_or(0) as u32;
        let starred = self.is_starred(song_ix);
        let station = self.player.station.is_some();
        // too long, they scroll.
        let host = self.marquees.current.unwrap_or(crate::marquee::Host::Player);
        let keys = if host == crate::marquee::Host::Expanded { ("expanded-title", "expanded-artist") } else { ("dock-title", "dock-artist") };
        // the side player's title cross-fades on a song change; full screen it just changes.
        let (swap, swap_ticker) = if host == crate::marquee::Host::Expanded {
            (crate::ui::Swapping { shown: 1.0, leaving: None }, div().into_any_element())
        } else {
            self.song_swap("dock-song", song)
        };
        let (title, artists) = self.player_names(song, keys, host, (TEXT_LG, TEXT_MD), PLAYER_TITLE_WEIGHT, 1.4, (t.t_on_art().into(), dim), swap.shown.into(), cx);
        let leaving = swap.leaving.map(|old| self.leaving_names(&old.0, (TEXT_LG, TEXT_MD), PLAYER_TITLE_WEIGHT, 1.4, (t.t_on_art().into(), dim), 1.0 - swap.shown));
        div()
            .flex()
            .flex_row()
            .items_center()
            .mb(t.s(PLAYER_META_GAP))
            .child(
                div()
                    .id("meta-title")
                    .relative()
                    .child(swap_ticker)
                    .children(leaving)
                    .flex_1()
                    .min_w(px(0.0))
                    .line_height(relative(1.4))
                    // Right-click on the song opens the same menu as More.
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| this.open_player_menu(event.position, false, cx)))
                    .child(crate::ui::titled(&t, div().flex().min_w(px(0.0)).overflow_hidden().text_size(t.text(TEXT_LG)).font_weight(PLAYER_TITLE_WEIGHT).text_color(t.t_on_art()).child(title), song.explicit, TEXT_LG).opacity(swap.shown))
                    .child(div().flex().min_w(px(0.0)).overflow_hidden().child(artists))
                    .children(self.output_badge(false, false, dim)),
            )
            .when(self.favorites_on, |d| d.child(
                crate::ui::player_button(&t, "meta-star", if station { tr(crate::ui::STATION_NO_STAR) } else { tr("Favorite") }, if starred { "heart-fill" } else { "heart-regular" }, 20.0, fg, fg, feel)
                    .when(!station, |d| {
                        d.stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                            if !starred {
                                crate::ui::pop("meta-star");
                            }
                            this.toggle_song_star(song_ix, cx);
                        }))
                    })
                    .when(station, |d| crate::ui::locked(d).on_click(cx.listener(|this, _, _, cx| this.show_toast(tr(crate::ui::STATION_NO_STAR), cx)))),
            ))
            .child(
                crate::ui::menu_on_press(crate::ui::player_menu_button(&t, "meta-more", tr("More"), "dots-three-bold", 20.0, fg, fg, feel).stop(&t), cx, |this, at, cx| this.open_player_menu(at + point(px(0.0), this.theme.s(14.0)), true, cx)),
            )
            .into_any_element()
    }
}

/// a song compared by id, so a cross-fade runs only when the song itself changes.
#[derive(Clone)]
pub struct SongById(pub crate::model::Song);

impl PartialEq for SongById {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}
