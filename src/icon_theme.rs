//! Freedesktop Icon Theme lookup. Theme metadata is cached, while inheritance is
//! traversed with cycle detection. Images in an inherited theme never displace
//! an available (possibly differently sized) image in the selected theme.
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};
struct Theme {
    parents: Vec<String>,
    directories: Vec<Directory>,
}
struct Directory {
    path: String,
    locations: Vec<PathBuf>,
    scale: i64,
    minimum: i64,
    maximum: i64,
}
impl Directory {
    fn rank(&self, size: u16, scale: u16) -> (bool, i64) {
        let exact = self.scale == i64::from(scale)
            && (self.minimum..=self.maximum).contains(&i64::from(size));
        let pixels = i64::from(size) * i64::from(scale);
        let distance = if pixels < self.minimum * self.scale {
            self.minimum * self.scale - pixels
        } else {
            (pixels - self.maximum * self.scale).max(0)
        };
        (!exact, distance)
    }
}
pub struct Resolver {
    watch: RefCell<Option<crate::directory_watch::DirectoryWatch>>,
    watched: RefCell<HashSet<PathBuf>>,
    roots: Vec<PathBuf>,
    pixmaps: Vec<PathBuf>,
    themes: RefCell<HashMap<String, Option<Rc<Theme>>>>,
}
impl Default for Resolver {
    fn default() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut roots = Vec::new();
        if let Some(home) = &home {
            roots.push(home.join(".icons"));
        }
        if let Some(data) = crate::session_data::user_data_dir() {
            roots.push(data.join("icons"));
        }
        let mut pixmaps = Vec::new();
        for dir in crate::session_data::dirs() {
            roots.push(dir.join("icons"));
            pixmaps.push(dir.join("pixmaps"));
        }
        Self {
            roots,
            pixmaps,
            watch: RefCell::new(crate::directory_watch::DirectoryWatch::new()),
            watched: Default::default(),
            themes: RefCell::new(HashMap::new()),
        }
    }
}
fn relative(value: &str) -> bool {
    !value.is_empty()
        && Path::new(value)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}
impl Resolver {
    pub fn changed(&self) -> bool {
        self.watch
            .borrow()
            .as_ref()
            .is_some_and(|w| w.relevant(|_| true))
    }
    fn watch_directory(&self, path: &Path) {
        if !self.watched.borrow().contains(path) {
            if let Some(watch) = self.watch.borrow_mut().as_mut() {
                watch.add(path);
            }
            self.watched.borrow_mut().insert(path.to_owned());
        }
    }
    pub fn lookup(&self, name: &str, theme: &str, size: u16, scale: u16) -> Option<PathBuf> {
        if Path::new(name).is_absolute() {
            if let Some(w) = self.watch.borrow_mut().as_mut() {
                w.add_file(Path::new(name));
            }
            return Path::new(name).is_file().then(|| name.into());
        }
        if !relative(name) || name.contains('/') || scale == 0 {
            return None;
        }
        let mut visited = HashSet::new();
        self.in_theme(name, theme, size, scale, &mut visited)
            .or_else(|| self.in_theme(name, "hicolor", size, scale, &mut visited))
            .or_else(|| {
                self.roots.iter().chain(&self.pixmaps).find_map(|root| {
                    self.watch_directory(root);
                    file(root, name)
                })
            })
    }
    fn metadata(&self, name: &str) -> Option<Rc<Theme>> {
        if !relative(name) || name.contains('/') {
            return None;
        }
        if let Some(value) = self.themes.borrow().get(name) {
            return value.clone();
        }
        for root in &self.roots {
            self.watch_directory(&root.join(name));
        }
        let mut theme = self
            .roots
            .iter()
            .find_map(|root| std::fs::read_to_string(root.join(name).join("index.theme")).ok())
            .and_then(|source| parse(&source));
        if let Some(metadata) = &mut theme {
            for base in self
                .roots
                .iter()
                .map(|r| r.join(name))
                .filter(|p| p.is_dir())
            {
                for directory in &mut metadata.directories {
                    let path = base.join(&directory.path);
                    self.watch_directory(&path);
                    if path.is_dir() {
                        directory.locations.push(path);
                    }
                }
            }
        }
        let theme = theme.map(Rc::new);
        self.themes.borrow_mut().insert(name.into(), theme.clone());
        theme
    }
    fn in_theme(
        &self,
        name: &str,
        theme: &str,
        size: u16,
        scale: u16,
        visited: &mut HashSet<String>,
    ) -> Option<PathBuf> {
        if visited.len() >= 128 || !visited.insert(theme.into()) {
            return None;
        }
        let metadata = self.metadata(theme)?;
        // Directories and roots are visited in precedence order. Equal ranks keep
        // their first match, and an exact match can never be improved upon.
        let mut best = None;
        for directory in &metadata.directories {
            let rank = directory.rank(size, scale);
            if best.as_ref().is_some_and(|(previous, _)| rank >= *previous) {
                continue;
            }
            for location in &directory.locations {
                if let Some(path) = file(location, name) {
                    if rank == (false, 0) {
                        return Some(path);
                    }
                    best = Some((rank, path));
                    break;
                }
            }
        }
        if let Some((_, path)) = best {
            return Some(path);
        }
        for parent in &metadata.parents {
            if let Some(path) = self.in_theme(name, parent, size, scale, visited) {
                return Some(path);
            }
        }
        None
    }
}
fn file(directory: &Path, name: &str) -> Option<PathBuf> {
    ["png", "svg", "xpm"]
        .into_iter()
        .map(|ext| directory.join(format!("{name}.{ext}")))
        .find(|path| path.is_file())
}
fn parse(source: &str) -> Option<Theme> {
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current = String::new();
    for line in source.lines().map(str::trim) {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current = line[1..line.len() - 1].into();
        } else if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(current.clone())
                .or_default()
                .insert(key.trim().into(), value.trim().into());
        }
    }
    let main = sections.get("Icon Theme")?;
    let list = |key: &str| {
        main.get(key)
            .map(|s| {
                s.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let mut directories = Vec::new();
    for path in list("Directories")
        .into_iter()
        .chain(list("ScaledDirectories"))
    {
        if !relative(&path) {
            continue;
        }
        let Some(section) = sections.get(&path) else {
            continue;
        };
        let number = |key: &str, default: i64| {
            section
                .get(key)
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|n| (0..=65535).contains(n))
                .unwrap_or(default)
        };
        let size = number("Size", 0);
        let scale = number("Scale", 1).max(1);
        if size == 0 {
            continue;
        }
        let (minimum, maximum) = match section
            .get("Type")
            .map(String::as_str)
            .unwrap_or("Threshold")
        {
            "Fixed" => (size, size),
            "Scalable" => (number("MinSize", size), number("MaxSize", size)),
            _ => {
                let threshold = number("Threshold", 2);
                ((size - threshold).max(0), size + threshold)
            }
        };
        if minimum > maximum {
            continue;
        }
        directories.push(Directory {
            path,
            locations: Vec::new(),
            scale,
            minimum,
            maximum,
        });
    }
    Some(Theme {
        parents: list("Inherits"),
        directories,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "strata-icons-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn theme(&self, name: &str, parent: &str) {
            let dir = self.0.join(name);
            std::fs::create_dir_all(dir.join("32/apps")).unwrap();
            std::fs::write(dir.join("index.theme"),format!("[Icon Theme]\nDirectories=32/apps\nInherits={parent}\n[32/apps]\nSize=32\nType=Fixed\n")).unwrap();
        }
        fn icon(&self, theme: &str) -> PathBuf {
            let path = self.0.join(theme).join("32/apps/test.svg");
            std::fs::write(&path, "test").unwrap();
            path
        }
        fn resolver(&self) -> Resolver {
            Resolver {
                roots: vec![self.0.clone()],
                pixmaps: vec![],
                watch: RefCell::new(crate::directory_watch::DirectoryWatch::new()),
                watched: Default::default(),
                themes: RefCell::new(HashMap::new()),
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn live_watch_detects_installs_inherited_assets_and_metadata() {
        let f = Fixture::new();
        let resolver = f.resolver();
        assert!(resolver.lookup("test", "Yaru", 32, 1).is_none());
        f.theme("Yaru", "parent");
        f.theme("parent", "");
        assert!(resolver.changed());
        let file = f.icon("parent");
        let resolver = f.resolver();
        assert_eq!(resolver.lookup("test", "Yaru", 32, 1), Some(file.clone()));
        assert!(!resolver.changed());
        std::fs::write(file, "changed").unwrap();
        assert!(resolver.changed());
        let resolver = f.resolver();
        resolver.lookup("test", "Yaru", 32, 1);
        f.theme("Yaru", "");
        assert!(resolver.changed());
    }
    #[test]
    fn recursive_inheritance_cycle_and_hicolor() {
        let fixture = Fixture::new();
        for (name, parent) in [("A", "B"), ("B", "C"), ("C", "A"), ("hicolor", "")] {
            fixture.theme(name, parent);
        }
        let expected = fixture.icon("C");
        let resolver = fixture.resolver();
        assert_eq!(resolver.lookup("test", "A", 24, 1), Some(expected));
        let fallback = fixture.icon("hicolor");
        std::fs::remove_file(fixture.0.join("C/32/apps/test.svg")).unwrap();
        assert_eq!(resolver.lookup("test", "A", 24, 1), Some(fallback));
        assert!(resolver.lookup("missing", "A", 24, 1).is_none());
        assert!(resolver.lookup("../test", "A", 24, 1).is_none());
    }
    #[test]
    fn exact_size_beats_earlier_candidates_and_ties_keep_root_order() {
        let first = Fixture::new();
        let second = Fixture::new();
        for root in [&first, &second] {
            root.theme("A", "");
            root.icon("A");
            let theme = root.0.join("A");
            std::fs::create_dir_all(theme.join("16/apps")).unwrap();
            std::fs::write(theme.join("16/apps/test.svg"), "small").unwrap();
            std::fs::write(theme.join("index.theme"),
                "[Icon Theme]\nDirectories=32/apps,16/apps\n[32/apps]\nSize=32\nType=Fixed\n[16/apps]\nSize=16\nType=Fixed\n").unwrap();
        }
        let mut resolver = first.resolver();
        resolver.roots.push(second.0.clone());
        for (size, expected) in [(16, "16"), (18, "16"), (24, "32")] {
            assert_eq!(
                resolver.lookup("test", "A", size, 1),
                Some(first.0.join(format!("A/{expected}/apps/test.svg")))
            );
        }
    }
    #[test]
    fn selected_theme_wins_over_better_sized_parent() {
        let fixture = Fixture::new();
        fixture.theme("A", "B");
        fixture.theme("B", "");
        let expected = fixture.icon("A");
        let index = fixture.0.join("A/index.theme");
        let source = std::fs::read_to_string(&index)
            .unwrap()
            .replace("Size=32", "Size=64");
        std::fs::write(index, source).unwrap();
        fixture.icon("B");
        assert_eq!(
            fixture.resolver().lookup("test", "A", 32, 1),
            Some(expected)
        );
    }
    #[test]
    fn user_root_overrides_system_and_missing_theme_uses_hicolor() {
        let user = Fixture::new();
        let system = Fixture::new();
        user.theme("A", "");
        system.theme("A", "");
        system.theme("hicolor", "");
        let expected = user.icon("A");
        system.icon("A");
        let fallback = system.icon("hicolor");
        let resolver = Resolver {
            roots: vec![user.0.clone(), system.0.clone()],
            pixmaps: vec![],
            watch: RefCell::new(crate::directory_watch::DirectoryWatch::new()),
            watched: Default::default(),
            themes: RefCell::new(HashMap::new()),
        };
        assert_eq!(resolver.lookup("test", "A", 32, 1), Some(expected));
        assert_eq!(resolver.lookup("test", "missing", 32, 1), Some(fallback));
    }
    #[test]
    fn scalable_threshold_and_scale_matching() {
        let theme=parse("[Icon Theme]\nDirectories=fixed,scalable,threshold\n[fixed]\nSize=16\nScale=2\nType=Fixed\n[scalable]\nSize=32\nType=Scalable\nMinSize=16\nMaxSize=128\n[threshold]\nSize=24\nThreshold=4").unwrap();
        assert_eq!(theme.directories[0].rank(16, 2), (false, 0));
        assert_eq!(theme.directories[0].rank(32, 1), (true, 0));
        assert_eq!(theme.directories[1].rank(96, 1), (false, 0));
        assert_eq!(theme.directories[2].rank(30, 1), (true, 2));
    }
}
