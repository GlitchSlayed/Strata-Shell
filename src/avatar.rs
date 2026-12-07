//! Quick Settings profile picture. GTK's image loaders handle account pictures with no extension.
use gdk_pixbuf::Pixbuf;
use std::path::PathBuf;
pub struct Avatar {
    login: String,
    real: String,
    image: Option<Pixbuf>,
    last_check: Option<std::time::Instant>,
    pending: Option<std::sync::mpsc::Receiver<Option<(String, Option<gio::glib::Bytes>)>>>,
}
impl Default for Avatar {
    fn default() -> Self {
        let login = gio::glib::user_name().to_string_lossy().into_owned();
        let real = gio::glib::real_name().to_string_lossy().into_owned();
        let paths = [
            PathBuf::from("/var/lib/AccountsService/icons").join(&login),
            gio::glib::home_dir().join(".face"),
            gio::glib::home_dir().join(".face.icon"),
        ];
        let image = paths
            .iter()
            .find_map(|p| Pixbuf::from_file_at_scale(p, 64, 64, false).ok());
        Self {
            login,
            real,
            image,
            last_check: None,
            pending: None,
        }
    }
}
impl Avatar {
    pub fn poll(&mut self, visible: bool) -> bool {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    if let Some((name, bytes)) = result {
                        let changed = self.real != name
                            || self.image.as_ref().map(|p| p.read_pixel_bytes()) != bytes;
                        self.real = name;
                        self.image = bytes.map(|b| {
                            Pixbuf::from_bytes(
                                &b,
                                gdk_pixbuf::Colorspace::Rgb,
                                true,
                                8,
                                64,
                                64,
                                256,
                            )
                        });
                        return changed;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(_) => return false,
            }
        }
        if visible && self.last_check.is_none_or(|t| t.elapsed().as_secs() >= 4) {
            self.last_check = Some(std::time::Instant::now());
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending = Some(rx);
            let login = self.login.clone();
            std::thread::spawn(move || {
                let profile = crate::accounts::list()
                    .ok()
                    .and_then(|profiles| profiles.into_iter().find(|p| p.login == login));
                let result = profile.map(|p| {
                    let bytes = [
                        PathBuf::from(p.icon),
                        PathBuf::from("/var/lib/AccountsService/icons").join(login),
                        gio::glib::home_dir().join(".face"),
                        gio::glib::home_dir().join(".face.icon"),
                    ]
                    .iter()
                    .find_map(|path| Pixbuf::from_file_at_scale(path, 64, 64, false).ok())
                    .and_then(|image| image.add_alpha(false, 0, 0, 0).ok())
                    .map(|image| image.read_pixel_bytes());
                    (p.name, bytes)
                });
                let _ = tx.send(result);
            });
        }
        false
    }
    pub fn label(&self, login: bool) -> &str {
        if login || self.real.is_empty() || self.real == "Unknown" {
            &self.login
        } else {
            &self.real
        }
    }
    pub fn draw(&self, pixels: &mut crate::output_scale::Raster, _size: (i32, i32), x: i32, y: i32, d: i32) -> bool {
        let Some(image) = &self.image else {
            return false;
        };
        let size=pixels.size;
        let (x,y,d,_)=crate::output_scale::rect((x,y,d,d),pixels.scale);
        let bytes = image.read_pixel_bytes();
        let src = bytes.as_ref();
        let stride = image.rowstride() as usize;
        let channels = image.n_channels() as usize;
        let r = d as f32 / 2.;
        for row in 0..d {
            for col in 0..d {
                let xx = x + col;
                let yy = y + row;
                if xx < 0 || xx >= size.0 || yy < 0 || yy >= size.1 {
                    continue;
                }
                let coverage =
                    (r + 0.5 - ((col as f32 + 0.5 - r).hypot(row as f32 + 0.5 - r))).clamp(0., 1.);
                if coverage == 0. {
                    continue;
                }
                let i = (row * image.height() / d) as usize * stride
                    + (col * image.width() / d) as usize * channels;
                let a = coverage
                    * if channels == 4 {
                        src[i + 3] as f32 / 255.
                    } else {
                        1.
                    };
                let j = ((yy * size.0 + xx) * 4) as usize;
                for k in 0..3 {
                    pixels[j + k] =
                        (src[i + k] as f32 * a + pixels[j + k] as f32 * (1. - a)).round() as u8
                }
                pixels[j + 3] = (255. * a + pixels[j + 3] as f32 * (1. - a)).round() as u8;
            }
        }
        true
    }
}

/// AccountsService supplies the same non-system accounts used by GNOME's user menu.
pub fn other_users() -> Vec<(String, String)> {
    let me = gio::glib::user_name();
    let mut users: Vec<_> = crate::accounts::list()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.locked && p.login != me.to_string_lossy())
        .map(|p| {
            let label = if p.name.is_empty() {
                p.login.clone()
            } else {
                p.name
            };
            (p.login, label)
        })
        .collect();
    users.sort_by(|a, b| a.1.cmp(&b.1));
    users
}
/// Delegate authentication and session locking to the display manager.
pub fn switch(user: Option<String>) -> std::sync::mpsc::Receiver<Result<(), String>> {
    use gio::prelude::*;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let run = || {
            let seat = std::env::var("XDG_SEAT_PATH")
                .map_err(|_| "The display manager did not publish a switchable seat".to_string())?;
            if !gio::glib::Variant::is_object_path(&seat) {
                return Err("Invalid display-manager seat".into());
            }
            let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
                .map_err(|e| e.to_string())?;
            let (method, args) = match user {
                Some(login) => ("SwitchToUser", Some((login, "").to_variant())),
                None => ("SwitchToGreeter", None),
            };
            bus.call_sync(
                Some("org.freedesktop.DisplayManager"),
                &seat,
                "org.freedesktop.DisplayManager.Seat",
                method,
                args.as_ref(),
                None,
                gio::DBusCallFlags::NONE,
                10000,
                gio::Cancellable::NONE,
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        };
        let _ = tx.send(run());
    });
    rx
}
