use super::{Def, Spec, children_of_kind, def, each, field, fields, named, text};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "Go",
    || tree_sitter_go::LANGUAGE.into(),
    (&["comment"], &[]),
    classify,
    USES,
);

/// `Timer` from a receiver `(t *Timer)` or `(t Timer[T])`.
fn receiver_type(n: Node, src: &[u8]) -> Option<String> {
    let p = field(n, "receiver")?.named_child(0)?;
    let mut t = field(p, "type")?;
    loop {
        match t.kind() {
            "pointer_type" => t = t.named_child(0)?,
            "generic_type" => t = field(t, "type")?,
            _ => return Some(text(t, src).to_string()),
        }
    }
}

fn spec_def<'t>(s: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    let Some(name) = field(s, "name") else {
        return Vec::new();
    };
    let ty = field(s, "type");
    let (kind, container) = match ty.map(|t| t.kind()) {
        Some("struct_type") => ("struct", true),
        Some("interface_type") => ("interface", true),
        _ => ("type", false),
    };
    // The signature stops at the field list, so it reads `type Timer struct`.
    let list =
        |t: Node<'t>| super::first_child_of_kind(t, &["field_declaration_list"]).unwrap_or(t);
    let body = ty.filter(|_| container).map(list);
    vec![def(kind, name, src, body, container)]
}

/// A declaration with one spec is that spec's symbol, so `type`/`const` and the doc comment are in
/// its range; a grouped one `type ( A ...; B ... )` is walked for its specs.
fn single<'t>(n: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut c = n.walk();
    let specs: Vec<Node> = n
        .named_children(&mut c)
        .filter(|x| kinds.contains(&x.kind()))
        .collect();
    if specs.len() == 1 {
        Some(specs[0])
    } else {
        None
    }
}

/// `const a, b = 1, 2`: a symbol for each name.
fn values<'t>(s: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    let names = fields(s, "name");
    each(
        names
            .into_iter()
            .map(|n| (def("constant", n, src, None, false), n))
            .collect(),
    )
}

fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        "function_declaration" => named(n, src, "function", false),
        "method_declaration" => {
            let mut defs = named(n, src, "method", false);
            let owner = receiver_type(n, src);
            defs.iter_mut()
                .for_each(|d| d.qualifier = owner.clone().into_iter().collect());
            defs
        }
        "type_declaration" => single(n, &["type_spec", "type_alias"])
            .map(|s| spec_def(s, src))
            .unwrap_or_default(),
        "type_spec" | "type_alias" => spec_def(n, src),
        "const_declaration" | "var_declaration" => {
            let s = single(n, &["const_spec", "var_spec"]);
            // `var ( ... )` holds its specs in a `var_spec_list`.
            s.map(|s| values(s, src)).unwrap_or_default()
        }
        "const_spec" | "var_spec" if top_group(n) => values(n, src),
        "field_declaration" => {
            let names = children_of_kind(n, "field_identifier");
            each(
                names
                    .into_iter()
                    .map(|f| (def("field", f, src, None, false), f))
                    .collect(),
            )
        }
        "method_elem" => named(n, src, "method", false),
        _ => Vec::new(),
    }
}

/// A spec in a grouped `const ( ... )` or `var ( ... )` at the top of a file.
fn top_group(n: Node) -> bool {
    let mut p = n.parent();
    if p.is_some_and(|x| x.kind() == "var_spec_list") {
        p = p.and_then(|x| x.parent());
    }
    p.and_then(|x| x.parent())
        .is_some_and(|g| g.kind() == "source_file")
}

const USES: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (selector_expression field: (field_identifier) @name))
(selector_expression field: (field_identifier) @name)
(type_identifier) @name
"#;
