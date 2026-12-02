use super::c::{declared, top_level, with_body};
use super::{Def, Spec, field, named, split};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "C++",
    || tree_sitter_cpp::LANGUAGE.into(),
    (&["comment"], &["template_declaration"]),
    classify,
    USES,
);

fn in_class(n: Node) -> bool {
    let mut p = n.parent();
    if p.is_some_and(|x| x.kind() == "template_declaration") {
        p = p.and_then(|x| x.parent());
    }
    p.is_some_and(|x| x.kind() == "field_declaration_list")
}

fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        // `namespace a::b` is `a/b`.
        "namespace_definition" => named(n, src, "namespace", true)
            .into_iter()
            .map(|d| split(d, "::"))
            .collect(),
        "class_specifier" | "struct_specifier" | "union_specifier"
            if field(n, "body").is_some() =>
        {
            let kind = if n.kind() == "class_specifier" {
                "class"
            } else {
                "struct"
            };
            let mut defs = named(n, src, kind, true);
            for d in &mut defs {
                let template = d.name_node.filter(|x| x.kind() == "template_type");
                if let Some(name) = template.and_then(|t| field(t, "name")) {
                    d.name = super::text(name, src).to_string();
                }
            }
            defs
        }
        "alias_declaration" => named(n, src, "type", false),
        "function_definition" => {
            let mut defs = super::c::classify(n, src);
            if in_class(n) {
                defs.iter_mut().for_each(|d| d.kind = "method");
            }
            defs
        }
        "declaration" if (in_class(n) || top_level(n)) && !with_body(n) => {
            let class = in_class(n);
            declared(n, src, |d| {
                match (d.is_function, class || !d.qualifier.is_empty()) {
                    (true, true) => "method",
                    (true, false) => "function",
                    _ => "constant",
                }
            })
        }
        _ => super::c::classify(n, src),
    }
}

const USES: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (field_expression field: (field_identifier) @name))
(call_expression function: (qualified_identifier name: (identifier) @name))
(call_expression function: (template_function name: (identifier) @name))
(call_expression function: (qualified_identifier name: (template_function name: (identifier) @name)))
(field_expression field: (field_identifier) @name)
(qualified_identifier scope: (namespace_identifier) @name)
(type_identifier) @name
"#;
