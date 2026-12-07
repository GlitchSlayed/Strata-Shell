//! Keyboard and assistive clipboard operations share the Run editor and Wayland seat.
use super::{COMMAND_BYTES, Dialog};
use crate::{
    Smallvil,
    shell_ui::text::{EditRequest, byte_range, selection_or_caret},
};
use cosmic_text::Edit;
use smithay::input::keyboard::keysyms;
use std::{ops::Range, sync::Arc};

impl Dialog {
    fn bytes_for(&self, range: Range<i32>) -> Option<Range<usize>> {
        self.editor
            .with_buffer(|b| byte_range(b.lines[0].text(), range))
    }
}

impl Smallvil {
    pub(crate) fn copy_command(&mut self, range: Range<i32>, cut: bool) -> bool {
        let Some(dialog) = self.shell.run_dialog.as_mut().filter(|_| !self.lock.active) else {
            return false;
        };
        let Some(bytes) = dialog.bytes_for(range.clone()).filter(|r| !r.is_empty()) else {
            return false;
        };
        let copied: Arc<str> = dialog
            .editor
            .with_buffer(|b| b.lines[0].text()[bytes].into());
        if cut {
            if dialog.edit_accessible(EditRequest::Delete(range.start, range.end)) != Some(true) {
                return false;
            }
            self.shell.invalidate_overlay();
        }
        self.set_clipboard_text(copied);
        true
    }

    pub(crate) fn paste_command(
        &mut self,
        range: Range<i32>,
        still_targeted: impl FnOnce(&Smallvil) -> bool + 'static,
        done: impl FnOnce(bool) + 'static,
    ) {
        let Some(dialog) = self.shell.run_dialog.as_ref().filter(|_| !self.lock.active) else {
            return done(false);
        };
        let Some(bytes) = dialog.bytes_for(range.clone()) else {
            return done(false);
        };
        let limit = dialog
            .editor
            .with_buffer(|b| COMMAND_BYTES.saturating_sub(b.lines[0].text().len() - bytes.len()));
        if limit == 0 {
            return done(false);
        }
        let revision = dialog.editor_revision;
        let epoch = self.lock.epoch;
        self.read_clipboard_text(limit, move |state, value| {
            let Some(value) = value.filter(|s| !s.is_empty()) else {
                return done(false);
            };
            if state.lock.active || state.lock.epoch != epoch || !still_targeted(state) {
                return done(false);
            }
            let Some(dialog) = state
                .shell
                .run_dialog
                .as_mut()
                .filter(|d| d.editor_revision == revision)
            else {
                return done(false);
            };
            let result = dialog.edit_accessible(EditRequest::Replace {
                start: range.start,
                end: range.end,
                value,
            });
            if result == Some(true) {
                state.shell.invalidate_overlay();
            }
            done(result.is_some());
        });
    }

    pub(super) fn command_clipboard_key(&mut self, key: u32, mask: u8) -> bool {
        enum Operation {
            Copy,
            Cut,
            Paste,
        }
        let operation = match (mask, key) {
            (1, keysyms::KEY_c | keysyms::KEY_C | keysyms::KEY_Insert | keysyms::KEY_KP_Insert) => {
                Operation::Copy
            }
            (1, keysyms::KEY_x | keysyms::KEY_X)
            | (4, keysyms::KEY_Delete | keysyms::KEY_KP_Delete) => Operation::Cut,
            (1, keysyms::KEY_v | keysyms::KEY_V)
            | (4, keysyms::KEY_Insert | keysyms::KEY_KP_Insert) => Operation::Paste,
            _ => return false,
        };
        let Some(dialog) = self.shell.run_dialog.as_ref() else {
            return false;
        };
        let range = selection_or_caret(&dialog.editor);
        match operation {
            Operation::Copy => {
                self.copy_command(range, false);
            }
            Operation::Cut => {
                self.copy_command(range, true);
            }
            Operation::Paste => self.paste_command(range, |_| true, |_| {}),
        }
        true
    }
}
