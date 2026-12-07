//! Background desktop-entry index and cached fuzzy search. No filesystem work
//! is done on the compositor thread when opening the overview or typing.
use crate::applications::{self, Application};
use fuzzy_matcher::{FuzzyMatcher, skim::SkimMatcherV2};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
fn normalized(value: &str) -> String {
    value
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}
#[derive(Default)]
pub struct Index {
    names: Vec<String>,
    documents: Vec<String>,
    postings: HashMap<char, Vec<usize>>,
    cache: RefCell<(String, Vec<usize>)>,
}
impl Index {
    pub fn new(apps: &[Application]) -> Self {
        let mut index = Self::default();
        for (id, app) in apps.iter().enumerate() {
            let name = normalized(&app.name);
            let doc = normalized(&app.search);
            for c in doc
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<HashSet<_>>()
            {
                index.postings.entry(c).or_default().push(id);
            }
            index.names.push(name);
            index.documents.push(doc);
        }
        index
    }
    pub fn query(&self, query: &str) -> Vec<usize> {
        let query = normalized(query.trim());
        if self.cache.borrow().0 == query {
            return self.cache.borrow().1.clone();
        }
        if query.is_empty() {
            return Vec::new();
        }
        let chars = query
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<HashSet<_>>();
        let mut lists = Vec::new();
        for c in chars {
            let Some(list) = self.postings.get(&c) else {
                *self.cache.borrow_mut() = (query, Vec::new());
                return Vec::new();
            };
            lists.push(list);
        }
        lists.sort_by_key(|list| list.len());
        let matcher = SkimMatcherV2::default().ignore_case();
        let mut scored = Vec::new();
        if let Some(first) = lists.first() {
            for &id in first.iter() {
                if !lists
                    .iter()
                    .skip(1)
                    .all(|list| list.binary_search(&id).is_ok())
                {
                    continue;
                }
                let mut score = 0i64;
                let mut matches = true;
                for term in query.split_whitespace() {
                    if self.documents[id]
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|word| word.starts_with(term))
                        && !self.names[id].contains(term)
                    {
                        score += 500;
                    } else if let Some(value) = matcher.fuzzy_match(&self.names[id], term) {
                        score += value + 200;
                    } else if let Some(value) = matcher.fuzzy_match(&self.documents[id], term) {
                        score += value;
                    } else {
                        matches = false;
                        break;
                    }
                }
                if matches {
                    if self.names[id] == query {
                        score += 10000;
                    } else if self.names[id].starts_with(&query) {
                        score += 2000;
                    }
                    scored.push((std::cmp::Reverse(score), self.names[id].as_str(), id));
                }
            }
        }
        scored.sort_unstable();
        let result = scored.into_iter().map(|(_, _, id)| id).collect::<Vec<_>>();
        *self.cache.borrow_mut() = (query, result.clone());
        result
    }
}
pub struct Catalog {
    pub apps: Vec<Application>,
    pub index: Index,
}
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},

};
use std::time::Instant;
use crate::directory_watch::DirectoryWatch;

fn wait_for_change(wake: &mut UnixStream, watcher: Option<&DirectoryWatch>) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut fds = vec![PollFd::new(&*wake, PollFlags::IN)];
        if let Some(w) = watcher {
            fds.push(PollFd::new(&w.fd, PollFlags::IN));
        }
        let timeout =
            Timespec::try_from(deadline.saturating_duration_since(Instant::now())).unwrap();
        match poll(&mut fds, Some(&timeout)) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return false,
            Ok(0) => return true,
            _ => {}
        }
        if !fds[0].revents().is_empty() {
            return wake.read(&mut [0; 128]).is_ok_and(|n| n > 0);
        }
        if watcher.is_some_and(|w| w.relevant(|p| p.extension().is_some_and(|s| s == "desktop"))) {
            // Coalesce close/write/rename bursts before rediscovering in XDG precedence order.
            std::thread::sleep(Duration::from_millis(65));
            return true;
        }
    }
}
pub struct Worker {
    requests: Option<UnixStream>,
    updates: Receiver<Catalog>,
}
impl Default for Worker {
    fn default() -> Self {
        let (requests, mut wake) = match UnixStream::pair() {
            Ok((tx, rx))
                if tx.set_nonblocking(true).is_ok() && rx.set_nonblocking(true).is_ok() =>
            {
                (Some(tx), Some(rx))
            }
            _ => (None, None),
        };
        let (update_tx, update_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut discovery = applications::Discovery::default();
            loop {
                let mut watcher = DirectoryWatch::new();
                let update = discovery.refresh(&mut |dir| {
                    if let Some(w) = watcher.as_mut() {
                        w.add(dir);
                    }
                });
                if let Some(apps) = update {
                    let index = Index::new(&apps);
                    if update_tx.send(Catalog { apps, index }).is_err() {
                        break;
                    }
                }
                if let Some(ref mut wake) = wake {
                    if !wait_for_change(wake, watcher.as_ref()) {
                        break;
                    }
                } else {
                    // A system out of file descriptors can still index once.
                    break;
                }
            }
        });
        Self {
            requests,
            updates: update_rx,
        }
    }
}
impl Worker {
    pub fn refresh(&self) {
        if let Some(mut requests) = self.requests.as_ref() {
            let _ = requests.write(&[1]);
        }
    }
    pub fn poll(&self) -> Option<Catalog> {
        self.updates.try_iter().last()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn app(name: &str, keywords: &str) -> Application {
        Application {
            categories: Vec::new(),
            desktop_file:Default::default(),
            id: name.into(),
            name: name.into(),
            icon: String::new(),
            launch: crate::applications::Launch::DesktopEntry,
            single_main_window: None,
            directory: None,
            search: format!("{name} {keywords}"),
        }
    }
    #[test]
    fn fuzzy_accent_multiword_and_exact_ranking() {
        let index = Index::new(&[
            app("Files", "folder directory"),
            app("Firefox", "web browser"),
            app("Café Editor", "text"),
        ]);
        assert_eq!(index.query("ffx"), vec![1]);
        assert_eq!(index.query("cafe edt"), vec![2]);
        assert_eq!(index.query("Files")[0], 0);
        assert_eq!(index.query("dir")[0], 0);
        assert!(index.query("unmatchable").is_empty());
        assert_eq!(index.query("ffx"), index.query("ffx"));
    }
}
