//! Sanket's pill-to-circle timing preview using GTK render nodes.
use crate::config::Config;
use adw::{gtk, prelude::*};
use gtk::{gdk, graphene, gsk};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const HOLD: f64 = 900.;
fn morph(elapsed: f64, speed: f64) -> f32 {
    let duration = 480. / speed;
    let half = HOLD + duration;
    let time = elapsed % (2. * half);
    let phase = ((time % half - HOLD) / duration).clamp(0., 1.);
    let eased = (1. - phase).powi(4) as f32;
    if time < half { 1. - eased } else { eased }
}

fn paint(picture: &gtk::Picture, progress: f32, accent: gdk::RGBA) {
    let scene = gtk::Snapshot::new();
    let pill = graphene::Rect::new(30., 53., 220. - 176. * progress, 44.);
    scene.push_rounded_clip(&gsk::RoundedRect::from_rect(pill, 22.));
    scene.append_color(&accent, &pill);
    let mut ink = picture
        .style_context()
        .lookup_color("accent_fg_color")
        .unwrap_or(gdk::RGBA::WHITE);
    let alpha = (1. - 2.2 * progress).max(0.);
    for (x, y, w, h, radius, opacity) in [
        (45., 68., 14., 14., 7., 0.95),
        (70., 66., 77., 7., 3.5, 0.95 * alpha),
        (70., 78., 48., 6., 3., 0.6 * alpha),
        (210., 53., 40., 44., 0., 0.18 * alpha),
    ] {
        let rect = graphene::Rect::new(x, y, w, h);
        scene.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, radius));
        ink.set_alpha(opacity);
        scene.append_color(&ink, &rect);
        scene.pop();
    }
    scene.pop();
    let frame = scene.to_paintable(Some(&graphene::Size::new(280., 150.)));
    picture.set_paintable(frame.as_ref());
}

pub fn page(config: Rc<RefCell<Config>>, save: Rc<dyn Fn()>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Animations")
        .icon_name("emblem-system-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder().title("Motion").build();
    let picture = gtk::Picture::builder()
        .height_request(150)
        .can_shrink(true)
        .alternative_text("Animation speed preview")
        .build();
    let speed = adw::SpinRow::with_range(0.25, 3., 0.25);
    speed.set_title("Animation speed");
    speed.set_digits(2);
    speed.set_value(config.borrow().animation_speed.into());
    let accent = {
        let config = config.clone();
        move || {
            let [r, g, b] = config
                .borrow()
                .accent
                .unwrap_or([233, 84, 32])
                .map(|v| f32::from(v) / 255.);
            gdk::RGBA::new(r, g, b, 1.)
        }
    };
    let tick = Rc::new(RefCell::new(None::<gtk::TickCallbackId>));
    let update = {
        let speed = speed.downgrade();
        move |picture: &gtk::Picture| {
            if let Some(id) = tick.borrow_mut().take() {
                id.remove();
            }
            paint(picture, 0., accent());
            if !picture.is_mapped() || !picture.settings().is_gtk_enable_animations() {
                return;
            }
            let Some(speed) = speed.upgrade() else { return };
            let start = Cell::new(None);
            let previous = Cell::new(None);
            let accent = accent.clone();
            *tick.borrow_mut() = Some(picture.add_tick_callback(move |picture, clock| {
                let now = clock.frame_time();
                let first = start.get().unwrap_or(now);
                start.set(Some(first));
                let p = morph((now - first) as f64 / 1000., speed.value());
                let frame = (p, accent());
                if previous.replace(Some(frame)) != Some(frame) {
                    paint(picture, p, frame.1);
                }
                gtk::glib::ControlFlow::Continue
            }));
        }
    };
    picture.connect_map(update.clone());
    picture.connect_unmap(update.clone());
    let weak = picture.downgrade();
    let gtk_settings = picture.settings();
    let handler = gtk_settings.connect_gtk_enable_animations_notify(move |_| {
        if let Some(picture) = weak.upgrade() {
            update(&picture);
        }
    });
    let handler = Cell::new(Some(handler));
    picture.connect_destroy(move |_| {
        if let Some(handler) = handler.take() {
            gtk_settings.disconnect(handler);
        }
    });
    speed.connect_value_notify(move |row| {
        config.borrow_mut().animation_speed = row.value() as f32;
        save();
    });
    let center = gtk::CenterBox::new();
    center.set_center_widget(Some(&picture));
    group.add(&center);
    page.add(&group);
    let controls = adw::PreferencesGroup::builder().title("Speed").build();
    controls.add(&speed);
    crate::sanket_settings::reset(&controls, move || speed.set_value(1.));
    page.add(&controls);
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a GTK display"]
    fn preview_follows_reduced_motion_visibility_and_live_speed() {
        use crate::settings_widgets::find;
        use std::time::{Duration, Instant};
        adw::init().unwrap();
        let config = Rc::new(RefCell::new(Config::default()));
        let panel = page(config.clone(), Rc::new(|| {}));
        let preview = find::<gtk::Picture>(panel.upcast_ref(), &|_| true).unwrap();
        let speed = find::<adw::SpinRow>(panel.upcast_ref(), &|_| true).unwrap();
        let redraws = Rc::new(Cell::new(0));
        let count = redraws.clone();
        preview.connect_paintable_notify(move |_| count.set(count.get() + 1));
        let settings = preview.settings();
        settings.set_gtk_enable_animations(true);
        let window = gtk::Window::builder().child(&panel).build();
        let pump = |seconds| {
            let end = Instant::now() + Duration::from_secs_f64(seconds);
            let context = gtk::glib::MainContext::default();
            while Instant::now() < end {
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(4));
            }
        };
        speed.set_value(0.5);
        assert_eq!(config.borrow().animation_speed, 0.5);
        window.present();
        pump(2.5);
        assert!(redraws.get() > 4);
        settings.set_gtk_enable_animations(false);
        let stopped = redraws.get();
        pump(1.3);
        assert_eq!(redraws.get(), stopped);
        window.set_visible(false);
        settings.set_gtk_enable_animations(true);
        let hidden = redraws.get();
        pump(1.3);
        assert_eq!(redraws.get(), hidden);
        window.close();
    }

    #[test]
    fn speed_changes_transition_time_and_preserves_endpoint_holds() {
        for speed in [0.25, 1., 3.] {
            let duration = 480. / speed;
            assert_eq!(morph(HOLD, speed), 0.);
            assert_eq!(morph(HOLD + duration / 2., speed), 0.9375);
            assert_eq!(morph(HOLD + duration, speed), 1.);
            assert_eq!(morph(2. * HOLD + duration, speed), 1.);
            assert_eq!(morph(2. * HOLD + 1.5 * duration, speed), 0.0625);
            assert_eq!(morph(2. * (HOLD + duration), speed), 0.);
        }
    }
}
