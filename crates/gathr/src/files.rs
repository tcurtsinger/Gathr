//! The person's files in a chat's messages, and the tree, words and pictures the window shows from
//! a chat's folders.
//! A file is saved in `<Project>/Shared/files/<chat part>`, the one folder every agent of the chat
//! reads on both engines, and named in the message by one line with its path: each engine opens it
//! from there. The folder goes with the chat, as its agents' folders do.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::folders::{self, Made};
use crate::platform::env::Vars;

/// What starts the line naming a file in a message's words: `Attached: <full path>`.
pub const ATTACHED: &str = "Attached: ";
/// The largest file the person may add to a message.
pub const MOST: usize = 10 * 1024 * 1024;

/// Where the person's files of `chat` go, recorded first so that deleting the chat removes it.
pub fn folder(conn: &Connection, data: &Path, chat: &str) -> Result<PathBuf, Error> {
    let dir = folders::shared_of(conn, data, chat)?
        .join("files")
        .join(folders::chat_part(chat));
    let made = Made {
        path: &dir,
        kind: "folder",
        chat,
        agent: None,
        project: None,
    };
    folders::made(conn, &made)?;
    Ok(dir)
}

/// Saves `bytes` in `dir` as the person's file `name`, made safe and unique there: its saved name.
pub fn save(dir: &Path, name: &str, bytes: &[u8]) -> Result<String, Error> {
    std::fs::create_dir_all(dir)?;
    // The extension is kept whole: a long name is cut in its stem.
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 8 => (stem, ext),
        _ => (name, ""),
    };
    let ext = match folders::safe_name(ext, "") {
        ext if ext.is_empty() => ext,
        ext => format!(".{ext}"),
    };
    let stem = folders::safe_name(stem, "file");
    for n in 1.. {
        let saved = match n {
            1 => format!("{stem}{ext}"),
            n => format!("{stem} {n}{ext}"),
        };
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(&saved));
        match file {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, bytes)?;
                return Ok(saved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!("a number is free")
}

/// The lines naming `names`, files saved in the chat's folder `dir`; refused when one isn't there.
pub fn lines(dir: &Path, names: &[String]) -> Result<String, Error> {
    let mut lines = Vec::new();
    for name in names {
        let one = Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name);
        let plain = one && !name.contains([':', '\\', '/']);
        let file = dir.join(name);
        if !plain || !file.is_file() {
            return Err(Error::Refused(format!("{name} isn't a file of this chat")));
        }
        lines.push(format!("{ATTACHED}{}", file.display()));
    }
    Ok(lines.join("\n"))
}

/// The lines naming `paths`, full paths of files in `roots` (a chat's tree); refused when one isn't.
/// Blocks on the disk.
pub fn attached(roots: &[PathBuf], paths: &[String]) -> Result<String, Error> {
    let mut lines = Vec::new();
    for path in paths {
        let Some(found) = inside(roots, path).filter(|f| f.is_file()) else {
            let why = format!("{path} isn't a file in this chat's folders");
            return Err(Error::Refused(why));
        };
        lines.push(format!("{ATTACHED}{}", found.display()));
    }
    Ok(lines.join("\n"))
}

/// `words` with the lines naming the files after them.
pub fn with_lines(words: &str, lines: &str) -> String {
    match (words.trim().is_empty(), lines.is_empty()) {
        (_, true) => words.to_string(),
        (true, false) => lines.to_string(),
        (false, false) => format!("{}\n\n{lines}", words.trim_end()),
    }
}

/// The folders a picture of `chat` may be shown from, anywhere in its project: the project's folder
/// in the agent folder, which holds Shared and every agent's folders, its part of Designs, and the
/// project's own folder.
pub fn roots(conn: &Connection, data: &Path, chat: &str) -> Result<Vec<PathBuf>, Error> {
    let shared = folders::shared_of(conn, data, chat)?;
    let mut roots = vec![
        shared.parent().unwrap_or(&shared).to_path_buf(),
        folders::designs_of(conn, data, chat)?,
    ];
    let own: Option<String> = conn
        .query_row(
            "SELECT p.folder FROM chats c JOIN projects p ON p.id = c.project_id WHERE c.id = ?1",
            [chat],
            |r| r.get(0),
        )
        .optional()?;
    roots.extend(own.map(PathBuf::from));
    Ok(roots.iter().map(|r| folders::real(r)).collect())
}

/// The folders a file of `chat` is shown from by its full path: its tree, and anywhere in its
/// project's folders (`roots`). So a file an agent links from its own folder, outside its folder for
/// this chat, opens. Blocks on the disk.
pub fn shown_from(conn: &Connection, data: &Path, chat: &str) -> Result<Vec<PathBuf>, Error> {
    let mut all = tree(conn, data, chat)?.roots();
    all.extend(roots(conn, data, chat)?);
    Ok(all)
}

/// Where the copies of the pictures `chat`'s messages showed are kept (`keep`): in Gathr's data
/// folder, which no agent tidies and the Files tab doesn't list, removed when the chat is deleted.
pub fn kept_dir(data: &Path, chat: &str) -> PathBuf {
    data.join("chats").join(chat).join("pictures")
}

/// The pictures `words` show as the window reads them (`parts` in ui/src/components/files.ts): each
/// `Attached: ` line and each markdown image's path, outside code blocks.
pub fn shown(words: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in words.lines() {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        if let Some(path) = line.strip_prefix(ATTACHED).map(str::trim) {
            found.extend((!path.is_empty()).then(|| path.to_string()));
            continue;
        }
        // `![alt](path)` or `![alt](<path with spaces>)`.
        let mut rest = line;
        while let Some(at) = rest.find("![") {
            rest = &rest[at + 2..];
            let Some((_, after)) = rest.split_once(']') else {
                break;
            };
            let Some(after) = after.strip_prefix('(').map(str::trim_start) else {
                continue;
            };
            let target = match after.strip_prefix('<') {
                Some(inner) => inner
                    .split_once('>')
                    .filter(|(_, more)| more.trim_start().starts_with(')'))
                    .map(|(t, _)| t),
                None => after.split_once(')').map(|(t, _)| t),
            };
            let path = target.map(str::trim).filter(|p| !p.is_empty());
            found.extend(path.map(String::from));
        }
    }
    found
}

/// Keeps in `kept` a copy of each of `paths` that `picture` serves from `roots` now, up to `MOST`
/// bytes, over an earlier copy of the same path: so it still shows once its file is gone. One that
/// can't be copied is skipped. Blocks on the disk.
pub fn keep(roots: &[PathBuf], kept: &Path, paths: &[String]) {
    for path in paths {
        let (Some((found, _)), Some(name)) = (picture(roots, path), kept_name(path)) else {
            continue;
        };
        if std::fs::metadata(&found).is_ok_and(|m| m.len() <= MOST as u64) {
            let _ = std::fs::create_dir_all(kept);
            let _ = std::fs::copy(&found, kept.join(name));
        }
    }
}

/// The copy `keep` kept of the picture at `path`, as `picture` gives it; none when none was kept.
pub fn kept(kept: &Path, path: &str) -> Option<(PathBuf, &'static str)> {
    let copy = kept.join(kept_name(path)?);
    picture(&[folders::real(kept)], &copy.to_string_lossy())
}

/// A copy's name: the hash of the path as the message wrote it, and the path's extension.
fn kept_name(path: &str) -> Option<String> {
    let ext = Path::new(path).extension()?.to_str()?.to_lowercase();
    let plain = ext.chars().all(|c| c.is_ascii_alphanumeric());
    plain.then(|| format!("{}.{ext}", crate::fetch::sha256(path.as_bytes())))
}

/// `path` as the disk names it, when it is inside one of `roots` once links and `..` are followed.
pub(crate) fn inside(roots: &[PathBuf], path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let found = folders::real(&std::fs::canonicalize(path).ok()?);
    roots
        .iter()
        .any(|root| found.starts_with(root))
        .then_some(found)
}

/// The picture at `path` with its media type, when it is a png, jpeg, gif or webp inside one of
/// `roots` once links and `..` are followed. Blocks on the disk.
pub fn picture(roots: &[PathBuf], path: &str) -> Option<(PathBuf, &'static str)> {
    let found = inside(roots, path)?;
    let ext = found.extension()?.to_str()?.to_lowercase();
    let kind = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    found.is_file().then_some((found, kind))
}

/// The largest file the window shows as text.
pub const SHOWN: u64 = 2 * 1024 * 1024;

/// A folder at the top of a chat's tree in the window.
#[derive(Debug, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub path: PathBuf,
    /// The agent whose folder it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// The folders of one chat the window shows: the project's own, Shared, its project's part of
/// Designs, and each of its agents' folder for this chat, those that are on the disk. Never another
/// chat's, nor another project's designs.
#[derive(Debug, Serialize, Deserialize)]
pub struct Tree {
    pub project: Option<Part>,
    pub shared: Option<Part>,
    pub designs: Option<Part>,
    pub agents: Vec<Part>,
}

impl Tree {
    fn parts(&self) -> impl Iterator<Item = &Part> {
        let tops = self.project.iter().chain(&self.shared);
        tops.chain(&self.designs).chain(&self.agents)
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.parts().map(|p| p.path.clone()).collect()
    }
}

/// `chat`'s tree. Blocks on the disk.
pub fn tree(conn: &Connection, data: &Path, chat: &str) -> Result<Tree, Error> {
    let part = |path: PathBuf, name: Option<String>, agent: Option<String>| {
        let path = folders::real(&path);
        let name = name.unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into()
        });
        path.is_dir().then_some(Part { name, path, agent })
    };
    // The project goes by its name, as everywhere else, not its folder's.
    let own: Option<(String, String)> = conn
        .query_row(
            "SELECT p.folder, p.name FROM chats c JOIN projects p ON p.id = c.project_id WHERE c.id = ?1",
            [chat],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let shared = folders::shared_of(conn, data, chat)?;
    let mut agents = Vec::new();
    for m in crate::team::members(conn, chat)? {
        if let Some(path) = folders::workspace(conn, chat, &m.agent)? {
            agents.extend(part(path, Some(m.name), Some(m.agent)));
        }
    }
    Ok(Tree {
        project: own.and_then(|(folder, name)| part(PathBuf::from(folder), Some(name), None)),
        shared: part(shared, Some(folders::SHARED.into()), None),
        designs: part(
            folders::designs_of(conn, data, chat)?,
            Some(folders::DESIGNS.into()),
            None,
        ),
        agents,
    })
}

/// One thing in a folder of the tree.
#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub folder: bool,
    /// When it last changed, in milliseconds since 1970: the Designs tab lists the newest first.
    pub modified: Option<u64>,
}

/// The folder at `path` inside one of `roots`, folders first and then files, each by name, `.git`
/// left out; none when it isn't a folder in them. Blocks on the disk.
pub fn listing(roots: &[PathBuf], path: &str) -> Option<Vec<Entry>> {
    let found = inside(roots, path)?;
    let mut entries: Vec<Entry> = std::fs::read_dir(&found)
        .ok()?
        .flatten()
        .map(|e| {
            let about = std::fs::metadata(e.path()).ok();
            let since = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).ok();
            Entry {
                name: e.file_name().to_string_lossy().into(),
                folder: about.as_ref().is_some_and(std::fs::Metadata::is_dir),
                modified: about
                    .and_then(|m| m.modified().ok())
                    .and_then(since)
                    .map(|d| d.as_millis() as u64),
                path: e.path(),
            }
        })
        .filter(|e| e.name != ".git")
        .collect();
    entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    Some(entries)
}

/// The most files a search answers.
pub const FOUND: usize = 50;

/// A file whose name holds the words searched for: its path, and its place in the tree from the top
/// folder's name down to its own name.
#[derive(Debug, Serialize)]
pub struct Found {
    pub path: PathBuf,
    pub crumbs: Vec<String>,
}

/// The files of `tree` whose name holds `words`, case ignored: a name that starts with them first,
/// then by name, at most `FOUND`. In a git checkout git lists them, so what the project ignores (its
/// builds, its packages) is never read; any other folder is walked. `.git` and links that lead out of
/// the tree are left out. The top folders are read at once.
pub async fn find(tree: &Tree, words: &str) -> Vec<Found> {
    let words = words.trim().to_lowercase();
    if words.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&Part> = tree.parts().collect();
    let mut reads = tokio::task::JoinSet::new();
    for (i, part) in parts.iter().enumerate() {
        let (root, words) = (part.path.clone(), words.clone());
        reads.spawn(async move {
            let listed = match git_files(&root).await {
                Some(listed) => listed,
                None => tokio::task::spawn_blocking(move || walk(&root, |n| n == ".git"))
                    .await
                    .unwrap_or_default(),
            };
            let hit = |rel: String| {
                let name = rel.rsplit('/').next().unwrap_or_default().to_lowercase();
                let at = name.find(&words)?;
                Some((at != 0, name, i, rel))
            };
            listed.into_iter().filter_map(hit).collect::<Vec<_>>()
        });
    }
    let mut hits: Vec<_> = reads.join_all().await.into_iter().flatten().collect();
    hits.sort();
    let roots = tree.roots();
    hits.into_iter()
        .filter_map(|(_, _, i, rel)| {
            let part = parts[i];
            let path = rel.split('/').fold(part.path.clone(), |p, s| p.join(s));
            inside(&roots, &path.to_string_lossy())?.is_file().then(|| {
                let steps = rel.split('/').map(String::from);
                let crumbs = std::iter::once(part.name.clone()).chain(steps).collect();
                Found { path, crumbs }
            })
        })
        .take(FOUND)
        .collect()
}

/// The files git knows in the checkout at `root` (tracked, and new ones it doesn't ignore), each as
/// its path from `root` with `/` between steps; none when `root` isn't a checkout or git fails.
async fn git_files(root: &Path) -> Option<Vec<String>> {
    if !root.join(".git").exists() {
        return None;
    }
    let env = git_env(root, std::env::vars_os().collect()).await.ok()?;
    let args = [
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    let ran = crate::run::run(Path::new("git"), &args, root, &env, GIT_LIMIT).await;
    let ran = ran.ok().filter(|r| r.code == Some(0))?;
    let mut listed: Vec<String> = ran
        .out
        .split('\0')
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    // A file in a merge is listed once per side.
    listed.dedup();
    Some(listed)
}

const GIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The environment `vars` for git that only reads in `dir`: without what would point git at
/// another repository, and with every command the repository's own config names turned off.
/// Agents write these repositories without asking, and git would start their `core.fsmonitor` as
/// it reads the index and their filters as it hashes a changed file: as the person, in no sandbox
/// (audit D1). Config given this way wins over the repository's; the person's own filters, in
/// their global or system config (git-lfs), still run where the repository doesn't redefine them.
pub(crate) async fn git_env(dir: &Path, vars: Vars) -> Result<Vars, String> {
    let mut env: Vars = vars
        .into_iter()
        .filter(|(k, _)| {
            let k = k.to_string_lossy();
            !crate::platform::env::LOCAL_GIT_VARS
                .iter()
                .any(|v| v.eq_ignore_ascii_case(&k))
        })
        .collect();
    // Reading config starts nothing. Exit code 1: no filter is set.
    let read = [
        "config",
        "-z",
        "--show-scope",
        "--name-only",
        "--get-regexp",
        r"^filter\.",
    ];
    let ran = crate::run::run(Path::new("git"), &read, dir, &env, GIT_LIMIT).await?;
    if !matches!(ran.code, Some(0 | 1)) {
        return Err(format!("git config failed: {}", ran.reason()));
    }
    let mut set = vec![("core.fsmonitor".to_string(), "false")];
    let mut words = ran.out.split('\0');
    while let (Some(scope), Some(key)) = (words.next(), words.next()) {
        let name = key.strip_prefix("filter.").and_then(|k| k.rsplit_once('.'));
        let Some((name, _)) = name.filter(|_| !matches!(scope, "global" | "system")) else {
            continue;
        };
        let off = ["clean", "smudge", "process"].map(|k| (format!("filter.{name}.{k}"), ""));
        set.extend(
            off.into_iter()
                .chain([(format!("filter.{name}.required"), "false")]),
        );
    }
    for (i, (key, value)) in set.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{i}").into(), key.into()));
        env.push((format!("GIT_CONFIG_VALUE_{i}").into(), value.into()));
    }
    env.push(("GIT_CONFIG_COUNT".into(), set.len().to_string().into()));
    env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    Ok(env)
}

/// The files under `root`, each as its path from it with `/` between steps, never inside a folder
/// named as `skip` says or through a link.
pub(crate) fn walk(root: &Path, skip: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, at)) = folders.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let (Ok(kind), name) = (entry.file_type(), entry.file_name()) else {
                continue;
            };
            let name = name.to_string_lossy();
            let here = match at.is_empty() {
                true => name.to_string(),
                false => format!("{at}/{name}"),
            };
            if kind.is_dir() && !skip(&name) {
                folders.push((entry.path(), here));
            } else if kind.is_file() {
                files.push(here);
            }
        }
    }
    files
}

/// Why a file isn't shown as text.
#[derive(Debug, PartialEq)]
pub enum Unshown {
    /// Not a file in the roots: moved, deleted, or never one of them.
    Gone,
    /// Over `SHOWN`.
    Large,
    /// Not UTF-8 text, or a PDF or workbook that can't be read (`documents`).
    NotText,
}

/// The words of the file at `path` inside one of `roots`. Blocks on the disk.
pub fn text(roots: &[PathBuf], path: &str) -> Result<String, Unshown> {
    let found = inside(roots, path)
        .filter(|f| f.is_file())
        .ok_or(Unshown::Gone)?;
    let size = std::fs::metadata(&found).map_err(|_| Unshown::Gone)?.len();
    if size > SHOWN {
        return Err(Unshown::Large);
    }
    let bytes = std::fs::read(&found).map_err(|_| Unshown::Gone)?;
    match String::from_utf8(bytes) {
        Ok(words) if !words.contains('\0') => Ok(words),
        _ => Err(Unshown::NotText),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_outside_the_chats_folders_is_refused() {
        let base = std::env::temp_dir().join(format!("gathr-files-{}", crate::ids::span_id()));
        let shared = base.join("Shared");
        let elsewhere = base.join("Elsewhere");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(shared.join("in.png"), b"png").unwrap();
        std::fs::write(elsewhere.join("out.png"), b"png").unwrap();
        let roots = [folders::real(&shared)];
        let shown = |p: PathBuf| picture(&roots, &p.to_string_lossy()).is_some();
        assert!(shown(shared.join("in.png")));
        assert!(
            !shown(shared.join("..").join("Elsewhere").join("out.png")),
            "a '..' path"
        );
        assert!(
            !shown(elsewhere.join("out.png")),
            "an absolute path elsewhere"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_or_file_outside_the_chats_folders_is_refused() {
        let base = std::env::temp_dir().join(format!("gathr-files-{}", crate::ids::span_id()));
        let shared = base.join("Shared");
        let elsewhere = base.join("Elsewhere");
        std::fs::create_dir_all(shared.join("docs")).unwrap();
        std::fs::create_dir_all(elsewhere.join("docs")).unwrap();
        std::fs::write(shared.join("in.md"), "in").unwrap();
        std::fs::write(elsewhere.join("out.md"), "out").unwrap();
        let roots = [folders::real(&shared)];
        let at = |p: PathBuf| p.to_string_lossy().into_owned();
        let listed = listing(&roots, &at(shared.clone())).unwrap();
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["docs", "in.md"], "folders first");
        assert!(
            listing(&roots, &at(shared.join("..").join("Elsewhere"))).is_none(),
            "'..'"
        );
        assert!(
            listing(&roots, &at(elsewhere.clone())).is_none(),
            "a folder elsewhere"
        );
        assert!(listing(&roots, "Elsewhere").is_none(), "a relative path");
        assert_eq!(text(&roots, &at(shared.join("in.md"))), Ok("in".into()));
        let out = shared.join("..").join("Elsewhere").join("out.md");
        assert_eq!(text(&roots, &at(out)), Err(Unshown::Gone), "'..'");
        let out = elsewhere.join("out.md");
        assert_eq!(
            text(&roots, &at(out)),
            Err(Unshown::Gone),
            "a file elsewhere"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_chats_tree_holds_its_own_projects_designs_and_never_anothers() {
        let base = std::env::temp_dir().join(format!("gathr-designs-{}", crate::ids::span_id()));
        let root = base.join("agents");
        let (shop, larder) = (base.join("shop"), base.join("larder"));
        for dir in [&shop, &larder] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let conn = crate::db::open(&base.join("gathr.db")).unwrap();
        let sql = format!(
            "INSERT INTO settings (key, value) VALUES ('{}', '{}');
             INSERT INTO projects (id, name, name_key, folder, created_ts) VALUES
                 ('p1', 'Shop', 'shop', '{}', 0), ('p2', 'Larder', 'larder', '{}', 0);
             INSERT INTO chats (id, title, created_ts, project_id) VALUES ('c1', 'Export', 0, 'p1'),
                 ('c2', 'Stock', 0, 'p2');",
            folders::SETTING,
            root.display(),
            shop.display(),
            larder.display()
        );
        conn.execute_batch(&sql).unwrap();
        let ours = folders::designs_of(&conn, &base, "c1").unwrap();
        let theirs = folders::designs_of(&conn, &base, "c2").unwrap();
        assert_eq!(ours, folders::real(&root).join("Designs").join("Shop"));
        for (dir, page) in [(&ours, "a.html"), (&theirs, "b.html")] {
            std::fs::create_dir_all(dir.join("export")).unwrap();
            std::fs::write(dir.join("export").join(page), "<p>made up</p>").unwrap();
        }
        let tree = tree(&conn, &base, "c1").unwrap();
        let designs = tree.designs.as_ref().unwrap();
        assert_eq!((designs.name.as_str(), &designs.path), ("Designs", &ours));
        let roots = tree.roots();
        let at = |p: PathBuf| p.to_string_lossy().into_owned();
        assert!(inside(&roots, &at(ours.join("export").join("a.html"))).is_some());
        let out = theirs.join("export").join("b.html");
        assert!(inside(&roots, &at(out)).is_none(), "another project's");
        let up = ours.join("..").join("Larder").join("export").join("b.html");
        assert!(inside(&roots, &at(up)).is_none(), "'..'");
        drop(conn);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn a_search_finds_files_by_name_only_in_the_chats_folders() {
        let base = std::env::temp_dir().join(format!("gathr-find-{}", crate::ids::span_id()));
        let (shared, project) = (base.join("Shared"), base.join("shop"));
        let elsewhere = base.join("Elsewhere");
        for dir in [
            shared.join(".git"),
            project.join("src"),
            project.join("build"),
            elsewhere.clone(),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        // Shared isn't a checkout: it is walked, and its `.git` and a link out of it are passed by.
        std::fs::write(shared.join("export-plan.md"), "").unwrap();
        std::fs::write(shared.join(".git").join("export-head"), "").unwrap();
        std::fs::write(elsewhere.join("export-secret.md"), "").unwrap();
        #[cfg(windows)]
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(shared.join("out"))
            .arg(&elsewhere)
            .output()
            .unwrap();
        #[cfg(windows)]
        assert!(made.status.success(), "mklink: {made:?}");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, shared.join("out")).unwrap();
        // The project is: what it ignores isn't listed.
        let git = |args: &[&str]| {
            let ran = std::process::Command::new("git")
                .args(args)
                .current_dir(&project)
                .output()
                .unwrap();
            assert!(ran.status.success(), "git {args:?}: {ran:?}");
        };
        git(&["init", "--quiet"]);
        std::fs::write(project.join(".gitignore"), "build/\n").unwrap();
        std::fs::write(project.join("src").join("ORDER-EXPORT.ts"), "").unwrap();
        std::fs::write(project.join("build").join("export.js"), "").unwrap();
        let part = |path: &Path, name: &str| Part {
            name: name.into(),
            path: folders::real(path),
            agent: None,
        };
        let tree = Tree {
            project: Some(part(&project, "shop")),
            shared: Some(part(&shared, "Shared")),
            designs: None,
            agents: Vec::new(),
        };
        let found = find(&tree, " Export").await;
        let crumbs: Vec<Vec<&str>> = found
            .iter()
            .map(|f| f.crumbs.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(
            crumbs,
            [
                vec!["Shared", "export-plan.md"],
                vec!["shop", "src", "ORDER-EXPORT.ts"]
            ],
            "starts with the words first; never .git, a link out, or what git ignores"
        );
        assert!(found[0].path.is_file());
        assert!(find(&tree, "  ").await.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn gathrs_git_reads_never_run_what_the_repo_names() {
        let base = std::env::temp_dir().join(format!("gathr-reads-{}", crate::ids::span_id()));
        let repo = base.join("Shared");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let mut command = std::process::Command::new("git");
            for var in crate::platform::env::LOCAL_GIT_VARS {
                command.env_remove(var);
            }
            let ran = command
                .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(ran.status.success(), "git {args:?}: {ran:?}");
        };
        git(&["init", "--quiet"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(repo.join("b.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "start"]);
        // What an agent may write: its fsmonitor, filters, and a filter from an included file.
        let marker = base.join("ran.txt");
        let ran = format!(
            "echo ran >> '{}'",
            marker.to_string_lossy().replace('\\', "/")
        );
        git(&["config", "core.fsmonitor", &ran]);
        git(&["config", "filter.x.clean", &ran]);
        git(&["config", "filter.x.process", &ran]);
        std::fs::write(
            base.join("more.cfg"),
            format!("[filter \"y\"]\n\tclean = {ran}\n"),
        )
        .unwrap();
        git(&[
            "config",
            "include.path",
            &base.join("more.cfg").to_string_lossy(),
        ]);
        let attributes = repo.join(".git").join("info").join("attributes");
        std::fs::write(attributes, "a.txt filter=x\nb.txt filter=y\n").unwrap();
        std::fs::write(repo.join("a.txt"), "one\n2\n").unwrap();
        std::fs::write(repo.join("b.txt"), "1\n").unwrap();
        std::fs::write(repo.join("n.txt"), "new\n").unwrap();

        let mut found = git_files(&repo).await.unwrap();
        found.sort();
        assert_eq!(found, ["a.txt", "b.txt", "n.txt"]);
        let change = crate::changes::list(&repo, &repo, 10).await.unwrap();
        let files: Vec<_> = change
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.added, f.removed))
            .collect();
        assert_eq!(files, [("a.txt", 1, 1), ("b.txt", 1, 1), ("n.txt", 1, 0)]);
        let lines = crate::changes::file(&repo, &repo, "a.txt", None)
            .await
            .unwrap();
        assert_eq!(lines.hunks.len(), 1);
        let uncommitted = crate::changes::uncommitted(&repo, &[], 10).await.unwrap();
        assert_eq!(uncommitted.files.len(), 3);
        crate::changes::uncommitted_file(&repo, "b.txt")
            .await
            .unwrap();
        let vars = std::env::vars_os().collect();
        assert!(crate::worktree::changed(&repo, &vars).await.unwrap());
        assert!(!marker.exists(), "git ran what the repo names");
        let _ = std::fs::remove_dir_all(&base);
    }
}
