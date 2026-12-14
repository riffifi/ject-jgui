//! Geist-only shaping and shared Unicode editing, selection, clipboard and history.
use cosmic_text::{
    Action, Attrs, Buffer, Cursor, Edit, Editor, Family, FontSystem, Metrics, Motion, Selection,
    Shaping,
};
use std::sync::Arc;
pub const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Geist.ttf"),
    include_bytes!("../assets/fonts/GeistMono.ttf"),
    include_bytes!("../assets/fonts/GeistPixel-Circle.ttf"),
    include_bytes!("../assets/fonts/GeistPixel-Grid.ttf"),
    include_bytes!("../assets/fonts/GeistPixel-Line.ttf"),
    include_bytes!("../assets/fonts/GeistPixel-Square.ttf"),
    include_bytes!("../assets/fonts/GeistPixel-Triangle.ttf"),
];
pub fn font_system() -> FontSystem {
    let mut db = cosmic_text::fontdb::Database::new();
    for (index, font) in FONTS.iter().enumerate() {
        let ids = db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(font.to_vec())));
        // Pixel cuts share a typographic family in the upstream font metadata.
        // Give each cut an internal alias so an application can select it explicitly.
        if index >= 2 {
            for id in ids {
                let mut face = db.face(id).unwrap().clone();
                face.families[0].0 = format!(
                    "Geist Pixel {}",
                    ["Circle", "Grid", "Line", "Square", "Triangle"][index - 2]
                );
                db.remove_face(id);
                db.push_face_info(face);
            }
        }
    }
    db.set_sans_serif_family("Geist");
    db.set_monospace_family("Geist Mono");
    db.set_serif_family("Geist");
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}
#[derive(Clone)]
struct Snapshot {
    text: String,
    cursor: Cursor,
    selection: Selection,
}
pub struct TextEditor {
    pub editor: Editor<'static>,
    pub preedit: String,
    pub preedit_cursor: Option<(usize, usize)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: f64,
    pub multiline: bool,
}
impl TextEditor {
    pub const SOURCE_INDENT_WIDTH: u16 = 4;

    pub fn set_source_mode(&mut self, source: bool) {
        let width = if source { Self::SOURCE_INDENT_WIDTH } else { 8 };
        self.editor.with_buffer_mut(|b| b.set_tab_width(width));
    }

    pub fn new(fonts: &mut FontSystem, text: &str, multiline: bool) -> Self {
        let mut b = Buffer::new(fonts, Metrics::new(14., if multiline { 22. } else { 20. }));
        b.set_wrap(cosmic_text::Wrap::None);
        b.set_text(
            text,
            &Attrs::new().family(Family::Name(if multiline { "Geist Mono" } else { "Geist" })),
            Shaping::Advanced,
            None,
        );
        Self {
            editor: Editor::new(b),
            preedit: String::new(),
            preedit_cursor: None,
            undo: vec![],
            redo: vec![],
            last_edit: f64::NEG_INFINITY,
            multiline,
        }
    }
    pub fn value(&self) -> String {
        self.editor.with_buffer(|b| {
            b.lines
                .iter()
                .map(|l| l.text())
                .collect::<Vec<_>>()
                .join("\n")
        })
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.value(),
            cursor: self.editor.cursor(),
            selection: self.editor.selection(),
        }
    }
    fn restore(&mut self, fonts: &mut FontSystem, s: Snapshot) {
        self.editor.with_buffer_mut(|b| {
            b.set_text(
                &s.text,
                &Attrs::new().family(Family::Name(if self.multiline {
                    "Geist Mono"
                } else {
                    "Geist"
                })),
                Shaping::Advanced,
                None,
            )
        });
        self.editor.set_cursor(s.cursor);
        self.editor.set_selection(s.selection);
        self.preedit.clear();
        self.editor.shape_as_needed(fonts, false);
    }
    fn checkpoint(&mut self, now: f64, coalesce: bool) {
        if !coalesce || now - self.last_edit > 0.3 || !self.redo.is_empty() {
            self.undo.push(self.snapshot());
            Self::trim_history(&mut self.undo);
        }
        self.redo.clear();
        self.last_edit = now;
    }
    fn trim_history(stack: &mut Vec<Snapshot>) {
        const MAX_BYTES: usize = 6 * 1024 * 1024;
        let mut bytes: usize = stack.iter().map(|snapshot| snapshot.text.len()).sum();
        while stack.len() > 1 && (stack.len() > 256 || bytes > MAX_BYTES) {
            bytes -= stack.remove(0).text.len();
        }
    }
    pub fn insert(&mut self, fonts: &mut FontSystem, text: &str, now: f64) {
        let text = if self.multiline {
            text.to_owned()
        } else {
            text.replace(['\n', '\r'], "")
        };
        if text.is_empty() {
            return;
        }
        self.checkpoint(now, true);
        self.editor.insert_string(&text, None);
        self.editor.shape_as_needed(fonts, false);
        self.preedit.clear();
    }
    pub fn newline_like_source(&mut self, fonts: &mut FontSystem, now: f64) {
        let start = self.editor.selection_bounds().map(|(start, _)| start).unwrap_or_else(|| self.editor.cursor());
        let indent = self.editor.with_buffer(|buffer| {
            let prefix = buffer.lines.get(start.line).and_then(|line| line.text().get(..start.index)).unwrap_or("");
            prefix.bytes().take_while(|&b| b == b' ' || b == b'\t').map(char::from).collect::<String>()
        });
        self.checkpoint(now, false);
        self.editor.insert_string(&format!("\n{indent}"), None);
        self.last_edit = f64::NEG_INFINITY;
        self.editor.shape_as_needed(fonts, false);
    }

    pub fn source_tab(&mut self, fonts: &mut FontSystem, reverse: bool, now: f64) {
        const STEP: usize = TextEditor::SOURCE_INDENT_WIDTH as usize;
        let bounds = self.editor.selection_bounds()
            .filter(|(start, end)| (start.line, start.index) != (end.line, end.index));
        let cursor = self.editor.cursor();
        if bounds.is_none() && !reverse {
            let column = self.editor.with_buffer(|buffer| {
                let prefix = buffer.lines.get(cursor.line).and_then(|line| line.text().get(..cursor.index)).unwrap_or("");
                prefix.chars().fold(0, |col, ch| if ch == '\t' { col + STEP - col % STEP } else { col + 1 })
            });
            self.checkpoint(now, false);
            self.editor.insert_string(&" ".repeat(STEP - column % STEP), None);
            self.last_edit = f64::NEG_INFINITY;
            self.editor.shape_as_needed(fonts, false);
            return;
        }

        let mut edited = self.snapshot();
        let (start, end) = bounds.unwrap_or((cursor, cursor));
        let end_line = if end.line > start.line && end.index == 0 { end.line - 1 } else { end.line };
        let mut changed = false;
        let mut text = String::new();
        for (index, line) in edited.text.split('\n').enumerate() {
            if index != 0 { text.push('\n'); }
            if index < start.line || index > end_line {
                text.push_str(line);
                continue;
            }
            if reverse {
                let remove = if line.starts_with('\t') { 1 } else {
                    line.bytes().take(STEP).take_while(|b| *b == b' ').count()
                };
                if remove != 0 {
                    changed = true;
                    if edited.cursor.line == index {
                        edited.cursor.index = edited.cursor.index.saturating_sub(remove);
                    }
                    if let Selection::Normal(pos) | Selection::Line(pos) | Selection::Word(pos) = &mut edited.selection {
                        if pos.line == index { pos.index = pos.index.saturating_sub(remove); }
                    }
                }
                text.push_str(&line[remove..]);
            } else {
                changed = true;
                text.push_str("    ");
                text.push_str(line);
                if edited.cursor.line == index { edited.cursor.index += STEP; }
                if let Selection::Normal(pos) | Selection::Line(pos) | Selection::Word(pos) = &mut edited.selection {
                    if pos.line == index { pos.index += STEP; }
                }
            }
        }
        if changed {
            self.checkpoint(now, false);
            edited.text = text;
            self.restore(fonts, edited);
            self.last_edit = f64::NEG_INFINITY;
        }
    }

    /// Move to the first character of an existing zero-based logical line.
    /// This is navigation, not an edit or a history reset.
    pub fn jump_to_line(&mut self, fonts: &mut FontSystem, line: usize) -> bool {
        self.select_columns(fonts, line, 0, 0)
    }
    /// Select a half-open range using zero-based Unicode scalar columns.
    pub fn select_columns(&mut self, fonts: &mut FontSystem, line: usize, start: usize, end: usize) -> bool {
        if !self.multiline || !self.preedit.is_empty() || start > end {
            return false;
        }
        let bounds = self.editor.with_buffer(|buffer| {
            let text = buffer.lines.get(line)?.text();
            let index = |column| text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).nth(column);
            Some((index(start)?, index(end)?))
        });
        let Some((a, z)) = bounds else { return false };
        self.editor.set_selection(if a == z { Selection::None } else { Selection::Normal(Cursor::new(line, a)) });
        self.editor.set_cursor(Cursor::new(line, z));
        self.last_edit = f64::NEG_INFINITY;
        self.editor.shape_as_needed(fonts, false);
        true
    }
    pub fn horizontal_scroll(&self) -> f32 {
        self.editor.with_buffer(|b| b.scroll().horizontal)
    }
    pub fn cursor_position(&self) -> Option<(f32, f32)> {
        let (x, y) = self.editor.cursor_position()?;
        Some((x as f32 - self.horizontal_scroll(), y as f32))
    }
    pub fn action(&mut self, fonts: &mut FontSystem, action: Action, shift: bool, now: f64) {
        let horizontal = self.horizontal_scroll() as i32;
        let action = match action {
            Action::Click { x, y } => Action::Click {
                x: x + horizontal,
                y,
            },
            Action::DoubleClick { x, y } => Action::DoubleClick {
                x: x + horizontal,
                y,
            },
            Action::TripleClick { x, y } => Action::TripleClick {
                x: x + horizontal,
                y,
            },
            Action::Drag { x, y } => Action::Drag {
                x: x + horizontal,
                y,
            },
            other => other,
        };
        let editing = matches!(
            action,
            Action::Backspace | Action::Delete | Action::Enter | Action::Indent | Action::Unindent
        );
        if editing {
            self.checkpoint(now, false)
        } else {
            self.last_edit = f64::NEG_INFINITY;
        }
        if matches!(action, Action::Motion(_)) {
            if shift {
                if matches!(self.editor.selection(), Selection::None) {
                    self.editor
                        .set_selection(Selection::Normal(self.editor.cursor()));
                }
            } else {
                self.editor.set_selection(Selection::None);
            }
        }
        self.editor.action(fonts, action);
        self.editor.shape_as_needed(fonts, false);
    }
    pub fn select_all(&mut self, fonts: &mut FontSystem) {
        self.editor
            .action(fonts, Action::Motion(Motion::BufferStart));
        self.editor
            .set_selection(Selection::Normal(self.editor.cursor()));
        self.editor.action(fonts, Action::Motion(Motion::BufferEnd));
        self.last_edit = f64::NEG_INFINITY;
    }
    pub fn undo(&mut self, fonts: &mut FontSystem) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(self.snapshot());
            Self::trim_history(&mut self.redo);
            self.restore(fonts, s);
            self.last_edit = f64::NEG_INFINITY;
        }
    }
    pub fn redo(&mut self, fonts: &mut FontSystem) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(self.snapshot());
            Self::trim_history(&mut self.undo);
            self.restore(fonts, s);
            self.last_edit = f64::NEG_INFINITY;
        }
    }
    pub fn cut(&mut self, fonts: &mut FontSystem, now: f64) -> Option<String> {
        let text = self.editor.copy_selection()?;
        self.checkpoint(now, false);
        self.editor.delete_selection();
        self.editor.shape_as_needed(fonts, false);
        Some(text)
    }
    pub fn resize(&mut self, fonts: &mut FontSystem, w: f32, h: f32, scale: f32) {
        self.editor.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(
                14. * scale,
                (if self.multiline { 22. } else { 20. }) * scale,
            ));
            b.set_size(Some(w), Some(h));
        });
        self.editor.shape_as_needed(fonts, false);
    }
}

/// Measure using the same shaping rules as the GPU renderer.
pub fn measure(
    fonts: &mut FontSystem,
    text: &str,
    role: crate::theme::TypeRole,
    scale: f32,
) -> f32 {
    let style = role.style();
    let mut b = Buffer::new(fonts, Metrics::new(style.size * scale, style.line * scale));
    b.set_text(
        text,
        &Attrs::new()
            .family(Family::Name(style.family))
            .weight(cosmic_text::Weight(style.weight))
            .letter_spacing(style.tracking),
        Shaping::Advanced,
        None,
    );
    b.shape_until_scroll(fonts, false);
    b.layout_runs().map(|r| r.line_w).fold(0., f32::max)
}
