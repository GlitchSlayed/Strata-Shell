use crate::accounts::{self, Edit, Profile};
use adw::{gtk, prelude::*};
type WeakPage = gtk::glib::WeakRef<adw::PreferencesPage>;
type WeakGroup = gtk::glib::WeakRef<adw::PreferencesGroup>;
fn apply(page: WeakPage, group: WeakGroup, path: String, edit: Edit) {
    if let Some(g) = group.upgrade() {
        g.set_sensitive(false);
    }
    gtk::glib::spawn_future_local(async move {
        let selected = path.clone();
        let result = gio::spawn_blocking(move || accounts::apply(&path, edit)).await;
        if let (Some(p), Some(g)) = (page.upgrade(), group.upgrade()) {
            if let Some(error) = result.ok().and_then(Result::err)
                && let Some(w) = p.root().and_downcast::<gtk::Window>()
            {
                crate::settings_navigation::toast(&w, adw::Toast::new(&error));
            }
            refresh(&p, &g, Some(selected));
        }
    });
}
fn populate(
    page: &adw::PreferencesPage,
    group: &adw::PreferencesGroup,
    profiles: Vec<Profile>,
    selected: Option<String>,
) {
    let labels: Vec<_> = profiles
        .iter()
        .map(|p| {
            if p.name.is_empty() {
                p.login.as_str()
            } else {
                &p.name
            }
        })
        .collect();
    let initial = selected
        .as_ref()
        .and_then(|s| profiles.iter().position(|p| &p.path == s))
        .unwrap_or(0);
    let choice = adw::ComboRow::builder()
        .title("User profile")
        .selected(initial as u32)
        .model(&gtk::StringList::new(&labels))
        .build();
    group.add(&choice);
    let details = gtk::Box::new(gtk::Orientation::Vertical, 10);
    details.set_margin_top(12);
    group.add(&details);
    let page = page.downgrade();
    let group = group.downgrade();
    let select = move |index: usize| {
        while let Some(child) = details.first_child() {
            details.remove(&child);
        }
        let Some(p) = profiles.get(index) else { return };
        let login = gtk::glib::user_name();
        let avatar = adw::Avatar::new(
            72,
            Some(if p.name.is_empty() { &p.login } else { &p.name }),
            true,
        );
        if !p.icon.is_empty() {
            let picture = p.icon.clone();
            let target = avatar.downgrade();
            gtk::glib::spawn_future_local(async move {
                let pixels = gio::spawn_blocking(move || {
                    let image = gdk_pixbuf::Pixbuf::from_file_at_scale(picture, 80, 80, true)
                        .ok()?
                        .add_alpha(false, 0, 0, 0)
                        .ok()?;
                    Some((
                        image.width(),
                        image.height(),
                        image.rowstride(),
                        image.read_pixel_bytes(),
                    ))
                })
                .await;
                if let (Ok(Some((w, h, stride, bytes))), Some(target)) = (pixels, target.upgrade())
                {
                    let texture = gtk::gdk::MemoryTexture::new(
                        w,
                        h,
                        gtk::gdk::MemoryFormat::R8g8b8a8,
                        &bytes,
                        stride as usize,
                    );
                    target.set_custom_image(Some(&texture));
                }
            });
        }
        details.append(&avatar);
        let rows = adw::PreferencesGroup::builder()
            .title(if login.to_string_lossy() == p.login {
                "Your account"
            } else {
                "Account details"
            })
            .build();
        details.append(&rows);
        let name = adw::EntryRow::builder()
            .title("Full name")
            .text(&p.name)
            .show_apply_button(true)
            .build();
        rows.add(&name);
        let email = adw::EntryRow::builder()
            .title("Email address")
            .text(&p.email)
            .show_apply_button(true)
            .build();
        rows.add(&email);
        let username = adw::ActionRow::builder()
            .title("Username")
            .subtitle(&p.login)
            .use_markup(false)
            .build();
        rows.add(&username);
        let home = adw::ActionRow::builder()
            .title("Home folder")
            .subtitle(&p.home)
            .use_markup(false)
            .build();
        rows.add(&home);
        let role = adw::ComboRow::builder()
            .title("Account type")
            .model(&gtk::StringList::new(&["Standard", "Administrator"]))
            .selected(p.admin as u32)
            .build();
        rows.add(&role);
        let automatic = adw::SwitchRow::builder()
            .title("Automatic login")
            .active(p.auto_login)
            .build();
        rows.add(&automatic);
        let picture = crate::settings_widgets::navigation_row("Change profile picture…");
        rows.add(&picture);
        let submit = {
            let page = page.clone();
            let group = group.clone();
            let path = p.path.clone();
            std::rc::Rc::new(move |edit| apply(page.clone(), group.clone(), path.clone(), edit))
        };
        let write = submit.clone();
        name.connect_apply(move |r| write(Edit::Name(r.text().trim().into())));
        let write = submit.clone();
        email.connect_apply(move |r| write(Edit::Email(r.text().trim().into())));
        let write = submit.clone();
        role.connect_selected_notify(move |r| write(Edit::Administrator(r.selected() == 1)));
        let write = submit.clone();
        automatic.connect_active_notify(move |r| write(Edit::AutomaticLogin(r.is_active())));
        picture.connect_activated(move |r| {
            let parent = r.root().and_downcast::<gtk::Window>();
            let dialog = gtk::FileChooserNative::new(
                Some("Select a profile picture"),
                parent.as_ref(),
                gtk::FileChooserAction::Open,
                Some("Select"),
                Some("Cancel"),
            );
            let filter = gtk::FileFilter::new();
            filter.add_pixbuf_formats();
            dialog.add_filter(&filter);
            let write = submit.clone();
            dialog.connect_response(move |d, response| {
                if response == gtk::ResponseType::Accept
                    && let Some(path) = d.file().and_then(|f| f.path())
                {
                    write(Edit::Picture(path.to_string_lossy().into_owned()));
                }
                d.destroy();
            });
            dialog.show();
        });
    };
    choice.set_selected(initial as u32);
    select(initial);
    choice.connect_selected_notify(move |r| select(r.selected() as usize));
}
fn refresh(
    page: &adw::PreferencesPage,
    previous: &adw::PreferencesGroup,
    selected: Option<String>,
) {
    let page = page.downgrade();
    let previous = previous.downgrade();
    gtk::glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(accounts::list).await;
        let (Some(page), Some(old)) = (page.upgrade(), previous.upgrade()) else {
            return;
        };
        let group = adw::PreferencesGroup::new();
        page.remove(&old);
        page.add(&group);
        match result {
            Ok(Ok(profiles)) if !profiles.is_empty() => populate(&page, &group, profiles, selected),
            _ => {
                let login = gtk::glib::user_name();
                let real = gtk::glib::real_name();
                let row = adw::ActionRow::builder()
                    .title(real.to_string_lossy())
                    .subtitle(login.to_string_lossy())
                    .use_markup(false)
                    .build();
                row.add_prefix(&adw::Avatar::new(48, Some(&login.to_string_lossy()), true));
                group.add(&row);
                group.set_description(Some("AccountsService is unavailable. Connect to the system account service to edit profiles."));
                let retry = gtk::Button::from_icon_name("view-refresh-symbolic");
                retry.set_tooltip_text(Some("Reload accounts"));
                group.set_header_suffix(Some(&retry));
                let p = page.downgrade();
                let g = group.downgrade();
                retry.connect_clicked(move |button| {
                    if let (Some(p), Some(g)) = (p.upgrade(), g.upgrade()) {
                        button.set_sensitive(false);
                        refresh(&p, &g, None);
                    }
                });
            }
        }
    });
}
pub fn page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Users")
        .icon_name("system-users-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Loading accounts…")
        .build();
    page.add(&group);
    refresh(&page, &group, None);
    page
}
