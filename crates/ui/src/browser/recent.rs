//! A small, profile-local list of pages opened in the browser.
use std::path::PathBuf;

const LIMIT: usize = 12;

enum DiskOp {
    WriteAtomic { path: PathBuf, bytes: Vec<u8> },
    WriteRaw { path: PathBuf, bytes: Vec<u8> },
    Remove(PathBuf),
}

fn disk_worker() -> &'static std::sync::mpsc::Sender<DiskOp> {
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<DiskOp>> =
        std::sync::OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<DiskOp>();
        let _ = std::thread::Builder::new()
            .name("browser-recent-io".into())
            .spawn(move || {
                while let Ok(op) = rx.recv() {
                    apply_disk_op(op);
                }
            });
        tx
    })
}

fn apply_disk_op(op: DiskOp) {
    match op {
        DiskOp::WriteAtomic { path, bytes } => {
            let result = (|| -> std::io::Result<()> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
                std::fs::write(&tmp, bytes)?;
                if let Err(error) = std::fs::rename(&tmp, &path) {
                    let _ = std::fs::remove_file(tmp);
                    return Err(error);
                }
                Ok(())
            })();
            if let Err(error) = result {
                tracing::warn!(%error, "could not save browser recent pages");
            }
        }
        DiskOp::WriteRaw { path, bytes } => {
            let result = path
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| std::fs::write(path, bytes));
            if let Err(error) = result {
                tracing::warn!(%error, "could not save browser favicon");
            }
        }
        DiskOp::Remove(path) => {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn shared(root: PathBuf) -> std::rc::Rc<std::cell::RefCell<Recent>> {
    use std::{
        cell::RefCell,
        collections::HashMap,
        rc::{Rc, Weak},
    };
    thread_local! {
        static STORES: RefCell<HashMap<PathBuf, Weak<RefCell<Recent>>>> = RefCell::new(HashMap::new());
    }
    STORES.with(|stores| {
        let mut stores = stores.borrow_mut();
        if let Some(existing) = stores.get(&root).and_then(Weak::upgrade) {
            return existing;
        }
        let recent = Rc::new(RefCell::new(Recent::for_profile(root.clone())));
        stores.insert(root, Rc::downgrade(&recent));
        recent
    })
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(super) struct Visit {
    pub url: String,
    pub title: String,
}

impl Visit {
    pub fn display(&self) -> (String, String) {
        let Ok(url) = url::Url::parse(&self.url) else {
            return (self.title.clone(), String::new());
        };
        let host = url.host_str().unwrap_or("").to_string();
        if matches!(host.as_str(), "duckduckgo.com" | "www.duckduckgo.com") {
            if let Some((_, query)) = url.query_pairs().find(|(key, _)| key == "q") {
                if !query.trim().is_empty() {
                    return (query.into_owned(), "DuckDuckGo search".into());
                }
            }
        }
        let title = self.title.trim();
        (
            if title.is_empty() {
                host.clone()
            } else {
                title.to_string()
            },
            host,
        )
    }
}

#[derive(Default)]
pub(super) struct Recent {
    path: Option<PathBuf>,
    pub visits: Vec<Visit>,
    icons: std::collections::HashMap<String, std::sync::Arc<gpui::Image>>,
}

impl Recent {
    pub fn for_profile(root: PathBuf) -> Self {
        let path = root.join("recent-pages.json");
        let visits: Vec<Visit> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut recent = Self {
            path: Some(path),
            visits: visits
                .into_iter()
                .filter(|v| super::model::allowed_navigation(&v.url))
                .take(LIMIT)
                .collect(),
            icons: Default::default(),
        };
        for visit in &recent.visits {
            let Some(path) = recent.icon_path(&visit.url) else {
                continue;
            };
            if let Ok(bytes) = std::fs::read(path) {
                if bytes.len() <= 1024 * 1024 {
                    recent.icons.insert(
                        visit.url.clone(),
                        std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)),
                    );
                }
            }
        }
        recent
    }

    pub fn record(&mut self, url: &str, title: &str) {
        if !super::model::allowed_navigation(url) {
            return;
        }
        self.visits.retain(|entry| entry.url != url);
        self.visits.insert(
            0,
            Visit {
                url: url.to_owned(),
                title: title.chars().take(200).collect(),
            },
        );
        while self.visits.len() > LIMIT {
            if let Some(old) = self.visits.pop() {
                self.icons.remove(&old.url);
                if let Some(path) = self.icon_path(&old.url) {
                    let _ = disk_worker().send(DiskOp::Remove(path));
                }
            }
        }
        self.save();
    }

    fn icon_path(&self, url: &str) -> Option<PathBuf> {
        use sha2::{Digest, Sha256};
        Some(
            self.path
                .as_ref()?
                .parent()?
                .join("favicons")
                .join(format!("{:x}.png", Sha256::digest(url.as_bytes()))),
        )
    }

    pub fn icon(&self, url: &str) -> Option<std::sync::Arc<gpui::Image>> {
        self.icons.get(url).cloned()
    }

    pub fn set_icon(&mut self, url: &str, bytes: Vec<u8>) {
        if !self.visits.iter().any(|visit| visit.url == url) {
            return;
        }
        if let Some(path) = self.icon_path(url) {
            let _ = disk_worker().send(DiskOp::WriteRaw {
                path,
                bytes: bytes.clone(),
            });
        }
        self.icons.insert(
            url.to_string(),
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)),
        );
    }

    pub fn remove(&mut self, url: &str) {
        self.icons.remove(url);
        if let Some(path) = self.icon_path(url) {
            let _ = disk_worker().send(DiskOp::Remove(path));
        }
        self.visits.retain(|entry| entry.url != url);
        self.save();
    }

    pub fn clear(&mut self) {
        let urls: Vec<String> = self.visits.iter().map(|visit| visit.url.clone()).collect();
        for url in urls {
            if let Some(path) = self.icon_path(&url) {
                let _ = disk_worker().send(DiskOp::Remove(path));
            }
        }
        self.icons.clear();
        self.visits.clear();
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        match serde_json::to_vec(&self.visits) {
            Ok(bytes) => {
                let _ = disk_worker().send(DiskOp::WriteAtomic {
                    path: path.clone(),
                    bytes,
                });
            }
            Err(error) => tracing::warn!(%error, "could not save browser recent pages"),
        }
    }
}
