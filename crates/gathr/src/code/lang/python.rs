use super::{Def, Spec, def, field, named};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "Python",
    || tree_sitter_python::LANGUAGE.into(),
    (&["comment"], &["decorated_definition"]),
    classify,
    USES,
);

/// Whether `n` is directly in a class body.
fn in_class(n: Node) -> bool {
    let mut p = n.parent();
    if p.is_some_and(|x| x.kind() == "decorated_definition") {
        p = p.and_then(|x| x.parent());
    }
    p.is_some_and(|b| {
        b.kind() == "block" && b.parent().is_some_and(|c| c.kind() == "class_definition")
    })
}

fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        "function_definition" => {
            let kind = if in_class(n) { "method" } else { "function" };
            named(n, src, kind, false)
        }
        "class_definition" => named(n, src, "class", true),
        "expression_statement" => {
            let module = n.parent().is_some_and(|p| p.kind() == "module");
            if !module && !in_class(n) {
                return Vec::new();
            }
            let left = n
                .named_child(0)
                .filter(|a| a.kind() == "assignment")
                .and_then(|a| field(a, "left"))
                .filter(|l| l.kind() == "identifier");
            let kind = if module { "constant" } else { "field" };
            left.map(|l| def(kind, l, src, None, false))
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

const USES: &str = r#"
(call function: (identifier) @name)
(call function: (attribute attribute: (identifier) @name))
(attribute attribute: (identifier) @name)
(type (identifier) @name)
(decorator (identifier) @name)
(class_definition superclasses: (argument_list (identifier) @name))
(import_from_statement name: (dotted_name (identifier) @name))
"#;
