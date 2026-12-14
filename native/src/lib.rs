mod annotations;
mod brockmann;
mod document;
mod picker;
mod runner;
mod theme;

use document::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Output {
    values: Map<String, Value>,
    clicked: HashMap<String, bool>,
    error: Option<String>,
    focus: Option<FocusRequest>,
    dialog: Option<picker::Request>,
    run: Option<runner::Action>,
}

/// A session owns state independently of windows and graphics devices.
pub(crate) struct Session {
    document: Map<String, Value>,
    widgets: Vec<Value>,
    output: Output,
    host: *const ject_native::HostV1,
    view: Option<u64>,
    on_event: Option<u64>,
}

impl Session {
    fn new(document: Map<String, Value>, host: *const ject_native::HostV1) -> Result<Self, String> {
        validate_document(&document)?;
        let view = callback(&Value::Object(document.clone()), "view");
        let on_event = callback(&Value::Object(document.clone()), "on_event");
        let mut session = Self {
            output: Output {
                values: initial_values(&document),
                ..Output::default()
            },
            widgets: document["widgets"].as_array().unwrap().clone(),
            document,
            host,
            view,
            on_event,
        };
        session.refresh()?;
        Ok(session)
    }

    fn refresh(&mut self) -> Result<(), String> {
        let Some(view) = self.view else {
            return Ok(());
        };
        // View functions are pure descriptions. One persistent event handler keeps
        // callback handles bounded even when the view creates a new tree each time.
        let widgets = unsafe {
            ject_native::invoke_callback(
                self.host,
                view,
                vec![Value::Object(self.output.values.clone())],
            )
        }?;
        let nodes = widgets
            .as_array()
            .ok_or("app view must return an array of widgets")?;
        fn check(nodes: &[Value]) -> Result<(), String> {
            for node in nodes {
                if ["on_click", "on_change"]
                    .iter()
                    .any(|key| callback(node, key).is_some())
                {
                    return Err("app views use the app's on_event handler; widget callbacks are supported by gui.run".into());
                }
                check(children(node))?;
            }
            Ok(())
        }
        let mut description = self.document.clone();
        description.insert("widgets".into(), widgets.clone());
        validate_document(&description)?;
        check(nodes)?;
        // A newly introduced input gets its default once. Existing state survives
        // reordering and temporary removal because IDs identify state, not positions.
        for (key, value) in initial_values(&description) {
            self.output.values.entry(key).or_insert(value);
        }
        self.widgets = nodes.clone();
        Ok(())
    }

    fn event(&mut self, id: &str, kind: &str, value: Value) -> Result<bool, String> {
        if kind == "close-request" {
            if id != "window" {
                return Err("close-request expects the ID 'window'".into());
            }
            return Ok(self.request_close());
        }
        if kind == "shortcut" {
            if !self.document.get("shortcuts").and_then(Value::as_object)
                .is_some_and(|bindings| bindings.values().any(|command| command.as_str() == Some(id)))
            {
                return Err(format!("undeclared shortcut command '{id}'"));
            }
            return Ok(self.safe_app_event(kind, id));
        }
        let widget = find_widget(&self.widgets, id)
            .ok_or_else(|| format!("document has no widget with ID '{id}'"))?
            .clone();
        if kind == "change" && widget["read_only"] == true {
            return Err(format!("widget '{id}' is read-only"));
        }
        if kind == "change" {
            self.output.values.insert(id.into(), value.clone());
        }
        if kind == "click" {
            self.output.clicked.insert(id.into(), true);
        }
        let key = match kind {
            "click" => "on_click",
            "change" => "on_change",
            _ => return Err("event kind must be 'change' or 'click'".into()),
        };
        let action = emit_event(
            self.host,
            callback(&widget, key),
            kind,
            id,
            value.clone(),
            &self.output.values,
        )?;
        let mut close = merge_action(&action, &mut self.output);
        self.record_run(kind, &action);
        let action = emit_event(
            self.host,
            self.on_event,
            kind,
            id,
            value,
            &self.output.values,
        )?;
        close |= merge_action(&action, &mut self.output);
        self.record_run(kind, &action);
        self.refresh()?;
        if !close && kind == "click" && widget["close"] == true {
            close = self.request_close();
        }
        Ok(close)
    }

    fn app_event(&mut self, kind: &str, id: &str, value: Value) -> Result<bool, String> {
        let action = emit_event(self.host, self.on_event, kind, id, value, &self.output.values)?;
        let close = merge_action(&action, &mut self.output);
        self.record_run(kind, &action);
        self.refresh()?;
        Ok(close)
    }

    fn record_run(&mut self, kind: &str, action: &Value) {
        if matches!(kind, "click" | "shortcut") {
            if let Some(request) = action.get("runner").and_then(runner::Action::parse) {
                self.output.run = Some(request);
            }
        }
    }

    fn request_close(&mut self) -> bool {
        if self.document.get("confirm_close").and_then(Value::as_bool) != Some(true) {
            return true;
        }
        self.safe_app_event("close-request", "window")
    }

    fn safe_app_event(&mut self, kind: &str, id: &str) -> bool {
        self.safe_app_event_value(kind, id, Value::Null)
    }

    fn safe_app_event_value(&mut self, kind: &str, id: &str, value: Value) -> bool {
        let previous = self.output.values.clone();
        let pending_focus = self.output.focus.clone();
        let pending_dialog = self.output.dialog.clone();
        let pending_run = self.output.run.clone();
        match self.app_event(kind, id, value) {
            Ok(close) => close,
            Err(_) => {
                // A failed guard must not destroy the live editor. Keep the
                // previous valid view/state, without logging application data.
                self.output.values = previous;
                self.output.focus = pending_focus;
                self.output.dialog = pending_dialog;
                self.output.run = pending_run;
                eprintln!("JGUI {kind} handler failed; window kept open");
                false
            }
        }
    }
}

fn call(
    function: &str,
    args: Vec<Value>,
    host: *const ject_native::HostV1,
) -> Result<Value, String> {
    if function == "themes" {
        return Ok(json!(theme::NAMES));
    }
    let document = args
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{function} expects a document"))?;
    match function {
        "validate" => {
            validate_document(document)?;
            Ok(Value::Bool(true))
        }
        "dispatch" => {
            let [_, Value::String(id), Value::String(kind), value] = args.as_slice() else {
                return Err("dispatch expects a document, widget ID, event kind, and value".into());
            };
            validate_document(document)?;
            let widget = find_widget(document["widgets"].as_array().unwrap(), id)
                .ok_or_else(|| format!("document has no widget with ID '{id}'"))?;
            let key = match kind.as_str() {
                "change" => "on_change",
                "click" => "on_click",
                _ => return Err("event kind must be 'change' or 'click'".into()),
            };
            if kind == "change" && widget["read_only"] == true {
                return Err(format!("widget '{id}' is read-only"));
            }
            let mut values = initial_values(document);
            if kind == "change" {
                values.insert(id.clone(), value.clone());
            }
            emit_event(
                host,
                callback(widget, key),
                kind,
                id,
                value.clone(),
                &values,
            )
        }
        "run" => brockmann::run(Session::new(document.clone(), host)?),
        "replay" => {
            let events = args
                .get(1)
                .and_then(Value::as_array)
                .ok_or("replay expects an array of events")?;
            let mut session = Session::new(document.clone(), host)?;
            let mut closed = false;
            for event in events {
                let id = event
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("event.id must be a string")?;
                let kind = event
                    .get("kind")
                    .and_then(Value::as_str)
                    .ok_or("event.kind must be a string")?;
                closed =
                    session.event(id, kind, event.get("value").cloned().unwrap_or(Value::Null))?;
                if closed {
                    break;
                }
            }
            Ok(
                json!({"values": session.output.values, "widgets": session.widgets, "closed": closed}),
            )
        }
        _ => Err(format!("unknown function '{function}'")),
    }
}

ject_native::ject_plugin_v2!(
    "jgui",
    ["run", "themes", "validate", "dispatch", "replay"],
    call
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_is_complete_before_rendering_and_explicit_state_wins() {
        let document = json!({"widgets": [
            {"kind": "column", "visible": false, "children": [
                {"kind": "text_input", "id": "name", "value": "default"},
                {"kind": "checkbox", "id": "ready"},
                {"kind": "slider", "id": "gain", "value": 3}
            ]},
            {"kind": "button", "id": "save"}
        ], "state": {"name": "override", "status": "idle"}});
        assert_eq!(
            initial_values(document.as_object().unwrap()),
            json!({"name": "override", "ready": false, "gain": 3, "status": "idle"})
                .as_object()
                .unwrap()
                .clone()
        );
    }

    #[test]
    fn malformed_fields_are_rejected_instead_of_silently_defaulted() {
        for fields in [
            json!({"width": "wide"}),
            json!({"height": null}),
            json!({"theme": 3}),
            json!({"view": "not a function"}),
            json!({"on_event": 42}),
        ] {
            let mut document = fields.as_object().unwrap().clone();
            document.insert("widgets".into(), json!([]));
            assert!(validate_document(&document).is_err());
        }
        for widget in [
            json!({"kind": "slider", "id": "x", "min": 10, "max": 2}),
            json!({"kind": "grid", "columns": 0}),
            json!({"kind": "select", "id": "x", "options": [1]}),
            json!({"kind": "checkbox", "id": "x", "value": "yes"}),
            json!({"kind": "label", "visible": "false"}),
            json!({"kind": "scroll", "height": -1}),
        ] {
            let document = json!({"widgets": [widget]});
            assert!(
                validate_document(document.as_object().unwrap()).is_err(),
                "{document}"
            );
        }
    }

    #[test]
    fn callback_actions_patch_state_and_request_close() {
        let mut output = Output::default();
        output.values.insert("tempo".into(), json!(120));
        let close = merge_action(
            &json!({ "set": { "tempo": 132, "status": "rendered" }, "close": true }),
            &mut output,
        );
        assert!(close);
        assert_eq!(output.values["tempo"], json!(132));
        assert_eq!(output.values["status"], json!("rendered"));
    }

    #[test]
    fn focus_actions_are_one_shot_requests_with_whole_positive_lines() {
        let mut output = Output::default();
        for invalid in [json!(""), json!(42), json!({"id":"source","line":0}),
                        json!({"id":"source","line":1.5}), json!({"id":"source","line":4294967296u64}),
                        json!({"id":"source","line":"1"}), json!({"line":3})] {
            assert!(!merge_action(&json!({"focus":invalid}), &mut output));
            assert!(output.focus.is_none(), "must reject {invalid}");
        }
        merge_action(&json!({"focus":"search"}), &mut output);
        assert_eq!(output.focus.take(), Some(FocusRequest { id:"search".into(), line:None, columns:None }));
        merge_action(&json!({"focus":{"id":"source","line":3.0}}), &mut output);
        assert_eq!(output.focus.take(), Some(FocusRequest { id:"source".into(), line:Some(3), columns:None }));
        merge_action(&json!({"focus":{"id":"source","line":2,"column":3,"end_column":6}}), &mut output);
        assert_eq!(output.focus.take(), Some(FocusRequest {
            id: "source".into(), line: Some(2), columns: Some((3, 6)),
        }));
        for focus in [json!({"id":"source","column":3}), json!({"id":"source","line":1,"column":2,"end_column":1})] {
            merge_action(&json!({"focus":focus}), &mut output);
            assert!(output.focus.is_none());
        }
    }

    #[test]
    fn documents_are_validated_before_opening_a_window() {
        let valid =
            json!({"widgets":[{"kind":"column","children":[{"kind":"label"}]}],"theme":"linen"});
        assert!(validate_document(valid.as_object().unwrap()).is_ok());

        let unknown = json!({"widgets":[{"kind":"mystery"}]});
        assert_eq!(
            validate_document(unknown.as_object().unwrap()).unwrap_err(),
            "document.widgets[0] has unknown widget kind 'mystery'"
        );
        let bad_size = json!({"widgets":[],"width":0});
        assert_eq!(
            validate_document(bad_size.as_object().unwrap()).unwrap_err(),
            "document.width must be a positive number"
        );
        let duplicate =
            json!({"widgets":[{"kind":"button","id":"save"},{"kind":"button","id":"save"}]});
        assert_eq!(
            validate_document(duplicate.as_object().unwrap()).unwrap_err(),
            "document.widgets[1].id duplicates 'save'"
        );

        let mut nested = json!({"kind":"label"});
        for _ in 0..66 {
            nested = json!({"kind":"column","children":[nested]});
        }
        let deep = json!({"widgets":[nested]});
        assert!(validate_document(deep.as_object().unwrap())
            .unwrap_err()
            .contains("maximum layout depth"));
    }
}
