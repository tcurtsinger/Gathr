//! The part every language shares: parse, walk the tree with a language's rules into a nested
//! outline, and run its uses query.

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, ParseOptions, Parser, QueryCursor, Tree};

use super::lang::{Def, Spec};

#[derive(Debug, Clone)]
pub struct Symbol {
    pub id: usize,
    pub parent: Option<usize>,
    pub kind: &'static str,
    pub name: String,
    pub name_path: String,
    /// Its whole range, with the comments, attributes and wrappers that belong to it.
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub signature: String,
    /// Its own text's hash (`own`).
    pub own: i64,
}

#[derive(Debug, Clone)]
pub struct Use {
    pub name: String,
    pub line: usize,
    pub in_symbol: Option<usize>,
}

pub struct Extracted {
    pub symbols: Vec<Symbol>,
    pub uses: Vec<Use>,
    pub has_error: bool,
}

/// A parse that takes longer is given up: none of the spike's 1,300 real files came near it.
const PARSE_LIMIT: Duration = Duration::from_secs(5);

/// The file's tree, or none when its parse ran past the limit.
pub fn parse(spec: &Spec, src: &[u8]) -> Option<Tree> {
    let mut p = Parser::new();
    p.set_language(&(spec.language)()).ok()?;
    let start = Instant::now();
    let mut past = |_: &tree_sitter::ParseState| match start.elapsed() > PARSE_LIMIT {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    };
    let len = src.len();
    let options = ParseOptions::new().progress_callback(&mut past);
    let mut read = |i: usize, _| if i < len { &src[i..] } else { &[] as &[u8] };
    p.parse_with_options(&mut read, None, Some(options))
}

/// The line of the tree's first parse error, if it has one.
pub fn first_error(tree: &Tree) -> Option<usize> {
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.is_error() || n.is_missing() {
            return Some(n.start_position().row + 1);
        }
        if n.has_error() {
            let mut cur = n.walk();
            let children: Vec<Node> = n.children(&mut cur).collect();
            stack.extend(children.into_iter().rev());
        }
    }
    None
}

pub fn extract(spec: &Spec, src: &[u8], tree: &Tree) -> Extracted {
    let mut w = Walker {
        spec,
        src,
        symbols: Vec::new(),
        qualified: Vec::new(),
        name_nodes: HashSet::new(),
    };
    w.walk(tree.root_node(), None, "");
    w.nest();
    own(&mut w.symbols, src);
    let uses = uses(spec, src, tree, &w.symbols, &w.name_nodes);
    Extracted {
        symbols: w.symbols,
        uses,
        has_error: tree.root_node().has_error(),
    }
}

/// The last row a node really covers: one that ends at column 0 ends on the row before.
fn end_row(n: Node) -> usize {
    let e = n.end_position();
    match e.column == 0 && e.row > n.start_position().row {
        true => e.row - 1,
        false => e.row,
    }
}

struct Walker<'a> {
    spec: &'a Spec,
    src: &'a [u8],
    symbols: Vec<Symbol>,
    /// The symbols named with a qualifier (`Timer::fire` in C++, a Go method's receiver).
    qualified: Vec<usize>,
    name_nodes: HashSet<usize>,
}

impl Walker<'_> {
    fn walk(&mut self, node: Node, parent: Option<usize>, path: &str) {
        // The first of the comments or attributes just before an item, and the last of them.
        let mut lead: Option<Node> = None;
        let mut last_att: Option<Node> = None;
        let mut prev_end: Option<usize> = None;
        let mut cur = node.walk();
        let children: Vec<Node> = node.named_children(&mut cur).collect();
        let (mut parent, mut path) = (parent, path.to_string());
        for c in children {
            if self.spec.attached.contains(&c.kind()) {
                if prev_end == Some(c.start_position().row) {
                    // A comment on the same line as the code before it belongs to that code.
                    lead = None;
                    last_att = None;
                    continue;
                }
                let joined = last_att.is_some_and(|a| end_row(a) + 1 >= c.start_position().row);
                if !joined {
                    lead = Some(c);
                }
                last_att = Some(c);
                continue;
            }
            let start = match (lead, last_att) {
                (Some(l), Some(a)) if end_row(a) + 1 >= c.start_position().row => Some(l),
                _ => None,
            };
            let before = self.symbols.len();
            self.handle(c, start, None, parent, &path);
            // C# `namespace X;`: what follows in the file is inside it.
            if self.spec.scoping.contains(&c.kind()) && self.symbols.len() > before {
                parent = Some(before);
                path = self.symbols[before].name_path.clone();
            }
            lead = None;
            last_att = None;
            prev_end = Some(end_row(c));
        }
    }

    fn handle<'t>(
        &mut self,
        c: Node<'t>,
        lead: Option<Node<'t>>,
        outer: Option<Node<'t>>,
        parent: Option<usize>,
        path: &str,
    ) {
        if self.spec.wrappers.contains(&c.kind()) {
            let (lead, outer) = (lead.or(Some(c)), outer.or(Some(c)));
            let mut cur = c.walk();
            let inner: Vec<Node> = c.named_children(&mut cur).collect();
            for ch in inner {
                let wraps = self.spec.wrappers.contains(&ch.kind());
                if wraps || !(self.spec.classify)(ch, self.src).is_empty() {
                    return self.handle(ch, lead, outer, parent, path);
                }
            }
            return self.walk(c, parent, path);
        }
        let mut defs = (self.spec.classify)(c, self.src);
        defs.retain(|d| !d.name.is_empty());
        if defs.is_empty() {
            return self.walk(c, parent, path);
        }
        let single = defs.len() == 1;
        for def in defs {
            let (lead, outer) = if single { (lead, outer) } else { (None, None) };
            self.emit(c, def, (lead, outer), parent, path);
        }
    }

    fn emit<'t>(
        &mut self,
        c: Node<'t>,
        def: Def<'t>,
        (lead, outer): (Option<Node<'t>>, Option<Node<'t>>),
        parent: Option<usize>,
        path: &str,
    ) {
        let first = def.range.or(lead).unwrap_or(c);
        let mut last = def.range.or(outer).unwrap_or(c);
        // `class Foo {...};` in C++ and `field: T,` in Rust: the `;` or `,` after it is its own.
        if let Some(n) = last.next_sibling()
            && !n.is_named()
            && (n.kind() == ";" || n.kind() == ",")
        {
            last = n;
        }
        let mut name_path = String::from(path);
        for q in def.qualifier.iter().chain(std::iter::once(&def.name)) {
            if !name_path.is_empty() {
                name_path.push('/');
            }
            name_path.push_str(q);
        }
        // Without a body, the signature is the item's first line.
        let first_line_end = || {
            let s = &self.src[c.start_byte()..c.end_byte()];
            let newline = s.iter().position(|b| *b == b'\n');
            newline.map_or(c.end_byte(), |i| c.start_byte() + i)
        };
        let sig_end = def.body.map_or_else(first_line_end, |b| b.start_byte());
        let signature = self.signature(c, sig_end.max(c.start_byte()));
        if let Some(n) = def.name_node {
            self.name_nodes.insert(n.start_byte());
        }
        let id = self.symbols.len();
        if !def.qualifier.is_empty() {
            self.qualified.push(id);
        }
        self.symbols.push(Symbol {
            id,
            parent,
            kind: def.kind,
            name: def.name,
            name_path: name_path.clone(),
            start_byte: first.start_byte(),
            end_byte: last.end_byte(),
            start_line: first.start_position().row + 1,
            end_line: end_row(last) + 1,
            signature,
            own: 0,
        });
        if def.container {
            self.walk(def.body.unwrap_or(c), Some(id), &name_path);
        }
    }

    /// The text of `c` up to `end`, without the comments in it, its white space collapsed, cut
    /// at 200 characters.
    fn signature(&self, c: Node, end: usize) -> String {
        let mut kept = Vec::new();
        let mut at = c.start_byte();
        let mut stack = vec![c];
        let mut comments = Vec::new();
        while let Some(n) = stack.pop() {
            if n.start_byte() >= end {
                continue;
            }
            if n.kind().contains("comment") {
                comments.push((n.start_byte(), n.end_byte()));
                continue;
            }
            let mut cur = n.walk();
            stack.extend(n.children(&mut cur));
        }
        comments.sort();
        for (a, b) in comments {
            let from = at.min(end);
            kept.extend_from_slice(&self.src[from..a.clamp(from, end)]);
            // `f(/* x */ y)` reads `f(y)`, and `a /* x */ b` reads `a b`.
            at = b.max(at);
            while self.src.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            let opened = kept
                .last()
                .is_some_and(|c| c.is_ascii_whitespace() || b"([{<".contains(c));
            let closes = self.src.get(at).is_some_and(|c| b")]}>,;".contains(c));
            if !opened && !closes {
                kept.push(b' ');
            }
        }
        kept.extend_from_slice(&self.src[at.min(end)..end]);
        cut(&kept)
    }

    /// A symbol named with a qualifier at the top of the file goes under the symbol of that path
    /// in the same file, if there is one: a Go method under its type, a C++ `Timer::fire` under
    /// `Timer`. Its path stays as it is.
    fn nest(&mut self) {
        for &id in &self.qualified {
            let s = &self.symbols[id];
            let Some((owner, _)) = s.name_path.rsplit_once('/') else {
                continue;
            };
            let found = self.symbols.iter().find(|o| {
                o.name_path == owner
                    && o.parent == s.parent
                    && matches!(o.kind, "class" | "struct" | "interface" | "type" | "enum")
            });
            if let Some(found) = found.map(|o| o.id) {
                self.symbols[id].parent = Some(found);
            }
        }
    }
}

/// Sets each symbol's `own`: the first 8 bytes of the SHA-256 of its text with its direct children's
/// cut out, and the white space around each cut, so a child changed, added or removed leaves its
/// parent's hash as it was; and with every `\r` left out, so the CRLF and LF forms of one file hash
/// the same. 8 bytes: only one symbol's versions in two forms of a file are compared, where a chance
/// clash (one in 2^64) doesn't come up.
fn own(symbols: &mut [Symbol], src: &[u8]) {
    let mut children: Vec<Vec<(usize, usize)>> = vec![Vec::new(); symbols.len()];
    for c in symbols.iter() {
        if let Some(p) = c.parent {
            children[p].push((c.start_byte, c.end_byte));
        }
    }
    let blank = |i: usize| src[i].is_ascii_whitespace();
    for (s, mut cuts) in symbols.iter_mut().zip(children) {
        cuts.sort();
        let (mut h, end) = (Sha256::new(), s.end_byte);
        let mut feed = |from: usize, to: usize| {
            for part in src[from..to].split(|b| *b == b'\r') {
                h.update(part);
            }
        };
        let mut at = s.start_byte;
        // A child may lie outside its parent (a Go method under its type): only what overlaps is cut.
        for (a, b) in cuts {
            let mut a = a.clamp(at, end);
            while a > at && blank(a - 1) {
                a -= 1;
            }
            feed(at, a);
            at = at.max(b.min(end));
            while at < end && blank(at) {
                at += 1;
            }
        }
        feed(at, end);
        let digest = h.finalize();
        s.own = i64::from_le_bytes(digest[..8].try_into().expect("a digest of 32 bytes"));
    }
}

/// White space collapsed, cut at 200 characters.
fn cut(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    let mut out = String::new();
    for w in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
        if out.chars().count() > 200 {
            out = out.chars().take(200).collect();
            out.push('…');
            break;
        }
    }
    out
}

fn uses(
    spec: &Spec,
    src: &[u8],
    tree: &Tree,
    symbols: &[Symbol],
    skip: &HashSet<usize>,
) -> Vec<Use> {
    let query = spec.uses();
    let names = query.capture_names();
    // Each symbol by where it starts, to find the innermost one around a use.
    let mut by_start: Vec<&Symbol> = symbols.iter().collect();
    by_start.sort_by_key(|s| (s.start_byte, std::cmp::Reverse(s.end_byte)));
    let mut cur = QueryCursor::new();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut it = cur.captures(query, tree.root_node(), src);
    while let Some((m, i)) = it.next() {
        let cap = m.captures()[*i];
        let b = cap.node.start_byte();
        if names[cap.index as usize] != "name" || skip.contains(&b) {
            continue;
        }
        let name = cap.node.utf8_text(src).unwrap_or("").to_string();
        let line = cap.node.start_position().row + 1;
        if name.is_empty() || !seen.insert((name.clone(), line)) {
            continue;
        }
        let before = by_start.partition_point(|s| s.start_byte <= b);
        let around = by_start[..before].iter().rev().find(|s| b < s.end_byte);
        out.push(Use {
            name,
            line,
            in_symbol: around.map(|s| s.id),
        });
    }
    out
}
