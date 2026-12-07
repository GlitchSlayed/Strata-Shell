//! Wayland seat selection transport for compositor-owned content.
use crate::{Smallvil, capture::Screenshot};
use smithay::{
    reexports::calloop::{
        Interest, Mode, PostAction, RegistrationToken,
        generic::Generic,
        timer::{TimeoutAction, Timer},
    },
    wayland::selection::data_device,
};
use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::Arc,
    time::{Duration, Instant},
};

const TRANSFER_TIMEOUT: Duration = Duration::from_millis(1500);

const TEXT_TYPES: &[&str] = &[
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "UTF8_STRING",
    "text/plain",
];

/// Preserve the exact MIME spelling for the Wayland send request. Prefer an
/// explicit UTF-8 encoding over an unqualified plain-text offer.
pub fn text_mime(offers: Vec<String>) -> Option<String> {
    fn preference(mime: &str) -> Option<u8> {
        let mut parts = mime.split(';').map(str::trim);
        let kind = parts.next()?;
        if kind.eq_ignore_ascii_case("UTF8_STRING") && parts.clone().next().is_none() {
            return Some(1);
        }
        if !kind.eq_ignore_ascii_case("text/plain") {
            return None;
        }
        let mut rank = 2;
        for part in parts {
            let (key, value) = part.split_once('=')?;
            if key.trim().eq_ignore_ascii_case("charset") {
                if !value.trim().trim_matches('"').eq_ignore_ascii_case("utf-8") {
                    return None;
                }
                rank = 0;
            }
        }
        Some(rank)
    }
    offers
        .into_iter()
        .filter_map(|mime| preference(&mime).map(|rank| (rank, mime)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, mime)| mime)
}

#[derive(Clone)]
pub enum Content {
    Text(Arc<str>),
    Image(Arc<Screenshot>),
}

impl Content {
    pub fn send(&self, mime: &str, fd: OwnedFd) {
        match self {
            Self::Text(text) if TEXT_TYPES.contains(&mime) => {
                let text = Arc::clone(text);
                gio::spawn_blocking(move || write_text(fd, text.as_bytes(), TRANSFER_TIMEOUT));
            }
            Self::Image(image) if mime == "image/png" => {
                let image = Arc::clone(image);
                std::thread::spawn(move || {
                    if let Ok(bytes) = image.bytes() {
                        let _ = std::fs::File::from(fd).write_all(bytes);
                    }
                });
            }
            _ => {}
        }
    }
}

/// Receivers can supply a nonblocking pipe which is already full. Wait on
/// the I/O worker and retry partial writes without changing the peer's flags.
fn write_text(fd: OwnedFd, mut bytes: &[u8], timeout: Duration) -> std::io::Result<()> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut file = std::fs::File::from(fd);
    let deadline = Instant::now() + timeout;
    while !bytes.is_empty() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(ErrorKind::TimedOut.into());
        };
        let mut fds = [PollFd::new(&file, PollFlags::OUT)];
        match poll(&mut fds, Some(&Timespec::try_from(remaining).unwrap())) {
            Ok(0) => return Err(ErrorKind::TimedOut.into()),
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        // Keep each pipe write within Linux's atomic write size.
        match file.write(&bytes[..bytes.len().min(4096)]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

type Completion = Box<dyn FnOnce(&mut Smallvil, Option<String>)>;

pub struct Pending {
    input: RegistrationToken,
    deadline: RegistrationToken,
    done: Completion,
}

// Accumulate complete UTF-8 before exposing it to the editor. A socket can
// split a scalar across writes or close partway through one.
fn receive(
    mut source: impl Read,
    bytes: &mut Vec<u8>,
    limit: usize,
) -> std::io::Result<Option<String>> {
    let mut chunk = [0; 1024];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => {
                return String::from_utf8(std::mem::take(bytes))
                    .map(Some)
                    .map_err(|_| ErrorKind::InvalidData.into());
            }
            Ok(n) if n > limit - bytes.len() => return Err(ErrorKind::InvalidData.into()),
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

impl Smallvil {
    pub(crate) fn set_clipboard_text(&self, value: Arc<str>) {
        data_device::set_data_device_selection(
            &self.display_handle,
            &self.seat,
            TEXT_TYPES.iter().map(|&s| s.to_string()).collect(),
            Content::Text(value),
        );
    }

    pub(crate) fn read_clipboard_text(
        &mut self,
        limit: usize,
        done: impl FnOnce(&mut Self, Option<String>) + 'static,
    ) {
        let owned = data_device::current_data_device_selection_userdata(&self.seat)
            .as_deref()
            .cloned();
        if let Some(content) = owned {
            let text = match content {
                Content::Text(s) if s.len() <= limit => Some(s.to_string()),
                _ => None,
            };
            done(self, text);
            return;
        }
        // A stalled clipboard owner must leave the dispatch loop and renderer free.
        // Only one outstanding external read is needed for the active editor.
        if self.clipboard_read.is_none()
            && let Some((input, deadline)) = self.watch_clipboard(limit)
        {
            self.clipboard_read = Some(Pending {
                input,
                deadline,
                done: Box::new(done),
            });
        } else {
            done(self, None);
        }
    }

    fn watch_clipboard(&self, limit: usize) -> Option<(RegistrationToken, RegistrationToken)> {
        let mime = self.clipboard_text_mime.as_ref()?;
        let (reader, writer) = UnixStream::pair().ok()?;
        reader.set_nonblocking(true).ok()?;
        data_device::request_data_device_client_selection(&self.seat, mime.clone(), writer.into())
            .ok()?;
        let mut bytes = Vec::new();
        let input = self
            .loop_handle
            .insert_source(
                Generic::new(reader, Interest::READ, Mode::Level),
                move |_, socket, state| {
                    let value = match receive(&**socket, &mut bytes, limit) {
                        Ok(None) => return Ok(PostAction::Continue),
                        Ok(value) => value,
                        Err(_) => None,
                    };
                    if let Some(pending) = state.clipboard_read.take() {
                        state.loop_handle.remove(pending.deadline);
                        (pending.done)(state, value);
                    }
                    Ok(PostAction::Remove)
                },
            )
            .ok()?;
        let deadline = self.loop_handle.insert_source(
            Timer::from_duration(TRANSFER_TIMEOUT),
            |_, _, state| {
                if let Some(pending) = state.clipboard_read.take() {
                    state.loop_handle.remove(pending.input);
                    (pending.done)(state, None);
                }
                TimeoutAction::Drop
            },
        );
        match deadline {
            Ok(deadline) => Some((input, deadline)),
            Err(_) => {
                self.loop_handle.remove(input);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_receiver_resumes_without_truncating_text_and_times_out_if_abandoned() {
        let (mut receiver, mut sender) = UnixStream::pair().unwrap();
        sender.set_nonblocking(true).unwrap();
        let mut filled = 0;
        loop {
            match sender.write(&[0; 4096]) {
                Ok(n) => filled += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(
            write_text(
                sender.try_clone().unwrap().into(),
                b"x",
                Duration::from_millis(5)
            )
            .unwrap_err()
            .kind(),
            ErrorKind::TimedOut
        );
        let worker = std::thread::spawn(move || {
            write_text(sender.into(), "café🙂".as_bytes(), TRANSFER_TIMEOUT)
        });
        let mut prefix = vec![0; filled];
        receiver.read_exact(&mut prefix).unwrap();
        let mut payload = String::new();
        receiver.read_to_string(&mut payload).unwrap();
        worker.join().unwrap().unwrap();
        assert_eq!(payload, "café🙂");
    }
    #[test]
    fn prefers_utf8_and_preserves_the_owner_spelling() {
        let formats = [
            "image/png",
            "TEXT/PLAIN",
            "UTF8_STRING",
            "text/plain; charset=iso-8859-1",
            "text/plain; charset=\"UTF-8\"",
        ]
        .map(str::to_owned);
        assert_eq!(
            text_mime(formats.into()),
            Some("text/plain; charset=\"UTF-8\"".into())
        );
        assert_eq!(
            text_mime(vec!["text/html".into(), "text/plain;charset=UTF-16".into()]),
            None
        );
    }

    #[test]
    fn split_utf8_requires_eof_and_rejects_oversize_or_incomplete_data() {
        for (parts, limit, expected) in [
            (vec![vec![0xf0, 0x9f], vec![0x99, 0x82]], 4, Some("🙂")),
            (vec![vec![0xf0, 0x9f]], 4, None),
            (vec![vec![b'x'; 1024], vec![b'x']], 1024, None),
        ] {
            let (reader, mut writer) = UnixStream::pair().unwrap();
            reader.set_nonblocking(true).unwrap();
            let mut bytes = Vec::new();
            for (i, part) in parts.iter().enumerate() {
                writer.write_all(part).unwrap();
                if i + 1 < parts.len() {
                    assert!(receive(&reader, &mut bytes, limit).unwrap().is_none());
                }
            }
            drop(writer);
            assert_eq!(
                receive(&reader, &mut bytes, limit)
                    .ok()
                    .flatten()
                    .as_deref(),
                expected
            );
        }
    }
}
