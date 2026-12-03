//! The newest documents in a team's shared folder, sent before the ask of a new conversation's first
//! turn: agents keep where their work stands there, in checkpoints, plans and status files, and a new
//! chat would otherwise start without knowing they exist.

use std::io::Read;
use std::path::{MAIN_SEPARATOR_STR, Path};
use std::time::{SystemTime, UNIX_EPOCH};

/// The most documents named.
const NEWEST: usize = 12;
/// The most characters of a title.
const TITLE: usize = 80;
/// The bytes of a file read for its title.
const HEAD: u64 = 1_024;

/// The part naming the newest Markdown files under `shared`, newest first, and how many it holds in
/// all; no part with none. Folders of packages, builds and dot folders aren't read. Blocks on the disk.
pub fn newest(shared: &Path) -> (Option<String>, usize) {
    let skip = |name: &str| name.starts_with('.') || name == "node_modules" || name == "target";
    let markdown = |rel: &String| {
        let ext = Path::new(rel).extension();
        ext.is_some_and(|e| e.eq_ignore_ascii_case("md"))
    };
    let mut found: Vec<(SystemTime, String)> = crate::files::walk(shared, skip)
        .into_iter()
        .filter(markdown)
        .filter_map(|rel| {
            let changed = std::fs::metadata(shared.join(&rel)).ok()?.modified().ok()?;
            Some((changed, rel))
        })
        .collect();
    let all = found.len();
    if all == 0 {
        return (None, 0);
    }
    found.sort_by(|a, b| b.cmp(a));
    let count = match all > NEWEST {
        true => format!("{NEWEST} of {all}"),
        false => all.to_string(),
    };
    let mut lines = vec![format!(
        "The newest documents in the team's shared folder \"{}\" ({count}, newest first):",
        shared.display()
    )];
    for (changed, rel) in found.iter().take(NEWEST) {
        let us = changed
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as i64;
        let day = &crate::ids::utc(us)[..10];
        let name = rel.replace('/', MAIN_SEPARATOR_STR);
        lines.push(match title(&shared.join(rel)) {
            Some(title) => format!("- {name}, {day}: {title}"),
            None => format!("- {name}, {day}"),
        });
    }
    lines.push("They hold where earlier work stands: read what bears on yours.".into());
    (Some(lines.join("\n")), all)
}

/// The first line with words at the start of the file, without its heading marks; none when the
/// start isn't text.
fn title(path: &Path) -> Option<String> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut head)
        .ok()?;
    // The read may end inside a character: what comes before it is text.
    let text = match std::str::from_utf8(&head) {
        Ok(text) => text,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    if text.contains('\0') {
        return None;
    }
    // Some editors save a file with a byte order mark before its first heading mark.
    let line = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|l| l.trim_start_matches('#').trim())
        .find(|l| !l.is_empty())?;
    Some(crate::text::cut(line, TITLE, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_newest_markdown_outside_packages_and_dot_folders() {
        let dir = std::env::temp_dir().join(format!("gathr-shared-{}", crate::ids::span_id()));
        let write = |rel: &str, words: &[u8], secs: u64| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, words).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs))
                .unwrap();
        };
        write(
            "plan.MD",
            b"\xef\xbb\xbf## Route (b) plan\nmore",
            1_764_633_600,
        );
        write("notes/a.md", b"\xff\xfe", 1_764_720_000);
        write("node_modules/x/readme.md", b"# no", 1_764_806_400);
        write(".git/notes.md", b"# no", 1_764_806_400);
        write("run.log", b"no", 1_764_806_400);
        let (part, all) = newest(&dir);
        let sep = MAIN_SEPARATOR_STR;
        let want = format!(
            "The newest documents in the team's shared folder \"{}\" (2, newest first):\n\
             - notes{sep}a.md, 2025-12-03\n- plan.MD, 2025-12-02: Route (b) plan\n\
             They hold where earlier work stands: read what bears on yours.",
            dir.display()
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((part.as_deref(), all), (Some(want.as_str()), 2));
    }
}
