//! Desktop-entry discovery and launch arguments. Exec is never evaluated by a shell.
use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    Command(Vec<String>),
    DesktopEntry,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Application {
    pub categories: Vec<String>,
    pub desktop_file:PathBuf,
    pub id: String,
    pub name: String,
    pub icon: String,
    pub launch: Launch,
    pub single_main_window: Option<bool>,
    pub directory: Option<PathBuf>,
    pub(crate) search: String,
}
/// Cache the winning file for each XDG desktop ID. A digest lets the worker
/// discard the source text after parsing and still detect same-size edits.
#[derive(Default)]
pub struct Discovery {
    entries: HashMap<String, CachedEntry>,
    locale: Option<String>,
}

#[derive(Default)]
struct CachedEntry {
    path: PathBuf,
    digest: Option<blake3::Hash>,
    app: Option<Box<Application>>,
    try_exec: Option<String>,
    visible: bool,
    visited: bool,
}

impl CachedEntry {
    fn published(&self) -> Option<&Application> {
        self.app.as_deref().filter(|_| self.visible)
    }

    fn available(&self) -> bool {
        self.app.is_some() && self.try_exec.as_deref().is_none_or(executable)
    }

    fn refresh<'a>(
        &mut self,
        path: &Path,
        id: &str,
        text: &mut String,
        locale_changed: bool,
        keys: impl FnOnce() -> &'a DesktopLocale,
    ) -> bool {
        text.clear();
        let source = std::fs::File::open(path)
            .and_then(|mut file| file.read_to_string(text))
            .ok()
            .map(|_| text.as_str());
        let digest = source.map(|s| blake3::hash(s.as_bytes()));
        if !locale_changed && self.path == path && self.digest == digest {
            // TryExec can change independently of any watched directory.
            let visible = self.available();
            return std::mem::replace(&mut self.visible, visible) != visible;
        }
        let parsed = source.and_then(|s| parse(s, path, id, keys()));
        let (app, try_exec) = match parsed {
            Some((app, guard)) => (Some(Box::new(app)), guard),
            None => (None, None),
        };
        let mut next = Self {
            path: path.to_owned(),
            digest,
            app,
            try_exec,
            ..Self::default()
        };
        next.visible = next.available();
        let changed = self.published() != next.published();
        *self = next;
        changed
    }
}

impl Discovery {
    /// Produce an ordered snapshot on the first scan or a visible change.
    pub fn refresh(&mut self, watch: &mut impl FnMut(&Path)) -> Option<Vec<Application>> {
        let roots: Vec<_> = crate::session_data::user_data_dir()
            .into_iter()
            .chain(crate::session_data::system_dirs())
            .map(|dir| dir.join("applications"))
            .collect();
        let locale = std::env::var("LC_ALL")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|s| !s.is_empty()))
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        self.from_roots(&roots, &locale, watch)
    }

    fn from_roots(
        &mut self,
        roots: &[PathBuf],
        locale: &str,
        watch: &mut impl FnMut(&Path),
    ) -> Option<Vec<Application>> {
        let mut changed = self.locale.is_none();
        let locale_changed = self.locale.as_deref() != Some(locale);
        let keys = OnceCell::new();
        if locale_changed {
            self.locale = Some(locale.to_owned());
        }
        let mut text = String::new();
        let mut paths = Vec::new();
        for root in roots {
            walk(root, 0, &mut paths, watch);
            paths.sort_unstable();
            for path in paths.drain(..) {
                let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
                    continue;
                };
                let id = if relative.contains('/') {
                    Cow::Owned(relative.replace('/', "-"))
                } else {
                    Cow::Borrowed(relative)
                };
                let entry = match self.entries.get_mut(id.as_ref()) {
                    Some(entry) if entry.visited => continue,
                    Some(entry) => entry,
                    None => self.entries.entry(id.to_string()).or_default(),
                };
                changed |= entry.refresh(&path, &id, &mut text, locale_changed, || {
                    keys.get_or_init(|| DesktopLocale::new(locale))
                });
                entry.visited = true;
            }
        }
        self.entries.retain(|_, entry| {
            let keep = std::mem::take(&mut entry.visited);
            changed |= !keep && entry.visible;
            keep
        });
        changed.then(|| {
            let mut apps: Vec<_> = self.entries
                .values()
                .filter_map(|entry| entry.published().cloned())
                .collect();
            apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
            apps
        })
    }
}

fn walk(path: &Path, depth: usize, paths: &mut Vec<PathBuf>, watch: &mut impl FnMut(&Path)) {
    if depth > 8 {
        return;
    }
    watch(path);
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, depth + 1, paths, watch);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            paths.push(path);
        }
    }
}
fn unescape(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_owned();
    }
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => result.push(' '),
                Some('n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some('r') => result.push('\r'),
                Some('\\') => result.push('\\'),
                Some(c) => {
                    result.push('\\');
                    result.push(c);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(c);
        }
    }
    result
}
/// Locale-qualified lookup keys, shared by all desktop files in one discovery pass.
struct DesktopLocale {
    keys: HashMap<String, (usize, usize)>,
}

const LOCALIZED_FIELDS: [&str; 3] = ["Name", "GenericName", "Keywords"];

impl DesktopLocale {
    fn new(locale: &str) -> Self {
        let (without_modifier, modifier) = locale.split_once('@')
            .map_or((locale, None), |(base, modifier)| (base, Some(modifier)));
        let region = without_modifier.split('.').next().unwrap_or(without_modifier);
        let language = region.split('_').next().unwrap_or(region);
        let mut tags = Vec::with_capacity(4);
        if let Some(modifier) = modifier {
            tags.push(format!("{region}@{modifier}"));
        }
        tags.push(region.to_owned());
        if let Some(modifier) = modifier {
            tags.push(format!("{language}@{modifier}"));
        }
        tags.push(language.to_owned());
        let mut keys = HashMap::new();
        for (field, name) in LOCALIZED_FIELDS.iter().enumerate() {
            for (rank, tag) in tags.iter().enumerate() {
                keys.entry(format!("{name}[{tag}]")).or_insert((field, rank));
            }
        }
        Self { keys }
    }
}

fn parse(source: &str, path: &Path, id: &str, locale: &DesktopLocale) -> Option<(Application, Option<String>)> {
    let mut fields = HashMap::new();
    let mut translated = [None::<(usize, &str)>; 3];
    let mut active = false;
    for line in source.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
            continue;
        }
        if active && !line.starts_with('#') {
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                if key.ends_with(']') {
                    if let Some(&(field, rank)) = locale.keys.get(key)
                        && translated[field].is_none_or(|(best, _)| rank <= best)
                    {
                        translated[field] = Some((rank, value));
                    }
                } else {
                    fields.insert(key, value);
                }
            }
        }
    }
    for (key, translation) in LOCALIZED_FIELDS.into_iter().zip(translated) {
        if let Some((_, value)) = translation {
            fields.insert(key, value);
        }
    }
    if fields.get("Type").copied() != Some("Application")
        || ["Hidden", "NoDisplay"]
            .iter()
            .any(|key| fields.get(*key).is_some_and(|v| *v == "true"))
    {
        return None;
    }
    let matches_desktop = |list: &str| {
        list.split(';')
            .any(|item| matches!(item, "Strata" | "GNOME"))
    };
    if fields
        .get("OnlyShowIn")
        .is_some_and(|list| !matches_desktop(list))
        || fields
            .get("NotShowIn")
            .is_some_and(|list| matches_desktop(list))
    {
        return None;
    }
    let name = fields.get("Name").map(|v| unescape(v)).unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let icon = fields.get("Icon").map(|v| unescape(v));
    let launch = if fields.get("DBusActivatable").is_some_and(|v| *v == "true") {
        Launch::DesktopEntry
    } else {
        let argv = exec_args(fields.get("Exec")?, &name, icon.as_deref().unwrap_or(""), path)?;
        if fields.get("Terminal").is_some_and(|v| *v == "true") {
            Launch::DesktopEntry
        } else {
            Launch::Command(argv)
        }
    };
    let search = format!(
        "{} {} {} {}",
        name,
        fields.get("GenericName").map(|v| unescape(v)).unwrap_or_default(),
        fields.get("Keywords").map(|v| unescape(v)).unwrap_or_default(),
        id
    )
    .to_lowercase();
    let directory = fields
        .get("Path")
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(unescape(s)));
    let app = Application {
        categories: fields.get("Categories").into_iter().flat_map(|s| s.split(';')).filter(|s| !s.is_empty()).map(String::from).collect(),
        desktop_file:path.into(),
        id: id.into(),
        name,
        icon: icon.unwrap_or_else(|| "application-x-executable-symbolic".into()),
        launch,
        single_main_window: fields.get("SingleMainWindow")
            .or_else(|| fields.get("X-GNOME-SingleWindow"))
            .map(|v| *v == "true"),
        directory,
        search,
    };
    Some((app, fields.get("TryExec").map(|s| (*s).to_owned())))
}
pub(crate) fn executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
fn executable(name: &str) -> bool {
    if name.contains('/') {
        executable_file(Path::new(name))
    } else {
        std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|p| executable_file(&p.join(name)))
        })
    }
}
fn exec_args(exec: &str, name: &str, icon: &str, path: &Path) -> Option<Vec<String>> {
    let mut result = Vec::new();
    for token in shlex::split(&unescape(exec))? {
        match token.as_str() {
            "%f" | "%F" | "%u" | "%U" => continue,
            "%i" => {
                if !icon.is_empty() {
                    result.extend(["--icon".into(), icon.into()]);
                }
                continue;
            }
            _ => {}
        }
        let mut expanded = String::new();
        let mut chars = token.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                expanded.push(c);
                continue;
            }
            match chars.next()? {
                '%' => expanded.push('%'),
                'c' => expanded.push_str(name),
                'k' => expanded.push_str(path.to_str()?),
                _ => return None,
            }
        }
        result.push(expanded);
    }
    if result.first().is_none_or(|s| s.is_empty()) {
        return None;
    }
    Some(result)
}
#[cfg(test)]
pub fn search(apps: &[Application], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let terms = query.split_whitespace().collect::<Vec<_>>();
    let mut results = apps
        .iter()
        .enumerate()
        .filter(|(_, app)| terms.iter().all(|term| app.search.contains(term)))
        .map(|(index, app)| {
            let name = app.name.to_lowercase();
            let rank = if name == query {
                0
            } else if name.starts_with(&query) {
                1
            } else if name.contains(&query) {
                2
            } else {
                3
            };
            (rank, name, index)
        })
        .collect::<Vec<_>>();
    results.sort();
    results.into_iter().map(|(_, _, index)| index).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn parse_fixture(source: &str, path: &Path, id: &str, locale: &str) -> Option<Application> {
        let (app, guard) = parse(source, path, id, &DesktopLocale::new(locale))?;
        guard.as_deref().is_none_or(executable).then_some(app)
    }
    #[test]
    fn exec_expansion_preserves_arguments_without_shell_evaluation() {
        assert_eq!(
            exec_args(
                "/bin/app --title %c %i %U --literal=%% $(touch)",
                "A B",
                "icon",
                Path::new("/a.desktop")
            )
            .unwrap(),
            vec![
                "/bin/app",
                "--title",
                "A B",
                "--icon",
                "icon",
                "--literal=%",
                "$(touch)"
            ]
        );
        assert!(exec_args("app %unknown", "A", "", Path::new("/a")).is_none());
        assert!(exec_args("app \"unterminated", "A", "", Path::new("/a")).is_none());
    }
    #[test]
    fn user_hidden_entry_masks_system_and_nested_ids_are_stable() {
        let root = std::env::temp_dir().join(format!("strata-apps-{}", std::process::id()));
        let user = root.join("user");
        let system = root.join("system");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(system.join("tools")).unwrap();
        let source = "[Desktop Entry]\nType=Application\nName=Tool\nExec=/bin/true\n";
        std::fs::write(system.join("masked.desktop"), source).unwrap();
        std::fs::write(
            user.join("masked.desktop"),
            "[Desktop Entry]\nHidden=true\n",
        )
        .unwrap();
        std::fs::write(system.join("tools/editor.desktop"), source).unwrap();
        let apps = Discovery::default().from_roots(&[user, system], "", &mut |_| {}).unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "tools-editor.desktop");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn invalid_entries_mask_lower_priority_files_without_contaminating_following_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let system = tmp.path().join("system");
        std::fs::create_dir(&user).unwrap();
        std::fs::create_dir(&system).unwrap();
        let valid = "[Desktop Entry]\nType=Application\nName=Valid\nExec=true\n";
        std::fs::write(system.join("a.desktop"), valid).unwrap();
        std::fs::write(user.join("a.desktop"), [0xff]).unwrap();
        std::fs::write(user.join("b.desktop"), valid).unwrap();
        std::fs::write(user.join("c.desktop"), "").unwrap();
        let apps = Discovery::default().from_roots(&[user, system], "C", &mut |_| {}).unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "b.desktop");
    }

    #[test]
    fn refresh_reuses_resolved_entries_and_observes_external_changes() {
        use std::{fs, os::unix::fs::{PermissionsExt, symlink}};

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("apps");
        fs::create_dir(&root).unwrap();
        let mut discovery = Discovery::default();
        let mut scan = |locale| discovery.from_roots(std::slice::from_ref(&root), locale, &mut |_| {});
        assert_eq!(scan("C"), Some(vec![]));
        assert!(scan("C").is_none());

        let guard = tmp.path().join("guard");
        let source = tmp.path().join("source");
        let link = root.join("example.desktop");
        symlink(&source, &link).unwrap();
        let data = format!("[Desktop Entry]\nType=Application\nName=Alpha\nName[fr]=Autre\nExec=true\nTryExec={}\n", guard.display());
        fs::write(&source, &data).unwrap();
        assert!(scan("C").is_none());
        fs::write(&guard, "").unwrap();
        fs::set_permissions(&guard, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(scan("C").unwrap()[0].name, "Alpha");
        assert!(scan("C").is_none());
        let mtime = fs::metadata(&source).unwrap().modified().unwrap();
        fs::write(&source, data.replace("Alpha", "Bravo")).unwrap();
        fs::File::open(&source).unwrap().set_modified(mtime).unwrap();
        assert_eq!(scan("C").unwrap()[0].name, "Bravo");
        assert_eq!(scan("fr").unwrap()[0].name, "Autre");
        fs::write(&source, format!("{data}# comment\n")).unwrap();
        assert!(scan("fr").is_none());
        fs::set_permissions(&guard, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(scan("fr"), Some(vec![]));
        fs::remove_file(&source).unwrap();
        assert!(scan("fr").is_none());
        fs::write(&source, data.replace("TryExec=", "Unused=")).unwrap();
        assert_eq!(scan("fr").unwrap()[0].desktop_file, link);
        fs::write(&source, [0xff]).unwrap();
        assert_eq!(scan("fr"), Some(vec![]));
    }

    #[test]
    fn locale_modifier_and_absent_icon_field() {
        let app = parse_fixture(
            "[Desktop Entry]\nType=Application\nName=Default\nName[sr@latin]=Latin\nExec=app %i\n",
            Path::new("/a"),
            "a",
            "sr_RS.UTF-8@latin",
        )
        .unwrap();
        assert_eq!(app.name, "Latin");
        assert_eq!(app.launch, Launch::Command(vec!["app".into()]));
    }
    #[test]
    fn localized_fields_resolve_independently_across_duplicates_and_action_groups() {
        let source = "[Desktop Entry]\nType=Application\nExec=true\nName[sr_RS@latin]=First\n\
            Name[sr_RS]=Regional\nName[sr@latin]=Latin\nName[sr]=Language\nName=Fallback\n\
            Name[sr_RS@latin]=Last\\sMatch\nGenericName[sr]=Generic\nKeywords[sr@latin]=latin-term\n\
            Keywords[sr_RS]=regional-term\n[Desktop Action Edit]\nName[sr_RS@latin]=Action";
        let path = Path::new("/fixture.desktop");
        let app = parse_fixture(source, path, "fixture.desktop", "sr_RS.UTF-8@latin").unwrap();
        assert_eq!(app.name, "Last Match");
        assert_eq!(app.search, "last match generic regional-term fixture.desktop");
        let app = parse_fixture(source, path, "fixture.desktop", "sr_ME@latin").unwrap();
        assert_eq!(app.name, "Latin");
        assert!(app.search.contains("generic latin-term"));
        let app = parse_fixture(source, path, "fixture.desktop", "en_US").unwrap();
        assert_eq!(app.name, "Fallback");
    }

    #[test]
    fn indexes_bus_only_and_terminal_launchers() {
        let entry = "[Desktop Entry]\nType=Application\nName=Fixture\n";
        let path = Path::new("/org.example.Fixture.desktop");
        for fields in ["DBusActivatable=true", "Terminal=true\nExec=editor %F"] {
            let app = parse_fixture(&format!("{entry}{fields}"), path, "org.example.Fixture.desktop", "").unwrap();
            assert_eq!(app.launch, Launch::DesktopEntry);
        }
        assert!(parse_fixture(&format!("{entry}Terminal=true"), path, "a.desktop", "").is_none());
    }
    #[test]
    fn single_window_prefers_the_standard_key_and_defaults_to_multi_window() {
        for (extra, expected) in [
            ("", None),
            ("X-GNOME-SingleWindow=true", Some(true)),
            ("SingleMainWindow=true", Some(true)),
            ("SingleMainWindow=false\nX-GNOME-SingleWindow=true", Some(false)),
        ] {
            let source = format!("[Desktop Entry]\nType=Application\nName=Test\nExec=true\n{extra}");
            let app = parse_fixture(&source, Path::new("/test.desktop"), "test.desktop", "").unwrap();
            assert_eq!(app.single_main_window, expected);
        }
    }
    #[test]
    fn localization_visibility_and_keyword_search() {
        let source = "[Desktop Entry]\nType=Application\nName=Files\nName[fr]=Fichiers\nExec=nautilus %U\nKeywords=folder;directory;\nOnlyShowIn=GNOME;\n";
        let app = parse_fixture(
            source,
            Path::new("/files.desktop"),
            "files.desktop",
            "fr_FR.UTF-8",
        )
        .unwrap();
        assert_eq!(app.name, "Fichiers");
        assert_eq!(search(&[app], "directory"), vec![0]);
        for extra in [
            "Hidden=true",
            "NoDisplay=true",
            "NotShowIn=GNOME;",
        ] {
            assert!(parse_fixture(&format!("{source}{extra}"), Path::new("/a"), "a", "").is_none());
        }
    }
}
