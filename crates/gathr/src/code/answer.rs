//! What the three reading tools answer, as plain text, from the store and the caller's checkout (`co`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

/// An answer is cut at about this many characters, with a line saying how much was left out.
pub(super) const MOST: usize = 12_000;

/// Past this many places, `code_uses` gives counts per file.
const PLACES: usize = 60;

/// Bodies come with this many matches or fewer.
const BODIES: usize = 3;

pub enum Ask {
    Outline {
        path: String,
        /// A file's symbols from this line on.
        from: Option<i64>,
    },
    Find {
        name: String,
        kind: Option<String>,
        within: Option<String>,
        body: bool,
    },
    Uses {
        name: String,
        within: Option<String>,
    },
}

pub fn answer(c: &Connection, dir: &Path, ask: &Ask) -> Result<String, String> {
    let lines = match ask {
        Ask::Outline { path, from } => {
            return outline(c, dir, &relative(dir, path)?, *from).map_err(|e| e.to_string());
        }
        Ask::Find {
            name,
            kind,
            within,
            body,
        } => {
            let within = within.as_deref().map(|w| relative(dir, w)).transpose()?;
            find(
                c,
                dir,
                name.trim(),
                kind.as_deref(),
                within.as_deref(),
                *body,
            )
        }
        Ask::Uses { name, within } => {
            let within = within.as_deref().map(|w| relative(dir, w)).transpose()?;
            uses(c, name.trim(), within.as_deref())
        }
    };
    Ok(fit(lines.map_err(|e| e.to_string())?))
}

/// `given`, relative to the checkout or absolute inside it, as a path from the checkout with `/`
/// between steps: empty for the checkout itself.
pub(super) fn relative(dir: &Path, given: &str) -> Result<String, String> {
    let given = given.trim();
    let outside = || format!("{given} is outside your checkout {}.", dir.display());
    let path = Path::new(given);
    let rel = match path.is_absolute() {
        true => inside(dir, path).ok_or_else(outside)?,
        false => path.to_path_buf(),
    };
    let mut parts: Vec<String> = Vec::new();
    for step in rel.components() {
        match step {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir if parts.pop().is_some() => {}
            _ => return Err(outside()),
        }
    }
    Ok(parts.join("/"))
}

/// `path` from `dir`, when it is in it; letter case aside on Windows.
fn inside(dir: &Path, path: &Path) -> Option<PathBuf> {
    let same = |a: Component, b: Component| match cfg!(windows) {
        true => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
        false => a == b,
    };
    let mut steps = path.components();
    for want in dir.components() {
        if !same(want, steps.next()?) {
            return None;
        }
    }
    Some(steps.as_path().to_path_buf())
}

/// Whether `path` is `within` or in it; everything is within the checkout itself.
pub(super) fn under(path: &str, within: Option<&str>) -> bool {
    match within {
        None | Some("") => true,
        Some(w) => path == w || path.strip_prefix(w).is_some_and(|r| r.starts_with('/')),
    }
}

/// `lines` joined, cut at about `MOST` characters with a last line saying what was left out.
pub(super) fn fit(lines: Vec<String>) -> String {
    cut(lines, "narrow the ask")
}

/// `lines` joined, cut at about `MOST` characters with a last line saying what was left out and `how`
/// to see it.
pub(super) fn cut(lines: Vec<String>, how: &str) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if out.len() + line.len() > MOST {
            let left = lines.len() - i;
            out.push_str(&format!("… {left} more lines left out: {how}."));
            return out;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// Why a file in the checkout has no symbols in the store, if it has none for a reason.
fn skipped(status: &str) -> Option<&'static str> {
    match status {
        "large" => Some("is over 4 MB, so it isn't indexed"),
        "minified" => Some("looks minified, so it isn't indexed"),
        "slow" => Some("took over 5 s to parse, so it isn't indexed"),
        _ => None,
    }
}

struct Row {
    id: i64,
    parent: Option<i64>,
    start: i64,
    line: String,
}

fn outline(c: &Connection, dir: &Path, rel: &str, from: Option<i64>) -> rusqlite::Result<String> {
    let file: Option<(i64, String)> = c
        .query_row(
            "SELECT f.fid, f.status FROM co JOIN files f ON f.fid = co.fid WHERE co.path = ?1",
            [rel],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((fid, status)) = file {
        if let Some(why) = skipped(&status) {
            return Ok(format!("{rel} {why}."));
        }
        let from = from.unwrap_or(1);
        let all = nested(symbols(c, fid, false)?);
        let (mut lines, more) = page(all.into_iter().filter(|(s, _)| *s >= from).collect());
        if lines.is_empty() {
            lines.push(match from > 1 {
                true => format!("No symbols in {rel} from line {from} on."),
                false => format!("No symbols in {rel}."),
            });
        }
        if let Some(more) = more {
            lines.push(more);
        } else if status == "errors" {
            lines.push(format!(
                "The parser found errors in {rel}: parts may be missing."
            ));
        }
        return Ok(lines.join("\n"));
    }
    let on_disk = dir.join(rel);
    if from.is_some() && on_disk.is_dir() {
        let rel = if rel.is_empty() { "your checkout" } else { rel };
        return Ok(format!(
            "from goes with a file, and {rel} is a folder: give a file, or leave from out."
        ));
    }
    let mut st = c.prepare(
        "SELECT co.path, f.fid, f.status FROM co JOIN files f ON f.fid = co.fid ORDER BY co.path",
    )?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get(1)?, r.get::<_, String>(2)?))
    })?;
    let mut files = Vec::new();
    for row in rows {
        let (path, fid, status): (String, i64, String) = row?;
        if under(&path, Some(rel)) {
            files.push((path, fid, status));
        }
    }
    let (mut lines, mut size) = (Vec::new(), 0);
    for (path, fid, status) in &files {
        let before = lines.len();
        match skipped(status) {
            Some(why) => lines.push(format!("{path} {why}.")),
            None => {
                lines.push(path.clone());
                lines.extend(
                    symbols(c, *fid, true)?
                        .into_iter()
                        .map(|r| format!("  {}", r.line)),
                );
            }
        }
        // What `cut` would cut: the folder's map instead, without outlining the rest first.
        size += lines[before..].iter().map(|l| l.len() + 1).sum::<usize>();
        if size > MOST + 1 {
            return Ok(cut(
                folder_map(c, rel, &files)?,
                "give a folder inside it or a file",
            ));
        }
    }
    if !lines.is_empty() {
        return Ok(cut(lines, "give a folder inside it or a file"));
    }
    Ok(match (on_disk.is_file(), on_disk.is_dir()) {
        (true, _) if !super::indexed(rel) => {
            format!("{rel} is in a language the index doesn't read, so it has no outline.")
        }
        (true, _) => format!("{rel} isn't indexed: git ignores it, or it was changed just now."),
        (_, true) => format!(
            "No indexed files in {}.",
            if rel.is_empty() { "your checkout" } else { rel }
        ),
        _ => format!("No file or folder {rel} in your checkout."),
    })
}

/// How many of its most used top-level symbols a folder's map gives for each part.
const TOP: usize = 3;

/// A file or folder directly in a folder, in its map.
#[derive(Default)]
struct Part {
    name: String,
    files: i64,
    symbols: i64,
    skipped: Option<&'static str>,
    /// Kind and name of each top-level symbol, one per name.
    top: Vec<(String, String)>,
}

/// The map of the folder `rel` holding `files`, for when listing them is too long: a line per file
/// or folder directly in it, with its counts and its most used top-level symbols.
fn folder_map(
    c: &Connection,
    rel: &str,
    files: &[(String, i64, String)],
) -> rusqlite::Result<Vec<String>> {
    // Uses are by name, so they are counted only for a name defined once in the checkout (a Rust
    // type's impls aside): `get` or `join` would count every call of any of them. One query.
    let used: HashMap<String, i64> = c
        .prepare(
            "SELECT n.name, count(*) FROM uses u JOIN co ON co.fid = u.fid JOIN names n ON n.id = u.name
             WHERE n.name IN (SELECT s.name FROM symbols s JOIN co ON co.fid = s.fid
                              WHERE s.kind <> 'impl' GROUP BY s.name HAVING count(*) = 1)
             GROUP BY u.name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut by_fid: HashMap<i64, (i64, Vec<(String, String)>)> = HashMap::new();
    let mut st = c.prepare(
        "SELECT fid, kind, name, parent IS NULL FROM symbols WHERE fid IN (SELECT fid FROM co) ORDER BY fid, id",
    )?;
    let rows = st.query_map([], |r| {
        let row: (i64, String, String, bool) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
        Ok(row)
    })?;
    for row in rows {
        let (fid, kind, name, top) = row?;
        let file = by_fid.entry(fid).or_default();
        file.0 += 1;
        if top {
            file.1.push((kind, name));
        }
    }
    let mut parts: Vec<Part> = Vec::new();
    for (path, fid, status) in files {
        let inner = path
            .strip_prefix(rel)
            .unwrap_or(path)
            .trim_start_matches('/');
        let name = match inner.split_once('/') {
            Some((folder, _)) => format!("{folder}/"),
            None => inner.to_string(),
        };
        // Paths come in order, so a folder's files come together.
        if parts.last().is_none_or(|p| p.name != name) {
            parts.push(Part {
                name,
                ..Default::default()
            });
        }
        let at = parts.len() - 1;
        let part = &mut parts[at];
        part.files += 1;
        part.skipped = skipped(status);
        let Some((count, top)) = by_fid.get(fid) else {
            continue;
        };
        part.symbols += count;
        for (kind, name) in top {
            match part.top.iter_mut().find(|(_, n)| n == name) {
                // A Rust type's impl gives way to the type.
                Some(had) if had.0 == "impl" => had.0 = kind.clone(),
                Some(_) => {}
                None => part.top.push((kind.clone(), name.clone())),
            }
        }
    }
    let whole = if rel.is_empty() { "Your checkout" } else { rel };
    let symbols = parts.iter().map(|p| p.symbols).sum();
    let mut lines = vec![format!(
        "{whole}: {}, {}. Too many to list, so this is its map:",
        many(files.len() as i64, "file"),
        many(symbols, "symbol")
    )];
    let mut said_uses = false;
    for mut p in parts {
        let folder = p.name.ends_with('/');
        if let (false, Some(why)) = (folder, p.skipped) {
            lines.push(format!("{} {why}.", p.name));
            continue;
        }
        let uses = |name: &str| used.get(name).copied().unwrap_or(0);
        // Counted ones first, types before the rest: a type's name is seldom also a call's.
        let types = ["struct", "enum", "class", "interface", "trait", "type"];
        p.top.sort_by_key(|(kind, name)| {
            let n = uses(name);
            (
                n == 0,
                !types.contains(&kind.as_str()),
                std::cmp::Reverse(n),
            )
        });
        let mut line = match folder {
            true => format!(
                "{} {}, {}",
                p.name,
                many(p.files, "file"),
                many(p.symbols, "symbol")
            ),
            false => format!("{} {}", p.name, many(p.symbols, "symbol")),
        };
        for (i, (kind, name)) in p.top.iter().take(TOP).enumerate() {
            line.push_str(if i == 0 { ": " } else { ", " });
            line.push_str(&match uses(name) {
                0 => format!("{kind} {name}"),
                n if !said_uses => format!("{kind} {name} ({})", many(n, "use")),
                n => format!("{kind} {name} ({n})"),
            });
            said_uses |= uses(name) > 0;
        }
        lines.push(line);
    }
    lines.push("Outline a folder or file from it to go on.".into());
    Ok(lines)
}

/// `n` of `what`, made plural when it isn't one.
fn many(n: i64, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

/// A file's outline lines, each with the line its symbol starts on, as many as fit in about `MOST`
/// characters, and, when some don't, a last line saying how to go on. The cut is at a line of the
/// file: those shown start before it and the rest at or after it, so `from` it gives just the rest,
/// even where the outline's order isn't the file's (a Go method under its type).
fn page(lines: Vec<(i64, String)>) -> (Vec<String>, Option<String>) {
    let mut sizes: Vec<(i64, usize)> = lines.iter().map(|(s, l)| (*s, l.len() + 1)).collect();
    sizes.sort();
    let mut size = 0;
    let mut at = None;
    for (s, len) in &sizes {
        size += len;
        if size > MOST {
            at = Some(*s);
            break;
        }
    }
    // The symbols of the first line always go in, so going on never asks for the same page.
    if at == sizes.first().map(|(s, _)| *s) {
        at = sizes.iter().map(|(s, _)| *s).find(|s| Some(*s) > at);
    }
    let Some(at) = at else {
        return (lines.into_iter().map(|(_, l)| l).collect(), None);
    };
    let left = lines.iter().filter(|(s, _)| *s >= at).count();
    let shown = lines.into_iter().filter(|(s, _)| *s < at).map(|(_, l)| l);
    let more = format!("… {left} more lines left out: ask again with from: {at} to go on.");
    (shown.collect(), Some(more))
}

/// A file's symbols, each `kind name [lines] signature`; only the top level ones with `top`.
fn symbols(c: &Connection, fid: i64, top: bool) -> rusqlite::Result<Vec<Row>> {
    let only = if top { "AND parent IS NULL" } else { "" };
    let sql = format!(
        "SELECT id, parent, kind, name, start_line, end_line, signature FROM symbols \
         WHERE fid = ?1 {only} ORDER BY id"
    );
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map([fid], |r| {
        let (kind, name): (String, String) = (r.get(2)?, r.get(3)?);
        let (a, b): (i64, i64) = (r.get(4)?, r.get(5)?);
        let signature: String = r.get(6)?;
        Ok(Row {
            id: r.get(0)?,
            parent: r.get(1)?,
            start: a,
            line: format!("{kind} {name} [{a}-{b}] {signature}"),
        })
    })?;
    rows.collect()
}

/// Each symbol under its parent, two spaces deeper, with the line it starts on.
fn nested(rows: Vec<Row>) -> Vec<(i64, String)> {
    let mut children: BTreeMap<Option<i64>, Vec<&Row>> = BTreeMap::new();
    for r in &rows {
        children.entry(r.parent).or_default().push(r);
    }
    let mut out = Vec::new();
    let mut stack: Vec<(&Row, usize)> = children
        .get(&None)
        .map(|top| top.iter().rev().map(|r| (*r, 0)).collect())
        .unwrap_or_default();
    while let Some((r, depth)) = stack.pop() {
        out.push((r.start, format!("{}{}", "  ".repeat(depth), r.line)));
        if let Some(under) = children.get(&Some(r.id)) {
            stack.extend(under.iter().rev().map(|c| (*c, depth + 1)));
        }
    }
    out
}

#[derive(Clone)]
pub(super) struct Found {
    pub path: String,
    pub fid: i64,
    parent: Option<i64>,
    kind: String,
    pub name_path: String,
    pub lines: (i64, i64),
    signature: String,
    pub bytes: (usize, usize),
}

fn find(
    c: &Connection,
    dir: &Path,
    name: &str,
    kind: Option<&str>,
    within: Option<&str>,
    body: bool,
) -> rusqlite::Result<Vec<String>> {
    let wanted = name.trim_matches('/');
    let found = matches(c, wanted, kind, within)?;
    if found.is_empty() {
        return Ok(vec![none(wanted, kind, within)]);
    }
    let bodies = body && found.len() <= BODIES;
    let mut lines = Vec::new();
    for (f, line) in found.iter().zip(listed(c, &found)?) {
        lines.push(line);
        if bodies {
            let text = std::fs::read(dir.join(&f.path)).ok();
            let text = text.as_deref().and_then(|t| t.get(f.bytes.0..f.bytes.1));
            if let Some(text) = text {
                // Line by line, so a long body is cut where the answer ends and not left out whole.
                lines.extend(String::from_utf8_lossy(text).lines().map(String::from));
                lines.push(String::new());
            }
        }
    }
    if body && !bodies {
        lines.push(format!(
            "Bodies come with {BODIES} matches or fewer: narrow with kind or in."
        ));
    }
    Ok(lines)
}

/// The symbols of the name or path `wanted` in the checkout, of `kind` and `within` when given.
pub(super) fn matches(
    c: &Connection,
    wanted: &str,
    kind: Option<&str>,
    within: Option<&str>,
) -> rusqlite::Result<Vec<Found>> {
    let last = wanted.rsplit('/').next().unwrap_or(wanted);
    let mut st = c.prepare(
        "SELECT co.path, s.fid, s.parent, s.kind, s.name_path, s.start_line, s.end_line, s.signature,
         s.start_byte, s.end_byte FROM symbols s JOIN co ON co.fid = s.fid WHERE s.name = ?1
         ORDER BY co.path, s.start_line",
    )?;
    let rows = st.query_map([last], |r| {
        Ok(Found {
            path: r.get(0)?,
            fid: r.get(1)?,
            parent: r.get(2)?,
            kind: r.get(3)?,
            name_path: r.get(4)?,
            lines: (r.get(5)?, r.get(6)?),
            signature: r.get(7)?,
            bytes: (r.get::<_, i64>(8)? as usize, r.get::<_, i64>(9)? as usize),
        })
    })?;
    let mut found = Vec::new();
    for f in rows {
        let f = f?;
        let by_path = f.name_path == wanted || f.name_path.ends_with(&format!("/{wanted}"));
        if by_path && kind.is_none_or(|k| f.kind == k) && under(&f.path, within) {
            found.push(f);
        }
    }
    Ok(found)
}

/// What a find says when nothing matches.
pub(super) fn none(wanted: &str, kind: Option<&str>, within: Option<&str>) -> String {
    let kind = kind.map(|k| format!(" of kind {k}")).unwrap_or_default();
    let within = within
        .filter(|w| !w.is_empty())
        .map(|w| format!(" in {w}"))
        .unwrap_or_default();
    format!("No symbol {wanted}{kind}{within} in your checkout.")
}

/// One line per symbol found: file, lines, kind, path and signature, and the container's signature
/// for symbols of one path whose containers differ (a Rust type's own `impl` and a trait's).
pub(super) fn listed(c: &Connection, found: &[Found]) -> rusqlite::Result<Vec<String>> {
    let mut containers: BTreeMap<&str, Vec<Option<String>>> = BTreeMap::new();
    let mut parent_sig = c.prepare("SELECT signature FROM symbols WHERE fid = ?1 AND id = ?2")?;
    let mut sigs = Vec::new();
    for f in found {
        let sig = match f.parent {
            Some(p) => parent_sig
                .query_row(params![f.fid, p], |r| r.get(0))
                .optional()?,
            None => None,
        };
        containers
            .entry(&f.name_path)
            .or_default()
            .push(sig.clone());
        sigs.push(sig);
    }
    let mut lines = Vec::new();
    for (f, sig) in found.iter().zip(sigs) {
        let all = &containers[f.name_path.as_str()];
        let differ = all.iter().any(|s| *s != all[0]);
        let (a, b) = f.lines;
        let mut line = format!(
            "{}:{a}-{b} {} {}: {}",
            f.path, f.kind, f.name_path, f.signature
        );
        if let Some(sig) = sig.filter(|_| differ) {
            line.push_str(&format!(" (in {sig})"));
        }
        lines.push(line);
    }
    Ok(lines)
}

fn uses(c: &Connection, name: &str, within: Option<&str>) -> rusqlite::Result<Vec<String>> {
    let name = name.trim_matches('/').rsplit('/').next().unwrap_or(name);
    let mut st = c.prepare(
        "SELECT co.path, u.line, s.name_path FROM uses u JOIN names n ON n.id = u.name
         JOIN co ON co.fid = u.fid LEFT JOIN symbols s ON s.fid = u.fid AND s.id = u.in_symbol
         WHERE n.name = ?1 ORDER BY co.path, u.line",
    )?;
    let rows = st.query_map([name], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    let mut by_file: BTreeMap<String, Vec<(i64, Option<String>)>> = BTreeMap::new();
    let mut places = 0;
    for row in rows {
        let (path, line, symbol) = row?;
        if under(&path, within) {
            by_file.entry(path).or_default().push((line, symbol));
            places += 1;
        }
    }
    let mut lines = vec![format!(
        "Where code names {name}, by name from the parser: anything else named {name} counts too; \
         comments and strings don't."
    )];
    if places == 0 {
        lines.push("None found.".into());
        return Ok(lines);
    }
    if places > PLACES {
        lines.push(format!(
            "{places} places in {} files: give in, a folder or file, to see each.",
            by_file.len()
        ));
        lines.extend(
            by_file
                .iter()
                .map(|(path, at)| format!("{path}: {}", at.len())),
        );
        return Ok(lines);
    }
    for (path, at) in by_file {
        lines.push(path);
        // Each symbol once, in the order its first use comes, with its lines.
        let mut symbols: Vec<(String, Vec<String>)> = Vec::new();
        for (line, symbol) in at {
            let symbol = symbol.unwrap_or_else(|| "(top level)".into());
            match symbols.iter_mut().find(|(s, _)| *s == symbol) {
                Some((_, lines)) => lines.push(line.to_string()),
                None => symbols.push((symbol, vec![line.to_string()])),
            }
        }
        lines.extend(
            symbols
                .into_iter()
                .map(|(s, at)| format!("  {s}: {}", at.join(", "))),
        );
    }
    Ok(lines)
}
