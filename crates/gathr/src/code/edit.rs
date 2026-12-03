//! `code_edit`: one symbol of the caller's checkout replaced, or text added before or after it, or
//! the symbol deleted, by its whole range in the store, without the agent reading the file.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{answer, extract, lang};
use crate::steps::Changed;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Replace,
    Before,
    After,
    Delete,
}

#[derive(Clone)]
pub struct Edit {
    /// A name or path, matched as `code_find` matches it.
    pub symbol: String,
    pub how: How,
    pub text: String,
    /// A file or folder, and a line inside the one meant: to pick one of several.
    pub within: Option<String>,
    pub line: Option<i64>,
    /// The answer names the file by its full path: one outside the agent's Gathr worktree.
    pub whole: bool,
}

/// What an edit answers, and the file it changed, if it wrote one; or the file it would write,
/// written only once the person allows it (`asks`).
#[derive(Debug)]
pub struct Edited {
    pub said: String,
    pub changed: Option<Changed>,
    pub asks: Option<PathBuf>,
}

fn said(said: String) -> Edited {
    Edited {
        said,
        changed: None,
        asks: None,
    }
}

/// Lines of context around a change in its diff, as `git diff` gives.
const CONTEXT: usize = 3;

/// The edit `e` in the checkout at `dir`, never in `data`; not written when `asks` says the
/// person is asked first about writing the file.
pub fn edit(
    c: &Connection,
    dir: &Path,
    data: &Path,
    e: &Edit,
    asks: impl Fn(&Path) -> bool,
) -> Result<Edited, String> {
    let within = (e.within.as_deref())
        .map(|w| answer::relative(dir, w))
        .transpose()?;
    let wanted = e.symbol.trim().trim_matches('/');
    let db = |e: rusqlite::Error| e.to_string();
    let mut found = answer::matches(c, wanted, None, within.as_deref()).map_err(db)?;
    if found.is_empty() {
        return Ok(said(answer::none(wanted, None, within.as_deref())));
    }
    if let Some(line) = e.line {
        let all = found.clone();
        found.retain(|f| f.lines.0 <= line && line <= f.lines.1);
        if found.is_empty() {
            let mut lines = vec![format!(
                "No symbol {wanted} covers line {line}, so nothing was written. Those named {wanted}:"
            )];
            lines.extend(answer::listed(c, &all).map_err(db)?);
            return Ok(said(answer::fit(lines)));
        }
    }
    if found.len() > 1 {
        let mut lines = vec![format!(
            "{} symbols match {wanted}, so nothing was written: give in (a file) or line (any line inside \
             the one you mean).",
            found.len()
        )];
        lines.extend(answer::listed(c, &found).map_err(db)?);
        return Ok(said(answer::fit(lines)));
    }
    let f = &found[0];
    if e.how != How::Delete && e.text.trim().is_empty() {
        return Err("give text, or use delete.".into());
    }
    let path = f.path.split('/').fold(dir.to_path_buf(), |p, s| p.join(s));
    let checkout = crate::approvals::Cover::Checkout(dir.to_path_buf());
    if !checkout.covers(&path, data) {
        return Err(format!(
            "{} isn't in your checkout as the disk has it.",
            f.path
        ));
    }
    if asks(&path) {
        return Ok(Edited {
            asks: Some(path),
            ..said(String::new())
        });
    }
    let spec = lang::for_path(&f.path).ok_or("its language isn't read")?;
    let again = || format!("{} changed just now, try again.", f.path);
    let old = std::fs::read(&path).map_err(|e| format!("{} wasn't read: {e}", f.path))?;
    let size: i64 = c
        .query_row("SELECT size FROM files WHERE fid = ?1", [f.fid], |r| {
            r.get(0)
        })
        .map_err(db)?;
    if old.len() as i64 != size {
        return Err(again());
    }
    let tree = extract::parse(spec, &old).ok_or("it took too long to parse")?;
    let now = extract::extract(spec, &old, &tree);
    let same =
        |s: &extract::Symbol| s.name_path == f.name_path && (s.start_byte, s.end_byte) == f.bytes;
    if !now.symbols.iter().any(same) {
        return Err(again());
    }
    let (mut new, mut lines) = apply(&old, f.bytes, e.how, &e.text, false);
    // Text put before a symbol of several lines gets a blank line after it, unless it became part
    // of the symbol (a comment or an attribute): then the blank line would cut it off.
    if e.how == How::Before && !attached(spec, f, &old, &new, lines.0) {
        (new, lines) = apply(&old, f.bytes, e.how, &e.text, true);
    }
    if !now.has_error {
        let tree = extract::parse(spec, &new).ok_or("the edit took too long to parse")?;
        if let Some(at) = extract::first_error(&tree) {
            return Err(format!(
                "the edit would leave a parse error near line {at} of {}, so nothing was written.",
                f.path
            ));
        }
    }
    if std::fs::read(&path).ok().as_deref() != Some(&old[..]) {
        return Err(again());
    }
    crate::memory::write(&path, &new).map_err(|e| format!("{} wasn't written: {e}", f.path))?;
    let file = match e.whole {
        true => path.display().to_string(),
        false => f.path.clone(),
    };
    let (name, (a, b)) = (&f.name_path, f.lines);
    let said = match e.how {
        How::Replace => format!(
            "Replaced {name} in {file}: lines {a}-{b} are now {a}-{}.",
            lines.1
        ),
        How::Before => format!(
            "Added lines {}-{} before {name} in {file}.",
            lines.0, lines.1
        ),
        How::After => format!(
            "Added lines {}-{} after {name} in {file}.",
            lines.0, lines.1
        ),
        How::Delete => format!("Deleted {name}, lines {a}-{b}, from {file}."),
    };
    Ok(Edited {
        said,
        changed: Some(changed(&path, &old, &new)),
        asks: None,
    })
}

/// Whether the symbol `f` of `old` starts, in `new`, on line `first`: what was put there is its own.
fn attached(spec: &lang::Spec, f: &answer::Found, old: &[u8], new: &[u8], first: i64) -> bool {
    let Some(tree) = extract::parse(spec, new) else {
        return false;
    };
    let end = f.bytes.1 + new.len() - old.len();
    (extract::extract(spec, new, &tree).symbols.iter())
        .any(|s| s.name_path == f.name_path && s.end_byte == end && s.start_line as i64 == first)
}

/// The file with the edit made, and the first and last line of what it put in (of what it took out,
/// for a delete). Text put before a symbol of several lines is followed by a blank line with `gap`.
fn apply(
    old: &[u8],
    (s, e): (usize, usize),
    how: How,
    text: &str,
    gap: bool,
) -> (Vec<u8>, (i64, i64)) {
    let first_nl = old.iter().position(|b| *b == b'\n');
    let eol: &[u8] = match first_nl {
        Some(n) if n > 0 && old[n - 1] == b'\r' => b"\r\n",
        _ => b"\n",
    };
    let start = line_start(old, s);
    let indent: Vec<u8> = old[start..s]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .copied()
        .collect();
    let multi = old[s..e].contains(&b'\n');
    // After the line the symbol ends on: past its newline, or the file's end.
    let next = |at: usize| {
        old[at..]
            .iter()
            .position(|b| *b == b'\n')
            .map(|n| at + n + 1)
    };
    let end = next(e);
    let blank = |a: usize, b: usize| old[a..b].iter().all(u8::is_ascii_whitespace);
    let mut out = Vec::with_capacity(old.len() + text.len());
    let at = match how {
        How::Replace => {
            // Text that brings its own indentation takes the place of the symbol's too.
            let own = trimmed(text).starts_with([' ', '\t']) && blank(start, s);
            out.extend_from_slice(&old[..if own { start } else { s }]);
            let at = out.len();
            out.extend(lines_of(text, &indent, true, eol));
            out.extend_from_slice(&old[e..]);
            at
        }
        How::Before => {
            out.extend_from_slice(&old[..start]);
            let at = out.len();
            out.extend(lines_of(text, &indent, false, eol));
            out.extend_from_slice(eol);
            if multi && gap {
                out.extend_from_slice(eol);
            }
            out.extend_from_slice(&old[start..]);
            at
        }
        How::After => {
            let after = end.unwrap_or(old.len());
            out.extend_from_slice(&old[..after]);
            if end.is_none() {
                out.extend_from_slice(eol);
            }
            if multi {
                out.extend_from_slice(eol);
            }
            let at = out.len();
            out.extend(lines_of(text, &indent, false, eol));
            if end.is_some() {
                out.extend_from_slice(eol);
            }
            out.extend_from_slice(&old[after..]);
            at
        }
        How::Delete => {
            let after = end.unwrap_or(old.len());
            let (mut a, mut b) = (s, e);
            // Whole lines when nothing else is on them, and one blank line of two left.
            if blank(start, s) && blank(e, after) {
                (a, b) = (start, after);
                let blank_before = a > 0 && blank(line_start(old, a - 1), a);
                let below = next(b).unwrap_or(old.len());
                if blank_before && b < old.len() && blank(b, below) {
                    b = below;
                }
            }
            out.extend_from_slice(&old[..a]);
            out.extend_from_slice(&old[b..]);
            let first = line_of(old, s);
            return (out, (first, line_of(old, e.max(s + 1) - 1)));
        }
    };
    let put = text_lines(text);
    let first = line_of(&out, at);
    (out, (first, first + put - 1))
}

/// Where the line holding byte `at` starts.
fn line_start(src: &[u8], at: usize) -> usize {
    src[..at]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |n| n + 1)
}

/// The line, from 1, that byte `at` is on.
fn line_of(src: &[u8], at: usize) -> i64 {
    src[..at].iter().filter(|b| **b == b'\n').count() as i64 + 1
}

/// How many lines `text` puts in.
fn text_lines(text: &str) -> i64 {
    trimmed(text).split('\n').count() as i64
}

/// `text` without the line endings before and after it, with `\n` between lines.
fn trimmed(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    text.trim_matches(['\n', '\r']).to_string()
}

/// `text` as it goes in: with the symbol's `indent` on each line that isn't empty when its first
/// line has none of its own (but on the first with `in_place`, which follows the indent already
/// there), and the file's line ending `eol`.
fn lines_of(text: &str, indent: &[u8], in_place: bool, eol: &[u8]) -> Vec<u8> {
    let text = trimmed(text);
    let indent = match text.starts_with([' ', '\t']) {
        true => &[][..],
        false => indent,
    };
    let mut out = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.extend_from_slice(eol);
        }
        if !(i == 0 && in_place) && !line.trim().is_empty() {
            out.extend_from_slice(indent);
        }
        out.extend_from_slice(line.as_bytes());
    }
    out
}

/// The file's change for its step, as a file tool's is: lines added and removed, and the one hunk
/// the edit makes, with three lines of context on each side.
fn changed(path: &Path, old: &[u8], new: &[u8]) -> Changed {
    let (old, new) = (String::from_utf8_lossy(old), String::from_utf8_lossy(new));
    let split = |s: &str| -> Vec<String> {
        s.lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect()
    };
    let (old, new) = (split(&old), split(&new));
    let same_start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - same_start;
    let same_end = (old.iter().rev().zip(new.iter().rev()))
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    let (removed, added) = (
        &old[same_start..old.len() - same_end],
        &new[same_start..new.len() - same_end],
    );
    let from = same_start.saturating_sub(CONTEXT);
    let tail = same_end.min(CONTEXT);
    let (old_n, new_n) = (
        same_start - from + removed.len() + tail,
        same_start - from + added.len() + tail,
    );
    let mut hunk = format!("@@ -{},{old_n} +{},{new_n} @@\n", from + 1, from + 1);
    let mut put = |mark: char, lines: &[String]| {
        for l in lines {
            hunk.push(mark);
            hunk.push_str(l);
            hunk.push('\n');
        }
    };
    put(' ', &old[from..same_start]);
    put('-', removed);
    put('+', added);
    let after = old.len() - same_end;
    put(' ', &old[after..after + tail]);
    crate::steps::changed(&path.display().to_string(), added.len(), removed.len())
        .with(&hunk, false)
}
