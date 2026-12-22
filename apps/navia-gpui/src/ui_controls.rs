//! Settings-style controls: switches, sliders, segmented pills, the glass select with its
//! filter, and text fields. Shared by Settings, the Equalizer and the smart playlist editor.

use crate::ui::Tipped;
use crate::i18n::tr;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, BoxShadow, Bounds, Context, Hsla, MouseButton, Pixels, Point, ScrollStrategy, SharedString, UniformListScrollHandle, Window, anchored, deferred, div, point, px, relative, uniform_list};

use crate::shell::{Drag, Route, Shell};
use crate::color::Srgb;
use crate::theme::Theme;
use crate::theme::size::*;
use crate::ui::{glass_edge, icon};
use crate::view_menu::{MenuRow, RowLook};

pub const FILTER_FROM: usize = 9;

#[derive(Clone, PartialEq, Debug)]
pub enum TextTarget {
    AccentHex,
    /// The Discord public server address in Settings.
    DiscordAddress,
    /// A new friend's Discord id and name, and the Lanyard address, in Settings.
    FriendId,
    ListenBrainzToken,
    FriendName,
    LanyardAddress,
    EqPresetName,
    SmartName,
    NewPlaylistName,
    NewPlaylistDescription,
    /// The Edit Details dialog's name and description.
    PlaylistName,
    PlaylistDescription,
    ImportLink,
    ImportName,
    ImportDescription,
    ImportFind,
    /// The share dialog's description and custom date.
    ShareDescription,
    ShareDate,
    SmartLimit,
    SmartValue { row: u64, side: u8 },
    SelectFilter,
    ConnectAddress,
    ConnectUser,
    ConnectPassword,
    Page,
    /// the search of the album or artist open beside a split view's list, whose own search is `Page`.
    Beside,
    /// The filter of an open submenu, such as Add to Playlist.
    MenuFind,
    /// The AirPlay PIN dialog's digits.
    AirPlayPin,
    /// The open Songs filter's find field, and a range filter's From and To.
    FilterFind,
    FilterFrom,
    FilterTo,
    ArtistPick,
}

pub struct PointerDrag {
    pub on_move: Rc<dyn Fn(&mut Shell, Point<Pixels>, &mut Context<Shell>)>,
    pub on_end: Option<Rc<dyn Fn(&mut Shell, &mut Context<Shell>)>>,
}

#[derive(Clone, PartialEq)]
pub struct SelectOption {
    pub value: SharedString,
    pub label: SharedString,
    pub group: Option<SharedString>,
    /// Not selectable. Says why when picked.
    pub unavailable: Option<&'static str>,
}

impl SelectOption {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { value: value.into(), label: label.into(), group: None, unavailable: None }
    }

    pub fn unavailable(value: impl Into<SharedString>, label: impl Into<SharedString>, reason: &'static str) -> Self {
        Self { value: value.into(), label: label.into(), group: None, unavailable: Some(reason) }
    }

    pub fn grouped(value: impl Into<SharedString>, label: impl Into<SharedString>, group: impl Into<SharedString>) -> Self {
        Self { value: value.into(), label: label.into(), group: Some(group.into()), unavailable: None }
    }
}

pub type SelectChange = Rc<dyn Fn(&mut Shell, SharedString, &mut Context<Shell>)>;
pub type SliderChange = Rc<dyn Fn(&mut Shell, f32, &mut Context<Shell>)>;

pub struct SelectState {
    key: String,
    value: SharedString,
    options: Rc<Vec<SelectOption>>,
    on_change: SelectChange,
    anchor: Bounds<Pixels>,
    query: String,
    active: usize,
    scroll: UniformListScrollHandle,
}

#[derive(Clone)]
enum SelectRow {
    Heading(SharedString),
    Option { index: usize, position: usize },
}

#[derive(Default)]
pub struct ControlState {
    pub bounds: HashMap<String, Rc<RefCell<Bounds<Pixels>>>>,
    pub text: Option<TextTarget>,
    pub select: Option<SelectState>,
    pub pointer: Option<PointerDrag>,
    pub held_slider: Option<(String, f32)>,
    pub hex_text: String,
    pub edit: Rc<RefCell<crate::text_field::FieldEdit>>,
}

/// turns a wheel into whole steps, for a control whose value moves one step a notch. some wheels send a notch in parts.
#[derive(Default)]
pub struct WheelSteps {
    /// in 120ths of a notch, the unit wheels count in.
    parts: i32,
}

impl WheelSteps {
    const NOTCH: i32 = 120;

    pub fn turn(&mut self, notches: f32) -> f32 {
        let parts = (notches * Self::NOTCH as f32).round() as i32;
        if parts.signum() != self.parts.signum() {
            self.parts = 0;
        }
        self.parts += parts;
        let steps = self.parts / Self::NOTCH;
        self.parts %= Self::NOTCH;
        steps as f32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SliderLook {
    /// A fill grows from the origin in the accent color.
    Accent,
    Plain,
    /// The accent hue, on a fixed rainbow track.
    Hue,
}

pub struct SliderSpec {
    pub key: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub origin: f32,
    pub look: SliderLook,
    /// Width in tokens, or `None` to fill the available width.
    pub width: Option<f32>,
    pub enabled: bool,
    pub on_change: SliderChange,
    /// Runs when the drag ends, to save the value.
    pub on_end: Option<Rc<dyn Fn(&mut Shell, &mut Context<Shell>)>>,
    pub on_release: bool,
}

impl SliderSpec {
    pub fn new(key: impl Into<String>, value: f32, min: f32, max: f32, on_change: impl Fn(&mut Shell, f32, &mut Context<Shell>) + 'static) -> Self {
        Self { key: key.into(), value, min, max, step: 1.0, origin: min, look: SliderLook::Accent, width: Some(200.0), enabled: true, on_change: Rc::new(on_change), on_end: None, on_release: false }
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    pub fn origin(mut self, origin: f32) -> Self {
        self.origin = origin;
        self
    }

    pub fn look(mut self, look: SliderLook) -> Self {
        self.look = look;
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width;
        self
    }

    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }

    pub fn on_end(mut self, f: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> Self {
        self.on_end = Some(Rc::new(f));
        self
    }

    pub fn on_release(mut self) -> Self {
        self.on_release = true;
        self
    }
}

pub fn switch(t: &Theme, id: impl Into<SharedString>, on: bool, enabled: bool, cx: &mut Context<Shell>, handler: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> gpui::Stateful<gpui::Div> {
    let flip = cx.listener(move |this, _: &(), _, cx| handler(this, cx));
    switch_shell(t, id, on, enabled, move |window, cx| flip(&(), window, cx))
}

/// [`switch`] for a caller that needs the window when it flips.
pub fn switch_shell(t: &Theme, id: impl Into<SharedString>, on: bool, enabled: bool, flip: impl Fn(&mut Window, &mut gpui::App) + 'static) -> gpui::Stateful<gpui::Div> {
    let id = gpui::ElementId::Name(id.into());
    let el = switch_look(t, id.clone(), on, enabled, 1.0).id(id.clone());
    if !enabled {
        return el;
    }
    let flip: Rc<dyn Fn(&mut Window, &mut gpui::App)> = Rc::new(flip);
    let keys = flip.clone();
    // the pointer and touch go through `switch_hold`, so a click here only counts from the keyboard
    el.child(switch_hold(id, on, flip)).on_click(move |event, window, cx| if event.is_keyboard() { keys(window, cx) }).stop(t)
}

/// a switch held by the pointer or a finger: the side its knob shows, the half of the track the pointer was last
/// over, and whether the hold has moved the knob.
#[derive(Clone, Copy)]
struct SwitchHold {
    side: bool,
    over: bool,
    moved: bool,
}

thread_local! {
    static SWITCH_HOLDS: RefCell<HashMap<gpui::ElementId, SwitchHold>> = Default::default();
}

fn held_switch(key: &gpui::ElementId) -> Option<SwitchHold> {
    SWITCH_HOLDS.with(|holds| holds.borrow().get(key).copied())
}

fn switch_part(key: &gpui::ElementId, part: &'static str) -> gpui::ElementId {
    gpui::ElementId::NamedChild(std::sync::Arc::new(key.clone()), part.into())
}

/// the system switch's tracking: held, the knob goes to the half of the track the pointer crosses into, wherever it
/// is above or below. let go, a knob that moved stays where it is, otherwise it's a click inside the switch or nothing.
fn switch_hold(key: gpui::ElementId, on: bool, flip: Rc<dyn Fn(&mut Window, &mut gpui::App)>) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            use gpui::{DispatchPhase, TouchDragEvent, TouchPhase};
            let view = window.current_view();
            let side = move |x: Pixels| x > bounds.center().x;
            let grab = {
                let key = key.clone();
                move |at: Point<Pixels>, cx: &mut gpui::App| {
                    SWITCH_HOLDS.with(|holds| holds.borrow_mut().insert(key.clone(), SwitchHold { side: on, over: side(at.x), moved: false }));
                    cx.notify(view);
                }
            };
            let follow = {
                let key = key.clone();
                move |x: Pixels, cx: &mut gpui::App| {
                    let changed = SWITCH_HOLDS.with(|holds| match holds.borrow_mut().get_mut(&key) {
                        Some(hold) if hold.over != side(x) => {
                            let over = side(x);
                            let moves = over != hold.side;
                            *hold = SwitchHold { side: over, over, moved: hold.moved || moves };
                            moves
                        }
                        _ => false,
                    });
                    if changed {
                        cx.notify(view);
                    }
                }
            };
            let release = {
                let key = key.clone();
                let flip = flip.clone();
                move |at: Option<Point<Pixels>>, window: &mut Window, cx: &mut gpui::App| {
                    let Some(hold) = SWITCH_HOLDS.with(|holds| holds.borrow_mut().remove(&key)) else { return };
                    let clicked = !hold.moved && at.is_some_and(|at| bounds.contains(&at));
                    let to = if hold.moved { hold.side } else { on != clicked };
                    // a knob that still has to travel shrinks back on its way, one that's there shrinks in place
                    let curve = if clicked {
                        crate::animation::Curve::spring(crate::theme::motion::SWITCH_SPRING, crate::theme::motion::SWITCH_BOUNCE)
                    } else {
                        crate::animation::Curve::ease(crate::theme::motion::SWITCH_LENS_IN, crate::theme::motion::EASE_IN_OUT)
                    };
                    crate::animation::animate(switch_part(&key, "press"), 0.0, curve);
                    if to != on {
                        flip(window, cx);
                    }
                    cx.notify(view);
                }
            };
            {
                let (hitbox, grab) = (hitbox.clone(), grab.clone());
                window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                        grab(event.position, cx);
                    }
                });
            }
            {
                let (follow, release) = (follow.clone(), release.clone());
                window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    // a release the window never saw, such as one outside it
                    if event.pressed_button != Some(MouseButton::Left) {
                        release(None, window, cx);
                    } else {
                        follow(event.position.x, cx);
                    }
                });
            }
            {
                let release = release.clone();
                window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        release(Some(event.position), window, cx);
                    }
                });
            }
            // a finger on the switch drags the knob rather than scrolling the page
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                match event.phase {
                    TouchPhase::Started if hitbox.is_hovered_at(event.start_position, window) => {
                        window.prevent_default();
                        grab(event.start_position, cx);
                    }
                    TouchPhase::Started => {}
                    TouchPhase::Moved => follow(event.position.x, cx),
                    TouchPhase::Ended => release(Some(event.position), window, cx),
                    TouchPhase::Cancelled => {
                        SWITCH_HOLDS.with(|holds| holds.borrow_mut().remove(&key));
                        cx.notify(view);
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// the system switch, at `scale`: 1, or `SWITCH_COMPACT` inside a menu row. `key` keeps its motion and hold.
pub fn switch_look(t: &Theme, key: impl Into<gpui::ElementId>, on: bool, enabled: bool, scale: f32) -> gpui::Div {
    use crate::animation::{Curve, animate, speed};
    use crate::theme::motion::{EASE_IN_OUT, SWITCH_BOUNCE, SWITCH_LENS_IN, SWITCH_SPRING, SWITCH_STRETCH, SWITCH_STRETCH_BOUNCE};
    let key = key.into();
    let s = |v: f32| t.s(v * scale);
    let hold = held_switch(&key).filter(|_| enabled);
    let side = hold.map_or(on, |hold| hold.side);
    let motion = animate(key.clone(), if side { 1.0 } else { 0.0 }, Curve::spring(SWITCH_SPRING, SWITCH_BOUNCE));
    let (press_key, stretch_key) = (switch_part(&key, "press"), switch_part(&key, "stretch"));
    let press = animate(press_key.clone(), if hold.is_some() { 1.0 } else { 0.0 }, Curve::ease(SWITCH_LENS_IN, EASE_IN_OUT));
    let pull = if hold.is_some() { SWITCH_STRETCH * speed(key.clone()).abs() } else { 0.0 };
    let stretch = animate(stretch_key.clone(), pull, Curve::spring(SWITCH_SPRING, SWITCH_STRETCH_BOUNCE));
    let p = press.value;
    let travel = SWITCH_W - SWITCH_KNOB_W - 2.0 * SWITCH_INSET;
    let center_x = SWITCH_INSET + motion.value * travel + SWITCH_KNOB_W / 2.0;
    let knob_w = (SWITCH_KNOB_W + (SWITCH_LENS_W - SWITCH_KNOB_W) * p) * (1.0 + stretch.value);
    let knob_h = (SWITCH_KNOB_H + (SWITCH_LENS_H - SWITCH_KNOB_H) * p) / (1.0 + stretch.value);
    let knob = div()
        .absolute()
        .left(s(center_x - knob_w / 2.0))
        .top(s((SWITCH_H - knob_h) / 2.0))
        .w(s(knob_w))
        .h(s(knob_h))
        .when(p < 1.0, |d| d.child(div().absolute().inset_0().rounded_full().bg(t.knob()).shadow(crate::ui::shadow_switch_knob(t)).opacity(1.0 - p)))
        .when(p > 0.0, |d| d.child(div().absolute().inset_0().opacity(p).child(crate::ui::glass_edge_layer(lens_edge(t), crate::ui::ROUND_FULL))));
    let fills = div()
        .absolute()
        .inset_0()
        .rounded_full()
        .bg(gpui::rgba(crate::theme::SWITCH_TRACK))
        .child(div().absolute().inset_0().rounded_full().bg(t.accent_hsla()).opacity(motion.value.clamp(0.0, 1.0)))
        .when(p > 0.0, |d| d.child(div().absolute().inset_0().rounded_full().bg(gpui::rgba(crate::theme::SWITCH_TRACK_PRESS)).opacity(p)))
        .when(!enabled, |d| d.opacity(SWITCH_DISABLED));
    let moving = motion.moving || press.moving || stretch.moving;
    div()
        .relative()
        .flex_none()
        .w(s(SWITCH_W))
        .h(s(SWITCH_H))
        .when(moving, |d| d.child(crate::animation::ticker([key.clone(), press_key, stretch_key])))
        .child(fills)
        .child(knob)
}

fn lens_edge(t: &Theme) -> gpui::GlassEdge {
    gpui::GlassEdge { shade: gpui::rgba(crate::theme::SWITCH_LENS_SHADE).into(), shade_width: t.s(crate::theme::SWITCH_LENS_SHADE_W), shade_falloff: 0.0, ..crate::ui::system_glass_edge(t) }
}

pub fn line_edge(t: &Theme) -> BoxShadow {
    BoxShadow { color: t.line().into(), offset: point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(1.0), inset: true }
}

/// The accent ring on a focused field, or the warning ring on an invalid one.
pub fn ring(color: impl Into<Hsla>) -> BoxShadow {
    BoxShadow { color: color.into(), offset: point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(2.0), inset: false }
}

/// whether a shadow is a ring from [`ring`] or [`field_ring`].
pub fn is_ring(shadow: &BoxShadow) -> bool {
    !shadow.inset && shadow.blur_radius == px(0.0) && shadow.spread_radius > px(0.0) && shadow.offset == point(px(0.0), px(0.0))
}

pub fn with_ring(mut base: Vec<BoxShadow>, color: impl Into<Hsla>) -> Vec<BoxShadow> {
    base.insert(0, ring(color));
    base
}

/// How wide a select pill is. Its container's width, a token width, or just its text.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PillWidth {
    Full,
    Fixed(f32),
    Fit,
}

/// Adds the thin invalid ring around a field or value with a problem.
pub fn with_invalid_ring(mut base: Vec<BoxShadow>) -> Vec<BoxShadow> {
    base.insert(0, invalid_ring());
    base
}

fn invalid_ring() -> BoxShadow {
    BoxShadow { color: gpui::rgba(crate::theme::INVALID_RING).into(), offset: point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(crate::theme::INVALID_RING_W), inset: false }
}

/// a field's outer ring for [`crate::ui::system_glass_on`]: the invalid ring, which wins over focus, or the accent
/// ring while focused.
pub fn field_ring(t: &Theme, focused: bool, invalid: bool) -> Vec<BoxShadow> {
    if invalid {
        vec![invalid_ring()]
    } else if focused {
        vec![ring(t.accent_hsla())]
    } else {
        Vec::new()
    }
}

/// A glass pill of mutually exclusive choices.
pub fn segmented_glass<T: Copy + PartialEq + 'static>(t: &Theme, id: &'static str, value: T, options: &[(T, &'static str)], enabled: bool, cx: &mut Context<Shell>, handler: impl Fn(&mut Shell, T, &mut Context<Shell>) + Clone + 'static) -> gpui::Div {
    let options: Vec<_> = options.iter().map(|&(option, label)| (option, label, None)).collect();
    segmented(t, SegmentedLook::Glass, id, value, &options, enabled, cx, handler)
}

pub fn segmented_settings<T: Copy + PartialEq + 'static>(t: &Theme, id: &'static str, value: T, options: &[(T, &'static str, Option<&'static str>)], enabled: bool, cx: &mut Context<Shell>, handler: impl Fn(&mut Shell, T, &mut Context<Shell>) + Clone + 'static) -> gpui::Div {
    segmented(t, SegmentedLook::Settings, id, value, options, enabled, cx, handler)
}

/// `Glass`: page toolbars, the larger size.
#[derive(Clone, Copy, PartialEq)]
enum SegmentedLook {
    Settings,
    Glass,
}

/// the system segmented control: equal segments as wide as the widest label, a divider between two that aren't
/// selected, and the selected one filled with the accent at once.
#[allow(clippy::too_many_arguments)]
fn segmented<T: Copy + PartialEq + 'static>(t: &Theme, look: SegmentedLook, id: &'static str, value: T, options: &[(T, &'static str, Option<&'static str>)], enabled: bool, cx: &mut Context<Shell>, handler: impl Fn(&mut Shell, T, &mut Context<Shell>) + Clone + 'static) -> gpui::Div {
    let (h, radius, pad) = match look {
        SegmentedLook::Settings => (t.s(SEGMENTED_H), t.s(SEGMENTED_R), t.s(SEGMENTED_PAD_X)),
        SegmentedLook::Glass => (t.s(SEGMENTED_GLASS_H), t.s(SEGMENTED_GLASS_H) / 2.0, t.s(SEGMENTED_GLASS_PAD_X)),
    };
    let selected = options.iter().position(|(option, ..)| *option == value);
    let fill: gpui::Hsla = if enabled { t.accent_hsla() } else { t.segmented_off().into() };
    let mut group = div().grid().grid_cols(options.len() as u16).flex_none().h(h).rounded(radius).bg(t.segmented_track());
    for (i, (option, label, reason)) in options.iter().enumerate() {
        let on = selected == Some(i);
        let (option, handler, reason) = (*option, handler.clone(), *reason);
        let divider = (i > 0 && !on && selected != Some(i - 1)).then(|| {
            div().absolute().left(t.s(-SEGMENTED_DIVIDER_W / 2.0)).top(t.s(SEGMENTED_DIVIDER_INSET)).bottom(t.s(SEGMENTED_DIVIDER_INSET)).w(t.s(SEGMENTED_DIVIDER_W)).bg(t.segmented_divider())
        });
        let ink = if on { t.knob() } else if reason.is_some() { t.t3().into() } else { gpui::rgba(crate::theme::SEGMENTED_INK).into() };
        let live = enabled && reason.is_none();
        let segment = div().id((id, i)).relative().children(divider);
        group = group.child(
            if live { crate::ui::pressable(segment, (id, i)) } else { segment }
                .flex()
                .items_center()
                .justify_center()
                .h_full()
                .px(pad)
                .rounded(radius)
                .whitespace_nowrap()
                .text_size(t.text(TEXT_MD))
                .text_color(if enabled { ink } else { ink.opacity(DISABLED_OPACITY) })
                .when(on, |d| d.bg(fill))
                .when(enabled, |d| {
                    d.stop(&t).on_click(cx.listener(move |this, _, _, cx| match reason {
                        Some(r) => this.show_toast(r, cx),
                        None => handler(this, option, cx),
                    }))
                })
                .child(*label),
        );
    }
    group
}

pub fn scroll_arrow(t: &Theme, id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, dir: f32) -> gpui::Stateful<gpui::Div> {
    let button = div().id(id).tip(t, label).flex().items_center().justify_center().flex_none().w(t.s(SCROLL_ARROW_W)).h(t.s(SCROLL_ARROW_H)).rounded_full();
    let (fill, solid) = (gpui::rgba(crate::theme::SCROLL_ARROW_FILL), gpui::rgba(crate::theme::SCROLL_ARROW_SOLID));
    crate::ui::glass_layers(button, t, crate::ui::ROUND_FULL, GLASS_BLUR, GLASS_SATURATION, fill, solid, Vec::new())
        .child(crate::ui::hover_fill(crate::ui::HoverShape::Pill, t.hover(), t.press()))
        .child(icon(t, if dir < 0.0 { "nv-scroll-left" } else { "nv-scroll-right" }, SCROLL_ARROW_GLYPH, t.t1()))
}

pub fn round_button(t: &Theme, id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, name: &'static str) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    crate::ui::pressable(div().id(id.clone()).tip(t, label), id).flex().items_center().justify_center().flex_none().relative().size(t.s(CONTROL_H)).rounded_full().map(|d| crate::ui::system_glass(d, t, crate::ui::ROUND_FULL, None)).child(crate::ui::hover_fill(crate::ui::HoverShape::Pill, t.glass_hover(), t.glass_press())).child(icon(t, name, 18.0, t.t1()))
}

/// a glass text button, such as a dialog's secondary button, on the same glass as pills and popups.
pub fn glass_action(t: &Theme, id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    crate::ui::pressable(div().id(id.clone()), id).flex().flex_row().items_center().justify_center().flex_none().gap(t.s(crate::theme::size::BUTTON_GAP)).relative().h(t.s(crate::theme::size::BUTTON_GLASS_H)).px(t.s(crate::theme::size::BUTTON_GLASS_PAD)).rounded_full().map(|d| crate::ui::system_glass(d, t, crate::ui::ROUND_FULL, None)).font_weight(BUTTON_WEIGHT).text_color(t.t1()).child(crate::ui::hover_fill(crate::ui::HoverShape::Pill, t.glass_hover(), t.glass_press()))
}

/// Any action button at the small size: `BUTTON_SMALL_H` tall, `BUTTON_SMALL_PAD` padding, `TEXT_XS` text.
pub fn small_action(t: &Theme, button: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    button.h(t.s(crate::theme::size::BUTTON_SMALL_H)).px(t.s(crate::theme::size::BUTTON_SMALL_PAD)).text_size(t.text(crate::theme::size::TEXT_XS))
}

/// How wide [`small_action`] draws a filled action with a semibold `label`, plus a leading
/// `CHIP_GLYPH` icon when `glyph` is set.
pub fn small_filled_action_width(t: &Theme, window: &mut gpui::Window, label: &str, glyph: bool) -> Pixels {
    use crate::theme::size::{BUTTON_SMALL_PAD, CHIP_GLYPH, BUTTON_GAP, TEXT_XS};
    let icon = if glyph { t.s(CHIP_GLYPH + BUTTON_GAP) } else { px(0.0) };
    t.s(BUTTON_SMALL_PAD * 2.0) + icon + crate::ui::text_width(window, label, t.text(TEXT_XS), PRIMARY_BUTTON_WEIGHT)
}

/// any action button at the compact size, such as a Settings row's.
pub fn compact_action(t: &Theme, button: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    button.h(t.s(crate::theme::size::BUTTON_COMPACT_H)).px(t.s(crate::theme::size::BUTTON_COMPACT_PAD)).text_size(t.text(crate::theme::size::TEXT_SM))
}

/// The small glass text button, such as a toast's Undo.
pub fn small_glass_action(t: &Theme, id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    small_action(t, glass_action(t, id))
}

pub fn primary_action_colored(t: &Theme, id: impl Into<gpui::ElementId>, fill: Srgb, ink: Hsla) -> gpui::Stateful<gpui::Div> {
    filled_action(t, id, true, fill, ink)
}

fn filled_action(t: &Theme, id: impl Into<gpui::ElementId>, enabled: bool, fill: Srgb, ink: Hsla) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let button = div()
        .id(id.clone())
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .gap(t.s(crate::theme::size::BUTTON_GAP))
        .h(t.s(crate::theme::size::BUTTON_GLASS_H))
        .px(t.s(crate::theme::size::BUTTON_GLASS_PAD))
        .rounded_full()
        .font_weight(PRIMARY_BUTTON_WEIGHT)
        .bg(fill.hsla(if enabled { 1.0 } else { DISABLED_OPACITY }))
        .shadow(crate::ui::button_edge())
        .text_color(if enabled { ink } else { t.t2().into() });
    if enabled { crate::ui::pressable(button, id) } else { button }
}

pub fn service_action(t: &Theme, id: impl Into<gpui::ElementId>, enabled: bool, fill: Srgb, hover: Srgb, ink: Hsla) -> gpui::Stateful<gpui::Div> {
    filled_action(t, id, enabled, fill, ink).pl(t.s(crate::theme::size::SERVICE_BUTTON_PAD_START)).gap(t.s(crate::theme::size::SERVICE_MARK_GAP)).font_weight(SERVICE_BUTTON_WEIGHT).when(enabled, |d| d.hover(move |s| s.bg(hover.hsla(1.0))))
}

pub fn checkbox(t: &Theme, id: impl Into<gpui::ElementId>, on: bool, mixed: bool, enabled: bool) -> gpui::Stateful<gpui::Div> {
    use crate::theme::size::{CHECKBOX_GLYPH, CHECKBOX_R, CHECKBOX_SIZE};
    let lit = on || mixed;
    let ink = t.on_accent.hsla(1.0);
    let id = id.into();
    let box_ = div()
        .id(id.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(t.s(CHECKBOX_SIZE))
        .rounded(t.s(CHECKBOX_R))
        .when(lit, |d| d.bg(t.accent.hsla(1.0)).shadow(crate::ui::button_edge()))
        .when(!lit, |d| d.bg(t.glass_fill()).shadow(glass_edge()))
        .when(mixed && !on, |d| d.child(icon(t, "minus-regular", CHECKBOX_GLYPH, ink)))
        .when(on, |d| d.child(icon(t, "check-bold", CHECKBOX_GLYPH, ink)))
        .when(!enabled, |d| d.opacity(DISABLED_OPACITY));
    if enabled { crate::ui::pressable(box_, id) } else { box_ }
}

pub fn danger_action(t: &Theme, id: impl Into<gpui::ElementId>, enabled: bool) -> gpui::Stateful<gpui::Div> {
    filled_action(t, id, enabled, Srgb::hex(crate::theme::DANGER), t.on_danger())
}

/// A dialog's button, using the shared actions at the dialog's padding.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DialogButton {
    Ghost,
    Primary,
    Danger,
}

pub fn dialog_button(t: &Theme, id: impl Into<gpui::ElementId>, kind: DialogButton, enabled: bool) -> gpui::Stateful<gpui::Div> {
    match kind {
        DialogButton::Ghost => glass_action(t, id).when(!enabled, |d| d.opacity(DISABLED_OPACITY)),
        DialogButton::Primary => primary_action(t, id, enabled),
        DialogButton::Danger => danger_action(t, id, enabled),
    }
}

/// An empty state's action, a glass text button a little below the message.
pub fn empty_action(t: &Theme, id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    glass_action(t, id).mt(t.s(8.0)).text_color(t.t1())
}

pub fn primary_action(t: &Theme, id: impl Into<gpui::ElementId>, enabled: bool) -> gpui::Stateful<gpui::Div> {
    filled_action(t, id, enabled, t.accent, t.on_accent.hsla(1.0))
}

#[derive(Clone, Copy, PartialEq)]
pub enum SelectList {
    /// the glass list under the pill, as Settings' selects.
    Glass,
    /// the shared menu with the chosen row over the pill.
    PopUp,
}

/// a select that can't be used, dimmed and inert, showing `value`.
pub fn disabled_select_pill(t: &Theme, value: impl Into<SharedString>, min_w: f32) -> AnyElement {
    let pill = div().flex().flex_row().items_center().justify_between().gap(t.s(SELECT_PILL_GAP)).flex_none().min_w(t.s(min_w)).max_w_full().h(t.s(CONTROL_H)).pl(t.s(SELECT_PAD_LEAD)).pr(t.s(SELECT_PAD_TRAIL)).rounded_full();
    crate::ui::system_glass(pill, t, crate::ui::ROUND_FULL, None).opacity(DISABLED_OPACITY).child(div().truncate().child(value.into())).child(icon(t, "caret-up-down-bold", POPUP_GLYPH, t.t2())).into_any_element()
}

/// the glass pill a field sits in, without its contents, with `ring` from [`field_ring`].
pub fn pill_shell(t: &Theme, id: impl Into<gpui::ElementId>, ring: Vec<BoxShadow>) -> gpui::Stateful<gpui::Div> {
    div().id(id).relative().flex().flex_row().items_center().flex_none().min_w(px(0.0)).h(t.s(CONTROL_H)).rounded_full().map(|d| crate::ui::system_glass_on(d, t, crate::ui::GlassGround::Page, crate::ui::ROUND_FULL, ring))
}

impl Shell {
    pub fn bounds_store(&mut self, key: &str) -> Rc<RefCell<Bounds<Pixels>>> {
        self.controls.bounds.entry(key.to_string()).or_default().clone()
    }

    pub fn clear_control_bounds(&mut self) {
        self.controls.bounds.clear();
        self.controls.select = None;
        self.controls.text = None;
    }

    pub fn render_slider(&mut self, spec: SliderSpec, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let store = self.bounds_store(&spec.key);
        let span = (spec.max - spec.min).max(f32::EPSILON);
        let fraction = |v: f32| ((v - spec.min) / span).clamp(0.0, 1.0);
        let (now, origin) = (fraction(self.held_slider(&spec.key).unwrap_or(spec.value)), fraction(spec.origin));
        let (from, to) = (now.min(origin), now.max(origin));
        let (track_h, track_top) = if spec.look == SliderLook::Hue { (6.0, 5.0) } else { (4.0, 6.0) };
        let mut track = div().absolute().left(px(0.0)).right(px(0.0)).top(t.s(track_top)).h(t.s(track_h)).rounded(t.s(track_h / 2.0)).overflow_hidden().bg(t.panel_2());
        if spec.look == SliderLook::Accent {
            track = track.child(div().absolute().top(px(0.0)).bottom(px(0.0)).left(relative(from)).w(relative((to - from).max(0.0))).bg(t.accent_hsla()));
        } else if spec.look == SliderLook::Hue {
            track = track.flex().flex_row().children(hue_segments());
        }
        let thumb = div()
            .absolute()
            .top(t.s(1.0))
            .left(relative(now))
            .ml(t.s(-14.0 * now))
            .size(t.s(14.0))
            .rounded_full()
            .bg(if spec.look == SliderLook::Hue { t.knob() } else { t.t1().into() })
            .shadow(vec![crate::ui::shadow_knob(&t)]);
        let (min, max, step, on_change, on_end) = (spec.min, spec.max, spec.step, spec.on_change.clone(), spec.on_end.clone());
        let held = spec.on_release.then(|| spec.key.clone());
        let thumb_w = t.s(14.0);
        let press_store = store.clone();
        let mut el = div().id(gpui::ElementId::Name(SharedString::from(spec.key.clone()))).relative().h(t.s(16.0)).flex_none();
        el = match spec.width {
            Some(w) => el.w(t.s(w)),
            None => el.w_full(),
        };
        el
            .when(!spec.enabled, |d| d.opacity(DISABLED_OPACITY))
            .child(track_bounds(store))
            .child(track)
            .child(thumb)
            .when(spec.enabled, |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.controls.text = None;
                    let (on_change, press_store, held) = (on_change.clone(), press_store.clone(), held.clone());
                    let (held_key, change) = (held.clone(), on_change.clone());
                    let apply = Rc::new(move |this: &mut Shell, position: Point<Pixels>, cx: &mut Context<Shell>| {
                        let b = *press_store.borrow();
                        let room = f32::from(b.size.width - thumb_w).max(1.0);
                        let frac = (f32::from(position.x - b.origin.x - thumb_w / 2.0) / room).clamp(0.0, 1.0);
                        let raw = min + frac * (max - min);
                        let snapped = (((raw - min) / step).round() * step + min).clamp(min, max);
                        match &held_key {
                            Some(key) => {
                                this.controls.held_slider = Some((key.clone(), snapped));
                                cx.notify();
                            }
                            None => change(this, snapped, cx),
                        }
                    });
                    apply(this, event.position, cx);
                    let on_end: Option<Rc<dyn Fn(&mut Shell, &mut Context<Shell>)>> = match held {
                        Some(_) => {
                            let (on_change, on_end) = (on_change.clone(), on_end.clone());
                            Some(Rc::new(move |this: &mut Shell, cx: &mut Context<Shell>| {
                                if let Some((_, value)) = this.controls.held_slider.take() {
                                    on_change(this, value, cx);
                                }
                                if let Some(on_end) = &on_end {
                                    on_end(this, cx);
                                }
                            }))
                        }
                        None => on_end.clone(),
                    };
                    this.controls.pointer = Some(PointerDrag { on_move: apply, on_end });
                    this.dragging = Some(Drag::Pointer);
                    cx.notify();
                }))
            })
            .into_any_element()
    }

    pub fn held_slider(&self, key: &str) -> Option<f32> {
        self.controls.held_slider.as_ref().filter(|(k, _)| k == key).map(|(_, v)| *v)
    }

    pub fn pointer_drag_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(on_move) = self.controls.pointer.as_ref().map(|p| p.on_move.clone()) {
            on_move(self, position, cx);
        }
    }

    pub fn pointer_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(on_end) = self.controls.pointer.take().and_then(|p| p.on_end) {
            on_end(self, cx);
        }
    }

    /// opens the shared glass list.
    #[allow(clippy::too_many_arguments)]
    pub fn select_pill(&mut self, key: &str, value: impl Into<SharedString>, options: Rc<Vec<SelectOption>>, placeholder: &'static str, width: Option<f32>, on_change: impl Fn(&mut Shell, SharedString, &mut Context<Shell>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.select_pill_sized(key, value, options, placeholder, width.map_or(PillWidth::Full, PillWidth::Fixed), on_change, cx)
    }

    /// `select_pill` with any width mode, including one sized to its text.
    #[allow(clippy::too_many_arguments)]
    pub fn select_pill_sized(&mut self, key: &str, value: impl Into<SharedString>, options: Rc<Vec<SelectOption>>, placeholder: &'static str, width: PillWidth, on_change: impl Fn(&mut Shell, SharedString, &mut Context<Shell>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.select_pill_at(key, value, options, placeholder, width, CONTROL_H, SelectList::Glass, on_change, cx)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn segmented_glass_or_select<T: Copy + PartialEq + 'static>(&mut self, id: &'static str, value: T, options: &[(T, &'static str)], room: Pixels, handler: impl Fn(&mut Shell, T, &mut Context<Shell>) + Clone + 'static, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let widest = options.iter().map(|(_, label)| crate::ui::text_width_app(cx, label, t.text(TEXT_MD), BODY_WEIGHT)).fold(px(0.0), |a, b| a.max(b));
        if (widest + t.s(SEGMENTED_GLASS_PAD_X * 2.0)) * options.len() as f32 <= room {
            return segmented_glass(&t, id, value, options, true, cx, handler).into_any_element();
        }
        let values: Vec<T> = options.iter().map(|(option, _)| *option).collect();
        let choices: Vec<SelectOption> = options.iter().enumerate().map(|(i, (_, label))| SelectOption::new(i.to_string(), *label)).collect();
        let current = options.iter().position(|(option, _)| *option == value).unwrap_or(0).to_string();
        // a segmented control too narrow for its row becomes a pop-up button, as the platforms do.
        self.select_pill_at(id, current, Rc::new(choices), "", PillWidth::Fit, SEGMENTED_GLASS_H, SelectList::PopUp, move |this, picked, cx| {
            if let Some(&option) = picked.parse::<usize>().ok().and_then(|i| values.get(i)) {
                handler(this, option, cx);
            }
        }, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn select_pill_at(&mut self, key: &str, value: impl Into<SharedString>, options: Rc<Vec<SelectOption>>, placeholder: &'static str, width: PillWidth, height: f32, list: SelectList, on_change: impl Fn(&mut Shell, SharedString, &mut Context<Shell>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let value: SharedString = value.into();
        let store = self.bounds_store(key);
        let open = self.controls.select.as_ref().is_some_and(|s| s.key == key);
        let current = options.iter().find(|o| o.value == value);
        let (text, is_placeholder): (SharedString, bool) = match current {
            Some(o) => (o.label.clone(), false),
            None if !value.is_empty() => (value.clone(), false),
            None => (SharedString::from(placeholder), true),
        };
        let key_owned = key.to_string();
        let on_change: SelectChange = Rc::new(on_change);
        let mut el = div()
            .id(gpui::ElementId::Name(SharedString::from(key.to_string())))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(t.s(SELECT_PILL_GAP))
            .min_w(px(0.0))
            .h(t.s(height))
            .pl(t.s(SELECT_PAD_LEAD))
            .pr(t.s(SELECT_PAD_TRAIL))
            .rounded_full()
            .map(|d| crate::ui::system_glass(d, &t, crate::ui::ROUND_FULL, open.then(|| t.accent_hsla())))
            .child(crate::ui::hover_fill(crate::ui::HoverShape::Pill, t.glass_hover(), t.glass_press()))
            .child(track_bounds(store.clone()))
            .child(div().when(width != PillWidth::Fit, |d| d.flex_1().min_w(px(0.0)).truncate()).when(is_placeholder, |d| d.text_color(t.t3())).child(text))
            .child(icon(&t, "caret-up-down-bold", POPUP_GLYPH, t.t2()))
            .stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let anchor = *store.borrow();
                match list {
                    SelectList::Glass => this.toggle_select(key_owned.clone(), value.clone(), options.clone(), on_change.clone(), anchor, cx),
                    SelectList::PopUp => this.pop_up_select(&value, &options, &on_change, anchor, cx),
                }
            }));
        el = match width {
            PillWidth::Fixed(w) => el.w(t.s(w)).flex_none(),
            PillWidth::Full => el.w_full(),
            PillWidth::Fit => el.flex_none(),
        };
        el.into_any_element()
    }

    fn pop_up_select(&mut self, value: &SharedString, options: &[SelectOption], on_change: &SelectChange, button: Bounds<Pixels>, cx: &mut Context<Self>) {
        let chosen = options.iter().position(|o| &o.value == value).unwrap_or(0);
        let rows = options
            .iter()
            .map(|o| {
                let (picked, on_change) = (o.value.clone(), on_change.clone());
                crate::view_menu::MenuRow::check(o.label.clone(), &o.value == value, move |this, cx| on_change(this, picked.clone(), cx))
            })
            .collect();
        let inset = self.theme.s(SELECT_PAD_LEAD);
        self.open_menu_over(rows, chosen, button, inset, cx);
    }

    pub fn toggle_select_public(&mut self, key: String, value: SharedString, options: Rc<Vec<SelectOption>>, on_change: SelectChange, anchor: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.toggle_select(key, value, options, on_change, anchor, cx);
    }

    fn toggle_select(&mut self, key: String, value: SharedString, options: Rc<Vec<SelectOption>>, on_change: SelectChange, anchor: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.controls.select.as_ref().is_some_and(|s| s.key == key) {
            self.close_select(cx);
            return;
        }
        let active = options.iter().position(|o| o.value == value).unwrap_or(0);
        let filtering = options.len() >= FILTER_FROM;
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(active, ScrollStrategy::Center);
        self.controls.select = Some(SelectState { key, value, options, on_change, anchor, query: String::new(), active, scroll });
        self.controls.text = filtering.then_some(TextTarget::SelectFilter);
        self.search_active = false;
        cx.notify();
    }

    /// Updates the options of the open select named `key` without closing it, as when devices change.
    pub fn refresh_select(&mut self, key: &str, options: Rc<Vec<SelectOption>>, cx: &mut Context<Self>) {
        let Some(state) = self.controls.select.as_mut().filter(|s| s.key == key) else { return };
        state.active = options.iter().position(|o| o.value == state.value).unwrap_or(0).min(options.len().saturating_sub(1));
        state.options = options;
        cx.notify();
    }

    pub fn close_select(&mut self, cx: &mut Context<Self>) {
        if self.controls.select.take().is_some() {
            self.controls.text = None;
            cx.notify();
        }
    }

    fn select_rows(state: &SelectState) -> Vec<SelectRow> {
        let q = navia_core::library::text::Needle::new(&state.query);
        let mut rows = Vec::new();
        let mut last_group: Option<SharedString> = None;
        let mut position = 0;
        for (index, option) in state.options.iter().enumerate() {
            if !q.matches_any([option.label.as_ref()].into_iter().chain(option.group.as_deref())) {
                continue;
            }
            if option.group.is_some() && option.group != last_group {
                rows.push(SelectRow::Heading(option.group.clone().expect("checked")));
            }
            last_group = option.group.clone();
            rows.push(SelectRow::Option { index, position });
            position += 1;
        }
        rows
    }

    pub fn select_choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(state) = self.controls.select.take() else { return };
        self.controls.text = None;
        if let Some(option) = state.options.get(index) {
            if let Some(reason) = option.unavailable {
                self.show_toast(reason, cx);
            } else if option.value != state.value {
                (state.on_change)(self, option.value.clone(), cx);
            }
        }
        cx.notify();
    }

    pub fn select_move(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(state) = self.controls.select.as_mut() else { return };
        let count = Self::select_rows(state).iter().filter(|r| matches!(r, SelectRow::Option { .. })).count();
        if count == 0 {
            return;
        }
        state.active = (state.active as i32 + delta).clamp(0, count as i32 - 1) as usize;
        self.select_scroll_to_active();
        cx.notify();
    }

    fn select_jump(&mut self, last: bool, cx: &mut Context<Self>) {
        let Some(state) = self.controls.select.as_mut() else { return };
        let count = Self::select_rows(state).iter().filter(|r| matches!(r, SelectRow::Option { .. })).count();
        state.active = if last { count.saturating_sub(1) } else { 0 };
        self.select_scroll_to_active();
        cx.notify();
    }

    fn select_scroll_to_active(&mut self) {
        let Some(state) = self.controls.select.as_ref() else { return };
        let rows = Self::select_rows(state);
        let target = rows.iter().position(|r| matches!(r, SelectRow::Option { position, .. } if *position == state.active));
        if let Some(target) = target {
            state.scroll.scroll_to_item(target, ScrollStrategy::Nearest);
        }
    }

    fn select_activate(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.controls.select.as_ref() else { return };
        let rows = Self::select_rows(state);
        let found = rows.iter().find_map(|r| match r {
            SelectRow::Option { index, position } if *position == state.active => Some(*index),
            _ => None,
        });
        if let Some(index) = found {
            self.select_choose(index, cx);
        }
    }

    /// drawn above everything.
    pub fn render_select(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let state = self.controls.select.as_ref()?;
        let rows = Self::select_rows(state);
        let filtering = state.options.len() >= FILTER_FROM;
        let anchor = state.anchor;
        let active = state.active;
        let value = state.value.clone();
        let scroll = state.scroll.clone();
        let query = state.query.clone();
        let row_h = f32::from(t.s(SELECT_ROW_H));
        let filter_h = if filtering { f32::from(t.s(MENU_FIND_H + MENU_FIND_SPACE)) } else { 0.0 };
        let padding = f32::from(t.s(MENU_PAD * 2.0));
        let rows_h = rows.len().max(1) as f32 * row_h;
        let natural = rows_h + filter_h + padding;
        let viewport = window.viewport_size();
        let edge = crate::view_menu::EDGE;
        let top_limit = f32::from(self.edge.top) + edge;
        let bottom_limit = f32::from(viewport.height - self.edge.bottom) - edge;
        let gap = f32::from(t.s(SELECT_GAP));
        let (bottom, top) = (f32::from(anchor.origin.y + anchor.size.height), f32::from(anchor.origin.y));
        let below = bottom_limit - bottom - gap;
        let above = top - gap - top_limit;
        let flip = natural > below && above > below;
        let max_h = (if flip { above } else { below }).max(f32::from(t.s(SELECT_MIN_H)));
        let height = natural.min(max_h);
        let y = if flip { (top - gap - height).max(top_limit) } else { bottom + gap };
        let width = f32::from(anchor.size.width).max(f32::from(t.s(SELECT_MIN_W))).min(f32::from(t.s(MENU_MAX_W)));
        let left_limit = f32::from(self.edge.left) + edge;
        let right_limit = f32::from(viewport.width - self.edge.right) - edge;
        let x = f32::from(anchor.origin.x).min(right_limit - width).max(left_limit);
        let list_h = height - filter_h - padding;
        let count = rows.len();
        let menu_rows = rows.clone();
        let list = uniform_list("select-options", count, cx.processor(move |this: &mut Shell, range: std::ops::Range<usize>, _window, cx| {
            let t = this.theme;
            let Some(options) = this.controls.select.as_ref().map(|s| s.options.clone()) else { return Vec::new() };
            range
                .map(|i| match &menu_rows[i] {
                    SelectRow::Heading(label) => div().flex().items_center().h(px(row_h)).px(t.s(SELECT_ROW_PAD_X)).text_size(t.text(MENU_DETAIL_TEXT)).font_weight(LABEL_WEIGHT).text_color(t.t2()).child(label.clone()).into_any_element(),
                    SelectRow::Option { index, position } => {
                        let (index, position) = (*index, *position);
                        let option = &options[index];
                        let chosen = option.value == value;
                        let row = match option.unavailable {
                            Some(reason) => MenuRow::held(option.label.clone(), None, Some(chosen), reason.into()),
                            None => MenuRow::check(option.label.clone(), chosen, |_, _| {}),
                        };
                        let Some(el) = this.menu_row_look(("select-option", index), &row, position == active, false, true, RowLook::Select) else { return div().into_any_element() };
                        el.w_full().on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if let Some(state) = this.controls.select.as_mut().filter(|s| *hovered && s.active != position) {
                                state.active = position;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.select_choose(index, cx)))
                        .into_any_element()
                    }
                })
                .collect()
        }))
        .track_scroll(&scroll)
        .h(px(list_h));
        let mut menu = crate::ui::float_panel(&t).w(px(width)).h(px(height)).p(t.s(MENU_PAD)).flex().flex_col().text_size(t.text(MENU_TEXT)).text_color(t.t1()).child(crate::ui::tip_only());
        if filtering {
            let line = self.text_line(&TextTarget::SelectFilter, &query, tr("Filter"), "select-filter-text", window);
            let clear = self.search_clear(TextTarget::SelectFilter, "select-filter-clear", &query, SEARCH_CLEAR_SM, cx);
            menu = menu.child(crate::ui::float_filter(&t, "select-filter", line, clear));
        }
        menu = menu.child(if count == 0 {
            div().px(t.s(MENU_ROW_PAD_X)).py(t.s(MENU_EMPTY_PAD_Y)).text_color(t.t2()).child(tr("No matches")).into_any_element()
        } else {
            list.into_any_element()
        });
        let scrim = div()
            .id("select-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_select(cx)))
            .child(anchored().position(point(px(x), px(y))).snap_to_window_with_margin(self.float_margin()).child(menu));
        Some(deferred(scrim).with_priority(10).into_any_element())
    }

    pub fn focus_text(&mut self, target: TextTarget, cx: &mut Context<Self>) {
        self.focus_field(target, cx);
    }

    /// Keys for an open select and the focused field. Returns true when handled.
    pub fn controls_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        if self.controls.select.is_some() {
            match key {
                "down" => self.select_move(1, cx),
                "up" => self.select_move(-1, cx),
                "home" => self.select_jump(false, cx),
                "end" => self.select_jump(true, cx),
                "enter" => self.select_activate(cx),
                "space" if self.controls.text.is_none() => self.select_activate(cx),
                _ => {
                    if self.controls.text == Some(TextTarget::SelectFilter) {
                        self.type_into(&TextTarget::SelectFilter, event, cx);
                    }
                }
            }
            return true;
        }
        if let Some(target) = self.controls.text.clone() {
            self.type_into(&target, event, cx);
            return true;
        }
        if matches!(self.route, Route::Equalizer) {
            return self.eq_key(event, cx);
        }
        false
    }

    fn type_into(&mut self, target: &TextTarget, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        self.field_key(target, event, cx);
    }

    pub fn text_value(&self, target: &TextTarget) -> String {
        match target {
            TextTarget::AccentHex => self.controls.hex_text.clone(),
            TextTarget::DiscordAddress => self.prefs.discord_public_address.clone(),
            TextTarget::FriendId => self.listen.draft_id.clone(),
            TextTarget::ListenBrainzToken => self.listenbrainz_token.clone(),
            TextTarget::FriendName => self.listen.draft_name.clone(),
            TextTarget::LanyardAddress => self.prefs.lanyard_address.clone(),
            TextTarget::EqPresetName => self.eq_ui.preset_name.clone(),
            TextTarget::SmartName => self.smart.name.clone(),
            TextTarget::NewPlaylistName => self.new_playlist.as_ref().map(|d| d.name.clone()).unwrap_or_default(),
            TextTarget::NewPlaylistDescription => self.new_playlist.as_ref().map(|d| d.description.clone()).unwrap_or_default(),
            TextTarget::ShareDescription | TextTarget::ShareDate => self.share_text(target),
            TextTarget::ImportLink | TextTarget::ImportName | TextTarget::ImportDescription | TextTarget::ImportFind => self.import_text(target),
            TextTarget::PlaylistName | TextTarget::PlaylistDescription => self.edit_playlist_text(target),
            TextTarget::SmartLimit => self.smart.state.limit.clone(),
            TextTarget::SmartValue { row, side } => self.smart_value_text(*row, *side),
            TextTarget::SelectFilter => self.controls.select.as_ref().map(|s| s.query.clone()).unwrap_or_default(),
            TextTarget::ConnectAddress | TextTarget::ConnectUser | TextTarget::ConnectPassword => self.connect_field(target),
            TextTarget::Page => self.page_field_value(),
            TextTarget::Beside => self.beside_field_value(),
            TextTarget::MenuFind => self.menu_find_text(),
            TextTarget::AirPlayPin => self.airplay_pin_text(),
            TextTarget::FilterFind | TextTarget::FilterFrom | TextTarget::FilterTo => self.filter_text(target),
            TextTarget::ArtistPick => self.artist_pick.query.clone(),
        }
    }

    pub fn set_text_value(&mut self, target: &TextTarget, value: String, cx: &mut Context<Self>) {
        match target {
            TextTarget::AccentHex => self.accent_hex_typed(value, cx),
            TextTarget::DiscordAddress => {
                self.prefs.discord_public_address = value;
                self.prefs.save();
                cx.notify();
            }
            TextTarget::ListenBrainzToken => {
                self.listenbrainz_token = value;
                cx.notify();
            }
            TextTarget::FriendId => {
                self.listen.draft_id = value.chars().filter(|c| !c.is_whitespace()).take(24).collect();
                cx.notify();
            }
            TextTarget::FriendName => {
                self.listen.draft_name = value;
                cx.notify();
            }
            TextTarget::LanyardAddress => {
                self.prefs.lanyard_address = value;
                self.prefs.save();
                cx.notify();
            }
            TextTarget::EqPresetName => {
                self.eq_ui.preset_name = value.chars().take(crate::eq_model::NAME_MAX).collect();
                cx.notify();
            }
            TextTarget::NewPlaylistName | TextTarget::NewPlaylistDescription => {
                if let Some(dialog) = self.new_playlist.as_mut() {
                    if *target == TextTarget::NewPlaylistName { dialog.name = value } else { dialog.description = value }
                    dialog.error = None;
                    cx.notify();
                }
            }
            TextTarget::ShareDescription | TextTarget::ShareDate => self.set_share_text(target, value, cx),
            TextTarget::ImportLink | TextTarget::ImportName | TextTarget::ImportDescription | TextTarget::ImportFind => self.set_import_text(target, value, cx),
            TextTarget::PlaylistName | TextTarget::PlaylistDescription => self.set_edit_playlist_text(target, value, cx),
            TextTarget::SmartName => {
                self.smart.name = value;
                self.smart.error = None;
                cx.notify();
            }
            TextTarget::SmartLimit => {
                self.smart.state.set_limit(&value);
                self.smart_changed(cx);
            }
            TextTarget::SmartValue { row, side } => self.smart_value_typed(*row, *side, value, cx),
            TextTarget::SelectFilter => {
                if let Some(state) = self.controls.select.as_mut() {
                    state.query = value;
                    state.active = 0;
                    self.select_scroll_to_active();
                }
                cx.notify();
            }
            TextTarget::ConnectAddress | TextTarget::ConnectUser | TextTarget::ConnectPassword => self.connect_field_typed(target, value, cx),
            TextTarget::Page => self.set_page_field(value, cx),
            TextTarget::Beside => self.set_beside_field(value, cx),
            TextTarget::MenuFind => self.set_menu_find_text(value, cx),
            TextTarget::AirPlayPin => self.airplay_pin_typed(value, cx),
            TextTarget::FilterFind | TextTarget::FilterFrom | TextTarget::FilterTo => self.filter_text_typed(target, value, cx),
            TextTarget::ArtistPick => {
                self.artist_pick.query = value;
                self.invalidate_page();
                cx.notify();
            }
        }
    }

    /// Enter in a field commits it, and is otherwise harmless.
    pub fn controls_enter(&mut self, cx: &mut Context<Self>) -> bool {
        if self.controls.select.is_some() {
            self.select_activate(cx);
            return true;
        }
        match self.controls.text.clone() {
            Some(TextTarget::EqPresetName) => {
                self.eq_commit_preset(cx);
                true
            }
            Some(TextTarget::ListenBrainzToken) => {
                self.submit_listenbrainz(cx);
                true
            }
            Some(TextTarget::FriendId | TextTarget::FriendName) => {
                self.add_friend(cx);
                true
            }
            Some(TextTarget::LanyardAddress) => {
                self.controls.text = None;
                self.apply_friends(cx);
                true
            }
            Some(TextTarget::ConnectAddress | TextTarget::ConnectUser | TextTarget::ConnectPassword) => {
                self.connect_submit(cx);
                true
            }
            Some(TextTarget::NewPlaylistName | TextTarget::NewPlaylistDescription) => {
                self.new_playlist_submit(cx);
                true
            }
            Some(TextTarget::AirPlayPin) => {
                self.airplay_pin_submit(cx);
                true
            }
            Some(TextTarget::ImportLink | TextTarget::ImportName | TextTarget::ImportDescription) => {
                self.import_enter(cx);
                true
            }
            Some(TextTarget::ShareDescription | TextTarget::ShareDate) => {
                self.share_submit(cx);
                true
            }
            Some(TextTarget::PlaylistName | TextTarget::PlaylistDescription) => {
                self.edit_playlist_submit(cx);
                true
            }
            Some(_) => {
                self.controls.text = None;
                cx.notify();
                true
            }
            None => false,
        }
    }

    /// Esc closes a select or leaves a field. Returns true when something closed.
    pub fn controls_dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        if self.controls.select.is_some() {
            self.close_select(cx);
            return true;
        }
        // as the page's own search does, the first Esc empties it.
        if self.controls.text == Some(TextTarget::Beside) && !self.beside_field_value().is_empty() {
            self.clear_field(TextTarget::Beside, cx);
            return true;
        }
        if let Some(target) = self.controls.text.take() {
            if target == TextTarget::EqPresetName {
                self.eq_ui.naming = false;
            }
            cx.notify();
            return true;
        }
        false
    }

    /// Leaves the current field on a press outside any field or select. Runs before the press
    /// reaches anything, so a pressed field takes the keyboard straight back.
    pub fn controls_outside_press(&mut self, cx: &mut Context<Self>) {
        if self.controls.select.is_some() {
            return;
        }
        let page_field = std::mem::take(&mut self.search_active);
        if self.controls.text.take().is_some() || page_field {
            cx.notify();
        }
    }
}

/// relative to its parent, for pointer math.
pub fn track_bounds(store: Rc<RefCell<Bounds<Pixels>>>) -> impl IntoElement {
    crate::view_topbar::track_bounds(store)
}

fn hue_segments() -> Vec<AnyElement> {
    const STOPS: [u32; 8] = [0xff6666, 0xffcc66, 0x99ff66, 0x66ffcc, 0x66ccff, 0x9966ff, 0xff66cc, 0xff6666];
    (0..STOPS.len() - 1)
        .map(|i| div().flex_1().h_full().bg(gpui::linear_gradient(90.0, gpui::linear_color_stop(gpui::rgb(STOPS[i]), 0.0), gpui::linear_color_stop(gpui::rgb(STOPS[i + 1]), 1.0))).into_any_element())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::WheelSteps;

    #[test]
    fn a_notch_sent_in_parts_is_one_step() {
        let mut wheel = WheelSteps::default();
        assert_eq!(wheel.turn(1.0), 1.0);
        let turned: Vec<f32> = (0..16).map(|_| wheel.turn(-0.125)).collect();
        assert_eq!(turned.iter().sum::<f32>(), -2.0);
        assert_eq!((turned[7], turned[15]), (-1.0, -1.0));
        wheel.turn(-0.875);
        assert_eq!(wheel.turn(0.125), 0.0);
        assert_eq!(wheel.turn(0.875), 1.0);
    }
}
