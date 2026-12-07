//! Small live diagrams of Sanket layout preferences, drawn using the configured font and accent.
use crate::config::{CompactMode, Config, NotificationLayout};
use adw::{gtk, prelude::*};
use gtk::cairo::Context;
use std::{cell::RefCell, rc::Rc};
#[derive(Clone, Copy)]
pub enum Preview {
    Avatar,
    Island,
    Calendar,
}
#[derive(Clone, Default)]
pub struct Previews(Rc<RefCell<Vec<gtk::glib::WeakRef<gtk::DrawingArea>>>>);
fn shape(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, color: [f64; 3]) {
    let r = r.min(w / 2.).min(h / 2.);
    cr.new_sub_path();
    for (cx, cy, angle) in [
        (x + w - r, y + r, -90.),
        (x + w - r, y + h - r, 0.),
        (x + r, y + h - r, 90.),
        (x + r, y + r, 180.),
    ] {
        cr.arc(
            cx,
            cy,
            r,
            angle * std::f64::consts::PI / 180.,
            (angle + 90.) * std::f64::consts::PI / 180.,
        );
    }
    cr.close_path();
    cr.set_source_rgb(color[0], color[1], color[2]);
    let _ = cr.fill();
}
impl Previews {
    pub fn refresh(&self) {
        self.0.borrow_mut().retain(|w| {
            if let Some(a) = w.upgrade() {
                a.queue_draw();
                true
            } else {
                false
            }
        });
    }
    pub fn add(&self, group: &adw::PreferencesGroup, kind: Preview, config: Rc<RefCell<Config>>) {
        let area = gtk::DrawingArea::builder()
            .content_height(match kind {
                Preview::Avatar => 70,
                _ => 166,
            })
            .hexpand(true)
            .build();
        area.set_tooltip_text(Some("Layout preview"));
        self.0.borrow_mut().push(area.downgrade());
        area.set_draw_func(move |area, cr, width, height| {
            let c = config.borrow();
            let s = (width as f64 / 308.)
                .min(
                    height as f64
                        / if matches!(kind, Preview::Avatar) {
                            70.
                        } else {
                            166.
                        },
                )
                .min(1.4);
            cr.translate((width as f64 - 308. * s) / 2., 0.);
            cr.scale(s, s);
            let foreground = gtk::gdk::RGBA::new(0.93, 0.93, 0.93, 1.);
            let label = |x, y, size, text: &str| {
                crate::settings_widgets::draw_diagram_label(area, cr, (x, y), size, text, &foreground);
            };
            let edge = [0.21, 0.21, 0.22];
            let raised = [0.24, 0.24, 0.25];
            let accent = c.accent.unwrap_or([233, 84, 32]).map(|v| v as f64 / 255.);
            let card = |x, y, w, h| {
                shape(cr, x, y, w, h, 12., edge);
                shape(cr, x + 1., y + 1., w - 2., h - 2., 11., [0.; 3]);
            };
            match kind {
                Preview::Avatar => {
                    card(8., 7., 292., 55.);
                    for x in [230., 266.] {
                        shape(cr, x, 21., 26., 26., 13., raised);
                    }
                    if c.show_avatar {
                        let w = if c.avatar_pill { 114. } else { 34. };
                        let x = if c.avatar_end { 220. - w } else { 18. };
                        shape(cr, x, 17., w, 34., 17., raised);
                        let d = 28. * f64::from(c.avatar_size);
                        shape(cr, x + 17. - d / 2., 34. - d / 2., d, d, d / 2., accent);
                        if c.avatar_pill {
                            let name = if c.avatar_login_name {
                                gio::glib::user_name()
                            } else {
                                gio::glib::real_name()
                            };
                            label(
                                x + 37.,
                                38.,
                                11.,
                                &name.to_string_lossy().chars().take(12).collect::<String>(),
                            );
                        }
                    }
                }
                Preview::Island => {
                    let compact = !matches!(c.active_compact_mode(), CompactMode::Never)
                        && !(c.active_compact_mode() == CompactMode::Demand && c.compact_expanded);
                    let rows = if !compact || c.compact_double { 2 } else { 1 };
                    let mut y = 20.;
                    let sliders = usize::from(!compact || c.compact_volume)
                        + usize::from(!compact || c.compact_brightness);
                    let h = 29. + sliders as f64 * 13. + rows as f64 * 25.;
                    let merged = c.notify_layout == NotificationLayout::Merged;
                    card(42., 8., 224., if merged { h + 45. } else { h });
                    for _ in 0..sliders {
                        shape(cr, 58., y, 188., 5., 2.5, raised);
                        shape(cr, 58., y, 92., 5., 2.5, accent);
                        y += 13.;
                    }
                    for i in 0..4 {
                        let cols = if rows == 2 { 2 } else { 4 };
                        let step = 192. / cols as f64;
                        shape(
                            cr,
                            58. + (i % cols) as f64 * step,
                            y + (i / cols) as f64 * 25.,
                            if compact { 22. } else { step - 5. },
                            21.,
                            11.,
                            if i % 2 == 0 { accent } else { raised },
                        );
                    }
                    {
                        let top = if merged { h + 6. } else { h + 15. };
                        if !merged {
                            card(42., top, 224., 47.);
                        }
                        let message_y = top + if merged { 18. } else { 5. };
                        let controls_y = top + if merged { 13. } else { 41. };
                        shape(cr, 49., message_y, 210., 25., 7., [0.13, 0.13, 0.14]);
                        label(56., message_y + 10., 8., &format!("System · {}", strata_shell::notification_time::label(0)));
                        label(56., message_y + 20., 9., "Backup Complete");
                        label(50., controls_y, 8., "Clear");
                        label(170., controls_y, 8., "More Notifications ›");
                    }
                }
                Preview::Calendar => {
                    card(8., 6., 292., 152.);
                    let (cx, cy) = if c.calendar_columns {
                        (24., 39.)
                    } else {
                        (30., 105.)
                    };
                    let month_x = if c.calendar_columns { 142. } else { 0. };
                    if c.show_date_header {
                        label(
                            24. + month_x,
                            25.,
                            12.,
                            &chrono::Local::now().format("%A, %B %-d").to_string(),
                        );
                    }
                    for i in 0..28 {
                        let x = month_x + 27. + (i % 7) as f64 * 16.;
                        let y = 42. + (i / 7) as f64 * 14.;
                        shape(cr, x, y, 6., 6., 3., if i == 10 { accent } else { raised });
                    }
                    if c.analog_clocks {
                        shape(cr, cx, cy, 20., 20., 10., raised);
                        cr.set_source_rgb(1., 1., 1.);
                        cr.move_to(cx + 10., cy + 4.);
                        cr.line_to(cx + 10., cy + 10.);
                        cr.line_to(cx + 14., cy + 13.);
                        let _ = cr.stroke();
                    }
                    label(cx + 25., cy + 15., 11., "World Clocks");
                    if c.show_events {
                        label(cx, cy + 40., 11., "Today’s Events");
                    }
                }
            }
        });
        group.add(&area);
    }
}
