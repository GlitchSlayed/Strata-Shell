//! CalendarServer is the GNOME Shell bridge to Evolution Data Server.
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use gio::{glib, prelude::*};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Instant,
};
static LABELS: std::sync::LazyLock<[&str; 8]> = std::sync::LazyLock::new(|| {
    let languages = glib::language_names_with_category("LC_MESSAGES");
    crate::translations::resolve(languages.iter().map(|s| s.as_str()), include_str!("../data/agenda.tsv"),
        ["Today", "Yesterday", "Tomorrow", "%B %-d", "%B %-d %Y", "No Events", "All Day", "%m/%d"])
});

pub fn heading(day: NaiveDate, today: NaiveDate) -> String {
    match (day - today).num_days() {
        0 => LABELS[0].into(),
        -1 => LABELS[1].into(),
        1 => LABELS[2].into(),
        _ => crate::calendar::date_label(day, LABELS[if day.year() == today.year() { 3 } else { 4 }]),
    }
}

pub fn empty_label() -> &'static str { LABELS[5] }

pub struct CardLayout { pub heading_height: i32, pub summary_height: i32, caption_height: i32 }

impl CardLayout {
    pub fn new(scale: f32) -> Self {
        let line = |size: f32| (size * 1.35 * scale).ceil() as i32;
        Self { heading_height: line(15.) + 6, summary_height: line(14.), caption_height: line(12.) }
    }
    pub fn row_height(&self) -> i32 { self.summary_height + self.caption_height + 6 }
    pub fn height(&self, count: usize, available: i32) -> Option<i32> {
        let body = available - self.heading_height;
        let row = if count == 0 { self.summary_height } else { self.row_height() };
        let rows = (body / row).min(count.clamp(1, 4) as i32);
        (rows > 0).then(|| self.heading_height + rows * row)
    }
}

const NAME: &str = "org.gnome.Shell.CalendarServer";
const PATH: &str = "/org/gnome/Shell/CalendarServer";
#[derive(Default)]
struct Entries {
    events: HashMap<String, (String, i64, i64)>,
    changed: bool,
    owner_changed: bool,
    calendars: Option<bool>,
    read_calendars: bool,
    property_revision: u64,
    request: u64,
}
pub struct Agenda {
    _subscription: gio::SignalSubscription,
    _properties: gio::SignalSubscription,
    _owner_subscription: gio::SignalSubscription,
    context: glib::MainContext,
    bus: gio::DBusConnection,
    entries: Rc<RefCell<Entries>>,
    last: Option<(NaiveDate, Instant)>,
    markers: u64,
}
impl Agenda {
    pub fn new(address: Option<&str>) -> Result<Self, glib::Error> {
        let address = match address {
            Some(a) => a.into(),
            None => {
                gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)?
            }
        };
        let bus = gio::DBusConnection::for_address_sync(
            &address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        )?;
        bus.set_exit_on_close(false);
        let entries = Rc::new(RefCell::new(Entries {
            read_calendars: true,
            ..Default::default()
        }));
        let store = entries.clone();
        let context = glib::MainContext::new();
        let subscription = context
            .with_thread_default(|| {
                bus.subscribe_to_signal(
                    Some(NAME),
                    Some(NAME),
                    None,
                    Some(PATH),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |signal| {
                        let args = signal.parameters;
                        let mut e = store.borrow_mut();
                        match signal.signal_name {
                            "EventsAddedOrUpdated" => {
                                let mut series = HashSet::new();
                                for row in args.child_value(0).iter() {
                                    let id = row.child_get::<String>(0);
                                    if !id.ends_with('\n')
                                        && let Some((prefix, _)) = id.rsplit_once('\n')
                                    {
                                        let prefix = format!("{prefix}\n");
                                        if series.insert(prefix.clone()) {
                                            e.events.retain(|key, _| !key.starts_with(&prefix));
                                        }
                                    }
                                    e.events.insert(
                                        id,
                                        (row.child_get(1), row.child_get(2), row.child_get(3)),
                                    );
                                }
                            }
                            "EventsRemoved" => {
                                for id in args.child_get::<Vec<String>>(0) {
                                    e.events.retain(|k, _| !k.starts_with(&id));
                                }
                            }
                            "ClientDisappeared" => {
                                let prefix = format!("{}\n", args.child_get::<String>(0));
                                e.events.retain(|k, _| !k.starts_with(&prefix));
                            }
                            _ => return,
                        }
                        e.changed = true;
                    },
                )
            })
            .expect("new calendar context");
        let store = entries.clone();
        let properties = context
            .with_thread_default(|| {
                bus.subscribe_to_signal(
                    Some(NAME),
                    Some("org.freedesktop.DBus.Properties"),
                    Some("PropertiesChanged"),
                    Some(PATH),
                    Some(NAME),
                    gio::DBusSignalFlags::NONE,
                    move |signal| {
                        let values =
                            glib::VariantDict::new(Some(&signal.parameters.child_value(1)));
                        let mut e = store.borrow_mut();
                        if let Ok(Some(value)) = values.lookup::<bool>("HasCalendars") {
                            e.calendars = Some(value);
                            e.read_calendars = false;
                        } else if signal
                            .parameters
                            .child_get::<Vec<String>>(2)
                            .iter()
                            .any(|key| key == "HasCalendars")
                        {
                            e.read_calendars = true;
                        } else {
                            return;
                        }
                        e.property_revision = e.property_revision.wrapping_add(1);
                        e.changed = true;
                    },
                )
            })
            .expect("calendar context");
        let store = entries.clone();
        let owner_subscription = context
            .with_thread_default(|| {
                bus.subscribe_to_signal(
                    Some("org.freedesktop.DBus"),
                    Some("org.freedesktop.DBus"),
                    Some("NameOwnerChanged"),
                    Some("/org/freedesktop/DBus"),
                    Some(NAME),
                    gio::DBusSignalFlags::NONE,
                    move |_| {
                        let mut entries = store.borrow_mut();
                        entries.events.clear();
                        entries.changed = true;
                        entries.owner_changed = true;
                        entries.calendars = None;
                        entries.read_calendars = true;
                        entries.property_revision = entries.property_revision.wrapping_add(1);
                        entries.request = entries.request.wrapping_add(1);
                    },
                )
            })
            .expect("new calendar context");
        Ok(Self {
            _subscription: subscription,
            _properties: properties,
            _owner_subscription: owner_subscription,
            bus,
            context,
            entries,
            last: None,
            markers: 0,
        })
    }
    pub fn poll(&mut self, visible_start: Option<NaiveDate>) -> bool {
        for _ in 0..16 {
            if !self.context.iteration(false) {
                break;
            }
        }
        if std::mem::take(&mut self.entries.borrow_mut().owner_changed) {
            self.last = None;
        }
        if visible_start.is_some() && std::mem::take(&mut self.entries.borrow_mut().read_calendars)
        {
            let store = self.entries.clone();
            let revision = store.borrow().property_revision;
            self.context
                .with_thread_default(|| {
                    self.bus.call(
                        Some(NAME),
                        PATH,
                        "org.freedesktop.DBus.Properties",
                        "Get",
                        Some(&(NAME, "HasCalendars").to_variant()),
                        None,
                        gio::DBusCallFlags::NONE,
                        4000,
                        gio::Cancellable::NONE,
                        move |result| {
                            if let Ok(reply) = result
                                && let Some(value) =
                                    reply.child_get::<glib::Variant>(0).get::<bool>()
                            {
                                let mut e = store.borrow_mut();
                                if e.property_revision == revision {
                                    e.calendars = Some(value);
                                    e.changed = true;
                                }
                            }
                        },
                    )
                })
                .expect("calendar context");
        }
        if let Some(day) = visible_start
            && self
                .last
                .is_none_or(|(d, t)| d != day || t.elapsed().as_secs() >= 300)
        {
            if let Some((start, end)) = midnight(day).zip(midnight(
                day + chrono::Days::new(crate::calendar::GRID_DAYS as u64),
            )) {
                if self.last.is_none_or(|(d, _)| d != day) {
                    let mut entries = self.entries.borrow_mut();
                    entries.events.clear();
                    entries.changed = true;
                }
                let request = {
                    let mut entries = self.entries.borrow_mut();
                    entries.request = entries.request.wrapping_add(1);
                    entries.request
                };
                let store = self.entries.clone();
                self.context
                    .with_thread_default(|| {
                        self.bus.call(
                            Some(NAME),
                            PATH,
                            NAME,
                            "SetTimeRange",
                            Some(&(start, end, true).to_variant()),
                            None,
                            gio::DBusCallFlags::NONE,
                            4000,
                            gio::Cancellable::NONE,
                            move |result| {
                                if result.is_err() {
                                    let mut e = store.borrow_mut();
                                    if e.request != request {
                                        return;
                                    }
                                    e.changed |= !e.events.is_empty();
                                    e.events.clear();
                                }
                            },
                        )
                    })
                    .expect("calendar context");
            }
            self.last = Some((day, Instant::now()));
        }
        let mut entries = self.entries.borrow_mut();
        let changed = std::mem::take(&mut entries.changed);
        if changed {
            self.markers = self.last.map_or(0, |(first, _)| {
                entries.events.values().fold(0, |mask, (_, start, end)| {
                    mask | event_mask(first, *start, *end)
                })
            });
        }
        changed
    }
    pub fn markers(&self, first: NaiveDate) -> u64 {
        if self.last.is_some_and(|(day, _)| day == first) && self.has_calendars() != Some(false) {
            self.markers
        } else {
            0
        }
    }
    pub fn has_calendars(&self) -> Option<bool> {
        self.entries.borrow().calendars
    }
    pub fn events_on(&self, day: NaiveDate) -> Vec<Event> {
        let Some((begin, finish)) = day_bounds(day) else {
            return Vec::new();
        };
        let entries = self.entries.borrow();
        let mut events: Vec<_> = entries
            .events
            .values()
            .filter(|(_, start, end)| {
                *start < finish && end >= start && (*end > begin || *start == begin)
            })
            .filter_map(|(summary, start, end)| {
                let start_local = Local.timestamp_opt(*start, 0).single()?.naive_local();
                let end_local = Local.timestamp_opt(*end, 0).single()?.naive_local();
                Some(Event {
                    summary: summary.clone(),
                    start: start_local,
                    end: end_local,
                    all_day: *start == begin && *end == finish,
                    instant: start == end,
                    spans_days: *start < begin || *end > finish,
                    sort_time: if *start < begin && *end <= finish {
                        *end
                    } else {
                        *start
                    },
                })
            })
            .collect();
        events.sort_by(|a, b| {
            a.sort_time
                .cmp(&b.sort_time)
                .then_with(|| a.summary.cmp(&b.summary))
        });
        events
    }
}

fn midnight(day: NaiveDate) -> Option<i64> {
    (0..24)
        .find_map(|h| {
            Local
                .from_local_datetime(&day.and_hms_opt(h, 0, 0)?)
                .earliest()
        })
        .map(|t| t.timestamp())
}

fn day_bounds(day: NaiveDate) -> Option<(i64, i64)> {
    midnight(day).zip(midnight(day.succ_opt()?))
}

/// CalendarServer uses an exclusive end. An instantaneous event occupies its start date.
fn event_mask(first: NaiveDate, start: i64, end: i64) -> u64 {
    if end < start {
        return 0;
    }
    let offset = |stamp| {
        Local
            .timestamp_opt(stamp, 0)
            .single()
            .map(|time| (time.date_naive() - first).num_days())
    };
    let Some((begin, last)) = offset(start).zip(offset(end.saturating_sub(1).max(start))) else {
        return 0;
    };
    let begin = begin.max(0);
    let last = last.min(crate::calendar::GRID_DAYS as i64 - 1);
    if begin > last {
        return 0;
    }
    ((1u64 << (last - begin + 1)) - 1) << begin
}

pub struct Event {
    pub summary: String,
    start: NaiveDateTime,
    end: NaiveDateTime,
    all_day: bool,
    spans_days: bool,
    instant: bool,
    sort_time: i64,
}
impl Event {
    pub fn time_label(&self, hour24: bool, year: i32, rtl: bool) -> String {
        if self.all_day {
            return LABELS[6].into();
        }
        let time = |stamp| crate::wall_clock::time_label(stamp, hour24);
        if self.instant {
            return time(self.start);
        }
        let range = |start: String, end: String| if rtl {
            format!("{end} – {start}")
        } else {
            format!("{start} – {end}")
        };
        if !self.spans_days {
            return range(time(self.start), time(self.end));
        }

        let midnight_end = self.end.time() == NaiveTime::MIN;
        let end_date = if midnight_end {
            self.end.date().pred_opt().unwrap_or(self.end.date())
        } else {
            self.end.date()
        };
        let fmt = if self.start.year() == year && end_date.year() == year { LABELS[7] } else { "%x" };
        let start = crate::calendar::date_label(self.start.date(), fmt);
        let end = crate::calendar::date_label(end_date, fmt);
        if self.start.time() == NaiveTime::MIN && midnight_end {
            return range(start, end);
        }
        let with_time = |date, stamp| if rtl {
            format!("{} {date}", time(stamp))
        } else {
            format!("{date} {}", time(stamp))
        };
        range(with_time(start, self.start), with_time(end, self.end))
    }
}

/// Match GNOME's MIME preference order, including its Evolution calendar action.
pub fn application() -> Option<gio::DesktopAppInfo> {
    let recommended = gio::AppInfo::recommended_for_type("text/calendar");
    let app = gio::AppInfo::default_for_type("text/calendar", false)
        .filter(|default| recommended.iter().any(|app| app.equal(default)))
        .or_else(|| recommended.into_iter().next())?;
    app.downcast().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_ranges_follow_direction_and_exclusive_midnight_ends() {
        let dec = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let jan = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let mut event = Event {
            summary: String::new(), start: dec.and_hms_opt(0, 0, 0).unwrap(), end: jan.and_hms_opt(0, 0, 0).unwrap(),
            all_day: false, spans_days: true, instant: false, sort_time: 0,
        };
        let first = crate::calendar::date_label(dec, LABELS[7]);
        let last = crate::calendar::date_label(jan.pred_opt().unwrap(), LABELS[7]);
        assert_eq!(event.time_label(true, 2026, false), format!("{first} – {last}"));
        assert_eq!(event.time_label(true, 2026, true), format!("{last} – {first}"));
        event.end = jan.and_hms_opt(9, 15, 0).unwrap();
        let first = crate::calendar::date_label(dec, "%x");
        let last = crate::calendar::date_label(jan, "%x");
        let from = crate::wall_clock::time_label(event.start, true);
        let to = crate::wall_clock::time_label(event.end, true);
        assert_eq!(event.time_label(true, 2026, true), format!("{to} {last} – {from} {first}"));
        event.spans_days = false;
        event.start = jan.and_hms_opt(8, 45, 0).unwrap();
        let from = crate::wall_clock::time_label(event.start, true);
        assert_eq!(event.time_label(true, 2027, true), format!("{to} – {from}"));
        event.all_day = true;
        assert_eq!(event.time_label(true, 2027, true), LABELS[6]);
    }

    #[test]
    fn regional_arabic_resolves_all_three_relative_day_names() {
        let labels = crate::translations::resolve(["ar_EG", "ar", "C"].into_iter(),
            include_str!("../data/agenda.tsv"), ["Today", "Yesterday", "Tomorrow"]);
        assert_eq!(labels, ["اليوم", "أمس", "غدا"]);
    }

    #[test]
    fn adjacent_years_still_use_relative_day_names() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        assert_eq!(heading(today.pred_opt().unwrap(), today), LABELS[1]);
        assert_eq!(heading(today, today.pred_opt().unwrap()), LABELS[2]);
        let earlier = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        assert_eq!(heading(earlier, today), crate::calendar::date_label(earlier, LABELS[4]));
    }

    #[test]
    fn agenda_only_reserves_room_for_whole_rows() {
        for scale in [1., 1.5, 2.] {
            let layout = CardLayout::new(scale);
            let one = layout.heading_height + layout.row_height();
            assert!(layout.height(2, one - 1).is_none());
            assert_eq!(layout.height(2, one + 1), Some(one));
            assert_eq!(layout.height(20, i32::MAX), Some(layout.heading_height + 4 * layout.row_height()));
            assert_eq!(layout.height(0, one), Some(layout.heading_height + layout.summary_height));
        }
    }

    #[test]
    fn event_markers_clip_ranges_and_respect_exclusive_ends() {
        let first = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let at = |offset| midnight(first + chrono::Duration::days(offset)).unwrap();
        assert_eq!(event_mask(first, at(3) + 3600, at(5)), 0b11000);
        assert_eq!(event_mask(first, at(7), at(8)), 1 << 7);
        assert_eq!(event_mask(first, at(8), at(8)), 1 << 8);
        assert_eq!(event_mask(first, at(-2), at(0)), 0);
        assert_eq!(event_mask(first, at(-2), at(44)), (1u64 << 42) - 1);
        assert_eq!(event_mask(first, at(41), at(44)), 1 << 41);
        assert_eq!(event_mask(first, at(42), at(43)), 0);
        assert_eq!(event_mask(first, at(2), at(1)), 0);
    }
}
