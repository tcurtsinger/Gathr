//! Downloads, as any browser does them, whoever clicked, nobody asked (the owner's picks, 2026-12-01): into the
//! person's Downloads folder, each keeping its own name, with a number added when the name is taken, as Edge does
//! for a person. Told where to save, the browser would write over a file of the same name: it saves each under its
//! id (`allowAndName`), and the file gets its name once done. This session's downloads go to the windows with the
//! browser's state, newest first; nothing of them is stored.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::Actor;

/// How many downloads the windows are told of at most.
const MOST: usize = 50;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Going,
    Done,
    Failed,
}

struct Download {
    /// The browser's id for it.
    id: String,
    /// The page whose frame started it, by its id.
    page: String,
    /// Where it goes: its name in the folder.
    path: PathBuf,
    at: String,
    state: State,
}

pub(super) struct Downloads {
    folder: Option<PathBuf>,
    /// Newest first.
    list: Vec<Download>,
}

impl Downloads {
    pub(super) fn new() -> Downloads {
        let folder = crate::browser::downloads_folder();
        Downloads {
            folder,
            list: Vec::new(),
        }
    }

    /// What the browser is told: save into the folder, each under its id; refused with no folder to save in.
    pub(super) fn behavior(&self) -> Value {
        match &self.folder {
            Some(folder) => {
                json!({ "behavior": "allowAndName", "downloadPath": folder, "eventsEnabled": true })
            }
            None => json!({ "behavior": "deny" }),
        }
    }

    /// The folder they go to, opened for the person.
    pub(super) fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// As the windows are told: `{"id", "name", "path", "at", "state"}`, `state` `going`, `done` or `failed`.
    pub(super) fn listed(&self) -> Value {
        let listed = self.list.iter().map(|d| {
            let name = d.path.file_name().unwrap_or_default().to_string_lossy();
            let state = match d.state {
                State::Going => "going",
                State::Done => "done",
                State::Failed => "failed",
            };
            json!({ "id": d.id, "name": name, "path": d.path, "at": d.at, "state": state })
        });
        Value::Array(listed.collect())
    }

    /// The browser is gone: what was under way with it failed.
    pub(super) fn forget(&mut self) {
        for d in self.list.iter_mut().filter(|d| d.state == State::Going) {
            d.state = State::Failed;
        }
    }
}

impl Actor {
    /// A download began (`Browser.downloadWillBegin`) or went on (`Browser.downloadProgress`).
    pub(super) fn download(&mut self, method: &str, params: &Value) {
        let id = params["guid"].as_str().unwrap_or_default();
        let Some(folder) = self.downloads.folder.clone() else {
            return;
        };
        if method == "Browser.downloadWillBegin" {
            let going = self
                .downloads
                .list
                .iter()
                .filter(|d| d.state == State::Going);
            let taken: Vec<&Path> = going.map(|d| d.path.as_path()).collect();
            let name = params["suggestedFilename"].as_str().unwrap_or_default();
            let path = free(&folder, name, &taken);
            // A download from the page's own frame is the page's: an agent acting there is told.
            let page = params["frameId"].as_str().unwrap_or_default().to_string();
            self.agents.downloading(&page, id, &path);
            let at = crate::ids::utc(crate::ids::now_us());
            let download = Download {
                id: id.to_string(),
                page,
                path,
                at,
                state: State::Going,
            };
            let list = &mut self.downloads.list;
            list.insert(0, download);
            // The oldest that has ended goes: one under way still needs its name.
            if list.len() > MOST
                && let Some(at) = list.iter().rposition(|d| d.state != State::Going)
            {
                list.remove(at);
            }
            return self.publish();
        }
        let list = &mut self.downloads.list;
        let Some(download) = list
            .iter_mut()
            .find(|d| d.id == id && d.state == State::Going)
        else {
            return;
        };
        match params["state"].as_str() {
            Some("completed") => {
                let saved = params["filePath"]
                    .as_str()
                    .map_or_else(|| folder.join(id), PathBuf::from);
                // Another file took the name meanwhile: the next free one.
                if download.path.exists() {
                    let name = download.path.file_name().unwrap_or_default();
                    download.path = free(&folder, &name.to_string_lossy(), &[]);
                }
                download.state = match std::fs::rename(&saved, &download.path) {
                    Ok(()) => State::Done,
                    Err(_) => State::Failed,
                };
                let (page, path) = (download.page.clone(), download.path.clone());
                if download.state == State::Done {
                    self.agents.downloaded(&page, id, &path);
                }
            }
            Some("canceled") => download.state = State::Failed,
            _ => return,
        }
        self.publish();
    }
}

/// `name` in `folder`, or with ` (1)`, ` (2)` … before its extension, as Edge names a download, the first that
/// is neither a file there nor `taken` by a download under way.
fn free(folder: &Path, name: &str, taken: &[&Path]) -> PathBuf {
    let name = Path::new(name).file_name().unwrap_or("download".as_ref());
    let file = Path::new(name);
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let extension = file
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut path = folder.join(name);
    let mut n = 0;
    while path.exists() || taken.contains(&path.as_path()) {
        n += 1;
        path = folder.join(format!("{stem} ({n}){extension}"));
    }
    path
}
