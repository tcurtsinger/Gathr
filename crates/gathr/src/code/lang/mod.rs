//! One file per language. Each gives the grammar, which node kinds sit in front of an item and
//! belong to it (comments, attributes, decorators), which wrap an item (export, a decorated
//! definition, a template), a `classify` function that says which symbols a node is, and a query
//! for uses. The walk that turns these into a nested outline is in `extract.rs`.

use std::sync::OnceLock;

use tree_sitter::{Language, Node, Query};

mod c;
mod cpp;
mod csharp;
mod go;
mod java;
mod javascript;
mod python;
mod rust;
mod typescript;

/// A symbol `classify` found in a node.
pub struct Def<'t> {
    pub kind: &'static str,
    pub name: String,
    /// The node holding the name, so it isn't counted as a use.
    pub name_node: Option<Node<'t>>,
    /// Where the signature stops (the body), if there is one.
    pub body: Option<Node<'t>>,
    /// Walked inside for nested symbols (classes, impls, modules). Functions aren't.
    pub container: bool,
    /// Name path in front of the name: `Foo` for C++ `Foo::bar`, the receiver of a Go method.
    pub qualifier: Vec<String>,
    /// The node the symbol covers when it isn't the whole item: one declarator of several.
    pub range: Option<Node<'t>>,
}

pub struct Spec {
    pub name: &'static str,
    pub language: fn() -> Language,
    pub attached: &'static [&'static str],
    pub wrappers: &'static [&'static str],
    /// Node kinds whose following siblings are inside them (C# `namespace X;`).
    pub scoping: &'static [&'static str],
    pub classify: for<'t> fn(Node<'t>, &[u8]) -> Vec<Def<'t>>,
    /// Our own query for uses: every capture named `@name` is a use.
    pub uses_query: &'static str,
    pub uses: OnceLock<Query>,
}

impl Spec {
    const fn new(
        name: &'static str,
        language: fn() -> Language,
        (attached, wrappers): (&'static [&'static str], &'static [&'static str]),
        classify: for<'t> fn(Node<'t>, &[u8]) -> Vec<Def<'t>>,
        uses_query: &'static str,
    ) -> Spec {
        Spec {
            name,
            language,
            attached,
            wrappers,
            scoping: &[],
            classify,
            uses_query,
            uses: OnceLock::new(),
        }
    }

    const fn scoped(mut self, scoping: &'static [&'static str]) -> Spec {
        self.scoping = scoping;
        self
    }

    /// The uses query, compiled once per run of the service.
    pub fn uses(&self) -> &Query {
        self.uses.get_or_init(|| {
            Query::new(&(self.language)(), self.uses_query)
                .unwrap_or_else(|e| panic!("the {} uses query: {e}", self.name))
        })
    }
}

/// The language of a file by its name, if one is indexed.
pub fn for_path(path: &str) -> Option<&'static Spec> {
    let (_, ext) = path.rsplit('/').next()?.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "rs" => &rust::SPEC,
        "ts" | "mts" | "cts" => &typescript::SPEC_TS,
        "tsx" => &typescript::SPEC_TSX,
        "js" | "mjs" | "cjs" | "jsx" => &javascript::SPEC,
        "py" | "pyi" => &python::SPEC,
        "c" | "h" => &c::SPEC,
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" => &cpp::SPEC,
        "cs" => &csharp::SPEC,
        "go" => &go::SPEC,
        "java" => &java::SPEC,
        _ => return None,
    })
}

// Small helpers the language files share.

pub fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    n.utf8_text(src).unwrap_or("")
}

pub fn field<'t>(n: Node<'t>, f: &str) -> Option<Node<'t>> {
    n.child_by_field_name(f)
}

/// Every child in field `f`: each declarator of `int a, b;`.
pub fn fields<'t>(n: Node<'t>, f: &str) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.children_by_field_name(f, &mut c).collect()
}

pub fn def<'t>(
    kind: &'static str,
    name_node: Node<'t>,
    src: &[u8],
    body: Option<Node<'t>>,
    container: bool,
) -> Def<'t> {
    Def {
        kind,
        name: text(name_node, src).to_string(),
        name_node: Some(name_node),
        body,
        container,
        qualifier: Vec::new(),
        range: None,
    }
}

/// `def` for the common shape: a `name` field and a `body` field.
pub fn named<'t>(n: Node<'t>, src: &[u8], kind: &'static str, container: bool) -> Vec<Def<'t>> {
    let Some(name) = field(n, "name") else {
        return Vec::new();
    };
    vec![def(kind, name, src, field(n, "body"), container)]
}

pub fn first_child_of_kind<'t>(n: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c)
        .find(|ch| kinds.contains(&ch.kind()))
}

pub fn children_of_kind<'t>(n: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c)
        .filter(|ch| ch.kind() == kind)
        .collect()
}

/// One symbol per declarator: the whole item when there is one, else each its own declarator.
pub fn each<'t>(mut defs: Vec<(Def<'t>, Node<'t>)>) -> Vec<Def<'t>> {
    let several = defs.len() > 1;
    defs.iter_mut()
        .for_each(|(d, at)| d.range = several.then_some(*at));
    defs.into_iter().map(|(d, _)| d).collect()
}

/// A name written with `sep` between parts (`a::b`, `A.B`) as a name and the qualifier before it.
pub fn split<'t>(mut d: Def<'t>, sep: &str) -> Def<'t> {
    let mut parts: Vec<String> = d.name.split(sep).map(|p| p.trim().to_string()).collect();
    if parts.len() > 1 {
        d.name = parts.pop().unwrap_or_default();
        d.qualifier.extend(parts);
    }
    d
}

/// An enum's member: `kind` "member", by its `name` field or the node itself.
pub fn member<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    let name = field(n, "name").unwrap_or(n);
    vec![def("member", name, src, field(n, "body"), false)]
}
