//! Retained interaction state. Input is applied before animation and rendering.
//! Pointer-down activates commands. Continuous controls capture until release;
//! thumb drags commit on release. Focus/disabled are independent state layers.
use crate::{
    animation::{Clock, Curve, Scroll, Transform, Tween},
    geometry::{Point, Rect},
    layout::{self, Grid, Layout},
    scene::{Primitive, Scene},
    text::{TextEditor, font_system},
    theme::{Color, Theme, TypeRole},
    widget::{ButtonStyle, Id, Kind, PlotData, PlotKind, Widget},
};
use cosmic_text::{Action as TextAction, Edit, Motion};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Text(String),
    Selection(usize),
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Changed(Id, Value),
    Click(Id),
    Context(Id, Point),
    MidiLearn(Id),
    MidiBound(Id, u8),
    Reorder { item: Id, before: Id },
    Dismissed,
    Command(String),
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub command: bool,
}
impl Modifiers {
    fn shortcut(self) -> bool {
        self.control || self.command
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Tab,
    Space,
    Enter,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Character(String),
    F3,
    F5,
    F6,
    F9,
    F10,
    F11,
    F12,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPhase {
    Start,
    Move,
    End,
    Cancel,
}
#[derive(Clone, Debug)]
pub enum Input {
    /// Wake an embedded host to consume application-owned parameter channels.
    Refresh,
    Leave,
    Move(Point),
    Down {
        position: Point,
        button: PointerButton,
        touch: bool,
    },
    Up(Point),
    Cancel,
    Wheel {
        delta: f32,
    },
    /// Precise logical pixels, including the OS's acceleration and momentum.
    Scroll {
        delta: Point,
        phase: ScrollPhase,
    },
    Key {
        key: Key,
        modifiers: Modifiers,
    },
    Text(String),
    ImePreedit(String, Option<(usize, usize)>),
    ImeCommit(String),
    Midi {
        cc: u8,
        value: u8,
    },
    Focus(bool),
}
struct State {
    value: Tween,
    press: Tween,
    model: f64,
    hover_since: Option<f64>,
    editor: Option<TextEditor>,
    kind: std::mem::Discriminant<Kind>,
    choice_widths: Vec<f32>,
    choice_offset: Tween,
    bounds: Option<Rect>,
    order: usize,
    reorder: Option<(Rect, Tween)>,
    word: bool,
    word_at: f64,
    learn: bool,
    cc: Option<u8>,
    bound_at: f64,
    peak: f32,
    peak_at: f64,
    appeared: f64,
    live_at: f64,
    live_due: f64,
    live_secondary: bool,
    live_swapped: bool,
    hit_at: f64,
    plot_zoom: f32,
    plot_pan_x: f32,
    plot_pan_y: f32,
    plot_hover: Option<(usize, usize)>,
}
impl State {
    fn new(w: &Widget, now: f64, fonts: &mut cosmic_text::FontSystem) -> Self {
        Self {
            value: Tween::new(w.value(), w.value(), now, 0., Curve::OutExpo),
            press: Tween::new(0., 0., now, 0., Curve::OutExpo),
            model: w.value(),
            hover_since: None,
            kind: std::mem::discriminant(&w.kind),
            choice_widths: Vec::new(),
            choice_offset: Tween::new(0., 0., now, 0., Curve::Linear),
            bounds: None,
            order: usize::MAX,
            reorder: None,
            editor: match &w.kind {
                Kind::Input {
                    value, multiline, ..
                } => Some(TextEditor::new(fonts, value, *multiline)),
                _ => None,
            },
            word: w.value() >= 0.5,
            word_at: -1.,
            learn: false,
            cc: None,
            bound_at: -1.,
            peak: -60.,
            peak_at: now,
            appeared: now,
            live_at: -1000.,
            live_due: now + w.live_tile.as_ref().map_or(f64::INFINITY, |l| l.interval),
            live_secondary: false,
            live_swapped: false,
            hit_at: -1000.,
            plot_zoom: 1.,
            plot_pan_x: 0.,
            plot_pan_y: 0.,
            plot_hover: None,
        }
    }
}
#[derive(Clone)]
struct Node {
    w: Widget,
    parent: Id,
    bounds: Rect,
    clip: Rect,
}
#[derive(Clone, Debug)]
struct Drag {
    id: Id,
    start: Point,
    last: Point,
    last_at: f64,
    velocity: f32,
    value: f64,
    thumb: bool,
    grab_offset: f32,
    touch: bool,
    moved: bool,
    started: f64,
    origin: Rect,
    reorder_target: Option<Id>,
}
#[derive(Clone, Debug)]
pub enum Overlay {
    CommandPalette {
        query: String,
        commands: Vec<String>,
    },
    Dialog {
        title: String,
        message: String,
        actions: Vec<String>,
    },
    Menu {
        position: Point,
        items: Vec<String>,
        owner: Option<Id>,
    },
    Picker {
        owner: Id,
        options: Vec<String>,
        selected: usize,
        bounds: Rect,
    },
}
#[derive(Clone, Debug)]
struct Popup {
    kind: Overlay,
    at: f64,
    selected: usize,
    previous_focus: Option<Id>,
    scroll: f32,
    candidate: Tween,
}
#[derive(Clone, Debug)]
struct ClosingPopup {
    popup: Popup,
    at: f64,
    duration: f64,
    bounds: Rect,
    rows: Vec<Rect>,
    reveal: Rect,
    opacity: f32,
    dim_opacity: f32,
    selected: usize,
}
#[derive(Clone, Debug)]
struct Toast {
    text: String,
    at: f64,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct DebugOptions {
    pub grid: bool,
    pub baselines: bool,
    pub hit_areas: bool,
    pub timings: bool,
}
pub struct Ui {
    pub clock: Clock,
    pub theme: Theme,
    /// Optional feedback. Off by default, independent of reduced motion.
    pub sound: crate::SoundSettings,
    pub sound_status: crate::SoundStatus,
    sound_requests: crate::sound::SoundRequests,
    previous_theme: Theme,
    theme_at: f64,
    nodes: Vec<Node>,
    states: BTreeMap<Id, State>,
    pub focus: Option<Id>,
    keyboard_focus: bool,
    focus_rect: [Tween; 4],
    hover: Option<Id>,
    pointer: Point,
    drag: Option<Drag>,
    pub modifiers: Modifiers,
    events: Vec<Event>,
    fonts: cosmic_text::FontSystem,
    clipboard: Option<arboard::Clipboard>,
    popup: Option<Popup>,
    closing_popup: Option<ClosingPopup>,
    toast: Option<Toast>,
    pub debug: DebugOptions,
    pub viewport: Rect,
    pub scroll: Scroll,
    /// Multiplier for precise trackpad pixels; 1 preserves platform acceleration.
    pub touchpad_gain: f32,
    scroll_bounds: Option<Rect>,
    scroll_at: f64,
    last_click: Option<(Id, f64)>,
    pub frame_ms: f32,
    page_at: f64,
    page_back: bool,
    page_outgoing: Option<Scene>,
    page_pending: bool,
    touch_start: Option<Point>,
    touch_scrolling: bool,
    touch_velocity: f32,
    pointer_at: f64,
    pub touch: bool,
    window_focused: bool,
}
impl Default for Ui {
    fn default() -> Self {
        Self::new(Theme::default())
    }
}
impl Ui {
    pub fn new(theme: Theme) -> Self {
        Self {
            clock: Clock::default(),
            previous_theme: theme.clone(),
            theme,
            theme_at: -1.,
            sound: crate::SoundSettings::default(),
            sound_status: crate::SoundStatus::Disabled,
            sound_requests: crate::sound::SoundRequests::default(),
            nodes: vec![],
            states: BTreeMap::new(),
            focus: None,
            keyboard_focus: false,
            focus_rect: [Tween::new(0., 0., 0., 0., Curve::OutExpo); 4],
            hover: None,
            pointer: Point::default(),
            drag: None,
            modifiers: Modifiers::default(),
            events: vec![],
            fonts: font_system(),
            clipboard: None,
            popup: None,
            closing_popup: None,
            toast: None,
            debug: DebugOptions::default(),
            viewport: Rect::default(),
            scroll: Scroll::default(),
            touchpad_gain: 1.,
            scroll_bounds: None,
            scroll_at: -1.,
            last_click: None,
            frame_ms: 0.,
            page_at: -10.,
            page_back: false,
            page_outgoing: None,
            page_pending: false,
            touch_start: None,
            touch_scrolling: false,
            touch_velocity: 0.,
            pointer_at: 0.,
            touch: false,
            window_focused: true,
        }
    }
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.previous_theme = self.current_theme();
            self.theme = theme;
            self.theme_at = self.clock.now();
        }
    }
    pub fn current_theme(&self) -> Theme {
        let t = ((self.clock.now() - self.theme_at) / 0.2).clamp(0., 1.) as f32;
        self.previous_theme.mix(&self.theme, t)
    }
    /// Request an explicit outcome cue after the app knows the operation's result.
    /// Requests coalesce; global mute and essential-only policy always win.
    pub fn play_sound(&mut self, cue: crate::SoundCue) {
        if self.sound.allows(cue) {
            self.sound_requests.push(cue);
        }
    }
    /// Custom hosts may consume semantic feedback and render it in their own engine.
    pub fn take_sound(&mut self) -> Option<crate::SoundCue> {
        self.sound_requests.take(self.sound)
    }
    fn widget_sound(&mut self, id: Id, automatic: crate::SoundCue) {
        use crate::SoundFeedback;
        let cue = self
            .node(id)
            .filter(|n| n.w.interactive())
            .and_then(|n| match n.w.sound {
                SoundFeedback::Silent => None,
                SoundFeedback::Auto => Some(automatic),
                SoundFeedback::Cue(cue) => Some(cue),
            });
        if let Some(cue) = cue {
            self.play_sound(cue);
        }
    }
    pub fn drain_events(&mut self) -> impl Iterator<Item = Event> + '_ {
        self.events.drain(..)
    }
    pub fn show_dialog(
        &mut self,
        title: impl Into<String>,
        message: impl Into<String>,
        actions: Vec<String>,
    ) {
        self.open(Overlay::Dialog {
            title: title.into(),
            message: message.into(),
            actions,
        });
    }
    pub fn command_palette(&mut self, commands: Vec<String>) {
        self.open(Overlay::CommandPalette {
            query: String::new(),
            commands,
        });
    }
    pub fn context_menu(&mut self, point: Point, items: Vec<String>) {
        self.open(Overlay::Menu {
            position: point,
            items,
            owner: None,
        });
    }
    pub fn notify(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            at: self.clock.now(),
        });
    }
    fn open(&mut self, kind: Overlay) {
        if let Overlay::Picker { owner, .. } = &kind {
            self.widget_sound(*owner, crate::SoundCue::Open);
        } else {
            self.play_sound(crate::SoundCue::Open);
        }
        self.input(Input::Cancel);
        self.closing_popup = None;
        let selected = if let Overlay::Picker { selected, .. } = &kind {
            *selected
        } else {
            0
        };
        self.popup = Some(Popup {
            kind,
            selected,
            at: self.clock.now(),
            previous_focus: self.focus,
            scroll: 0.,
            candidate: Tween::new(
                selected as f64,
                selected as f64,
                self.clock.now(),
                0.,
                Curve::OutExpo,
            ),
        });
        self.keep_picker_candidate_visible();
        self.keyboard_focus = false;
    }
    pub fn dismiss(&mut self) {
        self.close_popup(None);
    }
    fn close_popup(&mut self, selection: Option<usize>) {
        if let Some(p) = self.popup.take() {
            if let Overlay::Picker { owner, .. } = &p.kind {
                if selection.is_none() {
                    self.widget_sound(*owner, crate::SoundCue::Close);
                }
            } else {
                self.play_sound(crate::SoundCue::Close);
            }
            self.focus = p.previous_focus;
            if !matches!(p.kind, Overlay::Menu { .. }) {
                let now = self.clock.now();
                let (bounds, rows) = self.popup_geometry(&p);
                let desktop = matches!(p.kind, Overlay::Picker { .. }) && self.viewport.w >= 720.;
                let selected = selection.unwrap_or(match &p.kind {
                    Overlay::Picker { selected, .. } => *selected,
                    _ => p.selected,
                });
                let reveal = if desktop {
                    self.picker_reveal_rect(&p, now)
                } else {
                    bounds
                };
                self.closing_popup = Some(ClosingPopup {
                    opacity: Curve::OutExpo.sample(((now - p.at) / 0.12).clamp(0., 1.)) as f32,
                    dim_opacity: ((now - p.at) / 0.16).clamp(0., 1.) as f32,
                    popup: p,
                    at: now,
                    duration: if self.theme.reduce_motion {
                        0.1
                    } else if desktop {
                        0.2
                    } else {
                        0.14
                    },
                    bounds,
                    rows,
                    reveal,
                    selected,
                });
            }
            self.events.push(Event::Dismissed);
        }
    }
    pub fn navigate(&mut self, back: bool) {
        self.page_outgoing = Some(self.scene());
        self.page_pending = true;
        self.page_back = back;
        self.page_at = self.clock.now();
        self.scroll.offset = 0.;
    }
    /// Diff keyed nodes; removing a key also releases focus and pointer capture.
    pub fn reconcile(&mut self, mut root: Widget, viewport: Rect) {
        let parked = std::mem::take(&mut root.retained_editors);
        self.viewport = viewport;
        let now = self.clock.now();
        let mut nodes = vec![];
        struct LayoutPass {
            nodes: Vec<Node>,
            scale: f32,
            offset: f32,
            scroll: Option<(Rect, f32)>,
        }
        impl LayoutPass {
            fn visit(
                &mut self,
                mut w: Widget,
                fallback: Rect,
                clip: Rect,
                offset: f32,
                disabled: bool,
                parent: Id,
            ) {
                w.disabled |= disabled;
                let bounds = w.bounds.unwrap_or(fallback).translate(0., -offset);
                let children = std::mem::take(&mut w.children);
                let scale = self.scale;
                let sizes: Vec<_> = children
                    .iter()
                    .map(|c| {
                        let mut s = c.size;
                        s.height *= scale;
                        s.width = s.width.map(|v| v * scale);
                        s
                    })
                    .collect();
                let placements: Vec<_> = match w.layout {
                    Layout::Vertical { gap, padding } => {
                        layout::stack(bounds, &sizes, false, gap * scale, padding * scale)
                    }
                    Layout::Horizontal { gap, padding } => {
                        layout::stack(bounds, &sizes, true, gap * scale, padding * scale)
                    }
                    Layout::Tiles { columns } => children
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            Rect::new(
                                bounds.x + (i % columns.max(1)) as f32 * 104. * scale,
                                bounds.y + (i / columns.max(1)) as f32 * 104. * scale,
                                c.size.width.unwrap_or(96.) * scale,
                                c.size.height * scale,
                            )
                        })
                        .collect(),
                    _ => children.iter().map(|_| bounds).collect(),
                };
                if w.scrollable {
                    assert!(
                        self.scroll.is_none(),
                        "Only one scroll viewport can be mounted per Ui"
                    );
                    let bottom = children
                        .iter()
                        .zip(&placements)
                        .map(|(c, r)| c.bounds.unwrap_or(*r).bottom())
                        .fold(bounds.bottom(), f32::max);
                    self.scroll = Some((bounds, (bottom - bounds.bottom()).max(0.)));
                }
                let scrollable = w.scrollable;
                let disabled = w.disabled;
                let owner = w.id;
                self.nodes.push(Node {
                    w,
                    bounds,
                    clip,
                    parent,
                });
                for (child, r) in children.into_iter().zip(placements) {
                    // Explicit bounds are absolute logical coordinates. Stack bounds already
                    // contain their ancestor's translation, so apply each offset exactly once.
                    let delta = if scrollable { self.offset } else { 0. };
                    self.visit(child, r, clip.intersect(bounds), delta, disabled, owner);
                }
            }
        }
        let mut pass = LayoutPass {
            nodes: Vec::new(),
            scale: self.theme.text_scale,
            offset: self.scroll.offset,
            scroll: None,
        };
        pass.visit(root, viewport, viewport, 0., false, Id(0));
        self.scroll_bounds = pass.scroll.map(|v| v.0);
        self.scroll.max = pass.scroll.map_or(0., |v| v.1);
        nodes.append(&mut pass.nodes);
        let mut keys = BTreeSet::new();
        for (order, n) in nodes.iter().enumerate() {
            assert!(
                n.w.id.0 != 0,
                "Widget ID zero is reserved for the accessibility root"
            );
            assert!(keys.insert(n.w.id), "duplicate widget key {:?}", n.w.id);
            let w = &n.w;
            let s = self
                .states
                .entry(w.id)
                .or_insert_with(|| State::new(w, now, &mut self.fonts));
            if s.kind != std::mem::discriminant(&w.kind) {
                *s = State::new(w, now, &mut self.fonts);
            }
            let initial = s.order == usize::MAX;
            if s.order != usize::MAX
                && s.order != order
                && w.reorderable
                && let Some(old) = s.bounds
            {
                let from = if let Some((from, tween)) = s.reorder {
                    from.lerp(old, tween.sample(now).0 as f32)
                } else {
                    old
                };
                s.reorder = Some((
                    from,
                    Tween::new(
                        0.,
                        1.,
                        now,
                        if self.theme.reduce_motion { 0.1 } else { 0.20 },
                        Curve::OutExpo,
                    ),
                ));
            }
            s.order = order;
            s.bounds = Some(n.bounds);

            if let Kind::Choice { options, pivot, .. } = &w.kind {
                let role = if *pivot {
                    TypeRole::Title
                } else {
                    TypeRole::Body
                };
                s.choice_widths = options
                    .iter()
                    .map(|text| {
                        crate::text::measure(&mut self.fonts, text, role, self.theme.text_scale)
                    })
                    .collect();
                let target = choice_reveal_offset(
                    &s.choice_widths,
                    w.value() as usize,
                    24. * self.theme.text_scale,
                    n.bounds.w,
                    s.choice_offset.target,
                );
                if initial {
                    s.choice_offset =
                        Tween::new(target as f64, target as f64, now, 0., Curve::Linear);
                } else if (target as f64 - s.choice_offset.target).abs() > 0.01 {
                    s.choice_offset.retarget(
                        target as f64,
                        now,
                        if self.theme.reduce_motion { 0. } else { 0.18 },
                        Curve::OutExpo,
                    );
                }
            }
            if s.model != w.value() {
                let continuous = matches!(w.kind, Kind::Slider { .. } | Kind::Knob { .. });
                let direct = continuous && self.drag.as_ref().is_some_and(|d| d.id == w.id);
                let rounding = continuous
                    && w.range().is_some_and(|(min, max, _, _)| {
                        (s.model - w.value()).abs() <= (max - min).abs().max(1.) * 1e-6
                    });
                s.model = w.value();
                if !w.animate_value || direct || rounding {
                    s.value = Tween::new(s.model, s.model, now, 0., Curve::Linear);
                } else {
                    s.value.retarget(
                        w.value(),
                        now,
                        if self.theme.reduce_motion {
                            0.1
                        } else if matches!(w.kind, Kind::Toggle { .. }) {
                            0.18
                        } else {
                            0.24
                        },
                        if matches!(w.kind, Kind::Progress { .. }) {
                            Curve::Linear
                        } else {
                            Curve::OutExpo
                        },
                    );
                }
            }
            if let Kind::Input {
                value, multiline, ..
            } = &w.kind
            {
                if s.editor.as_ref().is_none_or(|e| e.value() != *value) {
                    s.editor = Some(TextEditor::new(&mut self.fonts, value, *multiline));
                }
                if let Some(e) = &mut s.editor {
                    e.set_source_mode(w.code_editing);
                    let text = input_text_bounds(n);
                    e.resize(
                        &mut self.fonts,
                        text.w,
                        text.h,
                        self.theme.text_scale,
                    );
                }
            }
        }
        self.states.retain(|id, state| {
            if keys.contains(id) {
                return true;
            }
            if !parked.iter().take(8).any(|saved| saved == id) {
                return false;
            }
            let Some(editor) = state.editor.as_mut().filter(|editor| editor.multiline) else {
                return false;
            };
            // Pending platform composition belongs to the old focus, not a tab.
            editor.preedit.clear();
            editor.preedit_cursor = None;
            true
        });
        self.nodes = nodes;
        if self
            .focus
            .is_some_and(|id| !self.nodes.iter().any(|n| n.w.id == id && n.w.interactive()))
        {
            self.focus = None;
        }
        if self.drag.as_ref().is_some_and(|d| !keys.contains(&d.id)) {
            self.drag = None;
        }
        if self.page_pending {
            self.page_pending = false;
        }
        self.update_focus_rect();
    }
    fn node(&self, id: Id) -> Option<Node> {
        self.nodes.iter().find(|n| n.w.id == id).cloned()
    }
    fn hit(&self, p: Point) -> Option<Id> {
        self.nodes
            .iter()
            .rev()
            .find(|n| {
                n.w.interactive()
                    && hit_bounds(n.bounds, if self.touch { 48. } else { 40. }).contains(p)
                    && n.clip.contains(p)
            })
            .map(|n| n.w.id)
    }
    fn update_focus_rect(&mut self) {
        if let Some(n) = self.focus.and_then(|id| self.node(id)) {
            let r = n.bounds.inset(-4.);
            let values = [r.x, r.y, r.w, r.h];
            for (t, v) in self.focus_rect.iter_mut().zip(values) {
                if t.target != v as f64 {
                    t.retarget(
                        v as f64,
                        self.clock.now(),
                        if self.theme.reduce_motion { 0. } else { 0.14 },
                        Curve::OutExpo,
                    );
                }
            }
        }
    }
    fn change(&mut self, id: Id, value: Value, animate: bool) {
        let now = self.clock.now();
        let animate = animate && self.node(id).is_none_or(|n| n.w.animate_value);
        let Some(s) = self.states.get_mut(&id) else {
            return;
        };
        let old_model = s.model;
        let n = match value {
            Value::Bool(v) => Some(u8::from(v) as f64),
            Value::Number(v) => Some(v),
            Value::Selection(v) => Some(v as f64),
            _ => None,
        };
        if let Some(n) = n {
            s.model = n;
            if animate {
                s.value.retarget(
                    n,
                    now,
                    if self.theme.reduce_motion { 0.1 } else { 0.18 },
                    Curve::OutExpo,
                )
            } else {
                s.value = Tween::new(n, n, now, 0., Curve::Linear)
            }
        }
        if let Some(n) = n {
            self.reveal_choice(id, n as usize);
        }
        if let Some(n) = n
            && let Some(node) = self.node(id)
        {
            let cue = match node.w.kind {
                Kind::Toggle { .. } => Some(if n >= 0.5 {
                    crate::SoundCue::ToggleOn
                } else {
                    crate::SoundCue::ToggleOff
                }),
                Kind::Picker { .. } | Kind::Choice { .. } => Some(crate::SoundCue::Select),
                _ => None,
            };
            if old_model != n
                && let Some(cue) = cue
            {
                self.widget_sound(id, cue);
            }
        }
        self.events.push(Event::Changed(id, value));
    }
    fn activate(&mut self, id: Id) {
        let Some(n) = self.node(id) else { return };
        if !n.w.interactive() {
            return;
        }
        let value = self.states[&id].model;
        if matches!(
            n.w.kind,
            Kind::Button {
                style: ButtonStyle::Primary
            }
        ) || matches!(n.w.sound, crate::SoundFeedback::Cue(_))
        {
            self.widget_sound(id, crate::SoundCue::Activate);
        }
        match n.w.kind {
            Kind::Toggle { .. } => self.change(id, Value::Bool(value < 0.5), true),
            Kind::Picker { options, .. } => self.open(Overlay::Picker {
                owner: id,
                options,
                selected: value as usize,
                bounds: n.bounds,
            }),
            Kind::ListItem { .. } => {
                self.events.push(Event::Click(id));
            }
            Kind::Tile { .. } => {
                self.states.get_mut(&id).unwrap().hit_at = self.clock.now();
                self.events.push(Event::Click(id));
            }
            Kind::Button { .. } | Kind::IconButton { .. } => self.events.push(Event::Click(id)),
            _ => {}
        }
    }
    pub fn focus_widget(&mut self, id: Id) {
        if self.node(id).is_some_and(|n| n.w.interactive()) {
            self.focus = Some(id);
            self.keyboard_focus = true;
            self.update_focus_rect();
        }
    }
    /// Focus a mounted input, optionally navigating to a one-based logical line.
    /// Invalid targets leave the current focus and editor unchanged.
    pub fn focus_text(&mut self, id: Id, line: Option<usize>) -> bool {
        if self.popup.is_some()
            || !self.node(id).is_some_and(|n| n.w.interactive())
            || self.focus.and_then(|key| self.states.get(&key))
                .and_then(|state| state.editor.as_ref())
                .is_some_and(|editor| !editor.preedit.is_empty())
        {
            return false;
        }
        let Some(editor) = self.states.get_mut(&id).and_then(|state| state.editor.as_mut()) else {
            return false;
        };
        if let Some(line) = line {
            let Some(line) = line.checked_sub(1) else { return false };
            if !editor.jump_to_line(&mut self.fonts, line) {
                return false;
            }
        }
        self.focus_widget(id);
        true
    }
    /// Select an existing half-open range on one one-based logical line.
    pub fn focus_text_range(&mut self, id: Id, line: usize, start: usize, end: usize) -> bool {
        if self.popup.is_some()
            || !self.node(id).is_some_and(|n| n.w.interactive())
            || self.focus.and_then(|key| self.states.get(&key))
                .and_then(|state| state.editor.as_ref())
                .is_some_and(|editor| !editor.preedit.is_empty())
        {
            return false;
        }
        let (Some(line), Some(start), Some(end)) =
            (line.checked_sub(1), start.checked_sub(1), end.checked_sub(1)) else { return false };
        let Some(editor) = self.states.get_mut(&id).and_then(|state| state.editor.as_mut()) else {
            return false;
        };
        if !editor.select_columns(&mut self.fonts, line, start, end) {
            return false;
        }
        self.focus_widget(id);
        true
    }
    pub fn begin_midi_learn(&mut self, id: Id) {
        if !self
            .node(id)
            .is_some_and(|n| n.w.interactive() && n.w.range().is_some())
        {
            return;
        }
        for s in self.states.values_mut() {
            s.learn = false;
        }
        if let Some(s) = self.states.get_mut(&id) {
            s.learn = true;
            self.events.push(Event::MidiLearn(id));
        }
    }
    pub fn accessibility_activate(&mut self, id: Id) {
        self.activate(id);
    }
    pub fn accessibility_value(&mut self, id: Id, value: f64) {
        if let Some((min, max, _, _)) = self.node(id).and_then(|n| n.w.range()) {
            self.change(id, Value::Number(value.clamp(min, max)), false);
        }
    }
    pub fn input(&mut self, input: Input) {
        let now = self.clock.now();
        if let Input::Midi { cc, value } = input {
            let learned = self.states.iter().find(|(_, s)| s.learn).map(|(id, _)| *id);
            if let Some(id) = learned {
                let s = self.states.get_mut(&id).unwrap();
                s.learn = false;
                s.cc = Some(cc);
                s.bound_at = now;
                self.events.push(Event::MidiBound(id, cc));
            }
            let ids: Vec<_> = self
                .states
                .iter()
                .filter(|(_, s)| s.cc == Some(cc))
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                if let Some((min, max, _, _)) = self
                    .node(id)
                    .filter(|n| n.w.interactive())
                    .and_then(|n| n.w.range())
                {
                    self.change(
                        id,
                        Value::Number(min + (max - min) * value as f64 / 127.),
                        false,
                    );
                }
            }
            return;
        }
        if self.popup.is_some() {
            self.popup_input(input);
            return;
        }
        match input {
            Input::Refresh => {}
            Input::Leave => {
                if let Some(s) = self.hover.and_then(|id| self.states.get_mut(&id)) {
                    s.hover_since = None;
                }
                self.hover = None;
            }
            Input::Move(p) => {
                let old = self.pointer;
                let dt = (now - self.pointer_at).max(0.001);
                self.pointer_at = now;
                if let Some(start) = self
                    .touch_start
                    .filter(|start| self.scroll_bounds.is_some_and(|r| r.contains(*start)))
                {
                    let range_drag = self
                        .drag
                        .as_ref()
                        .and_then(|d| self.node(d.id))
                        .is_some_and(|n| {
                            n.w.range().is_some()
                                || (n.w.reorderable
                                    && now - self.drag.as_ref().unwrap().started >= 0.25)
                                || matches!(
                                    n.w.kind,
                                    Kind::Toggle { .. }
                                        | Kind::Input { .. }
                                        | Kind::ColorPicker { .. }
                                )
                        });
                    if !range_drag
                        && (self.touch_scrolling
                            || ((p.y - start.y).abs() > 8.
                                && (p.y - start.y).abs() > (p.x - start.x).abs()))
                    {
                        self.touch_scrolling = true;
                        self.scroll.drag(old.y - p.y);
                        self.touch_velocity = (old.y - p.y) / dt as f32;
                        self.scroll_at = now;
                        if let Some(d) = self.drag.take() {
                            self.states.get_mut(&d.id).unwrap().press.retarget(
                                0.,
                                now,
                                0.22,
                                Curve::OutExpo,
                            );
                        }
                    }
                }
                self.pointer = p;
                let hit = self.hit(p);
                if hit != self.hover {
                    if let Some(s) = self.hover.and_then(|i| self.states.get_mut(&i)) {
                        s.hover_since = None
                    }
                    if let Some(s) = hit.and_then(|i| self.states.get_mut(&i)) {
                        s.hover_since = Some(now)
                    }
                    self.hover = hit;
                }
                if let Some(id) = hit
                    && let Some(n) = self.node(id)
                    && n.w.plot.is_some()
                {
                    let point = self
                        .states
                        .get(&id)
                        .and_then(|state| nearest_plot_point(&n, state, p));
                    if let Some(state) = self.states.get_mut(&id) {
                        state.plot_hover = point;
                    }
                } else {
                    for state in self.states.values_mut() {
                        state.plot_hover = None;
                    }
                }
                if let Some(mut drag) = self.drag.take() {
                    if let Some(n) = self.node(drag.id) {
                        let armed = !drag.touch || !n.w.reorderable || now - drag.started >= 0.25;
                        drag.moved |=
                            armed && (p.x - drag.start.x).abs() + (p.y - drag.start.y).abs() > 4.;
                        let dt = (now - drag.last_at).max(0.001);
                        drag.velocity = (p.x - drag.last.x) / dt as f32;
                        match n.w.kind {
                            Kind::Toggle { .. } if drag.thumb => {
                                let v =
                                    (drag.value + (p.x - drag.start.x) as f64 / 28.).clamp(0., 1.);
                                self.states.get_mut(&drag.id).unwrap().value =
                                    Tween::new(v, v, now, 0., Curve::Linear);
                            }
                            Kind::Slider {
                                min, max, vertical, ..
                            } => {
                                let track = slider_track(&n);
                                let coordinate = if vertical { p.y } else { p.x };
                                let length = if vertical { track.h } else { track.w };
                                let v = if self.modifiers.shift {
                                    let delta = if vertical {
                                        drag.last.y - p.y
                                    } else {
                                        p.x - drag.last.x
                                    };
                                    let next = (self.states[&drag.id].model
                                        + delta as f64 / length.max(1.) as f64 * (max - min) * 0.1)
                                        .clamp(min, max);
                                    drag.grab_offset = coordinate
                                        - slider_coordinate(&n, (next - min) / (max - min));
                                    next
                                } else {
                                    let unit = if vertical {
                                        (track.bottom() - coordinate + drag.grab_offset) as f64
                                            / length as f64
                                    } else {
                                        (coordinate - drag.grab_offset - track.x) as f64
                                            / length as f64
                                    };
                                    (min + unit.clamp(0., 1.) * (max - min)).clamp(min, max)
                                };
                                self.change(drag.id, Value::Number(v), false);
                            }
                            Kind::Knob { min, max, .. } => {
                                let sensitivity = if self.modifiers.shift { 0.1 } else { 1. };
                                let v = (self.states[&drag.id].model
                                    + (drag.last.y - p.y) as f64 / 200.
                                        * (max - min)
                                        * sensitivity)
                                    .clamp(min, max);
                                self.change(drag.id, Value::Number(v), false);
                            }
                            Kind::Custom if n.w.plot.is_some() => {
                                let state = self.states.get_mut(&drag.id).unwrap();
                                let view = n.bounds.inset(52.);
                                let pan_limit = 0.5 * (1. - 1. / state.plot_zoom);
                                state.plot_pan_x = (state.plot_pan_x
                                    - (p.x - drag.last.x) / view.w.max(1.) / state.plot_zoom)
                                    .clamp(-pan_limit, pan_limit);
                                state.plot_pan_y = (state.plot_pan_y
                                    + (p.y - drag.last.y) / view.h.max(1.) / state.plot_zoom)
                                    .clamp(-pan_limit, pan_limit);
                            }
                            Kind::Choice { .. } if drag.moved => {
                                self.pan_choice(drag.id, drag.last.x - p.x);
                            }
                            Kind::ColorPicker { ref picker, .. } => {
                                let position = self.states[&drag.id].value.sample(now).0;
                                if let Some(i) = picker.hit(n.bounds, position, p)
                                    && i != self.states[&drag.id].model as usize
                                {
                                    self.change(drag.id, Value::Selection(i), true);
                                }
                            }
                            Kind::Input { .. } => {
                                let r = input_text_bounds(&n);
                                if let Some(e) =
                                    self.states.get_mut(&drag.id).unwrap().editor.as_mut()
                                {
                                    e.action(
                                        &mut self.fonts,
                                        TextAction::Drag {
                                            x: (p.x - r.x) as i32,
                                            y: (p.y - r.y) as i32,
                                        },
                                        false,
                                        now,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    if drag.moved && self.node(drag.id).is_some_and(|n| n.w.reorderable) {
                        self.reorder_at(&mut drag, p);
                    }
                    drag.last = p;
                    drag.last_at = now;
                    self.drag = Some(drag);
                }
            }
            Input::Down {
                position: p,
                button,
                touch,
            } => {
                self.pointer = p;
                self.pointer_at = now;
                self.touch = touch;
                if touch {
                    self.touch_start = Some(p);
                    self.scroll.velocity = 0.;
                }
                self.keyboard_focus = false;
                let Some(id) = self.hit(p) else {
                    self.focus = None;
                    return;
                };
                self.focus = Some(id);
                let n = self.node(id).unwrap();
                if button == PointerButton::Secondary {
                    self.events.push(Event::Context(id, p));
                    if n.w.range().is_some() {
                        self.open(Overlay::Menu {
                            position: p,
                            items: vec!["MIDI learn".into()],
                            owner: Some(id),
                        });
                    }
                    return;
                }
                let double = self
                    .last_click
                    .is_some_and(|(i, t)| i == id && now - t < 0.35);
                self.last_click = Some((id, now));
                let v = self.states[&id].value.sample(now).0;
                self.states
                    .get_mut(&id)
                    .unwrap()
                    .press
                    .retarget(1., now, 0.06, Curve::OutExpo);
                let mut thumb = false;
                let mut grab_offset = 0.;
                match &n.w.kind {
                    Kind::Toggle { .. } => {
                        let track = toggle_track(n.bounds);
                        let tr =
                            Rect::new(track.x + 6. + v as f32 * 28. - 6., track.y - 8., 24., 36.);
                        thumb = tr.contains(p);
                        if !thumb {
                            self.activate(id)
                        }
                    }
                    Kind::Slider {
                        min, max, default, ..
                    }
                    | Kind::Knob {
                        min, max, default, ..
                    } => {
                        if double {
                            {
                                self.change(id, Value::Number(*default), true);
                                let s = self.states.get_mut(&id).unwrap();
                                s.value.duration = if !n.w.animate_value {
                                    0.
                                } else if self.theme.reduce_motion {
                                    0.1
                                } else {
                                    0.16
                                };
                            }
                        } else if let Kind::Slider { vertical, .. } = n.w.kind {
                            let track = slider_track(&n);
                            let coordinate = if vertical { p.y } else { p.x };
                            let center =
                                slider_coordinate(&n, (self.states[&id].model - min) / (max - min));
                            if (coordinate - center).abs() <= 24. {
                                grab_offset = coordinate - center;
                            }
                            let unit = if vertical {
                                (track.bottom() - coordinate + grab_offset) as f64 / track.h as f64
                            } else {
                                (coordinate - grab_offset - track.x) as f64 / track.w as f64
                            };
                            self.change(
                                id,
                                Value::Number(
                                    (min + unit.clamp(0., 1.) * (max - min)).clamp(*min, *max),
                                ),
                                false,
                            );
                        } else {
                            // Taking over an in-flight preset transition must not keep easing under the hand.
                            let model = self.states[&id].model;
                            self.states.get_mut(&id).unwrap().value =
                                Tween::new(model, model, now, 0., Curve::Linear);
                        }
                    }
                    Kind::ColorPicker { picker, .. } => {
                        if let Some(i) = picker.hit(n.bounds, v, p)
                            && i != self.states[&id].model as usize
                        {
                            self.change(id, Value::Selection(i), true);
                            self.widget_sound(id, crate::SoundCue::Select);
                        }
                        self.touch_start = None;
                    }
                    Kind::Choice { options, .. } => {
                        let spans = self.choice_spans(&n);
                        if self.choice_clip(&n).contains(p)
                            && let Some(i) = spans.iter().position(|r| r.contains(p))
                            && i < options.len()
                        {
                            self.change(id, Value::Selection(i), true);
                        }
                        self.touch_start = None;
                    }
                    Kind::Input { .. } => {
                        let r = input_rect(&n);
                        let text_rect = input_text_bounds(&n);
                        if p.x > r.right() - 32.
                            && !self.read_only_input(id)
                            && !self.states[&id].editor.as_ref().unwrap().multiline
                        {
                            let e = self.states.get_mut(&id).unwrap().editor.as_mut().unwrap();
                            e.select_all(&mut self.fonts);
                            e.action(&mut self.fonts, TextAction::Delete, false, now);
                            self.events.push(Event::Changed(id, Value::Text(e.value())));
                        } else {
                            let action = if double {
                                TextAction::DoubleClick {
                                    x: (p.x - text_rect.x) as i32,
                                    y: (p.y - text_rect.y) as i32,
                                }
                            } else {
                                TextAction::Click {
                                    x: (p.x - text_rect.x) as i32,
                                    y: (p.y - text_rect.y) as i32,
                                }
                            };
                            self.states
                                .get_mut(&id)
                                .unwrap()
                                .editor
                                .as_mut()
                                .unwrap()
                                .action(&mut self.fonts, action, false, now);
                        }
                    }
                    Kind::Custom if n.w.plot.is_some() => {}
                    _ => self.activate(id),
                }
                if self.popup.is_some() {
                    self.states
                        .get_mut(&id)
                        .unwrap()
                        .press
                        .retarget(0., now, 0.22, Curve::OutExpo);
                    return;
                }
                self.drag = Some(Drag {
                    id,
                    start: p,
                    last: p,
                    last_at: now,
                    velocity: 0.,
                    value: if matches!(n.w.kind, Kind::ColorPicker { .. }) {
                        self.states[&id].model
                    } else if double {
                        v
                    } else {
                        self.states[&id].value.sample(now).0
                    },
                    thumb,
                    grab_offset,
                    touch,
                    moved: false,
                    started: now,
                    origin: n.bounds,
                    reorder_target: None,
                });
                self.update_focus_rect();
            }
            Input::Up(p) => {
                if self.touch_scrolling {
                    self.scroll.velocity = self.touch_velocity;
                    self.touch_scrolling = false;
                    self.touch_start = None;
                    self.scroll_at = now;
                }
                if let Some(d) = self.drag.take()
                    && let Some(n) = self.node(d.id)
                {
                    if d.moved
                        && matches!(n.w.kind, Kind::ColorPicker { .. })
                        && self.states[&d.id].model != d.value
                    {
                        self.widget_sound(d.id, crate::SoundCue::Select);
                    }
                    if d.thumb {
                        let v = self.states[&d.id].value.sample(now).0;
                        let on = if d.velocity.abs() > 600. {
                            d.velocity > 0.
                        } else if !d.moved {
                            d.value < 0.5
                        } else {
                            v >= 0.5
                        };
                        self.change(d.id, Value::Bool(on), true);
                    }
                    if d.moved && n.w.reorderable {
                        self.land_reorder(&d, p);
                    }
                    self.states.get_mut(&d.id).unwrap().press.retarget(
                        0.,
                        now,
                        0.22,
                        Curve::OutExpo,
                    );
                }
                if let Some(start) = self.touch_start.take()
                    && (p.x - start.x).abs() > 80.
                {
                    let pivot = self
                        .nodes
                        .iter()
                        .find(|n| matches!(n.w.kind, Kind::Choice { pivot: true, .. }))
                        .cloned();
                    if let Some(n) = pivot
                        && let Kind::Choice { options, .. } = n.w.kind
                    {
                        let current = self.states[&n.w.id].model as usize;
                        let selected = if p.x < start.x {
                            (current + 1).min(options.len().saturating_sub(1))
                        } else {
                            current.saturating_sub(1)
                        };
                        self.change(n.w.id, Value::Selection(selected), true);
                    }
                }
            }
            Input::Cancel => {
                if let Some(d) = self.drag.as_ref().cloned()
                    && d.moved
                    && self.node(d.id).is_some_and(|n| n.w.reorderable)
                {
                    self.land_reorder(&d, d.last);
                }
                if let Some(d) = self.drag.take()
                    && let Some(s) = self.states.get_mut(&d.id)
                {
                    s.press.retarget(0., now, 0.22, Curve::OutExpo);
                    if d.thumb {
                        s.value.retarget(s.model, now, 0.18, Curve::OutExpo)
                    }
                }
                self.touch_start = None;
                self.touch_scrolling = false;
                self.touch_velocity = 0.;
            }
            Input::Scroll { delta, phase } => {
                if phase == ScrollPhase::Cancel {
                    self.scroll.velocity = 0.;
                    return;
                }
                let gain = if self.touchpad_gain.is_finite() {
                    self.touchpad_gain.clamp(0.1, 4.)
                } else {
                    1.
                };
                let delta = Point::new(delta.x * gain, delta.y * gain);
                if !delta.x.is_finite() || !delta.y.is_finite() {
                    return;
                }
                if let Some(id) = self.hover
                    && let Some(n) = self.node(id)
                {
                    if n.w.plot.is_some() {
                        let state = self.states.get_mut(&id).unwrap();
                        if self.modifiers.shift {
                            let pan_limit = 0.5 * (1. - 1. / state.plot_zoom);
                            state.plot_pan_x = (state.plot_pan_x
                                + delta.x.max(delta.y) / n.bounds.w.max(1.) / state.plot_zoom)
                                .clamp(-pan_limit, pan_limit);
                        } else {
                            state.plot_zoom =
                                (state.plot_zoom * (-delta.y * 0.006).exp()).clamp(1., 24.);
                        }
                        return;
                    }
                    if matches!(n.w.kind, Kind::Choice { .. }) {
                        self.pan_choice(
                            id,
                            -if delta.x.abs() > delta.y.abs() {
                                delta.x
                            } else {
                                delta.y
                            },
                        );
                        return;
                    }
                    if let Some(editor) = self.states.get_mut(&id).and_then(|s| s.editor.as_mut()) {
                        editor.action(
                            &mut self.fonts,
                            TextAction::Scroll { pixels: -delta.y },
                            false,
                            now,
                        );
                        return;
                    }
                }
                self.scroll.velocity = 0.;
                if self.scroll_bounds.is_some_and(|r| r.contains(self.pointer)) {
                    self.scroll.drag(-delta.y);
                    self.scroll_at = now;
                }
            }
            Input::Wheel { delta } => {
                if let Some(id) = self.hover
                    && self.node(id).is_some_and(|node| node.w.plot.is_some())
                {
                    let state = self.states.get_mut(&id).unwrap();
                    state.plot_zoom =
                        (state.plot_zoom * 1.15_f32.powf(delta)).clamp(1., 24.);
                    return;
                }
                if let Some(id) = self.hover
                    && self
                        .node(id)
                        .is_some_and(|n| matches!(n.w.kind, Kind::Choice { .. }))
                {
                    self.pan_choice(id, -delta * 32.);
                    return;
                }
                if let Some(id) = self.hover
                    && let Some(n) = self.node(id)
                    && let Kind::ColorPicker { picker, .. } = n.w.kind
                {
                    let current = self.states[&id].model as usize;
                    let next = if delta > 0. {
                        current.saturating_sub(1)
                    } else {
                        (current + 1).min(picker.schemes.len().saturating_sub(1))
                    };
                    if delta != 0. && next != current {
                        self.change(id, Value::Selection(next), true);
                    }
                    return;
                }
                if let Some(id) = self.hover {
                    if let Some(editor) = self.states.get_mut(&id).and_then(|s| s.editor.as_mut()) {
                        editor.action(
                            &mut self.fonts,
                            TextAction::Scroll {
                                pixels: -delta * 22.,
                            },
                            false,
                            now,
                        );
                        return;
                    }
                    if let Some((min, max, step, _)) = self.node(id).and_then(|n| n.w.range()) {
                        let factor = if self.modifiers.shift { 0.1 } else { 1. };
                        self.change(
                            id,
                            Value::Number(
                                (self.states[&id].model + delta as f64 * step * factor)
                                    .clamp(min, max),
                            ),
                            false,
                        );
                        return;
                    }
                }
                self.scroll.drag(-delta * 32.);
                self.scroll_at = now;
            }
            Input::Key { key, modifiers } => {
                self.modifiers = modifiers;
                self.key(key);
            }
            Input::Text(text) | Input::ImeCommit(text) => {
                if let Some(id) = self.focus
                    && !self.read_only_input(id)
                    && let Some(e) = self.states.get_mut(&id).and_then(|s| s.editor.as_mut())
                {
                    e.insert(&mut self.fonts, &text, now);
                    self.events.push(Event::Changed(id, Value::Text(e.value())));
                }
            }
            Input::ImePreedit(text, cursor) => {
                if let Some(e) = self
                    .focus
                    .filter(|&id| !self.read_only_input(id))
                    .and_then(|id| self.states.get_mut(&id))
                    .and_then(|s| s.editor.as_mut())
                {
                    e.preedit = text;
                    e.preedit_cursor = cursor;
                }
            }
            Input::Focus(f) => {
                self.window_focused = f;
                if !f {
                    self.input(Input::Cancel);
                }
            }
            Input::Midi { .. } => {}
        }
    }
    fn key(&mut self, key: Key) {
        let m = self.modifiers;
        if let Some(id) = self.focus
            && self.node(id).is_some_and(|node| node.w.plot.is_some())
        {
            let state = self.states.get_mut(&id).unwrap();
            match &key {
                Key::Character(key) if key == "+" || key == "=" => {
                    state.plot_zoom = (state.plot_zoom * 1.2).clamp(1., 24.);
                    return;
                }
                Key::Character(key) if key == "-" => {
                    state.plot_zoom = (state.plot_zoom / 1.2).max(1.);
                    return;
                }
                Key::Character(key) if key == "0" => {
                    state.plot_zoom = 1.;
                    state.plot_pan_x = 0.;
                    state.plot_pan_y = 0.;
                    return;
                }
                _ => {}
            }
        }
        match key {
            Key::F9 => {
                self.debug.grid = !self.debug.grid;
                return;
            }
            Key::F10 => {
                self.debug.baselines = !self.debug.baselines;
                return;
            }
            Key::F11 => {
                self.debug.hit_areas = !self.debug.hit_areas;
                return;
            }
            Key::F12 => {
                self.debug.timings = !self.debug.timings;
                return;
            }
            Key::Character(ref c) if m.shortcut() && m.shift && c.eq_ignore_ascii_case("s") => {
                self.clock.slow = !self.clock.slow;
                return;
            }
            Key::Space if m.shortcut() && m.shift => {
                self.clock.paused = !self.clock.paused;
                return;
            }
            Key::Character(ref c) if m.shortcut() && m.shift && c == "." => {
                self.clock.step(1. / 144.);
                return;
            }
            Key::Escape => {
                if self.drag.is_some() {
                    self.input(Input::Cancel);
                }
                for s in self.states.values_mut() {
                    s.learn = false;
                }
                if let Some(e) = self
                    .focus
                    .and_then(|id| self.states.get_mut(&id))
                    .and_then(|s| s.editor.as_mut())
                {
                    e.preedit.clear();
                    e.action(&mut self.fonts, TextAction::Escape, false, self.clock.now());
                }
                return;
            }
            Key::Tab => {
                if !m.control && !m.command && !m.alt
                    && let Some(id) = self.focus
                    && self.node(id).is_some_and(|node| node.w.code_editing && !node.w.tab_navigation)
                    && !self.read_only_input(id)
                {
                    if let Some(editor) = self.states.get_mut(&id).and_then(|state| state.editor.as_mut()) {
                        if editor.preedit.is_empty() {
                            let before = editor.value();
                            editor.source_tab(&mut self.fonts, m.shift, self.clock.now());
                            let after = editor.value();
                            if before != after { self.events.push(Event::Changed(id, Value::Text(after))); }
                        }
                    }
                    return;
                }
                let ids: Vec<_> = self
                    .nodes
                    .iter()
                    .filter(|n| n.w.interactive())
                    .map(|n| n.w.id)
                    .collect();
                if ids.is_empty() {
                    return;
                }
                let i = self.focus.and_then(|id| ids.iter().position(|i| *i == id));
                let next = if m.shift {
                    i.map_or(ids.len() - 1, |i| (i + ids.len() - 1) % ids.len())
                } else {
                    i.map_or(0, |i| (i + 1) % ids.len())
                };
                self.focus = Some(ids[next]);
                self.keyboard_focus = true;
                self.update_focus_rect();
                return;
            }
            _ => {}
        }
        let Some(id) = self.focus else { return };
        let Some(n) = self.node(id) else { return };
        self.keyboard_focus = true;
        if self.states[&id].editor.is_some() {
            self.edit_key(id, key);
            return;
        }
        if matches!(key, Key::Space | Key::Enter) {
            self.activate(id);
            return;
        }
        if matches!(n.w.kind, Kind::Toggle { .. }) {
            match key {
                Key::Left => self.change(id, Value::Bool(false), true),
                Key::Right => self.change(id, Value::Bool(true), true),
                _ => {}
            }
            return;
        }
        if let Some((min, max, step, default)) = n.w.range() {
            let value = self.states[&id].model;
            let step = step * if m.shift { 0.1 } else { 1. };
            let v = match key {
                Key::Left | Key::Down => Some(value - step),
                Key::Right | Key::Up => Some(value + step),
                Key::PageDown => Some(value - step * 10.),
                Key::PageUp => Some(value + step * 10.),
                Key::Home => Some(min),
                Key::End => Some(max),
                Key::Backspace => Some(default),
                _ => None,
            };
            if let Some(v) = v {
                self.change(id, Value::Number(v.clamp(min, max)), false);
            }
            return;
        }
        if let Kind::ColorPicker { picker, .. } = &n.w.kind {
            let current = self.states[&id].model as usize;
            let next = match key {
                Key::Left | Key::Up => current.saturating_sub(1),
                Key::Right | Key::Down => (current + 1).min(picker.schemes.len().saturating_sub(1)),
                Key::Home => 0,
                Key::End => picker.schemes.len().saturating_sub(1),
                _ => current,
            };
            if next != current {
                self.change(id, Value::Selection(next), true);
                self.widget_sound(id, crate::SoundCue::Select);
            }
            return;
        }
        if let Kind::Choice { options, .. } = n.w.kind {
            let current = self.states[&id].model as usize;
            let selected = match key {
                Key::Left | Key::Up => current.saturating_sub(1),
                Key::Right | Key::Down => (current + 1).min(options.len().saturating_sub(1)),
                Key::Home => 0,
                Key::End => options.len().saturating_sub(1),
                _ => current,
            };
            self.change(id, Value::Selection(selected), true);
        } else if n.w.reorderable && matches!(key, Key::Up | Key::Down | Key::Left | Key::Right) {
            let ids: Vec<_> = self
                .nodes
                .iter()
                .filter(|item| {
                    item.parent == n.parent && item.w.interactive() && item.w.reorderable
                })
                .map(|n| n.w.id)
                .collect();
            if let Some(i) = ids.iter().position(|i| *i == id) {
                let next = if matches!(key, Key::Up | Key::Left) {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(ids.len() - 1)
                };
                if m.alt {
                    self.events.push(Event::Reorder {
                        item: id,
                        before: ids[next],
                    });
                } else {
                    self.focus_widget(ids[next]);
                }
            }
        }
    }
    fn read_only_input(&self, id: Id) -> bool {
        self.nodes.iter().any(|node| {
            node.w.id == id && matches!(node.w.kind, Kind::Input { read_only: true, .. })
        })
    }

    fn edit_key(&mut self, id: Id, key: Key) {
        let read_only = self.read_only_input(id);
        let code_editing = self.node(id).is_some_and(|node| node.w.code_editing);
        let now = self.clock.now();
        let m = self.modifiers;
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        let e = self.states.get_mut(&id).unwrap().editor.as_mut().unwrap();
        let before = e.value();
        let shortcut = if let Key::Character(c) = &key {
            if m.shortcut() {
                Some(c.to_lowercase())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(c) = shortcut {
            match c.as_str() {
                "a" => e.select_all(&mut self.fonts),
                "c" => {
                    if let Some(text) = e.editor.copy_selection()
                        && let Some(cb) = &mut self.clipboard
                    {
                        let _ = cb.set_text(text);
                    }
                }
                "x" if !read_only => {
                    if let Some(text) = e.cut(&mut self.fonts, now)
                        && let Some(cb) = &mut self.clipboard
                    {
                        let _ = cb.set_text(text);
                    }
                }
                "v" if !read_only => {
                    if let Some(text) = self.clipboard.as_mut().and_then(|cb| cb.get_text().ok()) {
                        e.insert(&mut self.fonts, &text, now);
                    }
                }
                "z" if !read_only => {
                    if m.shift {
                        e.redo(&mut self.fonts)
                    } else {
                        e.undo(&mut self.fonts)
                    }
                }
                "y" if !read_only => e.redo(&mut self.fonts),
                _ => {}
            }
        } else if key == Key::Enter && code_editing && !read_only {
            if e.preedit.is_empty() {
                if !m.shift && !m.alt {
                    e.newline_like_source(&mut self.fonts, now);
                } else {
                    e.action(&mut self.fonts, TextAction::Enter, m.shift, now);
                }
            }
        } else {
            let action = match key {
                Key::Left => Some(TextAction::Motion(if m.shortcut() {
                    Motion::LeftWord
                } else {
                    Motion::Left
                })),
                Key::Right => Some(TextAction::Motion(if m.shortcut() {
                    Motion::RightWord
                } else {
                    Motion::Right
                })),
                Key::Up => Some(TextAction::Motion(Motion::Up)),
                Key::Down => Some(TextAction::Motion(Motion::Down)),
                Key::Home => Some(TextAction::Motion(if m.shortcut() {
                    Motion::BufferStart
                } else {
                    Motion::Home
                })),
                Key::End => Some(TextAction::Motion(if m.shortcut() {
                    Motion::BufferEnd
                } else {
                    Motion::End
                })),
                Key::PageUp => Some(TextAction::Motion(Motion::PageUp)),
                Key::PageDown => Some(TextAction::Motion(Motion::PageDown)),
                Key::Backspace if !read_only => Some(TextAction::Backspace),
                Key::Delete if !read_only => Some(TextAction::Delete),
                Key::Enter if e.multiline && !read_only => Some(TextAction::Enter),
                _ => None,
            };
            if let Some(action) = action {
                e.action(&mut self.fonts, action, m.shift, now);
            }
        }
        let after = e.value();
        if before != after {
            self.events.push(Event::Changed(id, Value::Text(after)));
        }
    }
    fn popup_geometry(&self, p: &Popup) -> (Rect, Vec<Rect>) {
        match &p.kind {
            Overlay::CommandPalette { query, commands } => {
                let labels = palette_matches(query, commands);
                let left =
                    Grid::new(self.viewport.w, self.viewport.h, self.theme.text_scale).margin;
                let h = (96. + labels.len() as f32 * 48.).min(self.viewport.h);
                let b = Rect::new(0., 0., self.viewport.w, h);
                (
                    b,
                    labels
                        .iter()
                        .enumerate()
                        .map(|(i, _)| {
                            Rect::new(left, 88. + i as f32 * 48., self.viewport.w - left * 2., 48.)
                        })
                        .collect(),
                )
            }
            Overlay::Dialog { actions, .. } => {
                let b = Rect::new(0., (self.viewport.h - 200.) / 2., self.viewport.w, 200.);
                let left =
                    Grid::new(self.viewport.w, self.viewport.h, self.theme.text_scale).margin;
                let rows = actions
                    .iter()
                    .enumerate()
                    .map(|(i, _)| Rect::new(left + i as f32 * 160., b.bottom() - 56., 144., 40.))
                    .collect();
                (b, rows)
            }
            Overlay::Menu {
                position, items, ..
            } => {
                let w = 200f32.min(self.viewport.w);
                let h = items.len() as f32 * 36.;
                let b = Rect::new(
                    position.x.min(self.viewport.right() - w).max(0.),
                    position.y.min(self.viewport.bottom() - h).max(0.),
                    w,
                    h,
                );
                (
                    b,
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, _)| Rect::new(b.x, b.y + i as f32 * 36., w, 36.))
                        .collect(),
                )
            }
            Overlay::Picker {
                bounds,
                options,
                selected,
                ..
            } => {
                let scale = self.theme.text_scale;
                let row_height = PICKER_ROW_HEIGHT * scale;
                let compact = self.viewport.w < 720.;
                let padding = if compact {
                    0.
                } else {
                    PICKER_MENU_PADDING * scale
                };
                let margin = if compact { 24. } else { 8. };
                let available_height = (self.viewport.h - 2. * margin).max(0.);
                let content_height = options.len() as f32 * row_height;
                let h = (content_height + 2. * padding).min(available_height);
                // On desktop, align the selected option's text with the closed
                // value, rather than placing the first option below the field.
                let anchor = picker_value_rect(*bounds, scale).y - (row_height - 24. * scale) / 2.;
                let desired_y = if compact {
                    margin
                } else {
                    anchor - padding - *selected as f32 * row_height
                };
                let top = self.viewport.y + margin;
                let y = desired_y.clamp(top, (self.viewport.bottom() - margin - h).max(top));
                let width = if compact {
                    (self.viewport.w - 2. * margin).max(0.)
                } else {
                    bounds.w.min((self.viewport.w - 2. * margin).max(0.))
                };
                let x = if compact {
                    self.viewport.x + margin
                } else {
                    bounds.x.clamp(
                        self.viewport.x + margin,
                        (self.viewport.right() - margin - width).max(self.viewport.x + margin),
                    )
                };
                let b = Rect::new(x, y, width, h);
                let visible_height = (h - 2. * padding).max(0.);
                let max_scroll = (content_height - visible_height).max(0.);
                // Hover does not move the menu under the pointer. Only explicit
                // scrolling or keyboard navigation changes the overflow offset.
                let scroll = p.scroll.clamp(0., max_scroll);
                (
                    b,
                    options
                        .iter()
                        .enumerate()
                        .map(|(i, _)| {
                            Rect::new(
                                b.x,
                                b.y + padding + i as f32 * row_height - scroll,
                                b.w,
                                row_height,
                            )
                        })
                        .collect(),
                )
            }
        }
    }
    fn keep_picker_candidate_visible(&mut self) {
        let Some(p) = self.popup.as_ref() else { return };
        if !matches!(p.kind, Overlay::Picker { .. }) {
            return;
        }
        let (bounds, rows) = self.popup_geometry(p);
        let padding = if self.viewport.w < 720. {
            0.
        } else {
            PICKER_MENU_PADDING * self.theme.text_scale
        };
        let inner = bounds.inset(padding);
        let Some(row) = rows.get(p.selected) else {
            return;
        };
        let adjustment = if row.y < inner.y {
            row.y - inner.y
        } else if row.bottom() > inner.bottom() {
            row.bottom() - inner.bottom()
        } else {
            0.
        };
        let scroll = (p.scroll + adjustment).max(0.);
        self.popup.as_mut().unwrap().scroll = scroll;
    }
    fn popup_input(&mut self, input: Input) {
        if let Some(Popup {
            kind: Overlay::CommandPalette { query, .. },
            selected,
            ..
        }) = &mut self.popup
        {
            use unicode_segmentation::UnicodeSegmentation;
            match &input {
                Input::Text(text) | Input::ImeCommit(text) => {
                    query.push_str(text);
                    *selected = 0;
                    return;
                }
                Input::Key {
                    key: Key::Backspace,
                    ..
                } => {
                    if let Some((index, _)) = query.grapheme_indices(true).next_back() {
                        query.truncate(index);
                    }
                    *selected = 0;
                    return;
                }
                Input::Key {
                    key: Key::Space, ..
                } => return,
                _ => {}
            }
        }
        let keyboard_navigation = matches!(
            &input,
            Input::Key {
                key: Key::Up | Key::Down | Key::Left | Key::Right | Key::Tab | Key::Home | Key::End,
                ..
            }
        );
        let p = self.popup.as_ref().unwrap().clone();
        let (full_bounds, rows) = self.popup_geometry(&p);
        let bounds = if matches!(p.kind, Overlay::Picker { .. }) && self.viewport.w >= 720. {
            self.picker_reveal_rect(&p, self.clock.now())
        } else {
            full_bounds
        };
        let mut commit = None;
        match input {
            Input::Key { key, modifiers } => match key {
                Key::Escape => {
                    self.dismiss();
                    return;
                }
                Key::Up | Key::Left => {
                    self.popup.as_mut().unwrap().selected = p.selected.saturating_sub(1);
                    self.keyboard_focus = true;
                }
                Key::Down | Key::Right | Key::Tab => {
                    let next = if modifiers.shift {
                        p.selected.saturating_sub(1)
                    } else {
                        (p.selected + 1) % rows.len().max(1)
                    };
                    self.popup.as_mut().unwrap().selected = next;
                    self.keyboard_focus = true;
                }
                Key::Home => self.popup.as_mut().unwrap().selected = 0,
                Key::End => self.popup.as_mut().unwrap().selected = rows.len().saturating_sub(1),
                Key::Enter | Key::Space => commit = Some(p.selected),
                _ => {}
            },
            Input::Down { position, .. } => {
                self.pointer = position;
                commit = rows
                    .iter()
                    .position(|r| bounds.intersect(*r).contains(position));
                if commit.is_none() && !bounds.contains(position) {
                    self.dismiss();
                }
            }
            Input::Scroll { delta, phase } if matches!(p.kind, Overlay::Picker { .. }) => {
                if phase != ScrollPhase::Cancel && delta.y.is_finite() {
                    let padding = if self.viewport.w < 720. {
                        0.
                    } else {
                        PICKER_MENU_PADDING * self.theme.text_scale
                    };
                    let max = (rows.len() as f32 * PICKER_ROW_HEIGHT * self.theme.text_scale
                        - (full_bounds.h - 2. * padding).max(0.))
                    .max(0.);
                    let gain = if self.touchpad_gain.is_finite() {
                        self.touchpad_gain.clamp(0.1, 4.)
                    } else {
                        1.
                    };
                    self.popup.as_mut().unwrap().scroll =
                        (p.scroll - delta.y * gain).clamp(0., max);
                    self.keyboard_focus = false;
                }
            }
            Input::Wheel { delta } if matches!(p.kind, Overlay::Picker { .. }) => {
                let padding = if self.viewport.w < 720. {
                    0.
                } else {
                    PICKER_MENU_PADDING * self.theme.text_scale
                };
                let content_height = rows.len() as f32 * PICKER_ROW_HEIGHT * self.theme.text_scale;
                let max_scroll = (content_height - (full_bounds.h - 2. * padding).max(0.)).max(0.);
                self.popup.as_mut().unwrap().scroll =
                    (p.scroll - delta * 32. * self.theme.text_scale).clamp(0., max_scroll);
                self.keyboard_focus = false;
            }
            Input::Move(position) => {
                self.pointer = position;
                if let Some(i) = rows
                    .iter()
                    .position(|r| bounds.intersect(*r).contains(position))
                {
                    let p = self.popup.as_mut().unwrap();
                    p.selected = i;
                    p.candidate =
                        Tween::new(i as f64, i as f64, self.clock.now(), 0., Curve::OutExpo);
                    self.keyboard_focus = false;
                }
            }
            _ => {}
        }
        if keyboard_navigation {
            self.keyboard_focus = true;
            self.keep_picker_candidate_visible();
            if let Some(p) = &mut self.popup {
                p.candidate.retarget(
                    p.selected as f64,
                    self.clock.now(),
                    if self.theme.reduce_motion
                        || self.viewport.w < 720.
                        || !matches!(p.kind, Overlay::Picker { .. })
                    {
                        0.
                    } else {
                        0.14
                    },
                    Curve::OutExpo,
                );
            }
        }
        if let Some(i) = commit.filter(|i| *i < rows.len()) {
            match p.kind {
                Overlay::CommandPalette { query, commands } => self.events.push(Event::Command(
                    palette_matches(&query, &commands)[i].clone(),
                )),
                Overlay::Dialog { actions, .. } => {
                    self.events.push(Event::Command(actions[i].clone()))
                }
                Overlay::Menu { items, owner, .. } => {
                    if let Some(id) = owner {
                        if items[i] == "MIDI learn" {
                            self.begin_midi_learn(id);
                        }
                    } else {
                        self.events.push(Event::Command(items[i].clone()));
                    }
                }
                Overlay::Picker { owner, .. } => {
                    self.change(owner, Value::Selection(i), false);
                    self.close_popup(Some(i));
                    return;
                }
            }
            self.dismiss();
        }
    }
    pub fn advance(&mut self, dt: f64) {
        let before = self.clock.now();
        self.clock.advance(dt);
        let now = self.clock.now();
        let dt = now - before;
        self.scroll.tick(dt as f32);
        let speed = self.reorder_scroll_speed();
        if speed != 0. {
            self.scroll.offset =
                (self.scroll.offset + speed * dt as f32).clamp(0., self.scroll.max);
            self.scroll.velocity = 0.;
            self.scroll_at = now;
            if let Some(mut drag) = self.drag.take() {
                self.reorder_at(&mut drag, self.pointer);
                self.drag = Some(drag);
            }
        }
        for (id, s) in &mut self.states {
            if let Some(live) = self
                .nodes
                .iter()
                .find(|n| n.w.id == *id)
                .and_then(|n| n.w.live_tile.as_ref())
            {
                if now >= s.live_due
                    && self.hover != Some(*id)
                    && self.drag.as_ref().is_none_or(|d| d.id != *id)
                {
                    s.live_at = now;
                    s.live_due = now + live.interval;
                    s.live_swapped = false;
                }
                if s.live_at >= s.appeared
                    && now - s.live_at >= if self.theme.reduce_motion { 0.05 } else { 0.2 }
                    && !s.live_swapped
                {
                    s.live_secondary = !s.live_secondary;
                    s.live_swapped = true;
                }
            }
            let word = s.value.sample(now).0 >= 0.5;
            if word != s.word {
                s.word = word;
                s.word_at = now;
            }
            if let Some(n) = self.nodes.iter().find(|n| n.w.id == *id)
                && let Kind::Meter { db, .. } = n.w.kind
            {
                if db > s.peak {
                    s.peak = db;
                    s.peak_at = now;
                } else if now - s.peak_at > 0.8 {
                    s.peak = (s.peak - 40. * dt as f32).max(db);
                }
            }
        }
        if self.toast.as_ref().is_some_and(|t| now - t.at > 2.82) {
            self.toast = None;
        }
        if self
            .closing_popup
            .as_ref()
            .is_some_and(|closing| now - closing.at >= closing.duration)
        {
            self.closing_popup = None;
        }
        if now - self.page_at > 0.5 {
            self.page_outgoing = None;
        }
        if let Some(d) = self
            .drag
            .as_ref()
            .filter(|d| {
                d.touch
                    && !d.moved
                    && now - d.started >= 0.5
                    && !self.node(d.id).is_some_and(|n| n.w.reorderable)
            })
            .cloned()
        {
            self.events.push(Event::Context(d.id, d.last));
            if self.node(d.id).is_some_and(|n| n.w.range().is_some()) {
                self.open(Overlay::Menu {
                    position: d.last,
                    items: vec!["MIDI learn".into()],
                    owner: Some(d.id),
                });
            }
            self.drag = None;
        }
    }
    pub fn needs_frame(&self) -> bool {
        let now = self.clock.now();
        if self.clock.paused {
            return false;
        }
        self.reorder_scroll_speed() != 0.
            || self.scroll.velocity.abs() > 0.1
            || self.scroll.offset < -0.1
            || self.scroll.offset > self.scroll.max + 0.1
            || (now - self.scroll_at < 1.0)
            || self.theme_at + 0.2 > now
            || self.page_at + 0.65 > now
            || self.states.values().any(|s| {
                s.value.active(now)
                    || s.choice_offset.active(now)
                    || now - s.hit_at < 0.3
                    || now - s.live_at < if self.theme.reduce_motion { 0.1 } else { 0.4 }
                    || s.reorder.is_some_and(|(_, t)| t.active(now))
                    || s.press.active(now)
                    || now - s.word_at < 0.17
                    || s.learn
                    || now - s.bound_at < 0.36
            })
            || self
                .focus_rect
                .iter()
                .any(|t| self.keyboard_focus && t.active(now))
            || self.toast.is_some()
            || self.closing_popup.is_some()
            || self
                .popup
                .as_ref()
                .is_some_and(|p| self.keyboard_focus && p.candidate.active(now))
            || self.popup.as_ref().is_some_and(|p| {
                now - p.at
                    < if matches!(&p.kind,Overlay::Picker{options,..} if options.len()>8) {
                        0.65
                    } else {
                        0.45
                    }
            })
            || self.drag.as_ref().is_some_and(|d| d.touch && !d.moved)
            || self
                .states
                .values()
                .any(|s| s.hover_since.is_some_and(|t| now - t < 0.7))
            || self
                .nodes
                .iter()
                .filter(|n| matches!(n.w.kind, Kind::Tile { .. }))
                .enumerate()
                .any(|(i, n)| {
                    now - self.states[&n.w.id].appeared
                        < if self.theme.reduce_motion {
                            0.1
                        } else {
                            0.4 + i as f64 * 0.03
                        }
                })
            || self
                .nodes
                .iter()
                .any(|n| matches!(n.w.kind, Kind::Progress { value: None }))
            || self
                .states
                .values()
                .any(|s| s.peak > -60. && now - s.peak_at < 2.4)
    }
    /// Next timer boundary: a focused caret sleeps between hard blink edges.
    pub fn next_wakeup(&self) -> Option<f64> {
        if !self.window_focused || self.clock.paused {
            return None;
        }
        let now = self.clock.now();
        let caret = self.text_focused().then(|| 0.53 - now.rem_euclid(0.53));
        let live = self
            .states
            .iter()
            .filter(|(id, _)| {
                self.hover != Some(**id) && self.drag.as_ref().is_none_or(|d| d.id != **id)
            })
            .map(|(_, s)| s.live_due - now)
            .filter(|v| v.is_finite())
            .map(|v| v.max(0.001))
            .min_by(f64::total_cmp);
        match (caret, live) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
    pub fn ime_cursor_rect(&self) -> Option<Rect> {
        let n = self.focus.and_then(|id| self.node(id))?;
        let editor = self.states.get(&n.w.id)?.editor.as_ref()?;
        let (x, y) = editor.cursor_position()?;
        let b = input_text_bounds(&n);
        Some(Rect::new(
            b.x + x,
            b.y + y,
            2.,
            20. * self.theme.text_scale,
        ))
    }
    pub fn drag_restore_position(&self) -> Option<Point> {
        self.drag
            .as_ref()
            .and_then(|d| self.node(d.id))
            .and_then(|n| {
                matches!(n.w.kind, Kind::Knob { .. })
                    .then_some(Point::new(n.bounds.center().x, n.bounds.y + 36.))
            })
    }
    pub fn dragging(&self) -> bool {
        self.drag
            .as_ref()
            .and_then(|d| self.node(d.id))
            .is_some_and(|n| n.w.range().is_some())
    }
    pub fn focused_single_line_input(&self) -> Option<Id> {
        if self.popup.is_some() {
            return None;
        }
        let id = self.focus?;
        let node = self.node(id)?;
        if node.w.disabled || !matches!(node.w.kind, Kind::Input { multiline: false, read_only: false, .. }) {
            return None;
        }
        self.states.get(&id)?.editor.as_ref()?.preedit.is_empty().then_some(id)
    }
    pub fn text_focused(&self) -> bool {
        if matches!(
            self.popup.as_ref().map(|p| &p.kind),
            Some(Overlay::CommandPalette { .. })
        ) {
            return true;
        }
        self.focus
            .and_then(|id| self.states.get(&id))
            .is_some_and(|s| s.editor.is_some())
    }
    /// Resolved bounds and effective clip for custom painting in a keyed tree.
    pub fn widget_geometry(&self, id: Id) -> Option<(Rect, Rect)> {
        self.nodes
            .iter()
            .find(|n| n.w.id == id)
            .map(|n| (n.bounds, n.clip))
    }
    pub fn scene(&self) -> Scene {
        let mut scene = Scene::default();
        let theme = self.current_theme();
        let now = self.clock.now();
        let lifted = self
            .drag
            .as_ref()
            .filter(|d| d.moved)
            .and_then(|d| self.node(d.id).filter(|n| n.w.reorderable));
        for (index, n) in self.nodes.iter().enumerate() {
            if lifted.as_ref().is_some_and(|drag| drag.w.id == n.w.id) {
                continue;
            }
            let start = scene.draws.len();
            self.paint_node(&mut scene, n, &theme);
            if now - self.page_at < 0.65 {
                let t = crate::animation::feather(now - self.page_at, index, theme.reduce_motion);
                scene.transform_since(start, t, Point::new(n.bounds.x, n.bounds.center().y));
            }
        }
        if let Some(n) = lifted {
            self.paint_node(&mut scene, &n, &theme);
        }
        if let Some(old) = &self.page_outgoing {
            let elapsed = now - self.page_at;
            let t = Curve::InExpo.sample((elapsed / 0.25).clamp(0., 1.)) as f32;
            let mut old = old.clone();
            old.transform_since(
                0,
                crate::animation::turnstile(t, self.page_back, true, theme.reduce_motion),
                Point::new(self.viewport.x, self.viewport.center().y),
            );
            if elapsed < 0.25 {
                old.draws.append(&mut scene.draws);
                scene = old;
            }
        }
        if self.keyboard_focus
            && self.popup.is_none()
            && self.closing_popup.is_none()
            && self.focus.is_some()
        {
            let v = self.focus_rect.map(|t| t.sample(now).0 as f32);
            scene.stroke(
                Rect::new(v[0], v[1], v[2], v[3]),
                2.,
                theme.accent,
                self.viewport,
            );
        }
        if let Some(closing) = &self.closing_popup {
            let p = &closing.popup;
            if matches!(p.kind, Overlay::Picker { .. }) && self.viewport.w >= 720. {
                self.paint_desktop_picker(&mut scene, p, &theme, Some(closing));
            } else {
                let start = scene.draws.len();
                self.paint_popup(&mut scene, p, &theme);
                let f = Curve::InExpo.sample(((now - closing.at) / closing.duration).clamp(0., 1.))
                    as f32;
                for (index, draw) in scene.draws[start..].iter_mut().enumerate() {
                    draw.transform.opacity *= 1. - f;
                    if index > 0 && !theme.reduce_motion {
                        draw.transform.y += 24. * f;
                    }
                }
            }
        }
        if let Some(p) = &self.popup {
            self.paint_popup(&mut scene, p, &theme);
        }
        if let Some(toast) = &self.toast {
            let age = now - toast.at;
            let opacity = if age < 0.16 {
                (age / 0.16) as f32
            } else if age > 2.66 {
                ((2.82 - age) / 0.16) as f32
            } else {
                1.
            };
            let r = Rect::new(
                0.,
                if theme.reduce_motion {
                    0.
                } else {
                    -8. * (1. - opacity)
                },
                self.viewport.w,
                48.,
            );
            scene.rect(r, theme.surface.alpha(opacity), self.viewport);
            scene.stroke(r, 1., theme.line.alpha(opacity), self.viewport);
            scene.text(
                r.inset(12.),
                &toast.text,
                TypeRole::Body,
                theme.fg.alpha(opacity),
                self.viewport,
            );
        }
        if self.popup.is_none()
            && self.drag.is_none()
            && let Some(n) = self.hover.and_then(|id| self.node(id))
            && let Some(text) = self.tooltip_text(&n)
            && let Some(at) = self.states[&n.w.id].hover_since
        {
            let elapsed = now - at - 0.6;
            if elapsed >= 0. {
                let a = (elapsed / 0.1).clamp(0., 1.) as f32;
                let w = (text.chars().count() as f32 * 6.5 + 24.).min(self.viewport.w - 16.);
                let anchor = n.bounds;
                let r = Rect::new(
                    anchor.x.min(self.viewport.w - w - 8.).max(8.),
                    (anchor.bottom() + 8.).min(self.viewport.h - 40.),
                    w,
                    32.,
                );
                scene.rect(r, theme.surface.alpha(a), self.viewport);
                scene.stroke(r, 1., theme.line.alpha(a), self.viewport);
                scene.text(
                    r.inset(8.),
                    &text,
                    TypeRole::Caption,
                    theme.fg.alpha(a),
                    self.viewport,
                );
            }
        }
        if let Some(bounds) = self.scroll_bounds.filter(|_| self.scroll.max > 0.) {
            let edge = self.pointer.x > bounds.right() - 12. && bounds.contains(self.pointer);
            let age = now - self.scroll_at;
            let alpha = if edge {
                1.
            } else if age < 0.12 {
                (age / 0.12) as f32
            } else if age < 0.8 {
                1.
            } else {
                ((1. - age) / 0.2).clamp(0., 1.) as f32
            };
            if alpha > 0. {
                let height = (bounds.h * bounds.h / (bounds.h + self.scroll.max)).max(24.);
                let y = bounds.y
                    + (bounds.h - height) * (self.scroll.offset / self.scroll.max).clamp(0., 1.);
                scene.rect(
                    Rect::new(
                        bounds.right() - if edge { 8. } else { 2. },
                        y,
                        if edge { 8. } else { 2. },
                        height,
                    ),
                    theme.line_strong.alpha(alpha),
                    self.viewport,
                );
            }
        }
        self.paint_debug(&mut scene, &theme);
        scene
    }
    fn reorder_scroll_speed(&self) -> f32 {
        let Some(d) = self.drag.as_ref().filter(|d| d.moved) else {
            return 0.;
        };
        if !self.node(d.id).is_some_and(|n| n.w.reorderable) {
            return 0.;
        }
        let Some(bounds) = self.scroll_bounds.filter(|r| r.contains(d.start)) else {
            return 0.;
        };
        let speed = if self.pointer.y < bounds.y + 40. {
            -(bounds.y + 40. - self.pointer.y) * 8.
        } else if self.pointer.y > bounds.bottom() - 40. {
            (self.pointer.y - (bounds.bottom() - 40.)) * 8.
        } else {
            0.
        };
        if (speed < 0. && self.scroll.offset <= 0.)
            || (speed > 0. && self.scroll.offset >= self.scroll.max)
        {
            0.
        } else {
            speed.clamp(-320., 320.)
        }
    }
    fn reorder_at(&mut self, drag: &mut Drag, p: Point) {
        let Some(owner) = self.node(drag.id) else {
            return;
        };
        let target = self
            .nodes
            .iter()
            .filter(|n| {
                n.parent == owner.parent
                    && n.w.reorderable
                    && n.w.interactive()
                    && n.w.id != drag.id
            })
            .find(|n| {
                n.bounds.contains(p) && n.clip.contains(p) && {
                    let vertical = (n.bounds.center().y - owner.bounds.center().y).abs()
                        > (n.bounds.center().x - owner.bounds.center().x).abs();
                    let (point, center, own) = if vertical {
                        (p.y, n.bounds.center().y, owner.bounds.center().y)
                    } else {
                        (p.x, n.bounds.center().x, owner.bounds.center().x)
                    };
                    if center > own {
                        point >= center
                    } else {
                        point <= center
                    }
                }
            })
            .map(|n| n.w.id);
        if let Some(before) = target
            && drag.reorder_target != Some(before)
        {
            self.events.push(Event::Reorder {
                item: drag.id,
                before,
            });
        }
        drag.reorder_target = target;
    }
    fn land_reorder(&mut self, drag: &Drag, p: Point) {
        let from = drag
            .origin
            .translate(p.x - drag.start.x, p.y - drag.start.y);
        if let Some(state) = self.states.get_mut(&drag.id) {
            state.reorder = Some((
                from,
                Tween::new(
                    0.,
                    1.,
                    self.clock.now(),
                    if self.theme.reduce_motion { 0.1 } else { 0.2 },
                    Curve::OutExpo,
                ),
            ));
        }
    }
    fn choice_clip(&self, n: &Node) -> Rect {
        n.clip.intersect(n.bounds)
    }
    fn reveal_choice(&mut self, id: Id, index: usize) {
        let Some(node) = self
            .node(id)
            .filter(|n| matches!(n.w.kind, Kind::Choice { .. }))
        else {
            return;
        };
        let s = self.states.get_mut(&id).unwrap();
        let target = choice_reveal_offset(
            &s.choice_widths,
            index,
            24. * self.theme.text_scale,
            node.bounds.w,
            s.choice_offset.target,
        );
        s.choice_offset.retarget(
            target as f64,
            self.clock.now(),
            if self.theme.reduce_motion { 0. } else { 0.18 },
            Curve::OutExpo,
        );
    }
    fn pan_choice(&mut self, id: Id, delta: f32) {
        let Some(n) = self.node(id) else { return };
        let spans = self.choice_spans(&n);
        if let (Some(first), Some(last)) = (spans.first(), spans.last()) {
            let max = (last.right() - first.x - n.bounds.w).max(0.);
            let current = n.bounds.x - first.x;
            let value = (current + delta).clamp(0., max) as f64;
            self.states.get_mut(&id).unwrap().choice_offset =
                Tween::new(value, value, self.clock.now(), 0., Curve::Linear);
        }
    }
    fn tooltip_text(&self, n: &Node) -> Option<String> {
        if let Kind::ColorPicker { picker, .. } = &n.w.kind {
            let position = self.states[&n.w.id].value.sample(self.clock.now()).0;
            return picker
                .hit(n.bounds, position, self.pointer)
                .map(|i| picker.schemes[i].description());
        }
        n.w.tooltip.clone()
    }
    fn choice_spans(&self, n: &Node) -> Vec<Rect> {
        let Kind::Choice { .. } = &n.w.kind else {
            return vec![];
        };
        let Some(s) = self.states.get(&n.w.id) else {
            return vec![];
        };
        let widths = &s.choice_widths;
        let mut x = n.bounds.x;
        let mut spans: Vec<_> = widths
            .iter()
            .map(|width| {
                let r = Rect::new(x, n.bounds.y, *width, n.bounds.h);
                x += width + 24. * self.theme.text_scale;
                r
            })
            .collect();
        let offset = s.choice_offset.sample(self.clock.now()).0 as f32;
        for r in &mut spans {
            r.x -= offset;
        }
        spans
    }
    fn paint_node(&self, scene: &mut Scene, n: &Node, t: &Theme) {
        let Some(s) = self.states.get(&n.w.id) else {
            return;
        };
        if t.reduce_motion && s.value.active(self.clock.now()) {
            let f = ((self.clock.now() - s.value.start) / 0.1).clamp(0., 1.) as f32;
            let start = scene.draws.len();
            self.paint_node_value(scene, n, t, Some(s.value.from));
            for d in &mut scene.draws[start..] {
                d.transform.opacity *= 1. - f;
            }
            let start = scene.draws.len();
            self.paint_node_value(scene, n, t, Some(s.value.target));
            for d in &mut scene.draws[start..] {
                d.transform.opacity *= f;
            }
        } else {
            self.paint_node_value(scene, n, t, None);
        }
    }
    fn paint_node_value(
        &self,
        scene: &mut Scene,
        n: &Node,
        t: &Theme,
        override_value: Option<f64>,
    ) {
        let Some(s) = self.states.get(&n.w.id) else {
            return;
        };
        let r = n.bounds;
        let clip = n.clip;
        let now = self.clock.now();
        let value = override_value.unwrap_or_else(|| s.value.sample(now).0);
        let press = s.press.sample(now).0 as f32;
        let hover = self.hover == Some(n.w.id);
        let focus = self.focus == Some(n.w.id);
        let disabled = n.w.disabled;
        let fg = if disabled { t.fg3 } else { t.fg };
        let secondary = if disabled { t.fg3 } else { t.fg2 };
        let accent = if disabled { t.fg3 } else { t.accent };
        let outline = if disabled {
            t.line
        } else if hover {
            t.fg
        } else {
            t.line_strong
        };
        let text_scale = t.text_scale;
        let start = scene.draws.len();
        let lifted = self
            .drag
            .as_ref()
            .is_some_and(|d| d.id == n.w.id && d.moved)
            && n.w.reorderable;
        if lifted {
            scene.rect(r, t.bg, clip);
        }
        match &n.w.kind {
            Kind::Group => {}
            Kind::Custom => {
                if let Some(plot) = &n.w.plot {
                    self.paint_plot(scene, n, t, plot, s);
                }
            }
            Kind::Label { role } => {
                if n.w.rule {
                    scene.rect(Rect::new(r.x, r.center().y, r.w, 1.), t.line_strong, clip);
                    return;
                }
                let text = if matches!(
                    role,
                    TypeRole::Display | TypeRole::Title | TypeRole::Heading
                ) {
                    n.w.label.to_lowercase()
                } else {
                    n.w.label.clone()
                };
                let b = if matches!(role, TypeRole::Display | TypeRole::Title) {
                    r.translate(-0.06 * role.style().size, 0.)
                } else {
                    r
                };
                scene.text(
                    b,
                    text,
                    *role,
                    if matches!(role, TypeRole::Label | TypeRole::Caption) {
                        secondary
                    } else {
                        fg
                    },
                    clip,
                );
            }
            Kind::Toggle { .. } => {
                scene.text(
                    Rect::new(r.x, r.y + 8., r.w - 80., 20. * text_scale),
                    &n.w.label,
                    TypeRole::Body,
                    secondary,
                    clip,
                );
                let elapsed = if override_value.is_some() {
                    1.
                } else {
                    now - s.word_at
                };
                let word = if override_value.is_some() {
                    value >= 0.5
                } else {
                    s.word
                };
                let incoming = if word { "On" } else { "Off" };
                let outgoing = if word { "Off" } else { "On" };
                let word_bounds = Rect::new(r.x, r.y + 32., r.w - 80., 28. * text_scale);
                if (0. ..0.17).contains(&elapsed) {
                    let out = (1. - elapsed / 0.09).clamp(0., 1.) as f32;
                    let inc = ((elapsed - 0.04) / 0.12).clamp(0., 1.) as f32;
                    scene.text(
                        word_bounds
                            .translate(0., if t.reduce_motion { 0. } else { 6. * (1. - out) }),
                        outgoing,
                        TypeRole::Value,
                        fg.alpha(out),
                        clip,
                    );
                    scene.text(
                        word_bounds.translate(
                            0.,
                            if t.reduce_motion {
                                0.
                            } else {
                                -6. * (1. - inc)
                            },
                        ),
                        incoming,
                        TypeRole::Value,
                        fg.alpha(inc),
                        clip,
                    );
                } else {
                    scene.text(word_bounds, incoming, TypeRole::Value, fg, clip);
                }
                let track = toggle_track(r);
                let progress = value.clamp(0., 1.) as f32;
                scene.stroke(
                    track,
                    2.,
                    if disabled {
                        outline
                    } else {
                        outline.mix(accent, progress)
                    },
                    clip,
                );
                if progress > 0. && !disabled {
                    // Both endpoints must be continuous. Using the thumb's center
                    // leaves a 12px cap that pops in/out when the tween starts/ends.
                    // Keep the thumb's travel/timing and wipe the full track extent.
                    scene.rect(
                        Rect::new(track.x, track.y, track.w * progress, track.h),
                        accent,
                        clip,
                    );
                }
                if press > 0. && !disabled {
                    scene.rect(track.inset(2.), t.accent.alpha(0.25 * press), clip);
                }
                let width = 12. + 4. * press;
                let x =
                    track.x + 6. + 28. * progress - if progress > 0.5 { width - 12. } else { 0. };
                scene.rect(
                    Rect::new(x, track.y - 4., width, 28.),
                    if disabled { t.fg3 } else { fg },
                    clip,
                );
            }
            Kind::Slider {
                min,
                max,
                bipolar,
                vertical,
                ..
            } => {
                let p = ((value - min) / (max - min).max(f64::EPSILON)).clamp(0., 1.);
                let track = slider_track(n);
                let coordinate = slider_coordinate(n, p);
                let zero = if *bipolar {
                    ((-min) / (max - min)).clamp(0., 1.)
                } else {
                    0.
                };
                let origin = slider_coordinate(n, zero);
                let readout = if s.learn {
                    "…".into()
                } else {
                    n.w.format_value
                        .map_or_else(|| format_value(value), |f| f(value))
                };
                if *vertical {
                    scene.text(
                        Rect::new(r.x, r.y, r.w, 20. * text_scale),
                        &n.w.label,
                        TypeRole::Label,
                        secondary,
                        clip,
                    );
                    scene.text(
                        Rect::new(r.x, r.bottom() - 24. * text_scale, r.w, 20. * text_scale),
                        readout,
                        TypeRole::MonoValue,
                        if press > 0. || s.learn { accent } else { fg },
                        clip,
                    );
                    scene.rect(Rect::new(track.x - 1., track.y, 2., track.h), outline, clip);
                    scene.rect(
                        Rect::new(
                            track.x - 3.,
                            coordinate.min(origin),
                            6.,
                            (coordinate - origin).abs(),
                        ),
                        accent,
                        clip,
                    );
                    scene.rect(
                        Rect::new(
                            track.x - 14.,
                            coordinate - (12. + 4. * press) / 2.,
                            28.,
                            12. + 4. * press,
                        ),
                        fg,
                        clip,
                    );
                } else {
                    let compact = r.w < 160. * text_scale;
                    scene.text(
                        Rect::new(
                            r.x,
                            r.y,
                            if compact { r.w } else { r.w - 88. * text_scale },
                            20. * text_scale,
                        ),
                        &n.w.label,
                        TypeRole::Label,
                        secondary,
                        clip,
                    );
                    let value_bounds = if compact {
                        Rect::new(r.x, r.y + 64., r.w, 20. * text_scale)
                    } else {
                        Rect::new(
                            r.right() - 72. * text_scale,
                            r.y,
                            72. * text_scale,
                            20. * text_scale,
                        )
                    };
                    scene.text(
                        value_bounds,
                        readout,
                        TypeRole::MonoValue,
                        if press > 0. || s.learn { accent } else { fg },
                        clip,
                    );
                    scene.rect(Rect::new(track.x, track.y - 1., track.w, 2.), outline, clip);
                    scene.rect(
                        Rect::new(
                            coordinate.min(origin),
                            track.y - 3.,
                            (coordinate - origin).abs(),
                            6.,
                        ),
                        accent,
                        clip,
                    );
                    scene.rect(
                        Rect::new(
                            coordinate - (12. + 4. * press) / 2.,
                            track.y - 14.,
                            12. + 4. * press,
                            28.,
                        ),
                        fg,
                        clip,
                    );
                }
            }
            Kind::Knob { min, max, .. } => {
                let p = ((value - min) / (max - min).max(f64::EPSILON)).clamp(0., 1.) as f32;
                let arc = Rect::new(r.center().x - 28., r.y + 8., 56., 56.);
                let angle = std::f32::consts::PI * 0.75;
                let sweep = std::f32::consts::PI * 1.5;
                scene.arc(
                    arc,
                    angle,
                    sweep,
                    2.,
                    if hover { t.line_strong } else { t.line },
                    clip,
                );
                scene.arc(arc, angle, sweep * p, 4. + 2. * press, accent, clip);
                let a = angle + sweep * p;
                let center = arc.center();
                scene.push(
                    Primitive::Line {
                        from: Point::new(center.x + a.cos() * 21., center.y + a.sin() * 21.),
                        to: Point::new(center.x + a.cos() * 27., center.y + a.sin() * 27.),
                        width: 2.,
                        color: fg,
                    },
                    clip,
                );
                let text = if s.learn {
                    "…".into()
                } else {
                    n.w.format_value
                        .map_or_else(|| format_value(value), |f| f(value))
                };
                let width = text.chars().count() as f32 * 8.4 * text_scale;
                scene.text(
                    Rect::new(
                        center.x - width / 2.,
                        center.y - 10. * text_scale,
                        width + 4.,
                        24. * text_scale,
                    ),
                    text,
                    TypeRole::MonoValue,
                    if s.learn { accent } else { fg },
                    clip,
                );
                scene.text(
                    Rect::new(arc.x, r.y + 72., r.right() - arc.x, 16. * text_scale),
                    &n.w.label,
                    TypeRole::Label,
                    secondary,
                    clip,
                );
            }
            Kind::Button { style } => {
                match style {
                    ButtonStyle::Primary => scene.rect(
                        r,
                        if disabled {
                            t.line
                        } else if press > 0. {
                            t.accent_press
                        } else if hover {
                            t.accent.mix(Color::hex(0xffffff), 0.1)
                        } else {
                            accent
                        },
                        clip,
                    ),
                    ButtonStyle::Secondary => scene.stroke(r, 2., outline, clip),
                    ButtonStyle::SelectedTab => {
                        scene.rect(r, t.surface, clip);
                        scene.rect(Rect::new(r.x, r.bottom() - 2., r.w, 2.), accent, clip);
                    },
                    ButtonStyle::Text => {
                        if hover || focus && self.keyboard_focus {
                            scene.rect(Rect::new(r.x, r.bottom() - 2., r.w, 2.), accent, clip);
                        }
                    }
                }
                let role = if *style == ButtonStyle::Text || r.h < 36. {
                    TypeRole::Body
                } else {
                    TypeRole::Value
                };
                let color = if *style == ButtonStyle::Primary && !disabled { t.on_accent } else { fg };
                let start = if *style == ButtonStyle::Text { 0. } else if r.h < 36. { 10. } else { 16. };
                let end = if *style == ButtonStyle::Text { 0. } else if r.h < 36. { 6. } else { 8. };
                let mut x = r.x + start;
                let content = clip.intersect(r);
                if let Some(icon) = n.w.toolbar_icon {
                    let icon_x = if n.w.toolbar_icon_only { r.x + (r.w - 16.) / 2. } else { x };
                    icon.paint(scene, Rect::new(icon_x, r.y + (r.h - 16.) / 2., 16., 16.), color, content);
                    x += 22.;
                }
                let width = (r.right() - end - x).max(0.);
                if width > 0. && !n.w.toolbar_icon_only {
                    scene.text(
                        Rect::new(x, r.y + (r.h - role.style().line * text_scale) / 2., width, role.style().line * text_scale),
                        &n.w.label, role, color, content,
                    );
                }
            }
            Kind::Input {
                multiline, error, read_only, value, ..
            } => {
                let b = input_rect(n);
                if !multiline {
                    scene.text(
                        Rect::new(r.x, r.y, r.w, 16. * text_scale),
                        &n.w.label,
                        TypeRole::Label,
                        secondary,
                        clip,
                    );
                    scene.stroke(
                        b,
                        2.,
                        if error.is_some() {
                            t.danger
                        } else if focus {
                            accent
                        } else {
                            outline
                        },
                        clip,
                    );
                }
                if let Some(e) = &s.editor {
                    let text_bounds = input_text_bounds(n);
                    let panel = if n.w.editor_gutter { t.surface } else { t.bg };
                    let clip_inside = clip.intersect(b.inset(4.));
                    let text_clip = if n.w.editor_gutter {
                        clip_inside.intersect(Rect::new(text_bounds.x, b.y, text_bounds.w + 4., b.h))
                    } else { clip_inside };
                    if n.w.editor_gutter {
                        let gutter_width = text_bounds.x - b.x - 10.;
                        scene.rect(b, panel, clip);
                        scene.rect(Rect::new(b.x, b.y, gutter_width, b.h), panel.mix(t.bg, 0.6), clip);
                        scene.rect(Rect::new(b.x + gutter_width, b.y, 1., b.h), t.line_strong, clip);
                        let gutter_clip = clip.intersect(b.inset(3.));
                        let cursor = e.editor.cursor().line;
                        e.editor.with_buffer(|buffer| {
                            for run in buffer.layout_runs() {
                                let number = (run.line_i + 1).to_string();
                                let current = focus && run.line_i == cursor;
                                if current {
                                    scene.rect(Rect::new(text_bounds.x, text_bounds.y + run.line_top,
                                        text_bounds.w, run.line_height), t.accent.alpha(0.055), text_clip);
                                }
                                let line_color = if current { accent } else { t.fg.mix(panel, 0.35) };
                                scene.text(
                                    Rect::new(b.x + gutter_width - 8. - number.len() as f32 * 8.4 * text_scale,
                                        text_bounds.y + run.line_top, gutter_width, run.line_height),
                                    number, TypeRole::MonoValue, line_color, gutter_clip,
                                );
                            }
                        });
                    }
                    if let Some((a, z)) = e.editor.selection_bounds() {
                        e.editor.with_buffer(|buffer| {
                            for run in buffer.layout_runs() {
                                if run.line_i < a.line || run.line_i > z.line {
                                    continue;
                                }
                                for (x, width) in run.highlight(a, z) {
                                    scene.rect(
                                        Rect::new(
                                            text_bounds.x + x - e.horizontal_scroll(),
                                            text_bounds.y + run.line_top,
                                            width,
                                            run.line_height,
                                        ),
                                        accent.alpha(0.4),
                                        text_clip,
                                    );
                                }
                            }
                        });
                    }
                    e.editor.with_buffer(|buffer| {
                        scene.push(
                            Primitive::ShapedText {
                                bounds: text_bounds,
                                buffer: std::sync::Arc::new(buffer.clone()),
                                color: fg,
                                source_spans: if !n.w.source_spans.is_empty() &&
                                    buffer.lines.iter().map(|line| line.text()).eq(value.split('\n')) {
                                    n.w.source_spans.clone()
                                } else {
                                    std::sync::Arc::default()
                                },
                                source_background: panel,
                            },
                            text_clip,
                        )
                    });
                    if focus && self.window_focused {
                        if let Some((x, y)) = e.cursor_position() {
                            let caret = Rect::new(
                                text_bounds.x + x,
                                text_bounds.y + y,
                                2.,
                                20. * text_scale,
                            );
                            if ((now / 0.53) as u64).is_multiple_of(2) {
                                scene.rect(caret, accent, text_clip);
                            }
                            if !e.preedit.is_empty() {
                                let width =
                                    (e.preedit.chars().count() as f32 * 9. * text_scale).max(8.);
                                scene.rect(
                                    Rect::new(caret.x, caret.y, width, 22. * text_scale),
                                    t.bg,
                                    text_clip,
                                );
                                scene.text(
                                    Rect::new(caret.x, caret.y, width, 22. * text_scale),
                                    &e.preedit,
                                    TypeRole::Body,
                                    fg,
                                    text_clip,
                                );
                                scene.rect(
                                    Rect::new(caret.x, caret.y + 20. * text_scale, width, 1.),
                                    accent,
                                    text_clip,
                                );
                            }
                        }
                        if !multiline && !read_only && !e.value().is_empty() {
                            scene.text(
                                Rect::new(b.right() - 28., b.y + 8., 24., 24.),
                                "×",
                                TypeRole::Value,
                                secondary,
                                clip,
                            );
                        }
                    }
                }
                if let Some(error) = error {
                    scene.text(
                        Rect::new(r.x, b.bottom() + 4., r.w, 16.),
                        error,
                        TypeRole::Caption,
                        t.danger,
                        clip,
                    );
                }
            }
            Kind::ListItem {
                selected,
                secondary: subtitle,
            } => {
                let progress = value.clamp(0., 1.) as f32;
                if progress > 0. {
                    scene.rect(
                        Rect::new(r.x, r.center().y - r.h * progress / 2., 4., r.h * progress),
                        accent,
                        clip,
                    );
                }
                let inset = if *selected { 12. } else { 0. };
                scene.text(
                    Rect::new(r.x + inset, r.y + 8., r.w - inset, 28. * text_scale),
                    &n.w.label,
                    TypeRole::Value,
                    fg.mix(t.accent_text(), value.clamp(0., 1.) as f32),
                    clip,
                );
                if !subtitle.is_empty() {
                    scene.text(
                        Rect::new(r.x + inset, r.y + 36., r.w - inset, 16. * text_scale),
                        subtitle,
                        TypeRole::Caption,
                        secondary,
                        clip,
                    );
                }
                if self
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.id == n.w.id && d.moved)
                {
                    scene.stroke(r, 1., t.line, clip);
                }
            }
            Kind::Picker { options, .. } => {
                let overlay_owns_row = self.viewport.w >= 720.
                    && (self.popup.as_ref().is_some_and(
                        |p| matches!(&p.kind,Overlay::Picker{owner,..} if *owner==n.w.id),
                    ) || !t.reduce_motion
                        && self.closing_popup.as_ref().is_some_and(
                            |c| matches!(&c.popup.kind,Overlay::Picker{owner,..} if *owner==n.w.id),
                        ));
                // The anchored overlay owns the value during its handoff. Suppress
                // the covered field to avoid ghost labels through a fading surface.
                if overlay_owns_row {
                    return;
                }
                if hover {
                    scene.stroke(r, 2., outline, clip);
                }
                let inset = PICKER_TEXT_INSET * text_scale;
                scene.text(
                    Rect::new(
                        r.x + inset,
                        r.y + 8. * text_scale,
                        (r.w - 2. * inset).max(0.),
                        20. * text_scale,
                    ),
                    &n.w.label,
                    TypeRole::Body,
                    secondary,
                    clip,
                );
                let text = options
                    .get(s.model.max(0.) as usize)
                    .map(String::as_str)
                    .unwrap_or("");
                scene.text(
                    picker_value_rect(r, text_scale),
                    text,
                    TypeRole::Value,
                    fg,
                    clip,
                );
            }
            Kind::ColorPicker { picker, .. } => {
                picker.paint(
                    scene,
                    crate::color_picker::PickerPaint {
                        bounds: r,
                        clip,
                        label: &n.w.label,
                        position: value,
                        selected: s.model as usize,
                        theme: t,
                        disabled,
                    },
                );
            }
            Kind::Choice { options, pivot, .. } => {
                let spans = self.choice_spans(n);
                let active = s.model.max(0.) as usize;
                for (i, (option, b)) in options.iter().zip(&spans).enumerate() {
                    scene.text(
                        *b,
                        if *pivot {
                            option.to_lowercase()
                        } else {
                            option.clone()
                        },
                        if *pivot {
                            TypeRole::Title
                        } else {
                            TypeRole::Body
                        },
                        if i == active {
                            fg
                        } else if *pivot {
                            t.fg3
                        } else {
                            secondary
                        },
                        self.choice_clip(n),
                    );
                }
                if !pivot && !spans.is_empty() {
                    let position = value.clamp(0., (spans.len() - 1) as f64);
                    let a = position.floor() as usize;
                    let b = position.ceil() as usize;
                    let underline = spans[a].lerp(spans[b], position.fract() as f32);
                    scene.rect(
                        Rect::new(underline.x, r.bottom() - 2., underline.w, 2.),
                        accent,
                        clip,
                    );
                }
            }
            Kind::Tile {
                value: primary,
                active,
            } => {
                let value = if s.live_secondary {
                    n.w.live_tile.as_ref().map_or(primary, |l| &l.secondary)
                } else {
                    primary
                };
                let pulse = (1. - ((now - s.hit_at) / 0.3)).clamp(0., 1.) as f32;
                if *active {
                    scene.rect(r, accent, clip);
                } else {
                    scene.stroke(r, 1., t.line, clip);
                }
                if !*active && pulse > 0. {
                    scene.rect(r, accent.alpha(pulse), clip);
                }
                let c = if *active {
                    t.on_accent
                } else {
                    fg.mix(t.on_accent, pulse)
                };
                let compact = r.h < 64. * text_scale;
                let padding = if compact { 8. } else { 12. };
                let role = if compact {
                    TypeRole::Value
                } else if r.h >= 160. * text_scale {
                    TypeRole::PixelDisplay
                } else {
                    TypeRole::MonoLarge
                };
                let (value_bounds, label_bounds) = if compact {
                    let vw = (value.chars().count() as f32 * 12. * text_scale)
                        .min((r.w - padding * 2.) * 0.45);
                    (
                        Rect::new(
                            r.x + padding,
                            r.center().y - 12. * text_scale,
                            vw,
                            24. * text_scale,
                        ),
                        Rect::new(
                            r.x + padding + vw + 8.,
                            r.center().y - 8. * text_scale,
                            (r.w - padding * 2. - vw - 8.).max(0.),
                            16. * text_scale,
                        ),
                    )
                } else {
                    let label_y = r.bottom() - 24. * text_scale;
                    (
                        Rect::new(
                            r.x + padding,
                            r.y + 8.,
                            (r.w - padding * 2.).max(0.),
                            (label_y - 8. - (r.y + 8.))
                                .max(0.)
                                .min(role.style().line * text_scale),
                        ),
                        Rect::new(
                            r.x + padding,
                            label_y,
                            (r.w - padding * 2.).max(0.),
                            16. * text_scale,
                        ),
                    )
                };
                scene.text(value_bounds, value, role, c, clip);
                scene.text(
                    label_bounds,
                    &n.w.label,
                    if compact {
                        TypeRole::Caption
                    } else {
                        TypeRole::Label
                    },
                    if *active { c } else { secondary },
                    clip,
                );
            }
            Kind::Meter { db, vertical } => {
                let level = ((db + 60.) / 60.).clamp(0., 1.);
                let peak = ((s.peak + 60.) / 60.).clamp(0., 1.);
                let b = if *vertical {
                    Rect::new(r.x, r.y, 4., r.h)
                } else {
                    Rect::new(r.x, r.y, r.w, 4.)
                };
                scene.rect(b, t.line, clip);
                let fill = if *vertical {
                    Rect::new(b.x, b.bottom() - b.h * level, b.w, b.h * level)
                } else {
                    Rect::new(b.x, b.y, b.w * level, b.h)
                };
                scene.rect(fill, accent, clip);
                let marker = if *vertical {
                    Rect::new(b.x, b.bottom() - b.h * peak, b.w, 2.)
                } else {
                    Rect::new(b.x + b.w * peak, b.y, 2., b.h)
                };
                scene.rect(marker, fg, clip);
                if *db > 0. {
                    scene.rect(
                        if *vertical {
                            Rect::new(b.x, b.y, b.w, 8.)
                        } else {
                            Rect::new(b.right() - 8., b.y, 8., b.h)
                        },
                        t.danger,
                        clip,
                    );
                }
            }
            Kind::Progress { value: progress } => {
                if progress.is_some() {
                    scene.rect(Rect::new(r.x, r.y + 1., r.w, 2.), t.line, clip);
                    scene.rect(
                        Rect::new(r.x, r.y, r.w * value.clamp(0., 1.) as f32, 4.),
                        accent,
                        clip,
                    );
                } else {
                    for i in 0..5 {
                        let phase = ((now - i as f64 * 0.16).rem_euclid(3.2) / 3.2) as f32;
                        let p = phase * phase * (3. - 2. * phase);
                        scene.rect(Rect::new(r.x + p * r.w, r.y, 4., 4.), accent, clip);
                    }
                }
            }
            Kind::IconButton { icon, expanded } => {
                let icon_start = scene.draws.len();
                let size = if r.w < 40. { 16. } else { 20. };
                icon.paint(
                    scene,
                    Rect::new(r.x + (r.w - size) / 2., r.y + (r.h - size) / 2., size, size),
                    if disabled {
                        t.fg3
                    } else if press > 0. {
                        accent
                    } else if hover {
                        fg
                    } else {
                        secondary
                    },
                    clip,
                );
                if !t.reduce_motion {
                    use crate::icons::Icon;
                    let mut tr = Transform::default();
                    if expanded.is_some() {
                        tr.rotate_z = match icon {
                            Icon::Plus => 45. * value as f32,
                            Icon::CaretUp
                            | Icon::CaretDown
                            | Icon::CaretLeft
                            | Icon::CaretRight => 180. * value as f32,
                            _ => 0.,
                        };
                    } else {
                        match icon {
                            Icon::ArrowUp | Icon::CaretUp => tr.y = -4. * press,
                            Icon::ArrowDown | Icon::CaretDown => tr.y = 4. * press,
                            Icon::ArrowLeft | Icon::CaretLeft => tr.x = -4. * press,
                            Icon::ArrowRight | Icon::CaretRight => tr.x = 4. * press,
                            _ => {}
                        }
                    }
                    scene.transform_since(icon_start, tr, r.center());
                    if matches!(icon, Icon::DotsThree | Icon::DotsThreeVertical) {
                        for draw in &mut scene.draws[icon_start..] {
                            if let Primitive::Triangle { points, .. } = &mut draw.primitive {
                                let horizontal = *icon == Icon::DotsThree;
                                let center = if horizontal {
                                    r.center().x
                                } else {
                                    r.center().y
                                };
                                let mid = points
                                    .iter()
                                    .map(|p| if horizontal { p.x } else { p.y })
                                    .sum::<f32>()
                                    / 3.;
                                let shift = if mid < center - 3. {
                                    -2. * press
                                } else if mid > center + 3. {
                                    2. * press
                                } else {
                                    0.
                                };
                                for p in points {
                                    if horizontal {
                                        p.x += shift
                                    } else {
                                        p.y += shift
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if (s.learn || now - s.bound_at < 0.36) && !disabled {
            if s.learn && !t.reduce_motion {
                let r = r.inset(-4.);
                let perimeter = 2. * (r.w + r.h);
                let point = |mut d: f32| {
                    d = d.rem_euclid(perimeter);
                    if d < r.w {
                        Point::new(r.x + d, r.y)
                    } else if d < r.w + r.h {
                        Point::new(r.right(), r.y + d - r.w)
                    } else if d < 2. * r.w + r.h {
                        Point::new(r.right() - (d - r.w - r.h), r.bottom())
                    } else {
                        Point::new(r.x, r.bottom() - (d - 2. * r.w - r.h))
                    }
                };
                let phase = (now as f32 * 24.).rem_euclid(10.);
                for i in 0..(perimeter / 10.).ceil() as usize {
                    let a = i as f32 * 10. + phase;
                    let b = (a + 6.).min(perimeter);
                    scene.push(
                        Primitive::Line {
                            from: point(a),
                            to: point(b),
                            width: 2.,
                            color: accent,
                        },
                        clip,
                    );
                }
            } else {
                let alpha = if s.learn {
                    1.
                } else {
                    ((0.36 - (now - s.bound_at)) / 0.12).clamp(0., 1.) as f32
                };
                scene.stroke(r.inset(-4.), 2., accent.alpha(alpha), clip);
            }
        }
        if let Some(cc) = s.cc {
            scene.text(
                Rect::new(r.x, r.bottom() + 4., r.w, 20.),
                format!("CC {cc}"),
                TypeRole::MonoValue,
                secondary,
                clip,
            );
        }
        if t.tilt
            && !t.reduce_motion
            && !disabled
            && matches!(
                n.w.kind,
                Kind::Button { .. } | Kind::Tile { .. } | Kind::ListItem { .. }
            )
        {
            let strength = if n.w.reorderable {
                0.25
            } else if matches!(n.w.kind, Kind::Tile { .. }) {
                0.5
            } else {
                1.
            };
            let transform = crate::animation::tilt(
                self.pointer,
                r,
                if lifted || s.reorder.is_some_and(|(_, tween)| tween.active(now)) {
                    0.
                } else {
                    press * strength
                },
            );
            scene.transform_since(start, transform, r.center());
        }
        if matches!(n.w.kind, Kind::Tile { .. }) {
            let index = self
                .nodes
                .iter()
                .filter(|node| matches!(node.w.kind, Kind::Tile { .. }))
                .position(|node| node.w.id == n.w.id)
                .unwrap_or(0);
            let elapsed = now - s.appeared;
            let f = if t.reduce_motion {
                (elapsed / 0.1).clamp(0., 1.) as f32
            } else {
                Curve::OutExpo.sample(((elapsed - index as f64 * 0.03) / 0.4).clamp(0., 1.)) as f32
            };
            let live = now - s.live_at;
            for draw in &mut scene.draws[start..] {
                draw.transform.opacity *= f;
                if !t.reduce_motion {
                    draw.transform.rotate_x += -12. * (1. - f);
                    draw.transform.y += 20. * (1. - f);
                }
                if live >= 0. && live < if t.reduce_motion { 0.1 } else { 0.4 } {
                    if t.reduce_motion {
                        draw.transform.opacity *= ((live - 0.05).abs() / 0.05) as f32;
                    } else {
                        draw.transform.rotate_x += if live < 0.2 {
                            -90. * Curve::InExpo.sample(live / 0.2) as f32
                        } else {
                            90. * (1. - Curve::OutExpo.sample((live - 0.2) / 0.2) as f32)
                        };
                    }
                }
            }
        }
        if lifted {
            let d = self.drag.as_ref().unwrap();
            scene.stroke(r, 1., t.line_strong, clip);
            for draw in &mut scene.draws[start..] {
                draw.transform.x += d.origin.x + self.pointer.x - d.start.x - r.x;
                draw.transform.y += d.origin.y + self.pointer.y - d.start.y - r.y;
                draw.transform.rotate_x = 0.;
                draw.transform.rotate_y = 0.;
                draw.transform.scale = 1.;
            }
        } else if let Some((from, tween)) = s.reorder.filter(|(_, tween)| tween.active(now)) {
            let f = tween.sample(now).0 as f32;
            for draw in &mut scene.draws[start..] {
                if t.reduce_motion {
                    draw.transform.opacity *= f;
                } else {
                    draw.transform.x += (from.x - r.x) * (1. - f);
                    draw.transform.y += (from.y - r.y) * (1. - f);
                }
            }
        }
    }
    fn picker_reveal_rect(&self, p: &Popup, now: f64) -> Rect {
        let (bounds, rows) = self.popup_geometry(p);
        let Overlay::Picker { selected, .. } = &p.kind else {
            return bounds;
        };
        if self.theme.reduce_motion {
            return bounds;
        }
        let from = rows
            .get(*selected)
            .copied()
            .unwrap_or(bounds)
            .inset(-PICKER_MENU_PADDING * self.theme.text_scale)
            .intersect(bounds);
        let f = Curve::OutExpo.sample(((now - p.at) / 0.22).clamp(0., 1.)) as f32;
        from.lerp(bounds, f)
    }
    fn paint_plot(
        &self,
        scene: &mut Scene,
        node: &Node,
        theme: &Theme,
        plot: &PlotData,
        state: &State,
    ) {
        let bounds = node.bounds;
        let clip = node.clip;
        scene.rect(bounds, theme.surface, clip);
        scene.stroke(bounds, 1., theme.line, clip);
        scene.text(
            Rect::new(bounds.x + 12., bounds.y + 7., bounds.w - 24., 22.),
            &node.w.label,
            TypeRole::Heading,
            theme.fg,
            clip,
        );
        let plot_rect = Rect::new(
            bounds.x + 54.,
            bounds.y + 40.,
            (bounds.w - 70.).max(1.),
            (bounds.h - 84.).max(1.),
        );
        let Some(geometry) = plot_geometry(node, state) else {
            return;
        };
        for tick in 0..=4 {
            let fraction = tick as f32 / 4.;
            let y = plot_rect.y + plot_rect.h * fraction;
            let value = geometry.y_max - (geometry.y_max - geometry.y_min) * fraction as f64;
            scene.push(
                Primitive::Line {
                    from: Point::new(plot_rect.x, y),
                    to: Point::new(plot_rect.right(), y),
                    width: 1.,
                    color: theme.line,
                },
                clip,
            );
            scene.text(
                Rect::new(bounds.x + 4., y - 8., 46., 16.),
                format!("{value:.2}"),
                TypeRole::Caption,
                theme.fg2,
                clip,
            );
        }
        scene.push(
            Primitive::Line {
                from: Point::new(plot_rect.x, plot_rect.y),
                to: Point::new(plot_rect.x, plot_rect.bottom()),
                width: 1.,
                color: theme.line_strong,
            },
            clip,
        );
        scene.push(
            Primitive::Line {
                from: Point::new(plot_rect.x, plot_rect.bottom()),
                to: Point::new(plot_rect.right(), plot_rect.bottom()),
                width: 1.,
                color: theme.line_strong,
            },
            clip,
        );

        let category_count = plot.series.first().map_or(0, |series| series.points.len());
        if category_count > 0 {
            let endpoints = [0, category_count - 1];
            for (position, index) in endpoints.into_iter().enumerate() {
                if position == 1 && endpoints[0] == index {
                    continue;
                }
                let x = map_plot_x(index as f64, geometry, plot_rect);
                let label = plot
                    .labels
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| (index + 1).to_string());
                scene.text(
                    Rect::new(x - 40., plot_rect.bottom() + 6., 80., 16.),
                    label,
                    TypeRole::Caption,
                    theme.fg2,
                    clip,
                );
            }
        }

        for (series_index, series) in plot.series.iter().enumerate() {
            let mut previous = None;
            for (point_index, (x, y)) in series.points.iter().enumerate() {
                let point = Point::new(
                    map_plot_x(*x, geometry, plot_rect),
                    map_plot_y(*y, geometry, plot_rect),
                );
                if plot.kind == PlotKind::Bar {
                    let slot = plot_rect.w / category_count.max(1) as f32;
                    let group_width = slot * 0.72;
                    let bar_width = group_width / plot.series.len().max(1) as f32;
                    let left = plot_rect.x
                        + slot * point_index as f32
                        + (slot - group_width) / 2.
                        + bar_width * series_index as f32;
                    let zero = map_plot_y(0., geometry, plot_rect);
                    scene.rect(
                        Rect::new(
                            left,
                            point.y.min(zero),
                            (bar_width - 1.).max(1.),
                            (point.y - zero).abs().max(1.),
                        ),
                        series.color,
                        clip,
                    );
                } else {
                    if plot.kind == PlotKind::Line
                        && let Some(previous) = previous
                    {
                        scene.push(
                            Primitive::Line {
                                from: previous,
                                to: point,
                                width: 2.,
                                color: series.color,
                            },
                            clip,
                        );
                    }
                    scene.rect(
                        Rect::new(point.x - 3., point.y - 3., 6., 6.),
                        series.color,
                        clip,
                    );
                    previous = Some(point);
                }
                if state.plot_hover == Some((series_index, point_index)) {
                    scene.stroke(
                        Rect::new(point.x - 7., point.y - 7., 14., 14.),
                        2.,
                        theme.accent,
                        clip,
                    );
                }
            }
            if plot.series.len() > 1 || !series.name.is_empty() {
                let column_width = (bounds.w - 24.) / plot.series.len() as f32;
                let legend_x = bounds.x + 12. + series_index as f32 * column_width;
                scene.rect(
                    Rect::new(legend_x, bounds.y + 28., 9., 9.),
                    series.color,
                    clip,
                );
                scene.text(
                    Rect::new(
                        legend_x + 14.,
                        bounds.y + 24.,
                        (column_width - 18.).max(16.),
                        18.,
                    ),
                    &series.name,
                    TypeRole::Caption,
                    theme.fg2,
                    clip,
                );
            }
        }
        if let Some((series_index, point_index)) = state.plot_hover
            && let Some(series) = plot.series.get(series_index)
            && let Some((x, y)) = series.points.get(point_index)
        {
            let x_label = plot
                .labels
                .get(point_index)
                .cloned()
                .unwrap_or_else(|| format!("{x:.2}"));
            scene.text(
                Rect::new(bounds.x + bounds.w - 190., bounds.y + 7., 178., 18.),
                format!("{} · {}: {:.3}", series.name, x_label, y),
                TypeRole::Caption,
                theme.accent,
                clip,
            );
        }
    }

    fn paint_desktop_picker(
        &self,
        scene: &mut Scene,
        p: &Popup,
        t: &Theme,
        closing: Option<&ClosingPopup>,
    ) {
        let Overlay::Picker {
            owner,
            bounds: field,
            options,
            selected,
            ..
        } = &p.kind
        else {
            return;
        };
        let now = self.clock.now();
        let (bounds, rows) =
            closing.map_or_else(|| self.popup_geometry(p), |c| (c.bounds, c.rows.clone()));
        let selected = closing.map_or(*selected, |c| c.selected);
        let closed_value =
            picker_value_rect(self.node(*owner).map_or(*field, |n| n.bounds), t.text_scale);
        let row_text = |row: Rect| {
            Rect::new(
                row.x + PICKER_TEXT_INSET * t.text_scale,
                row.y + (row.h - 24. * t.text_scale) / 2.,
                (row.w - 2. * PICKER_TEXT_INSET * t.text_scale).max(0.),
                24. * t.text_scale,
            )
        };
        let source = rows
            .get(selected)
            .copied()
            .map(row_text)
            .unwrap_or(closed_value);
        let open_alpha = Curve::OutExpo.sample(((now - p.at) / 0.12).clamp(0., 1.)) as f32;
        let (panel, alpha, dim_alpha, progress) = if let Some(c) = closing {
            let time = ((now - c.at) / c.duration).clamp(0., 1.);
            let progress = if t.reduce_motion {
                0.
            } else {
                Curve::OutExpo.sample(time) as f32
            };
            let row_height = PICKER_ROW_HEIGHT * t.text_scale;
            let padding = PICKER_MENU_PADDING * t.text_scale;
            let target = Rect::new(
                closed_value.x - PICKER_TEXT_INSET * t.text_scale,
                closed_value.y - (row_height - closed_value.h) / 2. - padding,
                closed_value.w + 2. * PICKER_TEXT_INSET * t.text_scale,
                row_height + 2. * padding,
            );
            (
                if t.reduce_motion {
                    bounds
                } else {
                    c.reveal.lerp(target, progress)
                },
                c.opacity * (1. - Curve::InExpo.sample(time) as f32),
                c.dim_opacity * (1. - Curve::OutExpo.sample(time) as f32),
                progress,
            )
        } else {
            (
                self.picker_reveal_rect(p, now),
                open_alpha,
                ((now - p.at) / 0.16).clamp(0., 1.) as f32,
                0.,
            )
        };
        scene.rect(
            self.viewport,
            Color::hex(0).alpha(if t.light { 0.4 } else { 0.6 } * dim_alpha),
            self.viewport,
        );
        scene.rect(panel, t.surface.alpha(alpha), self.viewport);
        scene.stroke(panel, 1., t.line.alpha(alpha), self.viewport);
        for (i, (text, row)) in options.iter().zip(&rows).enumerate() {
            if closing.is_some() && i == selected && !t.reduce_motion {
                continue;
            }
            let value = row_text(*row).translate(
                (closed_value.x - source.x) * progress,
                (closed_value.y - source.y) * progress,
            );
            scene.text(
                value,
                text,
                TypeRole::Value,
                if i == selected && closing.is_none() {
                    t.fg.mix(t.accent_text(), alpha)
                } else {
                    if i == selected { t.accent_text() } else { t.fg }.alpha(alpha)
                },
                panel,
            );
        }
        if closing.is_none() && self.keyboard_focus && !rows.is_empty() {
            let position = p.candidate.sample(now).0.clamp(0., (rows.len() - 1) as f64);
            let focus = rows[position.floor() as usize]
                .lerp(rows[position.ceil() as usize], position.fract() as f32)
                .inset(4. * t.text_scale);
            scene.stroke(focus, 2., t.accent.alpha(alpha), panel);
        }
        if let Some(c) = closing.filter(|_| !t.reduce_motion)
            && let Some(text) = options.get(selected)
        {
            // Carry the chosen text into the closed value. The underlying copy is
            // suppressed until this lands, avoiding double labels and a final pop.
            let color = t.fg.mix(t.accent_text(), c.opacity).mix(t.fg, progress);
            scene.text(
                source.lerp(closed_value, progress),
                text,
                TypeRole::Value,
                color,
                self.viewport,
            );
        }
    }
    fn paint_popup(&self, scene: &mut Scene, p: &Popup, t: &Theme) {
        if matches!(p.kind, Overlay::Picker { .. }) && self.viewport.w >= 720. {
            self.paint_desktop_picker(scene, p, t, None);
            return;
        }

        let age = self.clock.now() - p.at;
        let (b, rows) = self.popup_geometry(p);
        let is_menu = matches!(p.kind, Overlay::Menu { .. });
        let opacity = if is_menu {
            1.
        } else {
            (age / 0.16).clamp(0., 1.) as f32
        };
        if !is_menu {
            scene.rect(
                self.viewport,
                Color::hex(0).alpha(if t.light { 0.4 } else { 0.6 } * opacity),
                self.viewport,
            );
        }
        let start = scene.draws.len();
        scene.rect(b, t.surface, self.viewport);
        scene.stroke(b, 1., t.line, self.viewport);
        match &p.kind {
            Overlay::CommandPalette { query, commands } => {
                let left = Grid::new(self.viewport.w, self.viewport.h, t.text_scale).margin;
                scene.text(
                    Rect::new(left, 8., self.viewport.w - 2. * left, 16.),
                    "command",
                    TypeRole::Label,
                    t.fg2,
                    self.viewport,
                );
                let input = Rect::new(left, 32., self.viewport.w - left * 2., 40.);
                scene.stroke(input, 2., t.accent, self.viewport);
                scene.text(input.inset(8.), query, TypeRole::Body, t.fg, self.viewport);
                let labels = palette_matches(query, commands);
                for (i, (label, r)) in labels.iter().zip(rows).enumerate() {
                    scene.text(
                        r.inset(8.),
                        label,
                        TypeRole::Heading,
                        if i == p.selected {
                            t.accent_text()
                        } else {
                            t.fg
                        },
                        b,
                    );
                }
            }
            Overlay::Dialog {
                title,
                message,
                actions,
            } => {
                let x = Grid::new(self.viewport.w, self.viewport.h, t.text_scale).margin;
                scene.text(
                    Rect::new(x, b.y + 24., b.w - x * 2., 32.),
                    title.to_lowercase(),
                    TypeRole::Heading,
                    t.fg,
                    self.viewport,
                );
                scene.text(
                    Rect::new(x, b.y + 72., b.w - x * 2., 48.),
                    message,
                    TypeRole::Body,
                    t.fg,
                    self.viewport,
                );
                for (i, (text, r)) in actions.iter().zip(rows).enumerate() {
                    scene.text(
                        r.inset(8.),
                        text,
                        TypeRole::Body,
                        if p.selected == i {
                            t.accent_text()
                        } else {
                            t.fg
                        },
                        self.viewport,
                    );
                    if p.selected == i && self.keyboard_focus {
                        scene.stroke(r, 2., t.accent, self.viewport);
                    }
                }
            }
            Overlay::Menu { items, .. } => {
                for (i, (text, r)) in items.iter().zip(rows).enumerate() {
                    scene.text(
                        Rect::new(r.x + 12., r.y + 8., r.w - 24., 20.),
                        text,
                        TypeRole::Body,
                        if p.selected == i {
                            t.accent_text()
                        } else {
                            t.fg
                        },
                        self.viewport,
                    );
                }
            }
            Overlay::Picker {
                options, selected, ..
            } => {
                for (i, (text, r)) in options.iter().zip(rows).enumerate() {
                    let from = scene.draws.len();
                    let compact = self.viewport.w < 720.;
                    let text_bounds = if compact {
                        r.inset(8. * t.text_scale)
                    } else {
                        Rect::new(
                            r.x + PICKER_TEXT_INSET * t.text_scale,
                            r.y + (r.h - 24. * t.text_scale) / 2.,
                            (r.w - 2. * PICKER_TEXT_INSET * t.text_scale).max(0.),
                            24. * t.text_scale,
                        )
                    };
                    scene.text(
                        text_bounds,
                        text,
                        if compact {
                            TypeRole::Heading
                        } else {
                            TypeRole::Value
                        },
                        if *selected == i {
                            t.accent_text()
                        } else {
                            t.fg
                        },
                        b,
                    );
                    if self.keyboard_focus && p.selected == i {
                        scene.stroke(r.inset(4. * t.text_scale), 2., t.accent, b);
                    }
                    if self.viewport.w < 720. && !t.reduce_motion {
                        let f = Curve::OutExpo
                            .sample(((age - i as f64 * 0.03) / 0.22).clamp(0., 1.))
                            as f32;
                        scene.transform_since(
                            from,
                            Transform {
                                x: -40. * (1. - f),
                                opacity: f,
                                ..Default::default()
                            },
                            r.center(),
                        );
                    }
                }
            }
        }
        if !is_menu {
            let f = Curve::OutExpo
                .sample((age / if t.reduce_motion { 0.1 } else { 0.22 }).clamp(0., 1.))
                as f32;
            let transform = Transform {
                y: if t.reduce_motion
                    || matches!(p.kind, Overlay::Picker { .. }) && self.viewport.w >= 720.
                {
                    0.
                } else {
                    24. * (1. - f)
                },
                opacity: f,
                ..Default::default()
            };
            for draw in &mut scene.draws[start..] {
                draw.transform.y += transform.y;
                draw.transform.opacity *= transform.opacity;
            }
        }
    }
    fn paint_debug(&self, scene: &mut Scene, t: &Theme) {
        let b = self.viewport;
        if self.debug.grid {
            let g = Grid::new(b.w, b.h, t.text_scale);
            for i in 0..12 {
                let c = g.span(i, 1);
                scene.stroke(c, 1., t.accent.alpha(0.2), b);
            }
        }
        if self.debug.baselines {
            for y in (0..b.h as usize).step_by(4) {
                scene.rect(Rect::new(0., y as f32, b.w, 1.), t.accent.alpha(0.1), b);
            }
        }
        if self.debug.hit_areas {
            for n in &self.nodes {
                if n.w.interactive() {
                    scene.stroke(n.bounds, 1., t.accent.alpha(0.5), b);
                }
            }
        }
        if self.debug.timings {
            scene.rect(Rect::new(b.w - 240., 0., 240., 32.), t.surface, b);
            scene.text(
                Rect::new(b.w - 232., 8., 224., 20.),
                format!("{:.2} ms  {} nodes", self.frame_ms, self.nodes.len()),
                TypeRole::MonoValue,
                t.fg,
                b,
            );
        }
    }
    pub fn accessibility_tree(&self, scale: f64) -> accesskit::TreeUpdate {
        use accesskit::{Action, Node as ANode, NodeId, Role, Toggled, Tree, TreeId, TreeUpdate};
        let mut result = vec![];
        let mut children = vec![];
        if let Some(p) = &self.popup {
            let (_, rows) = self.popup_geometry(p);
            let labels = match &p.kind {
                Overlay::CommandPalette { query, commands } => palette_matches(query, commands),
                Overlay::Dialog { actions, .. } => actions.clone(),
                Overlay::Menu { items, .. } => items.clone(),
                Overlay::Picker { options, .. } => options.clone(),
            };
            for (i, (r, label)) in rows.into_iter().zip(labels).enumerate() {
                let id = NodeId(u64::MAX - i as u64);
                let mut n = ANode::new(Role::Button);
                n.set_label(label.clone());
                n.add_action(Action::Focus);
                n.add_action(Action::Click);
                n.set_bounds(accesskit::Rect::new(
                    r.x as f64 * scale,
                    r.y as f64 * scale,
                    r.right() as f64 * scale,
                    r.bottom() as f64 * scale,
                ));
                children.push(id);
                result.push((id, n));
            }
        } else {
            for item in &self.nodes {
                let w = &item.w;
                let s = &self.states[&w.id];
                if matches!(w.kind, Kind::Group)
                    || matches!(w.kind, Kind::Custom) && w.plot.is_none()
                {
                    continue;
                }
                let role = match w.kind {
                    Kind::Custom if w.plot.is_some() => Role::Image,
                    Kind::Toggle { .. } => Role::Switch,
                    Kind::Slider { .. } | Kind::Knob { .. } => Role::Slider,
                    Kind::Input {
                        multiline: true, ..
                    } => Role::MultilineTextInput,
                    Kind::Input { .. } => Role::TextInput,
                    Kind::Picker { .. } => Role::ComboBox,
                    Kind::Choice { .. } => Role::TabList,
                    Kind::ColorPicker { .. } => Role::RadioGroup,
                    Kind::ListItem { .. } => Role::ListBoxOption,
                    Kind::Meter { .. } => Role::Meter,
                    Kind::Progress { .. } => Role::ProgressIndicator,
                    Kind::Label { .. } => Role::Label,
                    _ => Role::Button,
                };
                let mut n = ANode::new(role);
                n.set_label(w.label.clone());
                let r = item.bounds;
                n.set_bounds(accesskit::Rect::new(
                    r.x as f64 * scale,
                    r.y as f64 * scale,
                    r.right() as f64 * scale,
                    r.bottom() as f64 * scale,
                ));
                if w.disabled {
                    n.set_disabled();
                } else if w.interactive() {
                    n.add_action(Action::Focus);
                    n.add_action(Action::Click);
                }
                if let Kind::Slider { vertical, .. } = w.kind {
                    n.set_orientation(if vertical {
                        accesskit::Orientation::Vertical
                    } else {
                        accesskit::Orientation::Horizontal
                    });
                }
                if let Some((min, max, step, _)) = w.range() {
                    n.set_numeric_value(s.model);
                    n.set_min_numeric_value(min);
                    n.set_max_numeric_value(max);
                    n.set_numeric_value_step(step);
                    n.add_action(Action::Increment);
                    n.add_action(Action::Decrement);
                    n.add_action(Action::SetValue);
                }
                match &w.kind {
                    Kind::Toggle { .. } => n.set_toggled(if s.model >= 0.5 {
                        Toggled::True
                    } else {
                        Toggled::False
                    }),
                    Kind::Input { read_only, .. } => {
                        if let Some(e) = &s.editor {
                            n.set_value(e.value());
                            if *read_only {
                                n.set_read_only();
                            } else {
                                n.add_action(Action::SetValue);
                            }
                        }
                    }
                    Kind::Picker { options, .. } => {
                        n.set_value(options.get(s.model as usize).cloned().unwrap_or_default());
                    }
                    Kind::ColorPicker { picker, .. } => {
                        let mut options = vec![];
                        for (i, scheme) in picker.schemes.iter().enumerate() {
                            let child_id = choice_accessibility_id(w.id, i);
                            let mut option = ANode::new(Role::RadioButton);
                            let mut label = scheme.description();
                            for color in scheme
                                .companions
                                .iter()
                                .take(picker.companions.get())
                                .flatten()
                            {
                                label.push_str(&format!(
                                    ", companion {}",
                                    crate::color_picker::hex(*color)
                                ));
                            }
                            option.set_label(label);
                            option.set_toggled(if i == s.model as usize {
                                Toggled::True
                            } else {
                                Toggled::False
                            });
                            let r = picker
                                .cell_bounds(item.bounds, s.value.sample(self.clock.now()).0, i)
                                .intersect(item.bounds)
                                .intersect(item.clip);
                            option.set_bounds(accesskit::Rect::new(
                                r.x as f64 * scale,
                                r.y as f64 * scale,
                                r.right() as f64 * scale,
                                r.bottom() as f64 * scale,
                            ));
                            if w.disabled {
                                option.set_disabled();
                            } else {
                                option.add_action(Action::Focus);
                                option.add_action(Action::Click);
                            }
                            result.push((child_id, option));
                            options.push(child_id);
                        }
                        n.set_children(options);
                    }
                    Kind::Choice { options, .. } => {
                        let mut tabs = vec![];
                        for (i, (label, r)) in
                            options.iter().zip(self.choice_spans(item)).enumerate()
                        {
                            let id = choice_accessibility_id(w.id, i);
                            let mut tab = ANode::new(Role::Tab);
                            tab.set_label(label.clone());
                            tab.set_selected(i == s.model as usize);
                            tab.set_bounds(accesskit::Rect::new(
                                r.x as f64 * scale,
                                r.y as f64 * scale,
                                r.right() as f64 * scale,
                                r.bottom() as f64 * scale,
                            ));
                            if w.disabled {
                                tab.set_disabled();
                            } else {
                                tab.add_action(Action::Focus);
                                tab.add_action(Action::Click);
                            }
                            tabs.push(id);
                            result.push((id, tab));
                        }
                        n.set_children(tabs);
                    }
                    Kind::ListItem { selected, .. } => n.set_selected(*selected),
                    _ => {}
                }
                let id = NodeId(w.id.0);
                children.push(id);
                result.push((id, n));
            }
        }
        let mut root = ANode::new(Role::Window);
        root.set_label("Brockmann");
        root.set_children(children.clone());
        result.push((NodeId(0), root));
        let focus = if let Some(p) = &self.popup {
            children.get(p.selected).copied().unwrap_or(NodeId(0))
        } else {
            self.focus.map(|id| NodeId(id.0)).unwrap_or(NodeId(0))
        };
        TreeUpdate {
            nodes: result,
            tree: Some(Tree::new(NodeId(0))),
            tree_id: TreeId::ROOT,
            focus,
        }
    }
    pub fn accessibility_action(&mut self, request: accesskit::ActionRequest) {
        use accesskit::{Action, ActionData};
        if self.popup.is_some() {
            let i = (u64::MAX - request.target_node.0) as usize;
            let count = self
                .popup
                .as_ref()
                .map(|p| self.popup_geometry(p).1.len())
                .unwrap_or(0);
            if i < count {
                self.popup.as_mut().unwrap().selected = i;
                if request.action == Action::Click {
                    self.popup_input(Input::Key {
                        key: Key::Enter,
                        modifiers: Modifiers::default(),
                    });
                }
            }
            return;
        }
        let choice = self
            .nodes
            .iter()
            .filter(|n| n.w.interactive())
            .find_map(|n| {
                let count = match &n.w.kind {
                    Kind::Choice { options, .. } => options.len(),
                    Kind::ColorPicker { picker, .. } => picker.schemes.len(),
                    _ => return None,
                };
                (0..count)
                    .find(|i| choice_accessibility_id(n.w.id, *i) == request.target_node)
                    .map(|i| (n.w.id, i))
            });
        if let Some((owner, index)) = choice {
            self.focus_widget(owner);
            if request.action == Action::Click
                || (request.action == Action::Focus
                    && self
                        .node(owner)
                        .is_some_and(|n| matches!(n.w.kind, Kind::ColorPicker { .. })))
            {
                self.change(owner, Value::Selection(index), true);
                if self
                    .node(owner)
                    .is_some_and(|n| matches!(n.w.kind, Kind::ColorPicker { .. }))
                {
                    self.widget_sound(owner, crate::SoundCue::Select);
                }
            }
            return;
        }
        let id = Id(request.target_node.0);
        if !self.node(id).is_some_and(|n| n.w.interactive()) {
            return;
        }
        match request.action {
            Action::Focus => self.focus_widget(id),
            Action::Click => self.activate(id),
            Action::Increment | Action::Decrement => {
                if let Some((min, max, step, _)) = self.node(id).and_then(|n| n.w.range()) {
                    let direction = if request.action == Action::Increment {
                        1.
                    } else {
                        -1.
                    };
                    self.change(
                        id,
                        Value::Number((self.states[&id].model + step * direction).clamp(min, max)),
                        false,
                    );
                }
            }
            Action::SetValue if !self.read_only_input(id) => match request.data {
                Some(ActionData::NumericValue(v)) => self.accessibility_value(id, v),
                Some(ActionData::Value(v)) => {
                    if let Some(e) = self.states.get_mut(&id).and_then(|s| s.editor.as_mut()) {
                        e.select_all(&mut self.fonts);
                        e.insert(&mut self.fonts, &v, self.clock.now());
                        self.events.push(Event::Changed(id, Value::Text(e.value())));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}
fn slider_track(n: &Node) -> Rect {
    if matches!(n.w.kind, Kind::Slider { vertical: true, .. }) {
        Rect::new(
            n.bounds.center().x,
            n.bounds.y + 28.,
            0.,
            (n.bounds.h - 68.).max(1.),
        )
    } else {
        Rect::new(
            n.bounds.x + 12.,
            n.bounds.y + 44.,
            (n.bounds.w - 24.).max(1.),
            0.,
        )
    }
}
fn slider_coordinate(n: &Node, unit: f64) -> f32 {
    let track = slider_track(n);
    if matches!(n.w.kind, Kind::Slider { vertical: true, .. }) {
        track.bottom() - unit as f32 * track.h
    } else {
        track.x + unit as f32 * track.w
    }
}
fn toggle_track(r: Rect) -> Rect {
    Rect::new(r.right() - 56., r.center().y - 10., 52., 20.)
}
fn input_rect(n: &Node) -> Rect {
    if matches!(
        n.w.kind,
        Kind::Input {
            multiline: true,
            ..
        }
    ) {
        n.bounds
    } else {
        Rect::new(n.bounds.x, n.bounds.y + 24., n.bounds.w, 40.)
    }
}
fn input_text_bounds(n: &Node) -> Rect {
    let b = input_rect(n);
    let offset = if n.w.editor_gutter { 72. } else { 12. };
    Rect::new(b.x + offset, b.y + 8., (b.w - offset - 12.).max(1.), (b.h - 8.).max(1.))
}
fn format_value(v: f64) -> String {
    if v.abs() >= 100. || (v - v.round()).abs() < 0.005 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}
#[derive(Clone, Copy)]
struct PlotGeometry {
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
}

fn plot_geometry(node: &Node, state: &State) -> Option<PlotGeometry> {
    let plot = node.w.plot.as_ref()?;
    let mut points = plot.series.iter().flat_map(|series| series.points.iter());
    let (first_x, first_y) = points.next()?;
    let (mut x_min, mut x_max) = (*first_x, *first_x);
    let (mut y_min, mut y_max) = (*first_y, *first_y);
    for (x, y) in points {
        x_min = x_min.min(*x);
        x_max = x_max.max(*x);
        y_min = y_min.min(*y);
        y_max = y_max.max(*y);
    }
    if plot.kind == PlotKind::Bar {
        y_min = y_min.min(0.);
        y_max = y_max.max(0.);
    }
    if x_min == x_max {
        x_min -= 0.5;
        x_max += 0.5;
    }
    if y_min == y_max {
        y_min -= 0.5;
        y_max += 0.5;
    }
    let zoom = state.plot_zoom.clamp(1., 24.) as f64;
    let x_span = (x_max - x_min) / zoom;
    let y_span = (y_max - y_min) / zoom;
    let x_center = (x_min + x_max) / 2. + state.plot_pan_x as f64 * (x_max - x_min);
    let y_center = (y_min + y_max) / 2. + state.plot_pan_y as f64 * (y_max - y_min);
    Some(PlotGeometry {
        x_min: x_center - x_span / 2.,
        x_max: x_center + x_span / 2.,
        y_min: y_center - y_span / 2.,
        y_max: y_center + y_span / 2.,
    })
}

fn map_plot_x(value: f64, geometry: PlotGeometry, bounds: Rect) -> f32 {
    bounds.x
        + ((value - geometry.x_min) / (geometry.x_max - geometry.x_min)) as f32 * bounds.w
}

fn map_plot_y(value: f64, geometry: PlotGeometry, bounds: Rect) -> f32 {
    bounds.bottom()
        - ((value - geometry.y_min) / (geometry.y_max - geometry.y_min)) as f32 * bounds.h
}

fn nearest_plot_point(node: &Node, state: &State, position: Point) -> Option<(usize, usize)> {
    let plot = node.w.plot.as_ref()?;
    let geometry = plot_geometry(node, state)?;
    let bounds = Rect::new(
        node.bounds.x + 54.,
        node.bounds.y + 40.,
        (node.bounds.w - 70.).max(1.),
        (node.bounds.h - 84.).max(1.),
    );
    let mut nearest = None;
    let mut distance = 144.;
    for (series_index, series) in plot.series.iter().enumerate() {
        for (point_index, (x, y)) in series.points.iter().enumerate() {
            let px = map_plot_x(*x, geometry, bounds);
            let py = map_plot_y(*y, geometry, bounds);
            let candidate = (px - position.x).powi(2) + (py - position.y).powi(2);
            if candidate < distance {
                distance = candidate;
                nearest = Some((series_index, point_index));
            }
        }
    }
    nearest
}

fn hit_bounds(r: Rect, min: f32) -> Rect {
    let w = r.w.max(min);
    let h = r.h.max(min);
    Rect::new(r.center().x - w / 2., r.center().y - h / 2., w, h)
}

fn choice_accessibility_id(owner: Id, index: usize) -> accesskit::NodeId {
    accesskit::NodeId(Id::from(format!("brockmann-option-{}-{index}", owner.0).as_str()).0)
}

fn palette_matches(query: &str, commands: &[String]) -> Vec<String> {
    let query = query.to_lowercase();
    commands
        .iter()
        .filter(|c| c.to_lowercase().contains(&query))
        .cloned()
        .collect()
}

// Shared closed/open picker geometry keeps value text at the same position.
const PICKER_TEXT_INSET: f32 = 16.;
const PICKER_ROW_HEIGHT: f32 = 48.;
const PICKER_MENU_PADDING: f32 = 8.;
fn picker_value_rect(bounds: Rect, scale: f32) -> Rect {
    let inset = PICKER_TEXT_INSET * scale;
    Rect::new(
        bounds.x + inset,
        bounds.y + 32. * scale,
        (bounds.w - 2. * inset).max(0.),
        24. * scale,
    )
}

fn choice_reveal_offset(
    widths: &[f32],
    index: usize,
    gap: f32,
    viewport: f32,
    current: f64,
) -> f32 {
    if widths.is_empty() {
        return 0.;
    }
    let index = index.min(widths.len() - 1);
    let left = widths[..index].iter().sum::<f32>() + gap * index as f32;
    let right = left + widths[index];
    let total = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
    let current = current as f32;
    let target = if left < current {
        left
    } else if right > current + viewport {
        right - viewport
    } else {
        current
    };
    target.clamp(0., (total - viewport).max(0.))
}
