use crate::{theme, Output};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub(crate) fn valid_shortcut(chord: &str) -> bool {
    if matches!(chord, "F3" | "Shift+F3" | "F5" | "F6") {
        return true;
    }
    let Some(letter) = chord
        .strip_prefix("Primary+Shift+")
        .or_else(|| chord.strip_prefix("Primary+"))
    else {
        return false;
    };
    letter.len() == 1
        && letter.as_bytes()[0].is_ascii_uppercase()
        && !["A", "C", "V", "X", "Y", "Z"].contains(&letter)
}

pub(crate) fn text(widget: &Value, key: &str) -> String {
    widget
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn callback(widget: &Value, key: &str) -> Option<u64> {
    widget.get(key).and_then(ject_native::callback_id)
}

pub(crate) fn emit_event(
    host: *const ject_native::HostV1,
    callback: Option<u64>,
    kind: &str,
    id: &str,
    value: Value,
    values: &Map<String, Value>,
) -> Result<Value, String> {
    let Some(callback) = callback else {
        return Ok(Value::Null);
    };
    let event = json!({
        "kind": kind,
        "id": id,
        "value": value,
        "values": values,
    });
    unsafe { ject_native::invoke_callback(host, callback, vec![event]) }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FocusRequest {
    pub id: String,
    pub line: Option<usize>,
    pub columns: Option<(usize, usize)>,
}

fn focus_request(value: &Value) -> Option<FocusRequest> {
    fn whole(value: &Value) -> Option<usize> {
        let n = value.as_f64()?;
        // Ject can encode whole numbers as JSON floats. Bound before casting.
        if n.fract() != 0. || !(1. ..= f64::from(u32::MAX)).contains(&n) {
            return None;
        }
        usize::try_from(n as u32).ok()
    }
    let (id, line, columns) = if let Some(id) = value.as_str() {
        (id, None, None)
    } else {
        let request = value.as_object()?;
        let id = request.get("id")?.as_str()?;
        let line = match request.get("line") {
            None => None,
            Some(line) => Some(whole(line)?),
        };
        let columns = match (request.get("column"), request.get("end_column")) {
            (None, None) => None,
            (Some(start), finish) if line.is_some() => {
                let start = whole(start)?;
                let finish = match finish {
                    Some(finish) => whole(finish)?,
                    None => start,
                };
                if finish < start {
                    return None;
                }
                Some((start, finish))
            }
            _ => return None,
        };
        (id, line, columns)
    };
    (!id.is_empty()).then(|| FocusRequest { id: id.into(), line, columns })
}

pub(crate) fn merge_action(action: &Value, output: &mut Output) -> bool {
    let Some(action) = action.as_object() else {
        return false;
    };
    if let Some(values) = action
        .get("set")
        .or_else(|| action.get("values"))
        .and_then(Value::as_object)
    {
        output.values.extend(values.clone());
    }
    if let Some(request) = action.get("focus").and_then(focus_request) {
        output.focus = Some(request);
    }
    if let Some(request) = action.get("dialog").and_then(crate::picker::Request::parse) {
        output.dialog = Some(request);
    }
    action
        .get("close")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn children(widget: &Value) -> &[Value] {
    widget
        .get("children")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(crate) fn find_widget<'a>(widgets: &'a [Value], id: &str) -> Option<&'a Value> {
    for widget in widgets {
        if widget.get("id").and_then(Value::as_str) == Some(id) {
            return Some(widget);
        }
        if let Some(found) = find_widget(children(widget), id) {
            return Some(found);
        }
    }
    None
}

// Seed every bound widget before the first event, including hidden children.
// Explicit document state takes precedence over constructor defaults.
pub(crate) fn initial_values(document: &Map<String, Value>) -> Map<String, Value> {
    fn collect(widgets: &[Value], values: &mut Map<String, Value>) {
        for widget in widgets {
            let kind = widget.get("kind").and_then(Value::as_str).unwrap_or("");
            let default = match kind {
                "text_input" | "password" | "multiline" | "select" | "radio" => Some(json!("")),
                "checkbox" | "toggle" => Some(json!(false)),
                "slider" | "number_input" | "meter" => Some(json!(0)),
                "value_text" => Some(Value::Null),
                _ => None,
            };
            if let (Some(id), Some(default)) = (widget.get("id").and_then(Value::as_str), default) {
                values.insert(
                    id.to_owned(),
                    widget.get("value").cloned().unwrap_or(default),
                );
            }
            collect(children(widget), values);
        }
    }
    let mut values = Map::new();
    if let Some(widgets) = document.get("widgets").and_then(Value::as_array) {
        collect(widgets, &mut values);
    }
    if let Some(state) = document.get("state").and_then(Value::as_object) {
        values.extend(state.clone());
    }
    values
}

pub(crate) fn validate_document(document: &Map<String, Value>) -> Result<(), String> {
    const MAX_WIDGETS: usize = 10_000;
    const MAX_LAYOUT_DEPTH: usize = 64;

    fn validate_plot(widget: &Value, location: &str) -> Result<(), String> {
        let chart = widget
            .get("chart")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{location}.chart must be a string"))?;
        if !["line", "scatter", "bar"].contains(&chart) {
            return Err(format!("{location}.chart must be line, scatter, or bar"));
        }
        let series = widget
            .get("series")
            .and_then(Value::as_array)
            .filter(|series| !series.is_empty() && series.len() <= 8)
            .ok_or_else(|| format!("{location}.series must contain 1 to 8 series"))?;
        let mut sample_count = None;
        for (series_index, item) in series.iter().enumerate() {
            let series_location = format!("{location}.series[{series_index}]");
            if item.get("name").is_some_and(|value| !value.is_string()) {
                return Err(format!("{series_location}.name must be a string"));
            }
            if let Some(color) = item.get("color") {
                let valid = color.as_str().is_some_and(|color| {
                    color.len() == 7
                        && color.starts_with('#')
                        && color[1..].chars().all(|c| c.is_ascii_hexdigit())
                });
                if !valid {
                    return Err(format!(
                        "{series_location}.color must be a six-digit hex color"
                    ));
                }
            }
            let count = if chart == "scatter" {
                let points = item
                    .get("points")
                    .and_then(Value::as_array)
                    .filter(|points| !points.is_empty() && points.len() <= 1000)
                    .ok_or_else(|| {
                        format!("{series_location}.points must contain 1 to 1000 [x, y] pairs")
                    })?;
                for (point_index, point) in points.iter().enumerate() {
                    let pair =
                        point
                            .as_array()
                            .filter(|pair| pair.len() == 2)
                            .ok_or_else(|| {
                                format!(
                                "{series_location}.points[{point_index}] must be an [x, y] pair"
                            )
                            })?;
                    if pair.iter().any(|value| {
                        value
                            .as_f64()
                            .is_none_or(|number| !number.is_finite() || number.abs() > 1e15)
                    }) {
                        return Err(format!(
                            "{series_location}.points[{point_index}] must contain finite values within +/- 1e15"
                        ));
                    }
                }
                points.len()
            } else {
                let values = item
                    .get("values")
                    .and_then(Value::as_array)
                    .filter(|values| !values.is_empty() && values.len() <= 1000)
                    .ok_or_else(|| {
                        format!("{series_location}.values must contain 1 to 1000 numbers")
                    })?;
                if values.iter().any(|value| {
                    value
                        .as_f64()
                        .is_none_or(|number| !number.is_finite() || number.abs() > 1e15)
                }) {
                    return Err(format!(
                        "{series_location}.values must contain finite numbers within +/- 1e15"
                    ));
                }
                values.len()
            };
            if let Some(expected) = sample_count {
                if count != expected {
                    return Err(format!(
                        "{location}.series must all have the same number of samples"
                    ));
                }
            } else {
                sample_count = Some(count);
            }
        }
        if let Some(labels) = widget.get("labels") {
            let labels = labels
                .as_array()
                .filter(|labels| labels.iter().all(Value::is_string))
                .ok_or_else(|| format!("{location}.labels must be an array of strings"))?;
            if !labels.is_empty() && Some(labels.len()) != sample_count {
                return Err(format!(
                    "{location}.labels must match the number of plotted samples"
                ));
            }
        }
        Ok(())
    }

    fn validate_widgets(
        widgets: &[Value],
        path: &str,
        ids: &mut HashSet<String>,
        widget_count: &mut usize,
        depth: usize,
    ) -> Result<(), String> {
        const KINDS: [&str; 30] = [
            "row",
            "editor_split",
            "wrap",
            "column",
            "group",
            "card",
            "collapsible",
            "scroll",
            "grid",
            "heading",
            "label",
            "code",
            "link",
            "badge",
            "separator",
            "spacer",
            "progress",
            "meter",
            "value_text",
            "text_input",
            "password",
            "multiline",
            "checkbox",
            "toggle",
            "slider",
            "number_input",
            "select",
            "radio",
            "button",
            "plot",
        ];
        if depth > MAX_LAYOUT_DEPTH {
            return Err(format!(
                "{path} exceeds the maximum layout depth of {MAX_LAYOUT_DEPTH}"
            ));
        }
        for (index, widget) in widgets.iter().enumerate() {
            *widget_count = widget_count
                .checked_add(1)
                .ok_or("document contains too many widgets")?;
            if *widget_count > MAX_WIDGETS {
                return Err(format!("document contains more than {MAX_WIDGETS} widgets"));
            }
            let location = format!("{path}[{index}]");
            let kind = widget
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{location}.kind must be a string"))?;
            if !KINDS.contains(&kind) {
                return Err(format!("{location} has unknown widget kind '{kind}'"));
            }
            let requires_id = matches!(
                kind,
                "meter"
                    | "value_text"
                    | "text_input"
                    | "password"
                    | "multiline"
                    | "checkbox"
                    | "toggle"
                    | "slider"
                    | "number_input"
                    | "select"
                    | "radio"
                    | "button"
                    | "plot"
            );
            if requires_id && widget.get("id").is_none() {
                return Err(format!("{location}.id must be a non-empty string"));
            }
            if let Some(id) = widget.get("id") {
                let id = id
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| format!("{location}.id must be a non-empty string"))?;
                if id.starts_with("@jgui:") {
                    return Err(format!("{location}.id uses the reserved @jgui: prefix"));
                }
                if !ids.insert(id.to_string()) {
                    return Err(format!("{location}.id duplicates '{id}'"));
                }
            }
            for callback_key in ["on_change", "on_click"] {
                if let Some(value) = widget.get(callback_key) {
                    if !value.is_null() && ject_native::callback_id(value).is_none() {
                        return Err(format!(
                            "{location}.{callback_key} must be a callback or nil"
                        ));
                    }
                }
            }
            for key in ["text", "label", "url", "tooltip"] {
                if widget.get(key).is_some_and(|value| !value.is_string()) {
                    return Err(format!("{location}.{key} must be a string"));
                }
            }
            for key in ["enabled", "visible", "open", "close"] {
                if widget.get(key).is_some_and(|value| !value.is_boolean()) {
                    return Err(format!("{location}.{key} must be a boolean"));
                }
            }
            if let Some(retain) = widget.get("retain_buffer") {
                if kind != "multiline" || !retain.is_boolean() ||
                    (retain == &Value::Bool(true) && (widget["id"].as_str().is_none() || widget["buffer_key"].as_str().is_none())) {
                    return Err(format!("{location}.retain_buffer requires a multiline widget with an explicit id and buffer_key"));
                }
            }
            for key in ["line_numbers", "fill", "compact", "visible_rule", "hug", "code_editing", "tab_navigation"] {
                if let Some(value) = widget.get(key) {
                    let allowed = match key {
                        "line_numbers" | "code_editing" | "tab_navigation" => kind == "multiline",
                        "fill" => matches!(kind, "multiline" | "column" | "editor_split"),
                        "compact" => kind == "button",
                        "hug" => kind == "row",
                        _ => kind == "separator",
                    };
                    if !value.is_boolean() || !allowed {
                        return Err(format!("{location}.{key} is not valid for this widget"));
                    }
                }
            }
            if let Some(submit) = widget.get("submit") {
                if kind != "text_input" || !submit.as_str().is_some_and(|id| {
                    !id.is_empty() && id.len() <= 80 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                }) {
                    return Err(format!("{location}.submit expects a command ID on a text_input"));
                }
            }
            if kind == "editor_split" && !widget.get("children").and_then(Value::as_array).is_some_and(|panes|
                (1..=2).contains(&panes.len()) && panes.iter().all(|pane| pane["kind"] == "column")) {
                return Err(format!("{location}.children expects a main column and optionally a leading sidebar column"));
            }
            if let Some(icon) = widget.get("icon") {
                if kind != "button" || icon.as_str().and_then(::brockmann::icons::ToolbarIcon::from_name).is_none() {
                    return Err(format!("{location}.icon must be a supported Lucide name on a button"));
                }
            }
            if let Some(only) = widget.get("icon_only") {
                if kind != "button" || !only.is_boolean() || (only == &Value::Bool(true) &&
                    (widget["icon"].as_str().is_none() || !widget["text"].as_str().is_some_and(|s| !s.trim().is_empty()))) {
                    return Err(format!("{location}.icon_only requires a button with icon and nonempty text"));
                }
            }
            if let Some(style) = widget.get("style") {
                if kind != "button" || !matches!(style.as_str(), Some("quiet" | "accent" | "selected-tab")) {
                    return Err(format!("{location}.style must be quiet, accent, or selected-tab on a button"));
                }
            }
            if let Some(role) = widget.get("role") {
                if !matches!(kind, "label" | "badge") || !matches!(role.as_str(), Some("caption" | "mono")) {
                    return Err(format!("{location}.role must be caption or mono on a label"));
                }
            }
            if let Some(syntax) = widget.get("syntax").filter(|syntax| !syntax.is_null()) {
                if kind != "multiline" || syntax.as_str() != Some("ject") {
                    return Err(format!("{location}.syntax only supports 'ject' on multiline widgets"));
                }
            }
            if let Some(key) = widget.get("buffer_key").filter(|key| !key.is_null()) {
                if kind != "multiline" || !key.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128) {
                    return Err(format!("{location}.buffer_key must be a non-empty string of at most 128 bytes for a multiline widget"));
                }
            }
            if let Some(read_only) = widget.get("read_only") {
                if kind != "multiline" || !read_only.is_boolean() {
                    return Err(format!("{location}.read_only is a boolean for multiline widgets"));
                }
                if read_only == true && widget.get("on_change").is_some_and(|f| !f.is_null()) {
                    return Err(format!("{location}: read-only multiline widgets cannot have an on_change handler"));
                }
            }
            let value_type = match kind {
                "text_input" | "password" | "multiline" | "select" | "radio" => Some("string"),
                "checkbox" | "toggle" => Some("boolean"),
                "slider" | "number_input" | "progress" | "meter" | "spacer" => Some("number"),
                _ => None,
            };
            if let (Some(value), Some(expected)) = (widget.get("value"), value_type) {
                let valid = match expected {
                    "string" => value.is_string(),
                    "boolean" => value.is_boolean(),
                    _ => value.as_f64().is_some_and(f64::is_finite),
                };
                if !valid {
                    return Err(format!("{location}.value must be a {expected}"));
                }
            }
            for key in ["min", "max", "speed", "height", "spacing"] {
                if let Some(value) = widget.get(key) {
                    let number = value
                        .as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| format!("{location}.{key} must be a finite number"))?;
                    if matches!(key, "speed" | "height") && number <= 0.0
                        || key == "spacing" && number < 0.0
                    {
                        return Err(format!("{location}.{key} is out of range"));
                    }
                }
            }
            if kind == "slider" {
                let min = widget.get("min").and_then(Value::as_f64).unwrap_or(0.0);
                let max = widget.get("max").and_then(Value::as_f64).unwrap_or(100.0);
                if min > max {
                    return Err(format!("{location}.min must not exceed max"));
                }
            }
            if kind == "plot" {
                let height = widget.get("height").and_then(Value::as_f64).unwrap_or(320.);
                if !(200. ..=1200.).contains(&height) {
                    return Err(format!("{location}.height must be from 200 to 1200"));
                }
                validate_plot(widget, &location)?;
            }
            if kind == "grid"
                && !widget
                    .get("columns")
                    .and_then(Value::as_u64)
                    .is_some_and(|n| n > 0)
            {
                return Err(format!("{location}.columns must be a positive integer"));
            }
            if matches!(kind, "select" | "radio")
                && !widget
                    .get("options")
                    .and_then(Value::as_array)
                    .is_some_and(|options| options.iter().all(Value::is_string))
            {
                return Err(format!("{location}.options must be an array of strings"));
            }
            if let Some(children) = widget.get("children") {
                let children = children
                    .as_array()
                    .ok_or_else(|| format!("{location}.children must be an array"))?;
                validate_widgets(
                    children,
                    &format!("{location}.children"),
                    ids,
                    widget_count,
                    depth + 1,
                )?;
            }
        }
        Ok(())
    }

    let widgets = document
        .get("widgets")
        .and_then(Value::as_array)
        .ok_or("document.widgets must be an array")?;
    if document
        .get("title")
        .is_some_and(|title| !title.is_string())
    {
        return Err("document.title must be a string".into());
    }
    for key in ["width", "height"] {
        let value = match document.get(key) {
            Some(value) => value
                .as_f64()
                .ok_or_else(|| format!("document.{key} must be a positive number"))?,
            None => 1.0,
        };
        if !value.is_finite() || value <= 0.0 {
            return Err(format!("document.{key} must be a positive number"));
        }
    }
    if document
        .get("state")
        .is_some_and(|state| !state.is_object())
    {
        return Err("document.state must be a dictionary".into());
    }
    if document
        .get("theme")
        .is_some_and(|theme| !theme.is_string())
    {
        return Err("document.theme must be a string".into());
    }
    theme::validate(
        document
            .get("theme")
            .and_then(Value::as_str)
            .unwrap_or("linen"),
    )?;
    for key in ["view", "on_event"] {
        if document
            .get(key)
            .is_some_and(|v| !v.is_null() && ject_native::callback_id(v).is_none())
        {
            return Err(format!("document.{key} must be a callback or nil"));
        }
    }
    if document.get("confirm_close").is_some_and(|v| !v.is_boolean()) {
        return Err("document.confirm_close must be a boolean".into());
    }
    let has_handler = document.get("on_event").and_then(ject_native::callback_id).is_some();
    if document.get("confirm_close").and_then(Value::as_bool) == Some(true) && !has_handler {
        return Err("confirm_close requires an app event handler".into());
    }
    if let Some(value) = document.get("runner_executable").filter(|v| !v.is_null()) {
        if !has_handler || !value.as_str().is_some_and(|p| std::path::Path::new(p).is_absolute()) {
            return Err("runner_executable requires an app event handler and a trusted absolute path".into());
        }
    }
    if let Some(value) = document.get("shortcuts") {
        let shortcuts = value.as_object().ok_or("document.shortcuts must be a dictionary")?;
        if shortcuts.len() > 32 {
            return Err("document.shortcuts supports at most 32 bindings".into());
        }
        if !shortcuts.is_empty() && !has_handler {
            return Err("shortcuts require an app event handler".into());
        }
        for (chord, command) in shortcuts {
            if !valid_shortcut(chord) {
                return Err(format!("invalid or reserved shortcut '{chord}'"));
            }
            if !command.as_str().is_some_and(|s| !s.trim().is_empty() && s.len() <= 128) {
                return Err("shortcut command IDs must be nonempty strings of at most 128 bytes".into());
            }
        }
    }
    let mut widget_count = 0;
    validate_widgets(
        widgets,
        "document.widgets",
        &mut HashSet::new(),
        &mut widget_count,
        0,
    )
}
