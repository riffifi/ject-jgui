# JGUI

Build desktop interfaces with ordinary Ject functions. JGUI owns the window,
layout, text editing, focus, animation and rendering. Applications need no Rust,
render loop or graphics setup.

The backend uses Brockmann's wgpu toolkit. Choose `metro-dark` or `metro-light`
for its Metro/Swiss appearance, or `linen` / `midnight` for JGUI's color palettes.
The former `egui-light` / `egui-dark` names remain color aliases; egui and eframe
are no longer dependencies.

![JGUI counter using the Metro dark theme](docs/metro-counter.png)

## Install

From an existing Ject 1.0 project:

```sh
ject add jgui --git https://github.com/riffifi/ject-jgui
ject native trust jgui
ject install --locked
```

Commit the generated `Ject.lock` with your app to pin the resolved Git revision.

## A reactive application

```ject
import "jgui" as gui

fn view(state)
    return [
        gui.heading("Count: " + state.count),
        gui.button("increment", "Increment"),
        gui.button("close", "Close", true)
    ]
end

fn update(event)
    if event.id == "increment"
        return {set: {count: event.values.count + 1}}
    end
end

gui.app("Counter", view, update, state={count: 0}, theme="metro-dark")
```

The view receives current state and returns an array of widgets. JGUI runs it
initially and after events, allowing ordinary conditionals, loops and
comprehensions to change the interface. Initialize state read by the first view
in `state={...}`. Newly introduced inputs contribute defaults; existing state
survives reordering, hiding and view rebuilding.

Events contain `{kind, id, value, values}`. Input changes update state before the
handler receives the event. Return `{set: {...}}` to patch state, `{close: true}`
to close, or nil to accept the input's automatic state update. Stable, unique
widget IDs preserve focus and editing state through tree rebuilds. Containers
may also have explicit IDs in their descriptions when their identity matters.

Reactive views use the app's one `on_event` handler. Pass widget callbacks to
`gui.run` for a static document instead; returning callbacks from a reactive
view is rejected, preventing callback handles accumulating on each rebuild.
Handlers run on the interpreter thread and should finish promptly. Background
Ject jobs are not implemented yet.

## Window close and keyboard commands

Reactive apps can opt in without changing existing widgets:

```ject
gui.app("Editor", view, update,
    state={dirty: false, ask_to_close: false},
    confirm_close=true,
    shortcuts={"Primary+S": "save", "Primary+Shift+S": "save_as", "F5": "run"})
```

- With `confirm_close=true`, the window manager and buttons marked to close
  send `{kind: "close-request", id: "window", value: nil, values: ...}` to
  `update`. Return `{close: true}` to approve. Returning nil keeps the window
  open; return `{set: {ask_to_close: true}}` to show a confirmation in the view.
  An explicit `{close: true}` from a later Save/Discard action bypasses the guard.
  Only close after a save succeeds. If the guard throws, JGUI keeps the last
  valid window state, but it does not roll back side effects from your callback.
- Shortcuts send `{kind: "shortcut", id: "save", value: nil, values: ...}`, using
  the command ID you declare. Bindings are `Primary+A` through `Primary+Z`,
  optionally with `Shift` as shown, or bare `F5`. Primary means Ctrl on
  Linux/Windows and Command on macOS. A/C/V/X/Y/Z combinations stay reserved
  for text editing. A held key does not repeat the command; an active IME
  composition takes precedence. Unbound keys keep normal widget behavior.

Both settings require an app event handler. Use `gui.replay` with
`{kind: "close-request", id: "window"}` or `{kind: "shortcut", id: "save"}`
to verify app behavior without opening a window. A close guard does not protect
against force-quits or process crashes.

## Editor focus and line navigation

Return `{focus: "search"}` from an event handler to focus a text input, or
`{focus: {id: "source", line: 42}}` to focus a multiline editor and move its
caret to the start of a line. Line numbers start at 1 and count logical lines,
not display rows. The request runs once, after any state changes are rendered,
so the same action can reveal an editor and move its caret there:

```ject
return {set: {show_editor: true}, focus: {id: "source", line: 42}}
```

Navigation does not change the document, emit a change event, or clear undo.
A jump clears the current selection. Missing, hidden, disabled, or non-text
targets are ignored, as are invalid or out-of-range line numbers. Input method
composition takes precedence. Keep the editor visible in its app layout;
this scrolls the text buffer, not the surrounding page. Headless `gui.replay`
does not simulate widget focus or the caret.

## Native Open and Save dialogs (Linux)

Return a `dialog` action from an app event handler. Open and Save each pick
one file; they do not read, create, or overwrite it.

```ject
fn on_event(event)
    if event.id == "open" and event.kind == "click"
        return {dialog: {kind: "open", id: "open_source", title: "Open Ject source"}}
    elseif event.id == "save_as" and event.kind == "click"
        return {dialog: {kind: "save", id: "save_source", name: "untitled.ject"}}
    elseif event.kind == "dialog"
        if event.value.status == "selected"
            return {set: {selected_path: event.value.path}}
        elseif event.value.status == "error"
            return {set: {picker_error: event.value.message}}
        end
    end
end
```

The result arrives asynchronously as `{kind: "dialog", id: ..., value: ...}`
on the normal Ject event thread. Outcomes are `selected` (absolute UTF-8 path),
`cancelled` (nil path), and `error` (nil path and error message). Requests made
while a picker is active are ignored. Save suggestions must be filenames, not
paths. Treat the returned path as a selection, not as evidence that any write
succeeded; apps decide how and when to write the document.

This uses the [Linux XDG FileChooser portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileChooser.html)
over the session bus. It requires a desktop portal with a FileChooser backend. Brockmann does not yet export a
parent-window handle, so the platform may show the picker as a separate window.
Windows and macOS report an unsupported-platform error. Headless `gui.replay`
does not open a picker. The action is intended for app event handlers, not
legacy per-widget callbacks without a central handler. From
`examples/jgui_demo`, use `ject run -- --picker` to try both dialogs. Automated tests
verify the request and response against an in-process D-Bus service; a live
GNOME or KDE picker has not yet been verified.

## Headless tests

```ject
let application = gui.application("Counter", view, update, state={count: 0})
let result = gui.replay(application, [
    {id: "increment", kind: "click", value: true}
])
assert(result.values.count == 1)
assert(result.widgets[0].text == "Count: 1")
```

`replay` uses the actual event/state/view pipeline without a window or GPU. It
returns `{values, widgets, closed}` and stops after a close action. It tests app
logic; it does not prove platform rendering or input behavior.

## Existing documents

`gui.run(title, widgets, state={...})`, `gui.document`, `gui.show`, `gui.validate`
and `gui.dispatch` remain available. Static widget callbacks receive the same
event and action format as the app handler. Defaults from hidden children are
available before the first event; explicit document state wins over defaults.
`dispatch` invokes one callback from initial state without applying its action.
Use `replay` for sequences that apply actions and rebuild views.

## Migration boundaries

The Brockmann backend intentionally differs from the older eframe backend:

- Password controls fail explicitly rather than displaying secrets unmasked.
- There is one automatically scrolling app viewport. Legacy `scroll` groups
  compose within it; independent nested scroll viewports are not implemented.
- `card`, `group` and `badge` use typographic grouping rather than decorated boxes.
  `wrap` adapts its column count to the window width; grids use equal-width
  columns. Number inputs use editable numeric text rather
  than drag adjustment; slider and picker interactions come from Brockmann.
- `link` emits an app click event; it does not launch a browser automatically.
- Window callbacks remain synchronous. Multiwindow hosting from a callback and
  asynchronous computation require further runtime work. Sequential windows
  reuse the platform event loop.

Use `gui.output("console", "Output", text, 240)` for a selectable, read-only
monospaced pane. Height is in logical pixels (48–4096). The app can replace
the contents via reactive state; keyboard edits, paste, and IME commits do not
change it. It is not a terminal emulator.

Brockmann supplies keyboard navigation, Unicode editing, selection, IME,
clipboard, undo/redo, reduced-motion behavior and the accessibility bridge.
The adapter has been exercised on Linux; cross-platform interaction and native
screen-reader testing remain open. Embedded fonts have a finite character set.

## Developing

Run `ject test` in this directory. From a fresh clone, try the example with:

```sh
cd examples/jgui_demo
ject install --locked
ject run -- --smoke  # deterministic replay; no display required
ject run             # open the native Brockmann window
```

In the window, try Tab and Shift+Tab to move focus, type into the name field,
and activate a focused button with Enter or Space. A Rust toolchain is
needed to build the native package; opening the window additionally requires
a working desktop session and a compatible graphics driver.

From the repository root, native adapter tests run with:

```sh
cargo test --manifest-path native/Cargo.toml -p jgui
cargo clippy --manifest-path native/Cargo.toml -p jgui --all-targets -- -D warnings
```

Brockmann is a portable, licensed source snapshot inside `native/vendor`, not a
path into a developer's home directory. Its provenance and the small hosting
patch are recorded in `native/vendor/brockmann/JGUI-PROVENANCE.md`.
