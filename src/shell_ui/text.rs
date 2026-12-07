//! Character offsets are Unicode scalar positions. The single-line editor stores UTF-8 bytes.
pub fn byte_offset(text: &str, offset: i32) -> Option<usize> {
    text.char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .nth(usize::try_from(offset).ok()?)
}

/// Project a Unicode scalar range into a single-line editor without copying the line.
pub fn byte_range(text: &str, range: std::ops::Range<i32>) -> Option<std::ops::Range<usize>> {
    let length = range.end.checked_sub(range.start)?;
    let start = byte_offset(text, range.start)?;
    Some(start..start + byte_offset(&text[start..], length)?)
}

/// Keyboard clipboard actions replace the selection, or insert at the caret.
pub fn selection_or_caret(editor: &cosmic_text::Editor<'_>) -> std::ops::Range<i32> {
    use cosmic_text::Edit;
    let at = editor.cursor();
    let (a, b) = editor.selection_bounds().unwrap_or((at, at));
    editor.with_buffer(|buffer| {
        let text = buffer.lines[0].text();
        let start = text[..a.index].chars().count() as i32;
        start..start + text[a.index..b.index].chars().count() as i32
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTarget {
    RunCommand,
}

#[derive(Debug)]
pub enum EditRequest {
    Set(String),
    Insert { at: i32, value: String, bytes: i32 },
    Replace { start: i32, end: i32, value: String },
    Delete(i32, i32),
    Caret(i32),
    AddSelection(i32, i32),
    SetSelection(i32, i32),
    RemoveSelection,
}

/// The shell's single-line entries accept printable characters and keep line separators out.
pub fn single_line_character(ch: char) -> bool {
    !ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}')
}

pub struct EditResult {
    pub changed: bool,
    pub content_changed: bool,
}

/// Apply character-based editing to the same UTF-8 buffer used by keyboard input and paint.
/// An invalid request leaves the cursor, selection and string intact.
pub fn apply_edit(
    editor: &mut cosmic_text::Editor<'_>,
    request: EditRequest,
    byte_limit: usize,
) -> Option<EditResult> {
    use EditRequest::*;
    use cosmic_text::{Cursor, Edit, Selection};
    let original = editor.with_buffer(|buffer| buffer.lines[0].text().to_owned());
    let cursor = editor.cursor();
    let selection = editor.selection();
    let selected = editor.selection_bounds().is_some_and(|(a, b)| a != b);
    let offset = |position| byte_offset(&original, position);
    let mut content_changed = false;
    match request {
        Caret(at) => {
            editor.set_cursor(Cursor::new(0, offset(at)?));
            editor.set_selection(Selection::None);
        }
        AddSelection(_, _) if selected => return None,
        SetSelection(_, _) | RemoveSelection if !selected => return None,
        AddSelection(start, end) | SetSelection(start, end) => {
            let (anchor, at) = (offset(start)?, offset(end)?);
            if anchor == at {
                return None;
            }
            editor.set_cursor(Cursor::new(0, at));
            editor.set_selection(Selection::Normal(Cursor::new(0, anchor)));
        }
        RemoveSelection => editor.set_selection(Selection::None),
        request => {
            let (start, end, value) = match &request {
                Set(value) => (0, original.len(), value.as_str()),
                Insert { at, value, bytes } => {
                    let end = match *bytes {
                        -1 => value.len(),
                        n => usize::try_from(n).ok()?.min(value.len()),
                    };
                    let pos = offset(*at)?;
                    (pos, pos, value.get(..end)?)
                }
                Replace { start, end, value } => {
                    let bytes = byte_range(&original, *start..*end)?;
                    (bytes.start, bytes.end, value.as_str())
                }
                Delete(start, end) => (offset(*start)?, offset(*end)?, ""),
                _ => unreachable!(),
            };
            let removed = original.get(start..end)?;
            if !value.chars().all(single_line_character)
                || original.len() - removed.len() + value.len() > byte_limit
            {
                return None;
            }
            content_changed = removed != value;
            editor.set_cursor(Cursor::new(0, end));
            if content_changed {
                editor.set_selection(Selection::Normal(Cursor::new(0, start)));
                if value.is_empty() {
                    editor.delete_selection();
                } else {
                    editor.insert_string(value, None);
                }
            }
            editor.set_selection(Selection::None);
        }
    }

    Some(EditResult {
        changed: content_changed || editor.cursor() != cursor || editor.selection() != selection,
        content_changed,
    })
}
