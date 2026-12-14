//! Translate JGUI's public descriptions to Brockmann. No graphics concepts cross
//! the native boundary; Ject callbacks run synchronously on the interpreter thread.
use crate::{
    document::{children, find_widget, text},
    picker::Picker, runner::Runner, theme, Session,
};
use ::brockmann::{
    layout::Layout,
    theme::{Color, TypeRole},
    ui::{Key, Modifiers, Value as UiValue},
    widget::{ButtonStyle, Kind, PlotData, PlotKind, PlotSeries},
    Application, Event, Id, InputSender, Rect, Ui, Widget,
};
use serde_json::{json, Map, Value};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

struct View {
    ids: HashMap<Id, String>,
    generated: HashSet<Id>,
    collapsed: HashMap<String, bool>,
    drafts: HashMap<String, String>,
}
impl View {
    fn new() -> Self {
        Self {
            ids: HashMap::new(),
            generated: HashSet::new(),
            collapsed: HashMap::new(),
            drafts: HashMap::new(),
        }
    }
    fn id(&mut self, node: &Value, path: &str) -> Result<Id, String> {
        let name = node
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("@jgui:{path}"));
        // The public ID still owns Ject state and event routing. Changing
        // buffer identity mounts a fresh native editor even if text is equal.
        let id = physical_id(&name, node.get("buffer_key").and_then(Value::as_str));
        if id.0 == 0 || !self.generated.insert(id) {
            return Err(format!("widget key collision at '{name}'"));
        }
        self.ids.insert(id, name);
        Ok(id)
    }
    fn build(
        &mut self,
        widgets: &[Value],
        values: &Map<String, Value>,
        viewport: Rect,
    ) -> Result<Widget, String> {
        self.ids.clear();
        self.generated.clear();
        let compact = widgets.iter().any(|node| node["fill"] == true);
        let margin = if compact { 22. } else if viewport.w < 720. { 24. } else { 48. };
        let top_margin = if compact { 18. } else { 24. };
        let gap = if compact { 8. } else { 12. };
        let width = (viewport.w - 2. * margin).max(1.);
        let mut children = Vec::new();
        let mut fill_index = None;
        for (i, node) in widgets.iter().enumerate() {
            if let Some(widget) = self.node(node, values, &format!("root/{i}"), width)? {
                if fill_index.is_none() && node["fill"] == true {
                    fill_index = Some(children.len());
                }
                children.push(widget);
            }
        }
        let available = (viewport.h - 2. * top_margin).max(1.);
        if let Some(index) = fill_index {
            let fixed: f32 = children.iter().enumerate().filter(|(i, _)| *i != index)
                .map(|(_, node)| node.size.height).sum();
            let remaining = (available - fixed - gap * children.len().saturating_sub(1) as f32).max(160.);
            fit_height(&mut children[index], remaining);
        }
        self.drafts
            .retain(|name, _| self.ids.values().any(|id| id == name));
        let mut content = Widget::column(Id::from("@jgui:content"), children).gap(gap);
        let mut parked = Vec::new();
        collect_parked(widgets, false, &mut parked);
        content.retained_editors = parked;
        // Brockmann has one scroll surface per Ui. The app root is that surface;
        // legacy scroll groups remain ordinary composition inside it.
        Ok(content
            .at(Rect::new(
                margin,
                top_margin,
                (viewport.w - 2. * margin).max(1.),
                available,
            ))
            .scrollable())
    }
    fn node(
        &mut self,
        node: &Value,
        values: &Map<String, Value>,
        path: &str,
        width: f32,
    ) -> Result<Option<Widget>, String> {
        if node.get("visible").and_then(Value::as_bool) == Some(false) {
            return Ok(None);
        }
        let id = self.id(node, path)?;
        let key = self.ids[&id].clone();
        let kind = text(node, "kind");
        let title = {
            let t = text(node, "text");
            if t.is_empty() {
                text(node, "label")
            } else {
                t
            }
        };
        let value = values
            .get(&key)
            .or_else(|| node.get("value"))
            .unwrap_or(&Value::Null);
        let widget = match kind.as_str() {
            "editor_split" => {
                let entries = children(node);
                let hide_rail = entries.len() < 2;
                let horizontal = !hide_rail && width >= 660.;
                let rail = 214.;
                let gap = 18.;
                let mut panes = Vec::new();
                for (i, child) in entries.iter().enumerate() {
                    let is_rail = !hide_rail && i == 0;
                    let pane_width = if horizontal {
                        if is_rail { rail } else { (width - rail - gap).max(1.) }
                    } else { width };
                    if let Some(mut widget) = self.node(child, values, &format!("{path}/{i}"), pane_width)? {
                        if horizontal && is_rail {
                            widget = widget.width(rail);
                            widget.fill_y = true;
                        }
                        panes.push(widget);
                    }
                }
                size_group(if horizontal { Widget::row(id, panes) } else { Widget::column(id, panes) }.gap(gap))
            }
            "row" | "wrap" | "column" | "group" | "card" | "grid" | "scroll" | "collapsible" => {
                let mut nested = Vec::new();
                let open = *self
                    .collapsed
                    .entry(key.clone())
                    .or_insert(node.get("open").and_then(Value::as_bool).unwrap_or(true));
                let gap = node.get("spacing").and_then(Value::as_f64).unwrap_or(12.) as f32;
                let columns = if kind == "grid" {
                    node["columns"].as_u64().unwrap_or(1) as usize
                } else if kind == "wrap" {
                    ((width / 180.).floor() as usize).max(1)
                } else if kind == "row" {
                    children(node).len().max(1)
                } else {
                    1
                };
                let cell_width =
                    ((width - columns.saturating_sub(1) as f32 * gap) / columns as f32).max(1.);
                if kind == "group" {
                    nested.push(Widget::label(
                        Id::from(format!("@jgui:{path}/title").as_str()),
                        &title,
                        TypeRole::Heading,
                    ));
                }
                if kind == "collapsible" {
                    nested.push(Widget::button(
                        id,
                        format!("{} {title}", if open { "−" } else { "+" }),
                        ButtonStyle::Text,
                    ));
                }
                if kind != "collapsible" || open {
                    for (index, child) in children(node).iter().enumerate() {
                        if let Some(widget) =
                            self.node(child, values, &format!("{path}/{index}"), cell_width)?
                        {
                            nested.push(widget);
                        }
                    }
                }
                let mut group = if kind == "row" {
                    Widget::row(id, nested).gap(gap)
                } else {
                    Widget::column(id, nested).gap(gap)
                };
                if kind == "collapsible" {
                    // The disclosure button owns the public key, the container a private one.
                    group.id = Id::from(format!("@jgui:{path}/container").as_str());
                }
                if kind == "grid" || kind == "wrap" {
                    let nodes = std::mem::take(&mut group.children);
                    let mut rows = Vec::new();
                    let mut iter = nodes.into_iter();
                    loop {
                        let cells: Vec<_> = iter
                            .by_ref()
                            .take(columns)
                            .map(|child| child.width(cell_width))
                            .collect();
                        if cells.is_empty() {
                            break;
                        }
                        let row = Widget::row(
                            Id::from(format!("@jgui:{path}/grid-row/{}", rows.len()).as_str()),
                            cells,
                        )
                        .gap(gap);
                        rows.push(size_group(row));
                    }
                    group.children = rows;
                    group = group.gap(gap);
                }
                if kind == "row" && node["hug"] == true {
                    let width: f32 = group.children.iter().map(|n| n.size.width.unwrap_or(n.size.height)).sum();
                    group.size.width = Some(width + gap * group.children.len().saturating_sub(1) as f32);
                }
                size_group(group)
            }
            "heading" => Widget::label(id, title, TypeRole::Title),
            "label" | "badge" => Widget::label(id, title, match node["role"].as_str() {
                Some("caption") => TypeRole::Label,
                Some("mono") => TypeRole::MonoValue,
                _ => TypeRole::Body,
            }),
            "plot" => plot_widget(id, title, node)?,
            "code" => Widget::label(id, title, TypeRole::MonoValue),
            "value_text" => Widget::label(id, format!("{title}{}", display(value)), TypeRole::Body),
            "separator" => {
                let mut widget = Widget::label(id, "", TypeRole::Caption).height(4.);
                widget.rule = node["visible_rule"] == true;
                widget
            },
            "spacer" => Widget::label(id, "", TypeRole::Caption)
                .height(value.as_f64().unwrap_or(8.).max(0.) as f32),
            "button" | "link" => {
                let style = match (kind.as_str(), node["style"].as_str()) {
                    ("link", _) | (_, Some("quiet")) => ButtonStyle::Text,
                    (_, Some("accent")) => ButtonStyle::Primary,
                    (_, Some("selected-tab")) => ButtonStyle::SelectedTab,
                    _ => ButtonStyle::Secondary,
                };
                let width = ((title.chars().count() as f32 * 8.) + 24.).max(36.);
                let mut button = Widget::button(id, title, style);
                button.toolbar_icon = node["icon"].as_str().and_then(::brockmann::icons::ToolbarIcon::from_name);
                button.toolbar_icon_only = node["icon_only"] == true;
                if button.toolbar_icon_only {
                    button = button.height(30.).width(34.);
                } else if node["compact"] == true {
                    let icon_width = if button.toolbar_icon.is_some() { 22. } else { 0. };
                    button = button.height(30.).width(width + icon_width);
                } else if button.toolbar_icon.is_some() {
                    button = button.width(width + 34.);
                }
                button
            },
            "checkbox" | "toggle" => Widget::toggle(id, title, value.as_bool().unwrap_or(false)),
            "text_input" | "multiline" => {
                let mut input = Widget::input(id, title, value.as_str().unwrap_or(""));
                if kind == "multiline" {
                    let text = value.as_str().unwrap_or("");
                    input.editor_gutter = node["line_numbers"] == true;
                    input.code_editing = node["code_editing"] == true;
                    input.tab_navigation = node["tab_navigation"] == true;
                    let spans = if let Some(spec) = node.get("highlights") {
                        crate::annotations::for_text(spec, text)
                    } else if node["syntax"] == "ject" {
                        crate::annotations::for_ject(text)
                    } else {
                        None
                    };
                    if let Some(spans) = spans {
                        input.source_spans = spans.into();
                    }
                    if let Kind::Input { multiline, read_only, .. } = &mut input.kind {
                        *multiline = true;
                        *read_only = node["read_only"].as_bool().unwrap_or(false);
                    }
                    input = input.height(node["height"].as_f64().unwrap_or(160.).clamp(48., 4096.) as f32);
                }
                input
            }
            "password" => {
                return Err("password fields are not yet supported by the new JGUI backend".into())
            }
            "number_input" => {
                let draft = self
                    .drafts
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| display(value));
                let mut input = Widget::input(id, title, &draft);
                if draft
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .is_none()
                {
                    if let Kind::Input { error, .. } = &mut input.kind {
                        *error = Some("Enter a finite number".into());
                    }
                }
                input
            }
            "slider" => Widget::slider(
                id,
                title,
                value.as_f64().unwrap_or(0.),
                node["min"].as_f64().unwrap_or(0.),
                node["max"].as_f64().unwrap_or(100.),
                node["value"].as_f64().unwrap_or(0.),
            ),
            "select" | "radio" => {
                let options: Vec<String> = node["options"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                let index = options
                    .iter()
                    .position(|item| Some(item.as_str()) == value.as_str())
                    .unwrap_or(0);
                if kind == "radio" {
                    Widget::choice(id, options, index, false)
                } else {
                    Widget::picker(id, title, options, index)
                }
            }
            "progress" | "meter" => Widget::new(
                id,
                title,
                Kind::Progress {
                    value: Some(value.as_f64().unwrap_or(0.).clamp(0., 1.) as f32),
                },
            )
            .height(32.),
            _ => return Err(format!("unsupported widget '{kind}'")),
        };
        let mut widget =
            widget.disabled(node.get("enabled").and_then(Value::as_bool) == Some(false));
        if let Some(tip) = node.get("tooltip").and_then(Value::as_str) {
            widget = widget.tooltip(tip);
        }
        let mut widget = widget;
        widget.fill_y = node["fill"] == true;
        Ok(Some(widget))
    }
}
fn plot_widget(id: Id, title: String, node: &Value) -> Result<Widget, String> {
    let plot_kind = match text(node, "chart").as_str() {
        "line" => PlotKind::Line,
        "scatter" => PlotKind::Scatter,
        "bar" => PlotKind::Bar,
        other => return Err(format!("unsupported native chart type '{other}'")),
    };
    let series = node["series"]
        .as_array()
        .ok_or("plot series must be an array")?
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Series {}", index + 1));
            let color = item
                .get("color")
                .and_then(Value::as_str)
                .map(parse_color)
                .transpose()?
                .unwrap_or_else(|| Color::hex(PLOT_PALETTE[index % PLOT_PALETTE.len()]));
            let points = if plot_kind == PlotKind::Scatter {
                item["points"]
                    .as_array()
                    .ok_or("scatter plot points must be an array")?
                    .iter()
                    .map(|point| {
                        let pair = point
                            .as_array()
                            .filter(|pair| pair.len() == 2)
                            .ok_or("scatter plot points must be [x, y] pairs")?;
                        let x = pair[0].as_f64().ok_or("scatter x values must be numeric")?;
                        let y = pair[1].as_f64().ok_or("scatter y values must be numeric")?;
                        Ok((x, y))
                    })
                    .collect::<Result<Vec<_>, String>>()?
            } else {
                item["values"]
                    .as_array()
                    .ok_or("plot values must be an array")?
                    .iter()
                    .enumerate()
                    .map(|(index, value)| {
                        value
                            .as_f64()
                            .map(|value| (index as f64, value))
                            .ok_or_else(|| "plot values must be numeric".to_owned())
                    })
                    .collect::<Result<Vec<_>, String>>()?
            };
            Ok(PlotSeries {
                name,
                points,
                color,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let labels = node["labels"]
        .as_array()
        .map(|labels| {
            labels
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let height = node["height"].as_f64().unwrap_or(320.) as f32;
    Ok(Widget::plot(
        id,
        title,
        PlotData {
            kind: plot_kind,
            series,
            labels,
        },
        height,
    ))
}

const PLOT_PALETTE: [u32; 8] = [
    0x4f86f7, 0xe76f51, 0x2a9d8f, 0xe9c46a, 0x8b5cf6, 0x64748b, 0xec4899, 0x84a98c,
];

fn parse_color(value: &str) -> Result<Color, String> {
    let hex = value
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6)
        .ok_or("plot color must be a six-digit hex color")?;
    u32::from_str_radix(hex, 16)
        .map(Color::hex)
        .map_err(|_| "plot color must be a six-digit hex color".into())
}

fn display(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| {
        if value.is_null() {
            String::new()
        } else {
            value.to_string()
        }
    })
}
fn physical_id(name: &str, key: Option<&str>) -> Id {
    if let Some(key) = key {
        Id::from(format!("@jgui:buffer:{}:{name}{key}", name.len()).as_str())
    } else {
        Id::from(name)
    }
}

fn collect_parked(nodes: &[Value], parent_hidden: bool, out: &mut Vec<Id>) {
    for node in nodes {
        if out.len() == 8 {
            return;
        }
        let hidden = parent_hidden || node["visible"] == false;
        if hidden && node["kind"] == "multiline" && node["retain_buffer"] == true {
            if let (Some(name), Some(key)) = (node["id"].as_str(), node["buffer_key"].as_str()) {
                let id = physical_id(name, Some(key));
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        collect_parked(children(node), hidden, out);
    }
}

fn fit_height(node: &mut Widget, height: f32) {
    node.size.height = height;
    match node.layout {
        Layout::Horizontal { .. } => {
            for child in node.children.iter_mut().filter(|n| n.fill_y) {
                fit_height(child, height);
            }
        }
        Layout::Vertical { gap, .. } => {
            if let Some(index) = node.children.iter().position(|n| n.fill_y) {
                let fixed: f32 = node.children.iter().enumerate().filter(|(i, _)| *i != index)
                    .map(|(_, n)| n.size.height).sum();
                let child_height = (height - fixed - gap * node.children.len().saturating_sub(1) as f32).max(160.);
                fit_height(&mut node.children[index], child_height);
                node.size.height = node.size.height.max(fixed + gap * node.children.len().saturating_sub(1) as f32 + child_height);
            }
        }
        _ => {}
    }
}

fn size_group(mut group: Widget) -> Widget {
    let height = match group.layout {
        Layout::Horizontal { .. } => group
            .children
            .iter()
            .map(|child| child.size.height)
            .fold(0., f32::max),
        Layout::Tiles { columns } => group
            .children
            .chunks(columns.max(1))
            .map(|row| row.iter().map(|child| child.size.height).fold(0., f32::max) + 8.)
            .sum::<f32>(),
        _ => {
            group
                .children
                .iter()
                .map(|child| child.size.height)
                .sum::<f32>()
                + group.children.len().saturating_sub(1) as f32
                    * match group.layout {
                        Layout::Vertical { gap, .. } => gap,
                        _ => 12.,
                    }
        }
    };
    if matches!(group.layout, Layout::Horizontal { .. }) {
        for child in &mut group.children {
            if child.size.width.is_none() {
                child.size.grow = 1.;
            }
        }
    }
    group.size.height = height;
    group
}

struct App {
    session: Rc<RefCell<Session>>,
    view: View,
    title: String,
    close: bool,
    picker: Picker,
    runner: Runner,
}
fn shortcut_chord(key: &Key, m: Modifiers, macos: bool) -> Option<String> {
    if m.alt {
        return None;
    }
    if *key == Key::F3 && !m.control && !m.command {
        return Some(if m.shift { "Shift+F3" } else { "F3" }.into());
    }
    if matches!(key, Key::F5 | Key::F6) && !m.control && !m.command && !m.shift {
        return Some(if *key == Key::F5 { "F5" } else { "F6" }.into());
    }
    let primary = if macos { m.command && !m.control } else { m.control && !m.command };
    if !primary {
        return None;
    }
    let Key::Character(letter) = key else { return None };
    let letter = letter.to_ascii_uppercase();
    let shift = if m.shift { "Shift+" } else { "" };
    let chord = format!("Primary+{shift}{letter}");
    crate::document::valid_shortcut(&chord).then_some(chord)
}

impl Application for App {
    fn configure(&mut self, ui: &mut Ui) {
        let session = self.session.borrow();
        ui.set_theme(theme::named(
            session
                .document
                .get("theme")
                .and_then(Value::as_str)
                .unwrap_or("linen"),
        ));
    }
    fn connected(&mut self, input: InputSender) {
        self.picker.connected(input.clone());
        self.runner.connected(input);
    }
    fn update(&mut self, _ui: &mut Ui) {
        let mut session = self.session.borrow_mut();
        let request = session.output.dialog.take();
        let run = session.output.run.take();
        if self.close || session.output.error.is_some() {
            return;
        }
        let was_busy = self.picker.busy();
        if let Some((id, value)) = self.picker.poll() {
            self.close |= session.safe_app_event_value("dialog", &id, value);
        }
        // Ignore overlapping requests, even if the earlier response arrived
        // during the same event-loop iteration.
        if !was_busy && !self.close && session.on_event.is_some() {
            if let Some(request) = request {
                if let Some((id, value)) = self.picker.start(request) {
                    self.close |= session.safe_app_event_value("dialog", &id, value);
                }
            }
        }
        if let Some((id, value)) = self.runner.poll() {
            if !self.close {
                self.close |= session.safe_app_event_value("runner", &id, value);
            }
        }
        if let Some(action) = run {
            if !self.close && session.on_event.is_some() {
                let executable = session.document.get("runner_executable").and_then(Value::as_str);
                if let Some((id, value)) = self.runner.apply(action, executable) {
                    self.close |= session.safe_app_event_value("runner", &id, value);
                }
            }
        }
    }
    fn title(&self) -> &str {
        &self.title
    }
    fn initial_size(&self) -> (f64, f64) {
        let session = self.session.borrow();
        (
            session
                .document
                .get("width")
                .and_then(Value::as_f64)
                .unwrap_or(680.),
            session
                .document
                .get("height")
                .and_then(Value::as_f64)
                .unwrap_or(560.),
        )
    }
    fn should_close(&self) -> bool {
        self.close || self.session.borrow().output.error.is_some()
    }
    fn close_requested(&mut self, _ui: &mut Ui) -> bool {
        self.close |= self.session.borrow_mut().request_close();
        self.close
    }
    fn shortcut(&mut self, key: &Key, modifiers: Modifiers, repeat: bool, ui: &mut Ui) -> bool {
        if *key == Key::Enter && !modifiers.control && !modifiers.command
            && !modifiers.alt && !modifiers.shift
        {
            if let Some(name) = ui.focused_single_line_input().and_then(|id| self.view.ids.get(&id)) {
                let mut session = self.session.borrow_mut();
                let command = find_widget(&session.widgets, name)
                    .and_then(|widget| widget.get("submit"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(command) = command {
                    if !repeat {
                        self.close |= session.safe_app_event("shortcut", &command);
                    }
                    return true;
                }
            }
        }
        let Some(chord) = shortcut_chord(key, modifiers, cfg!(target_os = "macos")) else {
            return false;
        };
        let mut session = self.session.borrow_mut();
        let Some(command) = session.document.get("shortcuts")
            .and_then(|bindings| bindings.get(chord))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return false;
        };
        if !repeat {
            self.close |= session.safe_app_event("shortcut", &command);
        }
        true
    }
    fn view(&mut self, viewport: Rect) -> Widget {
        let mut session = self.session.borrow_mut();
        match self
            .view
            .build(&session.widgets, &session.output.values, viewport)
        {
            Ok(tree) => tree,
            Err(error) => {
                session.output.error = Some(error);
                Widget::column(Id::from("@jgui:error"), vec![])
            }
        }
    }
    fn after_reconcile(&mut self, ui: &mut Ui) {
        let mut session = self.session.borrow_mut();
        let Some(request) = session.output.focus.take() else { return };
        if !self.close && session.output.error.is_none()
            && find_widget(&session.widgets, &request.id).is_some()
        {
            if let Some((&id, _)) = self.view.ids.iter().find(|(_, name)| *name == &request.id) {
                if let (Some(line), Some((start, finish))) = (request.line, request.columns) {
                    ui.focus_text_range(id, line, start, finish);
                } else {
                    ui.focus_text(id, request.line);
                }
            }
        }
    }
    fn event(&mut self, event: Event, _ui: &mut Ui) {
        let (id, kind, value) = match event {
            Event::Click(id) => (id, "click", Value::Bool(true)),
            Event::Changed(id, value) => {
                let value = match value {
                    UiValue::Bool(value) => json!(value),
                    UiValue::Number(value) => json!(value),
                    UiValue::Text(value) => json!(value),
                    UiValue::Selection(index) => json!(index),
                };
                (id, "change", value)
            }
            _ => return,
        };
        let Some(key) = self.view.ids.get(&id).cloned() else {
            return;
        };
        let mut session = self.session.borrow_mut();
        let Some(node) = find_widget(&session.widgets, &key).cloned() else {
            // Generated IDs belong to layout controls such as disclosures.
            if kind == "click" {
                let open = self.view.collapsed.entry(key).or_insert(true);
                *open = !*open;
            }
            return;
        };
        if node["kind"] == "collapsible" && kind == "click" {
            let open = self.view.collapsed.entry(key).or_insert(true);
            *open = !*open;
            return;
        }
        let value = if node["kind"] == "select" || node["kind"] == "radio" {
            let Some(value) = value
                .as_u64()
                .and_then(|i| node["options"].get(i as usize))
                .cloned()
            else {
                return;
            };
            value
        } else if node["kind"] == "number_input" {
            let draft = value.as_str().unwrap_or("").to_owned();
            self.view.drafts.insert(key.clone(), draft.clone());
            let Some(number) = draft.parse::<f64>().ok().filter(|n| n.is_finite()) else {
                return;
            };
            json!(number)
        } else {
            value
        };
        match session.event(&key, kind, value) {
            Ok(close) => self.close |= close,
            Err(error) => session.output.error = Some(format!("event callback failed: {error}")),
        }
    }
}

pub(crate) fn run(session: Session) -> Result<Value, String> {
    // Fail before opening a window for unsupported controls, including hidden
    // controls when they later become visible through a reactive view.
    let mut check = View::new();
    check.build(
        &session.widgets,
        &session.output.values,
        Rect::new(0., 0., 680., 560.),
    )?;
    let title = session
        .document
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("JGUI")
        .to_owned();
    let session = Rc::new(RefCell::new(session));
    ::brockmann::run(App {
        session: Rc::clone(&session),
        view: View::new(),
        title,
        close: false, picker: Picker::default(), runner: Runner::default(),
    })
    .map_err(|e| format!("window failed: {e}"))?;
    let session = session.borrow();
    if let Some(error) = &session.output.error {
        return Err(error.clone());
    }
    Ok(json!({ "values": session.output.values, "clicked": session.output.clicked }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcut_chords_respect_primary_platform_and_text_editing() {
        let control = Modifiers { control: true, ..Modifiers::default() };
        let command = Modifiers { command: true, ..Modifiers::default() };
        let letter = |s: &str| Key::Character(s.into());
        assert_eq!(shortcut_chord(&letter("s"), control, false).as_deref(), Some("Primary+S"));
        assert_eq!(shortcut_chord(&letter("s"), command, true).as_deref(), Some("Primary+S"));
        assert_eq!(shortcut_chord(&letter("s"), control, true), None);
        assert_eq!(shortcut_chord(&letter("s"), command, false), None);
        assert_eq!(shortcut_chord(&letter("S"), Modifiers { shift: true, ..control }, false).as_deref(), Some("Primary+Shift+S"));
        assert_eq!(shortcut_chord(&letter("s"), Modifiers { alt: true, ..control }, false), None);
        assert_eq!(shortcut_chord(&letter("v"), control, false), None);
        assert_eq!(shortcut_chord(&Key::F5, Modifiers::default(), false).as_deref(), Some("F5"));
        assert_eq!(shortcut_chord(&Key::F5, control, false), None);
    }
    #[test]
    fn adapter_preserves_input_identity_across_reordering() {
        let mut view = View::new();
        let values = Map::new();
        let viewport = Rect::new(0., 0., 680., 560.);
        let a = json!({"kind":"text_input","id":"name","value":"Ada"});
        let b = json!({"kind":"button","id":"save","text":"Save"});
        let first = view
            .build(&[a.clone(), b.clone()], &values, viewport)
            .unwrap();
        let second = view.build(&[b, a], &values, viewport).unwrap();
        assert_eq!(first.children[0].id, second.children[1].id);
    }
    #[test]
    fn disabled_containers_and_visibility_reach_the_toolkit() {
        let mut view = View::new();
        let values = Map::new();
        let nodes = json!([{"kind":"column","enabled":false,"children":[{"kind":"button","id":"save"}]},{"kind":"label","visible":false}]);
        let tree = view
            .build(
                nodes.as_array().unwrap(),
                &values,
                Rect::new(0., 0., 680., 560.),
            )
            .unwrap();
        assert_eq!(tree.children.len(), 1);
        assert!(tree.children[0].disabled);
    }
    unsafe extern "C" fn mock_callback(id: u64, ptr: *const u8, len: usize) -> ject_native::Buffer {
        let args: Vec<Value> =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(ptr, len) }).unwrap();
        let value = match id {
            1 => json!([
                {"kind":"heading","text":format!("Count: {}", args[0]["count"])},
                {"kind":"button","id":"increment","text":"Increment"},
                {"kind":"button","id":"close","text":"Close","close":true}
            ]),
            2 if args[0]["id"] == "increment" => {
                json!({"set":{"count":args[0]["values"]["count"].as_i64().unwrap()+1}})
            }
            3 if args[0]["kind"] == "shortcut" && args[0]["id"] == "save" => {
                json!({"set":{"count":args[0]["values"]["count"].as_i64().unwrap()+1}})
            }
            3 if args[0]["kind"] == "close-request" && args[0]["values"]["count"] == 1 => {
                json!({"close":true})
            }
            4 => {
                let mut widgets = vec![
                    json!({"kind":"text_input","id":"query","value":""}),
                    json!({"kind":"multiline","id":"disabled","enabled":false,"value":"locked"}),
                    json!({"kind":"button","id":"other","text":"Other"}),
                ];
                if args[0]["show"] == true {
                    widgets.push(json!({"kind":"multiline","id":"source","value":"αβ\nsecond\nthird","height":104}));
                }
                json!(widgets)
            }
            7 => json!([
                {"kind":"multiline","id":"source","value":"λ", "buffer_key":args[0]["document"]}
            ]),
            8 if args[0]["kind"] == "shortcut" => json!({
                "set":{"document":"second"}, "focus":{"id":"source","line":1}
            }),
            6 if args[0]["kind"] == "runner" => json!({"set":{"result":args[0]["value"]}}),
            6 => json!({"runner":{"kind":"check","id":"check","path":"/tmp/input.ject"}}),
            5 => match args[0]["id"].as_str() {
                Some("open") => json!({"set":{"show":true},"focus":{"id":"source","line":2.0}}),
                Some("jump") => json!({"focus":{"id":"source","line":3}}),
                _ => Value::Null,
            },
            _ => Value::Null,
        };
        ject_native::Buffer::from_vec(serde_json::to_vec(&json!({"ok":value})).unwrap())
    }

    #[test]
    fn app_shortcuts_route_once_and_guarded_close_uses_latest_state() {
        let host = ject_native::HostV1 {
            call_callback: mock_callback,
            free_buffer: ject_native::free_buffer,
        };
        let doc = json!({"widgets":[],"state":{"count":0},"view":ject_native::callback(1),
                         "on_event":ject_native::callback(3),"confirm_close":true,
                         "shortcuts":{"F5":"save"}});
        let session = Rc::new(RefCell::new(
            Session::new(doc.as_object().unwrap().clone(), &host).unwrap(),
        ));
        let mut app = App {
            session: Rc::clone(&session),
            view: View::new(),
            title: "Test".into(),
            close: false, picker: Picker::default(), runner: Runner::default(),
        };
        let mut ui = Ui::new(theme::named("metro-dark"));
        assert!(!app.close_requested(&mut ui));
        assert!(!app.shortcut(&Key::F9, Modifiers::default(), false, &mut ui));
        assert!(app.shortcut(&Key::F5, Modifiers::default(), false, &mut ui));
        assert!(app.shortcut(&Key::F5, Modifiers::default(), true, &mut ui));
        assert_eq!(session.borrow().output.values["count"], json!(1));
        assert!(app.close_requested(&mut ui));
        assert!(app.should_close());
    }

    #[test]
    fn source_mode_indents_undoes_and_can_tab_out_of_editor() {
        use ::brockmann::ui::Input;
        let mut view = View::new();
        let mut ui = Ui::new(theme::named("studio"));
        let viewport = Rect::new(0., 0., 640., 420.);
        let source = Id::from("source");
        let field = Id::from("destination");
        let model = |value: &str, navigate| vec![
            json!({"kind":"multiline","id":"source","value":value,
                   "code_editing":true,"tab_navigation":navigate}),
            json!({"kind":"text_input","id":"destination","value":""}),
        ];
        ui.reconcile(view.build(&model("  λ", false), &Map::new(), viewport).unwrap(), viewport);
        assert!(ui.focus_text(source, None));
        let send = |ui: &mut Ui, key, modifiers| -> Vec<String> {
            ui.input(Input::Key { key, modifiers });
            ui.drain_events().filter_map(|e| match e {
                Event::Changed(id, UiValue::Text(text)) if id == source => Some(text),
                _ => None,
            }).collect()
        };
        let plain = Modifiers::default();
        send(&mut ui, Key::End, plain);
        assert_eq!(send(&mut ui, Key::Tab, plain), ["  λ "]);
        assert_eq!(send(&mut ui, Key::Enter, plain), ["  λ \n  "]);
        let undo = Modifiers { control: true, ..plain };
        assert_eq!(send(&mut ui, Key::Character("z".into()), undo), ["  λ "]);
        assert_eq!(send(&mut ui, Key::Character("z".into()), undo), ["  λ"]);
        ui.input(Input::ImePreedit("仮".into(), Some((0, 3))));
        assert!(send(&mut ui, Key::Tab, plain).is_empty());
        assert!(send(&mut ui, Key::Enter, plain).is_empty());
        ui.input(Input::ImePreedit(String::new(), None));
        ui.reconcile(view.build(&model("  λ", true), &Map::new(), viewport).unwrap(), viewport);
        assert!(send(&mut ui, Key::Tab, plain).is_empty());
        assert_eq!(ui.focused_single_line_input(), Some(field));

        let text = "λ\nβ\nγ";
        ui.reconcile(view.build(&model(text, false), &Map::new(), viewport).unwrap(), viewport);
        assert!(ui.focus_text(source, Some(1)));
        let shift = Modifiers { shift: true, ..plain };
        assert!(send(&mut ui, Key::Tab, shift).is_empty());
        send(&mut ui, Key::Down, shift);
        send(&mut ui, Key::Down, shift);
        assert_eq!(send(&mut ui, Key::Tab, plain), ["    λ\n    β\nγ"]);
        assert_eq!(send(&mut ui, Key::Tab, shift), [text]);
        assert_eq!(send(&mut ui, Key::Character("z".into()), undo), ["    λ\n    β\nγ"]);
        assert_eq!(send(&mut ui, Key::Character("z".into()), undo), [text]);
    }

    #[test]
    fn submit_only_handles_plain_enter_in_the_focused_input() {
        use ::brockmann::ui::Input;
        let host = ject_native::HostV1 {
            call_callback: mock_callback, free_buffer: ject_native::free_buffer,
        };
        let doc = json!({
            "widgets":[
                {"kind":"text_input","id":"query","submit":"save","value":"1"},
                {"kind":"multiline","id":"source","value":"print 1"}
            ],
            "state":{"count":0},"on_event":ject_native::callback(3)
        });
        let session = Rc::new(RefCell::new(Session::new(doc.as_object().unwrap().clone(), &host).unwrap()));
        let mut app = App {
            session: Rc::clone(&session), view: View::new(), title: "Test".into(),
            close: false, picker: Picker::default(), runner: Runner::default(),
        };
        let mut ui = Ui::new(theme::named("studio"));
        let viewport = Rect::new(0., 0., 680., 560.);
        ui.reconcile(app.view(viewport), viewport);
        let plain = Modifiers::default();
        assert!(!app.shortcut(&Key::Enter, plain, false, &mut ui));
        assert!(ui.focus_text(Id::from("query"), None));
        assert!(!app.shortcut(&Key::Enter, Modifiers { shift: true, ..plain }, false, &mut ui));
        ui.input(Input::ImePreedit("仮".into(), Some((0, 3))));
        assert!(!app.shortcut(&Key::Enter, plain, false, &mut ui));
        ui.input(Input::ImePreedit(String::new(), None));
        assert!(app.shortcut(&Key::Enter, plain, false, &mut ui));
        assert!(app.shortcut(&Key::Enter, plain, true, &mut ui));
        assert_eq!(session.borrow().output.values["count"], 1);
        assert!(ui.focus_text(Id::from("source"), None));
        assert!(!app.shortcut(&Key::Enter, plain, false, &mut ui));
    }

    #[test]
    fn runner_only_dispatches_after_explicit_ui_activation() {
        let host = ject_native::HostV1 {
            call_callback: mock_callback,
            free_buffer: ject_native::free_buffer,
        };
        let doc = json!({
            "widgets":[{"kind":"text_input","id":"source","value":""}],
            "on_event":ject_native::callback(6),"shortcuts":{"F5":"check"},
            "confirm_close":true
        });
        let session = Rc::new(RefCell::new(Session::new(doc.as_object().unwrap().clone(), &host).unwrap()));
        let mut app = App {
            session: Rc::clone(&session), view: View::new(), title: "Test".into(),
            close: false, picker: Picker::default(), runner: Runner::default(),
        };
        let mut ui = Ui::new(theme::named("metro-dark"));
        app.update(&mut ui);
        assert!(session.borrow().output.values.get("result").is_none());
        session.borrow_mut().event("source", "change", json!("not a launch")).unwrap();
        app.update(&mut ui);
        assert!(session.borrow().output.values.get("result").is_none());
        assert!(!app.close_requested(&mut ui));
        app.update(&mut ui);
        assert!(session.borrow().output.values.get("result").is_none());
        assert!(app.shortcut(&Key::F5, Modifiers::default(), true, &mut ui));
        app.update(&mut ui);
        assert!(session.borrow().output.values.get("result").is_none());
        assert!(app.shortcut(&Key::F5, Modifiers::default(), false, &mut ui));
        app.update(&mut ui);
        assert_eq!(session.borrow().output.values["result"]["status"], "error");
        assert_eq!(session.borrow().output.values["result"]["message"], "No trusted Ject executable configured");
    }

    #[test]
    #[ignore = "requires an offscreen WGPU adapter"]
    fn paints_jgui_syntax_in_real_framebuffer() {
        use ::brockmann::{render::RenderOptions, Renderer};
        use std::{io::Write, sync::mpsc};

        pollster::block_on(async {
            let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
            let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
                force_fallback_adapter: true,
                ..Default::default()
            }).await.expect("offscreen WGPU adapter");
            let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
            let renderer_format = wgpu::TextureFormat::Rgba8UnormSrgb;
            let mut renderer = Renderer::new(device, queue, renderer_format);
            let fixture = std::env::var_os("JGUI_WIDGET_SCREENSHOT_MODEL").map(|path| {
                serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap()
            });
            let (width, height) = if fixture.is_some() { (1060u32, 800u32) } else { (800u32, 550u32) };
            let extent = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
            let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("JGUI editor screenshot"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: renderer_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let source = "# A tiny Ject program\nfn greet(name)\n    return \"Hello, \" + name\nend\n\nlet count = 3\nfor i in 1..count\n    print greet(\"Ject\")\nend";
            let nodes = [
                json!({"kind":"heading","text":"Ject source"}),
                json!({"kind":"label","text":"Live syntax colors • keywords, strings, numbers, and comments"}),
                json!({"kind":"multiline","id":"source","value":source, "height":310, "syntax":"ject"}),
                json!({"kind":"button","id":"close","text":"Close","close":true}),
            ];
            let viewport = Rect::new(0., 0., width as f32, height as f32);
            let empty = Map::new();
            let (nodes, state, palette): (&[Value], &Map<String, Value>, &str) =
                if let Some(ref fixture) = fixture {
                    (fixture["nodes"].as_array().unwrap(), fixture["state"].as_object().unwrap(), "studio")
                } else {
                    (&nodes, &empty, "metro-dark")
                };
            let theme = theme::named(palette);
            let mut ui = Ui::new(theme.clone());
            let mut view = View::new();
            ui.reconcile(view.build(nodes, state, viewport).unwrap(), viewport);
            let focus_name = fixture.as_ref().and_then(|f| f["focus_id"].as_str()).unwrap_or("source");
            if let Some(id) = view.ids.iter().find_map(|(id, name)| (name == focus_name).then_some(*id)) {
                if let Some(ref fixture) = fixture {
                    if let (Some(line), Some(start), Some(end)) = (
                        fixture["selection"]["line"].as_u64(),
                        fixture["selection"]["column"].as_u64(),
                        fixture["selection"]["end_column"].as_u64(),
                    ) {
                        assert!(ui.focus_text_range(id, line as usize, start as usize, end as usize));
                    } else {
                        ui.focus_text(id, Some(3));
                    }
                }
            }
            renderer.render(&ui.scene(), &texture.create_view(&Default::default()), RenderOptions {
                size: [width, height], scale: 1., text_scale: 1., background: theme.bg,
            }).unwrap();

            let stride = (width * 4).div_ceil(256) * 256;
            let output = renderer.device.create_buffer(&wgpu::BufferDescriptor {
                label: None, size: u64::from(stride * height),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = renderer.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &output, layout: wgpu::TexelCopyBufferLayout {
                        offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(height),
                    },
                },
                extent,
            );
            renderer.queue.submit(Some(encoder.finish()));
            let (send, receive) = mpsc::channel();
            output.slice(..).map_async(wgpu::MapMode::Read, move |result| send.send(result).unwrap());
            renderer.device.poll(wgpu::PollType::Wait).unwrap();
            receive.recv().unwrap().unwrap();
            let bytes = output.slice(..).get_mapped_range();
            let rows = bytes.chunks_exact(stride as usize);
            let pixels = rows.clone().flat_map(|row| row[..width as usize * 4].chunks_exact(4));
            for target in [[0xd7u8, 0xaf, 0xff], [0xa8, 0xdb, 0x9a], [0xff, 0xc4, 0x86], [0xaa, 0xb6, 0xc6]] {
                let hits = pixels.clone().filter(|pixel| {
                    pixel.iter().take(3).zip(target).all(|(&actual, expected)| actual.abs_diff(expected) <= 7)
                }).count();
                assert!(hits >= 2, "expected rendered syntax tint {target:?}; saw {hits} pixels");
            }
            if let Some(path) = std::env::var_os("JGUI_SYNTAX_SNAPSHOT") {
                let mut file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
                write!(file, "P6\n{width} {height}\n255\n").unwrap();
                for pixel in pixels {
                    file.write_all(&pixel[..3]).unwrap();
                }
            }
        });
    }

    #[test]
    fn editor_split_reflows_and_preserves_editing_surface_when_narrow() {
        let sidebar = json!({"kind":"column","children":[{"kind":"button","id":"files","text":"Files"}]});
        let main = json!({"kind":"column","fill":true,"children":[
            {"kind":"multiline","id":"source","value":"print 1", "fill":true},
            {"kind":"button","id":"output","text":"Output"}
        ]});
        let nodes = [json!({"kind":"editor_split","fill":true,"children":[sidebar,main]})];
        let mut view = View::new();
        let mut ui = Ui::new(theme::named("studio"));
        let wide = Rect::new(0., 0., 1000., 720.);
        ui.reconcile(view.build(&nodes, &Map::new(), wide).unwrap(), wide);
        let source = Id::from("source");
        let files = Id::from("files");
        let wide_source = ui.widget_geometry(source).unwrap().0;
        let wide_files = ui.widget_geometry(files).unwrap().0;
        assert!(wide_source.x >= wide_files.x + 212. && wide_source.h > 500.);
        let narrow = Rect::new(0., 0., 600., 720.);
        ui.reconcile(view.build(&nodes, &Map::new(), narrow).unwrap(), narrow);
        let narrow_source = ui.widget_geometry(source).unwrap().0;
        let narrow_files = ui.widget_geometry(files).unwrap().0;
        assert!(narrow_source.y > narrow_files.bottom());
        assert!(narrow_source.w > 530. && narrow_source.h > 450.);
    }

    #[test]
    fn lucide_icon_is_painted_alongside_the_button_label() {
        use ::brockmann::scene::Primitive;
        let viewport = Rect::new(0., 0., 470., 300.);
        let mut ui = Ui::new(theme::named("studio"));
        let mut view = View::new();
        let nodes = [json!({"kind":"button","id":"find","text":"Find","icon":"search","compact":true})];
        ui.reconcile(view.build(&nodes, &Map::new(), viewport).unwrap(), viewport);
        let scene = ui.scene();
        assert!(scene.draws.iter().filter(|draw| matches!(draw.primitive, Primitive::Triangle { .. })).count() >= 5);
        assert!(scene.draws.iter().any(|draw| matches!(&draw.primitive, Primitive::Text { text, .. } if text == "Find")));
    }

    #[test]
    fn paint_only_highlights_keep_caret_and_undo_and_clear_after_edits() {
        use ::brockmann::{scene::Primitive, ui::Input};

        let viewport = Rect::new(0., 0., 680., 560.);
        let mut ui = Ui::new(theme::named("metro-dark"));
        let mut view = View::new();
        let make = |highlight: bool| {
            let mut editor = json!({"kind":"multiline","id":"source","value":"let λ"});
            if highlight {
                editor["highlights"] = json!({"text":"let λ","spans":[
                    {"line":1, "start_byte":0, "end_byte":3, "kind":"keyword"}
                ]});
            }
            vec![editor]
        };
        let count = |ui: &mut Ui| ui.scene().draws.iter().map(|d| {
            match &d.primitive {
                Primitive::ShapedText {source_spans, ..} => source_spans.len(),
                _ => 0,
            }
        }).sum::<usize>();
        let no_spans = make(false);
        let colored = make(true);
        ui.reconcile(view.build(&no_spans, &Map::new(), viewport).unwrap(), viewport);
        assert!(ui.focus_text(Id::from("source"), Some(1)));
        let position = ui.ime_cursor_rect().unwrap();
        assert_eq!(count(&mut ui), 0);
        ui.reconcile(view.build(&colored, &Map::new(), viewport).unwrap(), viewport);
        assert_eq!(count(&mut ui), 1);
        assert_eq!(ui.ime_cursor_rect().unwrap(), position);
        assert_eq!(ui.drain_events().count(), 0);

        ui.input(Input::Text("!".into()));
        assert_eq!(count(&mut ui), 0, "the native editor text changed before reconciliation");
        let text = ui.drain_events().find_map(|e| match e {
            Event::Changed(_, UiValue::Text(text)) => Some(text),
            _ => None,
        }).unwrap();
        assert_eq!(text, "!let λ");
        ui.reconcile(view.build(&colored, &Map::from_iter([("source".into(), json!(text))]), viewport).unwrap(), viewport);
        assert_eq!(count(&mut ui), 0);
        let modifiers = if cfg!(target_os = "macos") {
            Modifiers { command: true, ..Modifiers::default() }
        } else {
            Modifiers { control: true, ..Modifiers::default() }
        };
        ui.input(Input::Key { key: Key::Character("z".into()), modifiers });
        assert!(ui.drain_events().any(|e| matches!(e, Event::Changed(_, UiValue::Text(ref text)) if text == "let λ")));
    }
    #[test]
    fn opening_equal_text_resets_undo_without_changing_the_public_editor_id() {
        use ::brockmann::ui::Input;

        let host = ject_native::HostV1 {
            call_callback: mock_callback,
            free_buffer: ject_native::free_buffer,
        };
        let doc = json!({
            "widgets":[], "state":{"document":"first"}, "view":ject_native::callback(7),
            "on_event":ject_native::callback(8), "shortcuts":{"F5":"new_buffer"}
        });
        let session = Rc::new(RefCell::new(Session::new(doc.as_object().unwrap().clone(), &host).unwrap()));
        let mut app = App {
            session: Rc::clone(&session), view: View::new(), title: "Test".into(),
            close: false, picker: Picker::default(), runner: Runner::default(),
        };
        let mut ui = Ui::new(theme::named("metro-dark"));
        let viewport = Rect::new(0., 0., 680., 560.);
        let rebuild = |app: &mut App, ui: &mut Ui| {
            ui.reconcile(app.view(viewport), viewport);
            app.after_reconcile(ui);
        };
        let native_id = |app: &App| *app.view.ids.iter().find(|(_, name)| *name == "source").unwrap().0;
        let deliver = |app: &mut App, ui: &mut Ui| {
            let events = ui.drain_events().collect::<Vec<_>>();
            for event in events {
                app.event(event, ui);
            }
        };
        let modifiers = if cfg!(target_os = "macos") {
            Modifiers { command: true, ..Modifiers::default() }
        } else {
            Modifiers { control: true, ..Modifiers::default() }
        };
        let undo = |ui: &mut Ui| ui.input(Input::Key {
            key: Key::Character("z".into()), modifiers,
        });

        rebuild(&mut app, &mut ui);
        let first = native_id(&app);
        assert!(ui.focus_text(first, Some(1)));
        ui.input(Input::Text("!".into()));
        deliver(&mut app, &mut ui);
        rebuild(&mut app, &mut ui);
        assert_eq!(native_id(&app), first);
        assert_eq!(session.borrow().output.values["source"], "!λ");
        undo(&mut ui);
        deliver(&mut app, &mut ui);
        rebuild(&mut app, &mut ui);
        assert_eq!(session.borrow().output.values["source"], "λ");
        ui.input(Input::Text("!".into()));
        deliver(&mut app, &mut ui);
        rebuild(&mut app, &mut ui);
        assert_eq!(session.borrow().output.values["source"], "!λ");

        // The second document's text is identical to the current editor.
        assert!(app.shortcut(&Key::F5, Modifiers::default(), false, &mut ui));
        rebuild(&mut app, &mut ui);
        assert_ne!(native_id(&app), first);
        assert!(ui.widget_geometry(first).is_none());
        assert!(ui.text_focused(), "public ID targets the new native editor");
        assert_eq!(ui.drain_events().count(), 0, "opening is not editing");
        undo(&mut ui);
        assert_eq!(ui.drain_events().count(), 0, "old undo history is gone");
        assert_eq!(session.borrow().output.values["source"], "!λ");

        ui.input(Input::Text("?".into()));
        deliver(&mut app, &mut ui);
        rebuild(&mut app, &mut ui);
        assert_eq!(session.borrow().output.values["source"], "?!λ");
        undo(&mut ui);
        deliver(&mut app, &mut ui);
        assert_eq!(session.borrow().output.values["source"], "!λ");
    }

    #[test]
    fn editor_focus_after_mount_and_jumps_preserve_text_and_undo() {
        use ::brockmann::ui::Input;
        let host = ject_native::HostV1 {
            call_callback: mock_callback,
            free_buffer: ject_native::free_buffer,
        };
        let doc = json!({"widgets":[],"state":{"show":false},"view":ject_native::callback(4),
                         "on_event":ject_native::callback(5),"shortcuts":{"F5":"open","Primary+G":"jump"}});
        let session = Rc::new(RefCell::new(
            Session::new(doc.as_object().unwrap().clone(), &host).unwrap(),
        ));
        let mut app = App {
            session: Rc::clone(&session), view: View::new(), title: "Test".into(), close: false, picker: Picker::default(), runner: Runner::default(),
        };
        let mut ui = Ui::new(theme::named("metro-dark"));
        let viewport = Rect::new(0., 0., 680., 560.);
        let rebuild = |app: &mut App, ui: &mut Ui| {
            ui.reconcile(app.view(viewport), viewport);
            app.after_reconcile(ui);
        };
        let deliver = |app: &mut App, ui: &mut Ui| {
            let events = ui.drain_events().collect::<Vec<_>>();
            for event in events {
                app.event(event, ui);
            }
        };
        let source = Id::from("source");
        rebuild(&mut app, &mut ui);
        assert!(ui.widget_geometry(source).is_none());
        assert!(app.shortcut(&Key::F5, Modifiers::default(), false, &mut ui));
        rebuild(&mut app, &mut ui);
        assert!(ui.text_focused());
        assert!(session.borrow().output.focus.is_none());
        assert_eq!(session.borrow().output.values["source"], "αβ\nsecond\nthird");
        assert_eq!(ui.drain_events().count(), 0, "moving the caret is not an edit");

        ui.input(Input::Text("!".into()));
        deliver(&mut app, &mut ui);
        rebuild(&mut app, &mut ui);
        assert_eq!(session.borrow().output.values["source"], "αβ\n!second\nthird");

        let primary = if cfg!(target_os = "macos") {
            Modifiers { command: true, ..Modifiers::default() }
        } else {
            Modifiers { control: true, ..Modifiers::default() }
        };
        assert!(app.shortcut(&Key::Character("g".into()), primary, false, &mut ui));
        rebuild(&mut app, &mut ui);
        for (id, line) in [("query", Some(1)), ("disabled", None), ("other", None),
                           ("missing", None), ("source", Some(0)), ("source", Some(4))] {
            assert!(!ui.focus_text(Id::from(id), line), "invalid target {id} {line:?}");
        }
        // Programmatic focus cannot steal the IME's active input.
        ui.input(Input::ImePreedit("仮".into(), Some((0, 3))));
        assert!(!ui.focus_text(Id::from("query"), None));
        assert!(!ui.focus_text(source, Some(1)));
        ui.input(Input::ImePreedit(String::new(), None));
        ui.input(Input::Text("?".into()));
        deliver(&mut app, &mut ui);
        rebuild(&mut app, &mut ui);
        assert_eq!(session.borrow().output.values["source"], "αβ\n!second\n?third");

        for expected in ["αβ\n!second\nthird", "αβ\nsecond\nthird"] {
            ui.input(Input::Key { key: Key::Character("z".into()), modifiers: primary });
            deliver(&mut app, &mut ui);
            rebuild(&mut app, &mut ui);
            assert_eq!(session.borrow().output.values["source"], expected);
        }
    }

    #[test]
    fn editor_gutter_matches_scrolled_layout_and_fill_reacts_to_panes() {
        use ::brockmann::scene::Primitive;

        let text = (1..=90).map(|row| format!("print {row}")).collect::<Vec<_>>().join("\n");
        let tall = Rect::new(0., 0., 840., 640.);
        let small = Rect::new(0., 0., 840., 460.);
        let editor = json!({"kind":"multiline","id":"source","value":text,"line_numbers":true,"fill":true,"syntax":"ject"});
        let pane = json!({"kind":"multiline","id":"console","read_only":true,"value":"result","height":110});
        let id = Id::from("source");
        let mut view = View::new();
        let mut ui = Ui::new(theme::named("studio"));
        let nodes = [editor.clone(), pane];
        ui.reconcile(view.build(&nodes, &Map::new(), tall).unwrap(), tall);
        let full = ui.widget_geometry(id).unwrap().0;
        ui.reconcile(view.build(&nodes, &Map::new(), small).unwrap(), small);
        let short = ui.widget_geometry(id).unwrap().0;
        assert!(short.h + 170. < full.h);
        ui.reconcile(view.build(&[editor], &Map::new(), small).unwrap(), small);
        assert!(ui.widget_geometry(id).unwrap().0.h >= short.h + 110.);
        assert!(ui.focus_text(id, Some(90)));
        let caret = ui.ime_cursor_rect().unwrap();
        let scene = ui.scene();
        let number = scene.draws.iter().find_map(|draw| match &draw.primitive {
            Primitive::Text { text, bounds, .. } if text == "90" => Some(*bounds),
            _ => None,
        }).expect("scrolled logical line number");
        assert!(number.x < caret.x);
        assert!((number.y - caret.y).abs() <= 2., "line {number:?}, caret {caret:?}");
        assert!(!scene.draws.iter().any(|draw| matches!(&draw.primitive,
            Primitive::Text { text, .. } if text == "1"
        )));
        ui.input(::brockmann::ui::Input::Text("#".into()));
        assert!(ui.drain_events().any(|event| matches!(event,
            Event::Changed(_, UiValue::Text(edited)) if edited.ends_with("\n#print 90")
        )));
    }

    #[test]
    fn hidden_retained_buffers_preserve_independent_undo_until_closed() {
        use ::brockmann::ui::Input;

        let mut view = View::new();
        let viewport = Rect::new(0., 0., 675., 550.);
        let mut ui = Ui::new(theme::named("studio"));
        let mut values = Map::from_iter([("first".into(), json!("alpha")), ("second".into(), json!("beta"))]);
        let render = |view: &mut View, ui: &mut Ui, values: &Map<String, Value>, first: bool, keep_first: bool| {
            let mut nodes = vec![json!({"kind":"multiline","id":"second","buffer_key":"tab2","visible":!first,"retain_buffer":true})];
            if keep_first {
                nodes.push(json!({"kind":"multiline","id":"first","buffer_key":"tab1","visible":first,"retain_buffer":true}));
            }
            ui.reconcile(view.build(&nodes, values, viewport).unwrap(), viewport);
        };
        let pull = |ui: &mut Ui| ui.drain_events().find_map(|e| match e {
            Event::Changed(_, UiValue::Text(text)) => Some(text),
            _ => None,
        });
        let primary = if cfg!(target_os = "macos") {
            Modifiers { command: true, ..Modifiers::default() }
        } else {
            Modifiers { control: true, ..Modifiers::default() }
        };
        let a = physical_id("first", Some("tab1"));
        let b = physical_id("second", Some("tab2"));
        render(&mut view, &mut ui, &values, true, true);
        assert!(ui.focus_text(a, Some(1)));
        ui.input(Input::Text("!".into()));
        assert_eq!(pull(&mut ui).as_deref(), Some("!alpha"));
        values.insert("first".into(), json!("!alpha"));
        render(&mut view, &mut ui, &values, false, true);
        assert!(ui.widget_geometry(a).is_none());
        assert!(!ui.focus_text(a, None));
        assert!(ui.focus_text(b, Some(1)));
        ui.input(Input::Text("?".into()));
        assert_eq!(pull(&mut ui).as_deref(), Some("?beta"));
        values.insert("second".into(), json!("?beta"));
        render(&mut view, &mut ui, &values, true, true);
        assert!(ui.focus_text(a, None));
        ui.input(Input::Key { key: Key::Character("z".into()), modifiers: primary });
        assert_eq!(pull(&mut ui).as_deref(), Some("alpha"));
        values.insert("first".into(), json!("alpha"));
        render(&mut view, &mut ui, &values, false, true);
        assert!(ui.focus_text(b, None));
        ui.input(Input::Key { key: Key::Character("z".into()), modifiers: primary });
        assert_eq!(pull(&mut ui).as_deref(), Some("beta"));
        values.insert("second".into(), json!("beta"));
        render(&mut view, &mut ui, &values, false, false);
        render(&mut view, &mut ui, &values, true, true);
        assert!(ui.focus_text(a, None));
        ui.input(Input::Key { key: Key::Character("y".into()), modifiers: primary });
        assert_eq!(pull(&mut ui), None);
    }

    #[test]
    fn search_range_selects_unicode_without_editing_and_preserves_undo() {
        use ::brockmann::ui::Input;

        let text = "one\nλ🙂 beta\nlast";
        let nodes = [json!({"kind":"multiline","id":"source","value":text,"height":120})];
        let viewport = Rect::new(0., 0., 680., 560.);
        let mut ui = Ui::new(theme::named("studio"));
        ui.reconcile(View::new().build(&nodes, &Map::new(), viewport).unwrap(), viewport);
        let id = Id::from("source");
        assert!(!ui.focus_text_range(id, 2, 0, 3));
        assert!(!ui.focus_text_range(id, 2, 2, 90));
        assert!(!ui.focus_text_range(id, 2, 3, 1));
        assert!(ui.focus_text_range(id, 2, 1, 3));
        let color = theme::named("studio").accent.alpha(0.4);
        let selected: Vec<_> = ui.scene().draws.iter().filter_map(|draw| match draw.primitive {
            ::brockmann::scene::Primitive::Rect { color: found, bounds, .. } if found == color => Some(bounds),
            _ => None,
        }).collect();
        assert_eq!(selected.len(), 1, "only one logical line is selected");
        assert!((selected[0].y - ui.ime_cursor_rect().unwrap().y).abs() <= 2.);
        assert!(!ui.drain_events().any(|e| matches!(e, Event::Changed(..))));
        ui.input(Input::ImePreedit("仮".into(), Some((0, 3))));
        assert!(!ui.focus_text_range(id, 1, 1, 2));
        ui.input(Input::ImePreedit(String::new(), None));
        ui.input(Input::Text("•".into()));
        assert!(ui.drain_events().any(|e| matches!(e,
            Event::Changed(_, UiValue::Text(edited)) if edited == "one\n• beta\nlast"
        )));
        let primary = if cfg!(target_os = "macos") {
            Modifiers { command: true, ..Modifiers::default() }
        } else {
            Modifiers { control: true, ..Modifiers::default() }
        };
        ui.input(Input::Key { key: Key::Character("z".into()), modifiers: primary });
        assert!(ui.drain_events().any(|e| matches!(e,
            Event::Changed(_, UiValue::Text(edited)) if edited == text
        )));
        assert_eq!(shortcut_chord(&Key::F3, Modifiers { shift: true, ..Modifiers::default() }, false).as_deref(), Some("Shift+F3"));
    }

    #[test]
    fn line_jump_scrolls_a_long_buffer_to_show_the_caret() {
        let text = (1..=90).map(|row| format!("line {row}")).collect::<Vec<_>>().join("\n");
        let nodes = [json!({"kind":"multiline","id":"source","value":text,"height":120})];
        let viewport = Rect::new(0., 0., 680., 560.);
        let mut ui = Ui::new(theme::named("metro-dark"));
        let tree = View::new().build(&nodes, &Map::new(), viewport).unwrap();
        ui.reconcile(tree, viewport);
        let id = Id::from("source");
        let (bounds, _) = ui.widget_geometry(id).unwrap();
        assert!(ui.focus_text(id, Some(90)));
        let caret = ui.ime_cursor_rect().expect("target line should be shaped");
        assert!(caret.y >= bounds.y && caret.y + caret.h <= bounds.y + bounds.h);
        ui.input(::brockmann::ui::Input::Text("!".into()));
        let mut events = ui.drain_events();
        let Some(Event::Changed(_, UiValue::Text(edited))) = events.next() else {
            panic!("typing should update the focused editor");
        };
        assert!(edited.ends_with("\n!line 90"));
    }

    #[test]
    fn toolkit_pointer_events_update_ject_state_rebuild_the_view_and_close() {
        use ::brockmann::{
            ui::{Input, PointerButton},
            Point,
        };
        let host = ject_native::HostV1 {
            call_callback: mock_callback,
            free_buffer: ject_native::free_buffer,
        };
        let document = json!({"widgets":[],"state":{"count":0},"view":ject_native::callback(1),"on_event":ject_native::callback(2)});
        let session = Rc::new(RefCell::new(
            Session::new(document.as_object().unwrap().clone(), &host).unwrap(),
        ));
        let mut app = App {
            session: Rc::clone(&session),
            view: View::new(),
            title: "Counter".into(),
            close: false, picker: Picker::default(), runner: Runner::default(),
        };
        let mut ui = Ui::new(theme::named("metro-dark"));
        let viewport = Rect::new(0., 0., 680., 560.);
        let tree = app.view(viewport);
        ui.reconcile(tree, viewport);
        for key in ["increment", "close"] {
            let (rect, _) = ui.widget_geometry(Id::from(key)).unwrap();
            let position = Point::new(rect.x + rect.w / 2., rect.y + rect.h / 2.);
            ui.input(Input::Down {
                position,
                button: PointerButton::Primary,
                touch: false,
            });
            let events: Vec<_> = ui.drain_events().collect();
            assert!(!events.is_empty(), "button must produce a toolkit event");
            for event in events {
                app.event(event, &mut ui);
            }
            ui.input(Input::Up(position));
            let tree = app.view(viewport);
            ui.reconcile(tree, viewport);
        }
        assert_eq!(session.borrow().output.values["count"], json!(1));
        assert_eq!(session.borrow().widgets[0]["text"], json!("Count: 1"));
        assert!(app.should_close());
    }

    #[test]
    fn grids_use_available_width_and_collapsed_defaults_are_preserved() {
        let mut view = View::new();
        let values = Map::new();
        let nodes = json!([
            {"kind":"grid","columns":2,"spacing":8,"children":[{"kind":"button","id":"a"},{"kind":"button","id":"b"}]},
            {"kind":"collapsible","text":"More","open":false,"children":[{"kind":"label","text":"Hidden"}]}
        ]);
        let tree = view
            .build(
                nodes.as_array().unwrap(),
                &values,
                Rect::new(0., 0., 680., 560.),
            )
            .unwrap();
        assert_eq!(
            tree.children[0].children[0].children[0].size.width,
            Some(312.)
        );
        assert_eq!(tree.children[1].children.len(), 1);
        assert!(!view.collapsed["@jgui:root/1"]);
    }

    #[test]
    fn native_plot_renders_and_supports_wheel_zoom_and_drag_pan() {
        use ::brockmann::{
            scene::Primitive,
            ui::{Input, PointerButton},
            Point,
        };
        let nodes = json!([{
            "kind":"plot",
            "id":"metrics",
            "text":"Resource usage",
            "chart":"line",
            "height":280,
            "labels":["a","b","c"],
            "series":[{"name":"CPU","values":[0,5,1],"color":"#4f86f7"}]
        }]);
        let mut view = View::new();
        let tree = view
            .build(
                nodes.as_array().unwrap(),
                &Map::new(),
                Rect::new(0., 0., 720., 560.),
            )
            .unwrap();
        assert!(tree.children[0].plot.is_some());

        let mut ui = Ui::new(theme::named("metro-dark"));
        let viewport = Rect::new(0., 0., 720., 560.);
        ui.reconcile(tree, viewport);
        let (bounds, _) = ui.widget_geometry(Id::from("metrics")).unwrap();
        let pointer = Point::new(bounds.x + bounds.w / 2., bounds.y + bounds.h / 2.);
        let series_lines = |scene: &::brockmann::scene::Scene| {
            scene
                .draws
                .iter()
                .filter_map(|draw| match &draw.primitive {
                    Primitive::Line {
                        from, to, width, ..
                    } if *width == 2. => Some((*from, *to)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        ui.input(Input::Move(pointer));
        let initial = series_lines(&ui.scene());
        assert!(
            !initial.is_empty(),
            "native line chart must produce plot strokes"
        );
        ui.input(Input::Wheel { delta: 1. });
        let zoomed = series_lines(&ui.scene());
        assert_ne!(initial, zoomed, "wheel input should zoom the plotted data");

        ui.input(Input::Down {
            position: pointer,
            button: PointerButton::Primary,
            touch: false,
        });
        let moved = Point::new(pointer.x + 24., pointer.y + 12.);
        ui.input(Input::Move(moved));
        ui.input(Input::Up(moved));
        let panned = series_lines(&ui.scene());
        assert_ne!(zoomed, panned, "drag input should pan the plotted data");
    }
    #[test]
    fn output_is_selectable_but_ignores_editing_and_ime() {
        use ::brockmann::ui::{Input, Key, Modifiers};
        let nodes = json!([{
            "kind":"multiline", "id":"terminal", "label":"Output",
            "value":"first\nsecond", "height":224, "read_only":true,
        }]);
        let mut view = View::new();
        let viewport = Rect::new(0., 0., 720., 560.);
        let tree = view.build(nodes.as_array().unwrap(), &Map::new(), viewport).unwrap();
        let mut ui = Ui::new(theme::named("metro-dark"));
        ui.reconcile(tree, viewport);
        ui.input(Input::Key { key: Key::Tab, modifiers: Modifiers::default() });
        ui.input(Input::Text("typed".into()));
        ui.input(Input::ImePreedit("preedit".into(), None));
        ui.input(Input::ImeCommit("committed".into()));
        for key in [Key::Backspace, Key::Delete, Key::Enter] {
            ui.input(Input::Key { key, modifiers: Modifiers::default() });
        }
        assert!(!ui.drain_events().any(|e| matches!(e, Event::Changed(..))));
        let access = ui.accessibility_tree(1.);
        assert_eq!(access.focus.0, Id::from("terminal").0);
        let entry = access
            .nodes
            .iter()
            .find(|(id, _)| id.0 == Id::from("terminal").0)
            .unwrap();
        assert_eq!(entry.1.value(), Some("first\nsecond"));
        assert!(entry.1.is_read_only());
    }

}
