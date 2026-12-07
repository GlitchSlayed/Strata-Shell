//! Compositor-owned command prompt. The editor shares the shell font and glyph caches.
mod clipboard;
use crate::{
    Smallvil,
    shell_ui::semantics::{Bounds, Node, Role, TextValue},
    shell_ui::{Retained, text_geometry::{TextGeometry, TextViewport}},
    theme::{Theme, rounded},
    typography::Typography,
};
use cosmic_text::{
    Action, Buffer, Color, Cursor, Edit, Editor, Metrics, Motion, Selection,
    Shaping, Wrap,
};
use gio::prelude::SettingsExt;
use smithay::input::keyboard::keysyms;

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(default)]
pub struct Style {
    pub width: i32,
    pub radius: f32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            width: 400,
            radius: 18.,
        }
    }
}

const COMMAND_BYTES: usize = 4096;

fn next_editor_revision() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static REVISION: AtomicU64 = AtomicU64::new(1);
    REVISION.fetch_add(1, Ordering::Relaxed)
}

pub struct Dialog {
    pub(crate) editor_revision: u64,
    completion: Option<std::sync::mpsc::Receiver<Option<(usize, String)>>>,
    opening: Option<(String, std::sync::mpsc::Receiver<Option<i32>>)>,
    editor: Editor<'static>,
    error: Option<String>,
    history_index: usize,
    drafts: std::collections::HashMap<usize, String>,
    // Horizontal scroll is logical and independent for each painted output.
    scroll: std::collections::HashMap<String, f64>,
    geometry: Retained<GeometryKey, TextGeometry>,
    pub(crate) painted_output: String,
}

// Locate the final argument without treating quoted or escaped spaces as separators.
fn active_word(line: &str) -> Option<(usize, String)> {
    let mut start = 0;
    let mut quote = None;
    let mut chars = line.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\\' if quote != Some('\'') => {
                chars.next()?;
            }
            '\'' | '"' if quote == Some(ch) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            ' ' | '\t' if quote.is_none() => start = i + ch.len_utf8(),
            _ => {}
        }
    }
    let mut raw = line[start..].to_owned();
    if let Some(q) = quote {
        raw.push(q);
    }
    let mut words = shlex::split(&raw)?;
    let word = words.pop()?;
    (!word.is_empty() && words.is_empty()).then_some((start, word))
}

fn complete_word(line: &str) -> Option<(usize, String)> {
    let (start, word) = active_word(line)?;
    let mut matches = std::collections::BTreeSet::new();
    let (prefix, directory) = if let Some((parent, prefix)) = word.rsplit_once('/') {
        let mut directory = format!("{parent}/");
        if let Some(relative) = directory.strip_prefix("~/")
            && line[start..].starts_with("~/")
        {
            directory = format!(
                "{}/{relative}",
                std::env::var("HOME").ok()?.trim_end_matches('/')
            );
        }
        for entry in std::fs::read_dir(&directory).ok()?.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name.starts_with(prefix)
                || name.chars().any(char::is_control)
                || (name.starts_with('.') && !prefix.starts_with('.'))
            {
                continue;
            }
            matches.insert(name);
        }
        (prefix, directory)
    } else {
        for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if name.starts_with(&word)
                    && !name.chars().any(char::is_control)
                    && crate::applications::executable_file(&entry.path())
                {
                    matches.insert(name);
                }
            }
        }
        (word.as_str(), String::new())
    };
    let first = matches.first()?;
    let last = matches.last()?;
    let common: String = first
        .chars()
        .zip(last.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a)
        .collect();
    let unique = first == last;
    if common.len() == prefix.len() && !unique {
        return None;
    }
    let is_directory =
        unique && !directory.is_empty() && std::path::Path::new(&directory).join(&common).is_dir();
    let mut path = directory + &common;
    if is_directory {
        path.push('/');
    }
    let mut replacement = shlex::try_quote(&path).ok()?.into_owned();
    if unique && !is_directory {
        replacement.push(' ');
    }
    (start + replacement.len() <= COMMAND_BYTES).then_some((start, replacement))
}

const TITLE: &str = "Run a Command";
const HINT: &str = "Press ESC to close";

struct Layout {
    dialog: Bounds,
    entry: Bounds,
    feedback: Bounds,
}

impl Layout {
    fn new(size: (i32, i32), style: Style) -> Self {
        let width = style.width.clamp(240, 1000).min((size.0 - 24).max(1));
        let height = 158;
        let (x, y) = ((size.0 - width) / 2, (size.1 - height) / 2);
        Self {
            dialog: (x, y, width, height),
            entry: (x + 24, y + 69, width - 48, 44),
            feedback: (x, y + 125, width, 25),
        }
    }
}

#[derive(PartialEq)]
struct GeometryKey {
    revision: u64,
    dialog: Bounds,
    size: (i32, i32),
    scale: f64,
    font_scale: f32,
    scroll: f64,
}

// A mixed-direction line can end on a glyph other than the last visual glyph.
// cosmic-text 0.14 then omits its caret. Resolve that trailing edge from the shaped run.
fn caret_position(editor: &Editor<'_>) -> (i32, Option<Bounds>) {
    if let Some((x, _)) = editor.cursor_position() {
        return (x, None);
    }
    let cursor = editor.cursor();
    let fallback = editor.with_buffer(|buffer| {
        let run = buffer.layout_runs().find(|run| run.line_i == cursor.line)?;
        let glyph = run.glyphs.iter().find(|g| g.end == cursor.index)?;
        let x = if glyph.level.is_rtl() {
            glyph.x
        } else {
            glyph.x + glyph.w
        };
        Some((x as i32, run.line_top as i32, 1, run.line_height as i32))
    });
    (fallback.map_or(0, |rect| rect.0), fallback)
}

impl GeometryKey {
    fn prepare(
        &self,
        editor: &mut Editor<'_>,
        fonts: &mut cosmic_text::FontSystem,
    ) -> (TextViewport, i32, Option<Bounds>) {
        editor.with_buffer_mut(|buffer| buffer.set_metrics(fonts, self.metrics()));
        editor.shape_as_needed(fonts, false);
        let (caret, fallback) = caret_position(editor);
        let width = editor.with_buffer(|b| b.layout_runs().next().map_or(0., |run| run.line_w));
        let (view, scroll) = self.viewport(caret, width);
        (view, scroll, fallback)
    }

    fn metrics(&self) -> Metrics {
        Metrics::new(17. * self.font_scale, 25. * self.font_scale)
    }

    fn viewport(&self, caret: i32, line_width: f32) -> (TextViewport, i32) {
        let (x, y, w, _) = self.dialog;
        let px = |n| crate::output_scale::px(n, self.scale);
        let start = px(x + 35);
        let available = (px(x + w - 35) - start).max(1);
        let previous = (self.scroll * self.scale).round() as i32;
        let visible = (available - 2).max(0);
        let max_scroll = (line_width.ceil() as i32 - visible).max(0);
        let scroll = previous.clamp((caret - visible).max(0), caret.max(0)).min(max_scroll);
        let left = start.max(0);
        let top = px(y + 71).max(0);
        let right = (start + available).min(px(self.size.0));
        let bottom = px(y + 111).min(px(self.size.1));
        (
            TextViewport {
                origin: (start - scroll, px(y + 78)),
                clip: (left, top, (right - left).max(0), (bottom - top).max(0)),
                scale: self.scale,
            },
            scroll,
        )
    }
}

impl Dialog {
    fn new(typeface: &mut Typography, history_len: usize) -> Self {
        let mut buffer = Buffer::new(&mut typeface.fonts, Metrics::new(17., 25.));
        buffer.set_wrap(&mut typeface.fonts, Wrap::None);
        buffer.set_text(
            &mut typeface.fonts,
            "",
            &typeface.face.attrs(400),
            Shaping::Advanced,
        );
        Self {
            editor_revision: next_editor_revision(),
            completion: None,
            opening: None,
            editor: Editor::new(buffer),
            error: None,
            history_index: history_len,
            drafts: Default::default(),
            scroll: Default::default(),
            geometry: Retained::new("command-text", None),
            painted_output: String::new(),
        }
    }

    pub fn update_font(&mut self, typeface: &mut Typography) {
        self.editor_revision = next_editor_revision();
        let value = self.text();
        self.editor.with_buffer_mut(|buffer| {
            buffer.set_text(
                &mut typeface.fonts,
                &value,
                &typeface.face.attrs(400),
                Shaping::Advanced,
            )
        });
    }
    fn text(&self) -> String {
        self.editor.with_buffer(|b| b.lines[0].text().to_owned())
    }

    pub fn edit_accessible(&mut self, request: crate::shell_ui::text::EditRequest) -> Option<bool> {
        let edit = crate::shell_ui::text::apply_edit(&mut self.editor, request, COMMAND_BYTES)?;
        self.completion = None;
        if edit.content_changed {
            self.opening = None;
            self.error = None;
        }
        if edit.changed { self.editor_revision = next_editor_revision(); }
        Some(edit.changed)
    }

    fn complete(&mut self) {
        let line = self.text();
        if self.completion.is_some() || self.editor.cursor().index != line.len() || line.is_empty()
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.completion = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(complete_word(&line));
        });
    }

    pub fn poll_completion(&mut self) -> bool {
        let Some(rx) = &self.completion else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(_) => None,
        };
        self.completion = None;
        let Some((start, replacement)) = result else {
            return false;
        };
        self.editor
            .set_selection(Selection::Normal(Cursor::new(0, start)));
        self.editor.insert_string(&replacement, None);
        self.editor_revision=next_editor_revision();
        self.error = None;
        true
    }

    pub fn poll_open_path(&mut self) -> Option<bool> {
        use std::sync::mpsc::TryRecvError;
        let code = match self.opening.as_ref()?.1.try_recv() {
            Ok(code) => code,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        let (original_error, _) = self.opening.take()?;
        self.error = match code {
            Some(0) => None,
            Some(2) => Some(original_error),
            _ => Some("Could not open this item with its default application".into()),
        };
        Some(code == Some(0))
    }

    fn history(&mut self, history: &[String], previous: bool) {
        let next = if previous {
            self.history_index.saturating_sub(1)
        } else {
            (self.history_index + 1).min(history.len())
        };
        if next == self.history_index {
            return;
        }
        let current = self.text();
        if self.history_index == history.len() || !current.is_empty() {
            self.drafts.insert(self.history_index, current);
        }
        self.history_index = next;
        let line = self
            .drafts
            .get(&next)
            .or_else(|| history.get(next))
            .map_or("", String::as_str);
        self.editor
            .set_selection(Selection::Normal(Cursor::new(0, 0)));
        self.editor.set_cursor(Cursor::new(0, self.text().len()));
        self.editor.insert_string(line, None);
        self.error = None;
    }

    fn edit(&mut self, key: u32, ch: Option<char>, mask: u8, fonts: &mut cosmic_text::FontSystem) {
        let ctrl = mask & 1 != 0;
        let motion = match key {
            keysyms::KEY_Left => Some(if ctrl { Motion::LeftWord } else { Motion::Left }),
            keysyms::KEY_Right => Some(if ctrl {
                Motion::RightWord
            } else {
                Motion::Right
            }),
            keysyms::KEY_Home => Some(Motion::Home),
            keysyms::KEY_End => Some(Motion::End),
            _ => None,
        };
        if ctrl && key == keysyms::KEY_a {
            self.editor.set_cursor(Cursor::new(0, self.text().len()));
            self.editor
                .set_selection(Selection::Normal(Cursor::new(0, 0)));
        } else if let Some(motion) = motion {
            if mask & 4 == 0 {
                self.editor.set_selection(Selection::None);
            } else if self.editor.selection() == Selection::None {
                self.editor
                    .set_selection(Selection::Normal(self.editor.cursor()));
            }
            self.editor.action(fonts, Action::Motion(motion));
        } else {
            let action = match key {
                keysyms::KEY_BackSpace => Action::Backspace,
                keysyms::KEY_Delete => Action::Delete,
                _ => {
                    let Some(c) = ch.filter(|&c| crate::shell_ui::text::single_line_character(c) && mask & 11 == 0) else {
                        return;
                    };
                    let selected = self.editor.selection_bounds().map_or(0, |(a,b)| b.index-a.index);
                    if self.editor.with_buffer(|b| b.lines[0].text().len()) - selected + c.len_utf8() > COMMAND_BYTES {
                        return;
                    }
                    Action::Insert(c)
                }
            };
            self.editor.action(fonts, action);
            self.error = None;
        }
    }

    pub fn rect(&self, size: (i32, i32), style: Style) -> (i32, i32, i32, i32) {
        Layout::new(size, style).dialog
    }

    pub fn semantics(&self, size: (i32, i32), style: Style) -> Node {
        let layout = Layout::new(size, style);
        let mut dialog = Node::new("run-dialog", Role::Dialog, TITLE, layout.dialog);
        let mut entry = Node::new("command", Role::TextBox, "Command", layout.entry);
        entry.focused = true;
        entry.text_target = Some(crate::shell_ui::text::TextTarget::RunCommand);
        entry.text = Some(TextValue::from_editor(
            self.text(),
            self.editor.cursor().index,
            self.editor.selection_bounds().map(|(a, b)| (a.index, b.index)),
        ));
        let (role, feedback) = self.error.as_deref().map_or((Role::Label, HINT), |e| (Role::Alert, e));
        dialog.children.push(entry);
        dialog.children.push(Node::new("feedback", role, feedback, layout.feedback));
        dialog
    }

    fn geometry_key(
        &self,
        output: &str,
        size: (i32, i32),
        dialog: Bounds,
        scale: f64,
        typeface: &Typography,
    ) -> GeometryKey {
        GeometryKey {
            revision: self.editor_revision,
            dialog,
            size,
            scale,
            font_scale: typeface.scale * scale as f32,
            scroll: self.scroll.get(output).copied().unwrap_or_default(),
        }
    }

    pub fn text_geometry(
        &self,
        output: &str,
        size: (i32, i32),
        style: Style,
        scale: f64,
        typeface: &mut Typography,
    ) -> std::sync::Arc<TextGeometry> {
        let key = self.geometry_key(output, size, self.rect(size, style), scale, typeface);
        self.geometry.snapshot(key, |key| {
            // A geometry read following paint can use the existing shaped line.
            if let Some(geometry) = self.editor.with_buffer(|buffer| {
                if buffer.metrics() != key.metrics() {
                    return None;
                }
                let run = buffer.layout_runs().next()?;
                let (caret, _) = caret_position(&self.editor);
                let (view, _) = key.viewport(caret, run.line_w);
                Some(TextGeometry::from_run(run, view))
            }) {
                return geometry;
            }
            // Before paint, or at another output's scale, project a private
            // editor so a read cannot change keyboard metrics or horizontal scroll.
            let mut editor = self.editor.clone();
            let (view, _, _) = key.prepare(&mut editor, &mut typeface.fonts);
            editor.with_buffer(|b| {
                b.layout_runs()
                    .next()
                    .map(|run| TextGeometry::from_run(run, view))
                    .unwrap_or_default()
            })
        })
    }

    pub fn draw(
        &mut self,
        output: &str,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        theme: Theme,
        blurred: bool,
        typeface: &mut Typography,
    ) {
        let layout = Layout::new(size, theme.run_dialog);
        let (x, y, w, h) = layout.dialog;
        theme.draw_popover(pixels, size, (x, y, w, h), theme.run_dialog.radius, blurred);
        typeface.draw_weight(
            pixels,
            size,
            (x + w / 2, y + 25),
            TITLE,
            20.,
            theme.foreground,
            true,
            800,
        );
        rounded(pixels, size, layout.entry, 9., theme.accent);
        rounded(pixels, size, (x + 26, y + 71, w - 52, 40), 7., theme.raised);
        if self.painted_output != output {
            output.clone_into(&mut self.painted_output);
        }
        let key = self.geometry_key(output, size, layout.dialog, pixels.scale, typeface);
        let (view, scroll, fallback_caret) = key.prepare(&mut self.editor, &mut typeface.fonts);
        if scroll == 0 {
            self.scroll.remove(output);
        } else {
            let logical = f64::from(scroll) / pixels.scale;
            if let Some(previous) = self.scroll.get_mut(output) {
                *previous = logical;
            } else {
                self.scroll.insert(output.to_owned(), logical);
            }
        }
        let (clip_x, clip_y, clip_w, clip_h) = view.clip;
        let color = |c: [u8; 4]| Color::rgba(c[0], c[1], c[2], c[3]);
        let mut paint = |dx: i32, dy: i32, rw: u32, rh: u32, c: Color| {
            let px = view.origin.0 + dx;
            let py = view.origin.1 + dy;
            let left = px.max(clip_x);
            let right = (px + rw as i32).min(clip_x + clip_w);
            for yy in py.max(clip_y)..(py + rh as i32).min(clip_y + clip_h).min(pixels.size.1) {
                for xx in left..right {
                    let idx = ((yy * pixels.size.0 + xx) * 4) as usize;
                    let [r, g, b, a] = c.as_rgba();
                    for (i, v) in [r, g, b].into_iter().enumerate() {
                        pixels[idx + i] = ((v as u32 * a as u32
                            + pixels[idx + i] as u32 * (255 - a as u32))
                            / 255) as u8;
                    }
                }
            }
        };
        self.editor.draw(
            &mut typeface.fonts,
            &mut typeface.cache,
            color(theme.foreground),
            color(theme.foreground),
            color(theme.accent),
            color(theme.background),
            &mut paint,
        );
        if let Some((x, y, w, h)) = fallback_caret {
            paint(x, y, w as u32, h as u32, color(theme.foreground));
        }
        typeface.draw(
            pixels,
            size,
            (x + w / 2, layout.feedback.1),
            self.error.as_deref().unwrap_or(HINT),
            12.,
            theme.foreground,
            true,
        );
    }
}

fn desktop_settings(schema: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    Some(gio::Settings::new_full(
        &schema,
        gio::SettingsBackend::NONE,
        None,
    ))
}

fn command_line_enabled() -> bool {
    !desktop_settings("org.gnome.desktop.lockdown")
        .is_some_and(|settings| settings.boolean("disable-command-line"))
}

fn terminal_argv(exec: &str, exec_arg: &str, command: Vec<String>) -> Option<Vec<String>> {
    let mut argv = shlex::split(exec)?;
    if argv.first().is_none_or(String::is_empty) {
        return None;
    }
    argv.extend(shlex::split(exec_arg)?);
    argv.extend(command);
    Some(argv)
}

fn preferred_terminal(command: Vec<String>) -> Option<Vec<String>> {
    match desktop_settings("org.gnome.desktop.default-applications.terminal") {
        Some(settings) => terminal_argv(
            &settings.string("exec"),
            &settings.string("exec-arg"),
            command,
        ),
        None => terminal_argv("kgx", "--", command),
    }
}

fn existing_path(line: &str, home: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    let resolve = |text: &str| {
        let path = Path::new(text);
        if let Ok(rest) = path.strip_prefix("~") {
            home.join(rest)
        } else if path.is_absolute() || path.starts_with(".") || path.starts_with("..") {
            PathBuf::from(path)
        } else {
            home.join(path)
        }
    };
    let raw = resolve(line.trim());
    if raw.exists() {
        return Some(raw);
    }
    let words = shlex::split(line)?;
    let [word] = &words[..] else { return None };
    if word.is_empty() {
        return None;
    }
    let path = resolve(word);
    path.exists().then_some(path)
}

// Runs in the application session so GIO and D-Bus activation inherit its display and theme.
pub fn open_path(line: &str) -> i32 {
    use gio::prelude::FileExt;
    let Some(path) = existing_path(line, &gio::glib::home_dir()) else {
        return 2;
    };
    let uri = gio::File::for_path(path).uri();
    match gio::glib::MainContext::default().block_on(gio::AppInfo::launch_default_for_uri_future(
        &uri,
        gio::AppLaunchContext::NONE,
    )) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Run Command could not open the item: {error}");
            1
        }
    }
}

impl Smallvil {
    pub fn open_run_dialog(&mut self) {
        if !command_line_enabled() {
            return;
        }
        self.shell.overview = false;
        self.shell.calendar_open = false;
        self.shell.quick_open = false;
        self.shell.run_dialog = Some(Dialog::new(
            &mut self.shell.typography.borrow_mut(),
            self.shell.command_history.entries.len(),
        ));
        self.shell.invalidate_overlay();
    }

    pub fn command_key(&mut self, key: u32, ch: Option<char>, mask: u8) {
        if self.command_clipboard_key(key, mask) { return; }
        let Some(mut dialog) = self.shell.run_dialog.take() else {
            return;
        };
        self.shell.invalidate_overlay();
        dialog.editor_revision=next_editor_revision();
        if key != keysyms::KEY_Tab {
            dialog.completion = None;
        }
        if dialog.opening.is_some()
            && matches!(
                key,
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_ISO_Enter
            )
        {
            self.shell.run_dialog = Some(dialog);
            return;
        }
        if key != keysyms::KEY_Escape
            && (ch.is_some_and(|c| !c.is_control())
                || matches!(
                    key,
                    keysyms::KEY_BackSpace
                        | keysyms::KEY_Delete
                        | keysyms::KEY_Up
                        | keysyms::KEY_Down
                        | keysyms::KEY_Tab
                ))
        {
            dialog.opening = None;
        }
        match key {
            keysyms::KEY_Tab => dialog.complete(),
            keysyms::KEY_Escape => return,
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_ISO_Enter => {
                if !command_line_enabled() {
                    return;
                }
                let line = dialog.text();
                self.shell.command_history.record(&line);
                dialog.history_index = self.shell.command_history.entries.len();
                dialog.drafts.clear();
                match shlex::split(line.trim()) {
                    Some(argv) if argv.is_empty() => return,
                    Some(argv) => {
                        let argv = if mask & 1 != 0 {
                            let Some(argv) = preferred_terminal(argv) else {
                                dialog.error = Some("Check the preferred terminal command".into());
                                self.shell.run_dialog = Some(dialog);
                                return;
                            };
                            argv
                        } else {
                            argv
                        };
                        match self.spawn_program(&argv[0], &argv[1..], None) {
                            Ok(()) => return,
                            Err(e) => {
                                dialog.error = Some(match e.kind() {
                                    std::io::ErrorKind::NotFound => "Command not found".into(),
                                    std::io::ErrorKind::PermissionDenied => {
                                        "Permission denied".into()
                                    }
                                    _ => "Could not start the command".into(),
                                })
                            }
                        }
                    }
                    None => dialog.error = Some("Finish the quoted or escaped argument".into()),
                }
                if let Ok(mut command) =
                    std::env::current_exe().and_then(|exe| self.session_command(&exe))
                {
                    command.arg("--open-run-path").arg(&line);
                    let (sender, receiver) = std::sync::mpsc::channel();
                    dialog.opening = Some((dialog.error.take().unwrap_or_default(), receiver));
                    std::thread::spawn(move || {
                        let _ = sender.send(command.status().ok().and_then(|status| status.code()));
                    });
                }
            }
            keysyms::KEY_Up | keysyms::KEY_Down => {
                dialog.history(&self.shell.command_history.entries, key == keysyms::KEY_Up)
            }
            _ => dialog.edit(key, ch, mask, &mut self.shell.typography.borrow_mut().fonts),
        }
        self.shell.run_dialog = Some(dialog);
    }

    pub fn command_click(&mut self, output: &str, scale: f64, point: (i32, i32), size: (i32, i32)) {
        let Some(dialog) = &mut self.shell.run_dialog else {
            return;
        };
        dialog.completion = None;
        let layout = Layout::new(size, self.shell.theme.run_dialog);
        let (x, y, w, h) = layout.dialog;
        if !(x..x + w).contains(&point.0) || !(y..y + h).contains(&point.1) {
            self.shell.run_dialog = None;
        } else if (layout.entry.1..layout.entry.1 + layout.entry.3).contains(&point.1) {
            dialog.editor_revision = next_editor_revision();
            let mut typeface = self.shell.typography.borrow_mut();
            let key = dialog.geometry_key(output, size, layout.dialog, scale, &typeface);
            let (view, _, _) = key.prepare(&mut dialog.editor, &mut typeface.fonts);
            dialog.editor.action(
                &mut typeface.fonts,
                Action::Click {
                    x: crate::output_scale::px(point.0, scale) - view.origin.0,
                    y: (key.metrics().line_height / 2.) as i32,
                },
            );
        }
        self.shell.invalidate_overlay();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "profiles retained text geometry on mixed Unicode commands"]
    fn profile_command_geometry() {
        use crate::shell_ui::text::EditRequest;
        use std::{hint::black_box, time::Instant};
        let mut fonts = Typography::default();
        let mut dialog = Dialog::new(&mut fonts, 0);
        let theme = Theme::new(false, None);
        let command = "é🙂ab中 ".chars().cycle().take(1600).collect::<String>();
        assert_eq!(
            dialog.edit_accessible(EditRequest::Set(command)),
            Some(true)
        );
        for (size, scale) in [((1024, 576), 1.25), ((731, 411), 1.75)] {
            let mut pixels = crate::output_scale::Raster::new(size, scale);
            dialog.draw("fixture", &mut pixels, size, theme, false, &mut fonts);
            let key = dialog.geometry_key(
                "fixture",
                size,
                dialog.rect(size, theme.run_dialog),
                scale,
                &fonts,
            );
            let view = dialog.editor.with_buffer(|b| {
                key.viewport(
                    caret_position(&dialog.editor).0,
                    b.layout_runs().next().unwrap().line_w,
                )
                .0
            });
            let get = |geometry: &TextGeometry, i| {
                let n = 1599 - i % 12;
                let (x, y, w, h) = geometry.extents(n..n + 1).unwrap();
                let hit = geometry
                    .offset_at(i64::from(x + w / 2), i64::from(y + h / 2))
                    .unwrap();
                assert_eq!(n, hit);
                black_box(x + hit)
            };
            let retained =
                dialog.text_geometry("fixture", size, theme.run_dialog, scale, &mut fonts);
            let (cells, bytes) = retained.retained_storage();
            let queries = 1000;
            let start = Instant::now();
            let cold: i32 = (0..queries)
                .map(|i| {
                    dialog.editor.with_buffer(|b| {
                        let geometry =
                            TextGeometry::from_run(b.layout_runs().next().unwrap(), view);
                        get(black_box(&geometry), i)
                    })
                })
                .sum();
            let rebuild_ns = start.elapsed().as_nanos() / queries as u128;
            let start = Instant::now();
            let warm: i32 = (0..queries)
                .map(|i| {
                    let geometry =
                        dialog.text_geometry("fixture", size, theme.run_dialog, scale, &mut fonts);
                    get(black_box(&geometry), i)
                })
                .sum();
            let retained_ns = start.elapsed().as_nanos() / queries as u128;
            assert_eq!(cold, warm);
            println!(
                "scale={scale} pairs={queries} visible_cells={cells} retained_cell_bytes={bytes} rebuild_ns={rebuild_ns} retained_ns={retained_ns}"
            );
        }
    }

    #[test]
    fn geometry_queries_project_other_outputs_without_changing_editor_or_scroll() {
        use crate::shell_ui::text::EditRequest;
        let mut fonts = Typography::default();
        let mut dialog = Dialog::new(&mut fonts, 0);
        let theme = Theme::new(false, None);
        let size = (580, 240);
        let command = "Wide🙂אב".repeat(30);
        let end = command.chars().count() as i32;
        assert_eq!(
            dialog.edit_accessible(EditRequest::Set(command)),
            Some(true)
        );
        let mut pixels = crate::output_scale::Raster::new(size, 1.25);
        dialog.draw("A", &mut pixels, size, theme, false, &mut fonts);
        let metrics = dialog.editor.with_buffer(|buffer| buffer.metrics());
        let scroll = dialog.scroll.clone();
        let first = dialog.text_geometry("A", size, theme.run_dialog, 1.25, &mut fonts);
        assert!(first.extents(0..1).is_none());
        assert!(first.extents(end - 1..end).is_some());
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &dialog.text_geometry("A", size, theme.run_dialog, 1.25, &mut fonts)
        ));
        let other = dialog.text_geometry("B", (260, 220), theme.run_dialog, 1.75, &mut fonts);
        assert!(other.extents(0..1).is_none());
        assert!(other.extents(end - 1..end).is_some());
        assert_eq!(
            dialog.editor.with_buffer(|buffer| buffer.metrics()),
            metrics
        );
        assert_eq!(dialog.scroll, scroll);
        assert_eq!(dialog.painted_output, "A");
        assert_eq!(dialog.edit_accessible(EditRequest::Caret(0)), Some(true));
        let new = dialog.text_geometry("A", size, theme.run_dialog, 1.25, &mut fonts);
        assert!(new.extents(0..1).is_some());
        assert!(new.extents(end - 1..end).is_none());
        assert!(first.extents(0..1).is_none());
        fonts.scale = 1.5;
        let large = dialog.text_geometry("A", size, theme.run_dialog, 1.25, &mut fonts);
        assert!(large.extents(0..1).unwrap().2 > new.extents(0..1).unwrap().2);
    }

    #[test]
    fn resolves_home_paths_and_preserves_literal_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("it's a file");
        std::fs::write(&file, "").unwrap();
        for input in [
            "it's a file",
            "~/it's a file",
            "\"~/it's a file\"",
            file.to_str().unwrap(),
        ] {
            assert_eq!(existing_path(input, dir.path()).as_ref(), Some(&file));
        }
        assert_eq!(existing_path("~", dir.path()).as_deref(), Some(dir.path()));
        assert!(existing_path("missing --flag", dir.path()).is_none());
        assert!(existing_path("''", dir.path()).is_none());
    }

    #[test]
    fn path_completion_preserves_argument_boundaries_and_ambiguous_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().display();
        for name in ["a café", "a caméra", ".hidden"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        std::fs::create_dir(dir.path().join("sub dir")).unwrap();
        for (input, expected, space) in [
            ("a", "a ca", false),
            ("'a caf", "a café", true),
            ("a\\ cam", "a caméra", true),
            ("sub", "sub dir/", false),
            (".hi", ".hidden", true),
        ] {
            let line = format!("cat {base}/{input}");
            let (start, replacement) = complete_word(&line).unwrap();
            assert_eq!(replacement.ends_with(' '), space);
            let result = format!("{}{}", &line[..start], replacement);
            assert_eq!(
                shlex::split(&result).unwrap(),
                ["cat".to_string(), format!("{base}/{expected}")]
            );
        }
        assert!(complete_word(&format!("cat {base}/missing")).is_none());
    }

    #[test]
    fn terminal_keeps_arguments_and_accepts_an_empty_exec_flag() {
        let command = vec!["printf".into(), "two words".into(), "$HOME".into()];
        assert_eq!(
            terminal_argv("terminal --title 'Run Command'", "-e", command.clone()).unwrap(),
            [
                "terminal",
                "--title",
                "Run Command",
                "-e",
                "printf",
                "two words",
                "$HOME"
            ]
        );
        assert_eq!(
            terminal_argv("terminal", "", command.clone()).unwrap()[1..],
            command
        );
        assert!(terminal_argv("", "-e", command.clone()).is_none());
        assert!(terminal_argv("terminal", "'", command).is_none());
    }

    #[test]
    fn assistive_edits_cancel_old_results_and_respect_the_keyboard_byte_limit() {
        use crate::shell_ui::text::EditRequest::*;
        use std::sync::mpsc::channel;
        let mut font = Typography::default();
        let mut dialog = Dialog::new(&mut font, 0);
        assert_eq!(dialog.edit_accessible(Set("abc".into())), Some(true));
        let (completion, receive) = channel();
        dialog.completion = Some(receive);
        let (opening, receive) = channel();
        dialog.opening = Some(("old error".into(), receive));
        assert_eq!(dialog.edit_accessible(Insert { at: 1, value: "🙂".into(), bytes: 1 }), None);
        assert!(dialog.completion.is_some() && dialog.opening.is_some());
        assert_eq!(dialog.edit_accessible(Set("é".repeat(COMMAND_BYTES / 2))), Some(true));
        assert!(completion.send(Some((0, "stale".into()))).is_err());
        assert!(opening.send(Some(0)).is_err());
        assert!(!dialog.poll_completion());
        assert_eq!(dialog.edit_accessible(Set("é".repeat(COMMAND_BYTES / 2))), Some(false));
        dialog.edit(keysyms::KEY_x, Some('x'), 0, &mut font.fonts);
        assert_eq!(dialog.text().len(), COMMAND_BYTES);
        assert_eq!(dialog.edit_accessible(AddSelection(0, 1)), Some(true));
        dialog.edit(keysyms::KEY_x, Some('x'), 0, &mut font.fonts);
        assert_eq!(dialog.text().len(), COMMAND_BYTES - 1);
        assert!(dialog.text().starts_with("xé"));
    }

    #[test]
    fn history_navigation_restores_draft_and_selection_edits_utf8() {
        let mut font = Typography::default();
        let history = vec!["strata-settings".into()];
        let mut dialog = Dialog::new(&mut font, history.len());
        dialog.editor.insert_string("café", None);
        dialog.history(&history, true);
        assert_eq!(dialog.text(), "strata-settings");
        dialog.editor.insert_string(" --help", None);
        dialog.history(&history, false);
        assert_eq!(dialog.text(), "café");
        dialog.history(&history, true);
        assert_eq!(dialog.text(), "strata-settings --help");
        dialog.history(&history, false);
        dialog.edit(keysyms::KEY_a, None, 1, &mut font.fonts);
        dialog.edit(keysyms::KEY_x, Some('x'), 0, &mut font.fonts);
        assert_eq!(dialog.text(), "x");
    }
}
