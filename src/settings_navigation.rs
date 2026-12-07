//! Two-pane libadwaita Settings navigation, collapsing to a page stack on narrow windows.
use adw::{gtk, prelude::*};
pub fn toast(window: &impl IsA<gtk::Window>, toast: adw::Toast) {
    let window = window.as_ref();
    if let Some(preferences) = window.downcast_ref::<adw::PreferencesWindow>() {
        preferences.add_toast(toast);
    } else if let Some(overlay) = window
        .downcast_ref::<adw::ApplicationWindow>()
        .and_then(|w| w.content())
        .and_downcast::<adw::ToastOverlay>()
    {
        overlay.add_toast(toast);
    }
}
use std::{cell::RefCell, collections::HashMap, rc::Rc};

fn panel_keywords(widget: &gtk::Widget, words: &mut String) {
    fn append(words: &mut String, text: &str) {
        words.push(' ');
        words.push_str(&text.to_lowercase());
    }
    if let Some(group) = widget.downcast_ref::<adw::PreferencesGroup>() {
        append(words, &group.title());
    }
    if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
        append(words, &row.title());
        if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
            if let Some(subtitle) = row.subtitle() {
                append(words, &subtitle);
            }
        }
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        panel_keywords(&widget, words);
    }
}

pub struct Navigation {
    keywords: Rc<RefCell<HashMap<String, String>>>,
    list: gtk::ListBox,
    stack: gtk::Stack,
}
impl Navigation {
    pub fn new(window: &adw::ApplicationWindow) -> Self {
        let split = adw::NavigationSplitView::builder()
            .min_sidebar_width(200.)
            .max_sidebar_width(265.)
            .build();
        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search settings")
            .margin_start(10)
            .margin_end(10)
            .margin_bottom(8)
            .build();
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar.append(&search);
        sidebar.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .vexpand(true)
                .build(),
        );
        let left = adw::ToolbarView::new();
        left.add_top_bar(&adw::HeaderBar::new());
        left.set_content(Some(&sidebar));
        split.set_sidebar(Some(&adw::NavigationPage::new(&left, "Settings")));
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(150)
            .build();
        let right = adw::ToolbarView::new();
        right.add_top_bar(&adw::HeaderBar::new());
        right.set_content(Some(&stack));
        let page = adw::NavigationPage::new(&right, "Appearance");
        split.set_content(Some(&page));
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(&split));
        window.set_content(Some(&overlay));
        let breakpoint =
            adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 680sp").unwrap());
        breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(breakpoint);
        let pages = stack.clone();
        let nav = split.downgrade();
        list.connect_row_selected(move |_, r| {
            if let Some(r) = r.and_then(|r| r.downcast_ref::<adw::ActionRow>()) {
                pages.set_visible_child_name(&r.title());
                page.set_title(&r.title());
                if let Some(nav) = nav.upgrade() {
                    nav.set_show_content(true);
                }
            }
        });
        let nav = split.downgrade();
        list.connect_row_activated(move |list, row| {
            list.select_row(Some(row));
            if let Some(nav) = nav.upgrade() {
                nav.set_show_content(true);
            }
        });
        let keywords = Rc::new(RefCell::new(HashMap::<String, String>::new()));
        let index = keywords.clone();
        let filter = search.downgrade();
        list.set_filter_func(move |row| {
            filter.upgrade().is_none_or(|field| {
                row.downcast_ref::<adw::ActionRow>().is_some_and(|r| {
                    let query = field.text().to_lowercase();
                    query.is_empty()
                        || index.borrow().get(r.title().as_str()).is_some_and(|words| {
                            query.split_whitespace().all(|term| words.contains(term))
                        })
                })
            })
        });
        let rows = list.downgrade();
        search.connect_search_changed(move |_| {
            if let Some(list) = rows.upgrade() {
                list.invalidate_filter();
            }
        });
        let rows = list.downgrade();
        let nav = split.downgrade();
        search.connect_activate(move |_| {
            let Some(rows) = rows.upgrade() else { return };
            rows.invalidate_filter();
            let mut i = 0;
            while let Some(row) = rows.row_at_index(i) {
                if row.is_child_visible() {
                    rows.select_row(Some(&row));
                    if let Some(nav) = nav.upgrade() {
                        nav.set_show_content(true);
                    }
                    break;
                }
                i += 1;
            }
        });
        let field = search.clone();
        let nav = split.clone();
        let find = gio::SimpleAction::new("find-panel", None);
        find.connect_activate(move |_, _| {
            if nav.is_collapsed() {
                nav.set_show_content(false);
            }
            field.grab_focus();
            field.select_region(0, -1);
        });
        window.add_action(&find);
        let empty = gtk::Label::new(Some("No matching settings"));
        empty.add_css_class("dim-label");
        list.set_placeholder(Some(&empty));
        let rows = list.clone();
        let nav = split.clone();
        let action = gio::SimpleAction::new("panel", Some(gtk::glib::VariantTy::STRING));
        action.connect_activate(move |_, p| {
            if let Some(name) = p.and_then(|v| v.str()) {
                let mut i = 0;
                while let Some(row) = rows.row_at_index(i) {
                    if row
                        .downcast_ref::<adw::ActionRow>()
                        .is_some_and(|r| r.title() == name)
                    {
                        search.set_text("");
                        rows.invalidate_filter();
                        rows.select_row(Some(&row));
                        nav.set_show_content(true);
                        break;
                    }
                    i += 1;
                }
            }
        });
        window.add_action(&action);
        Self {
            stack,
            list,
            keywords,
        }
    }
    pub fn add(&self, page: &adw::PreferencesPage) {
        let title = page.title();
        let mut words = title.to_lowercase();
        panel_keywords(page.upcast_ref(), &mut words);
        self.keywords.borrow_mut().insert(title.to_string(), words);
        self.stack.add_named(page, Some(&title));
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .activatable(true)
            .build();
        row.set_title(&title);
        if let Some(icon) = page.icon_name() {
            let panel = match title.as_str() {
                "Appearance" => Some("appearance"),
                "Displays" => Some("display"),
                "Power" => Some("power"),
                "Sound" => Some("sound"),
                "Keyboard" => Some("keyboard"),
                "Mouse & Touchpad" => Some("mouse"),
                "Notifications" => Some("notifications"),
                "Bluetooth" => Some("bluetooth"),
                "Users" => Some("users"),
                "Accessibility" => Some("accessibility"),
                "Window Tiling" => Some("multitasking"),
                "Calendar" => Some("time"),
                _ => None,
            };
            let image = if let Some(panel) = panel {
                gtk::Image::from_gicon(&gio::ThemedIcon::from_names(&[
                    &format!("org.gnome.Settings-{panel}-symbolic"),
                    icon.as_str(),
                ]))
            } else {
                gtk::Image::from_icon_name(&icon)
            };
            row.add_prefix(&image);
        }
        self.list.append(&row);
        if self.list.selected_row().is_none() {
            self.list.select_row(Some(&row));
        }
    }
}
