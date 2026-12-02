use super::{Def, Spec, def, each, field, member, named, text};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "JavaScript",
    || tree_sitter_javascript::LANGUAGE.into(),
    (&["comment", "decorator"], &["export_statement"]),
    classify,
    USES,
);

/// `const x = ...` counts only at the top of a file, under `export`, or in a TS namespace.
fn top_level(n: Node) -> bool {
    let Some(p) = n.parent() else {
        return true;
    };
    match p.kind() {
        "program" | "export_statement" | "ambient_declaration" => true,
        "statement_block" => p
            .parent()
            .is_some_and(|g| matches!(g.kind(), "internal_module" | "module")),
        _ => false,
    }
}

const FUNCTION_VALUES: &[&str] = &[
    "arrow_function",
    "function_expression",
    "function",
    "generator_function",
];

/// The function a value is: itself, or the one a `memo(...)` or `forwardRef(...)` wraps.
fn function_of<'t>(value: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    if FUNCTION_VALUES.contains(&value.kind()) {
        return Some(value);
    }
    let callee = field(value, "function").filter(|_| value.kind() == "call_expression")?;
    let callee = field(callee, "property").unwrap_or(callee);
    if !matches!(text(callee, src), "memo" | "forwardRef") {
        return None;
    }
    let first = field(value, "arguments")?.named_child(0)?;
    function_of(first, src)
}

/// A value's symbol kind and where its signature stops.
fn valued<'t>(value: Option<Node<'t>>, src: &[u8]) -> (&'static str, Option<Node<'t>>) {
    match value.and_then(|v| function_of(v, src)) {
        Some(f) => ("function", field(f, "body")),
        None if value.is_some_and(|v| v.kind() == "class") => ("class", None),
        None => ("constant", None),
    }
}

/// `X.prototype.f = ...`, `exports.f = ...`, `module.exports.f = ...` and `module.exports = ...`.
fn assigned<'t>(n: Node<'t>, src: &[u8]) -> Option<Def<'t>> {
    let a = n
        .named_child(0)
        .filter(|a| a.kind() == "assignment_expression")?;
    let (left, value) = (field(a, "left")?, field(a, "right"));
    let (object, property) = (field(left, "object")?, field(left, "property")?);
    let (kind, body) = valued(value, src);
    let mut d = def(kind, property, src, body, false);
    match (text(object, src), text(property, src)) {
        ("module", "exports") => d.name = "module.exports".into(),
        ("exports" | "module.exports", _) => {}
        (o, _) if o.ends_with(".prototype") => {
            let owner = field(object, "object")?;
            d.qualifier.push(text(owner, src).to_string());
            d.kind = if kind == "function" {
                "method"
            } else {
                "field"
            };
        }
        _ => return None,
    }
    Some(d)
}

/// Shared by JavaScript and TypeScript.
pub fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            named(n, src, "function", false)
        }
        "class_declaration" | "abstract_class_declaration" => named(n, src, "class", true),
        "method_definition" | "method_signature" | "abstract_method_signature" => {
            named(n, src, "method", false)
        }
        "field_definition" => field(n, "property")
            .map(|p| def("field", p, src, None, false))
            .into_iter()
            .collect(),
        "public_field_definition" => {
            let value = field(n, "value").filter(|v| FUNCTION_VALUES.contains(&v.kind()));
            let mut defs = named(
                n,
                src,
                if value.is_some() { "method" } else { "field" },
                false,
            );
            defs.iter_mut()
                .for_each(|d| d.body = value.and_then(|v| field(v, "body")));
            defs
        }
        "property_signature" => named(n, src, "field", false),
        "interface_declaration" => named(n, src, "interface", true),
        "type_alias_declaration" => named(n, src, "type", false),
        "enum_declaration" => named(n, src, "enum", true),
        "property_identifier" | "enum_assignment"
            if n.parent().is_some_and(|p| p.kind() == "enum_body") =>
        {
            member(n, src)
        }
        "internal_module" | "module" => {
            let mut defs = named(n, src, "module", true);
            // `declare module "events"`: the module's name without its quotes.
            for d in &mut defs {
                d.name = d.name.trim_matches(['"', '\'']).to_string();
            }
            defs
        }
        // `export default function () {}` and the like have no name of their own.
        "function_expression" | "function" | "arrow_function" | "generator_function" | "class"
            if n.parent().is_some_and(|p| p.kind() == "export_statement") =>
        {
            let kind = if n.kind() == "class" {
                "class"
            } else {
                "function"
            };
            vec![Def {
                kind,
                name: "default".into(),
                name_node: None,
                body: field(n, "body"),
                container: kind == "class",
                qualifier: Vec::new(),
                range: None,
            }]
        }
        "lexical_declaration" | "variable_declaration" if top_level(n) => {
            let mut c = n.walk();
            let declarators = n
                .named_children(&mut c)
                .filter(|d| d.kind() == "variable_declarator");
            let defs = declarators.filter_map(|d| {
                let name = field(d, "name").filter(|x| x.kind() == "identifier")?;
                let (kind, body) = valued(field(d, "value"), src);
                Some((def(kind, name, src, body, false), d))
            });
            each(defs.collect())
        }
        "expression_statement" if top_level(n) => assigned(n, src).into_iter().collect(),
        _ => Vec::new(),
    }
}

const USES: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (member_expression property: (property_identifier) @name))
(new_expression constructor: (identifier) @name)
(member_expression property: (property_identifier) @name)
(import_specifier name: (identifier) @name)
(jsx_opening_element name: (identifier) @name (#match? @name "^[A-Z]"))
(jsx_self_closing_element name: (identifier) @name (#match? @name "^[A-Z]"))
(class_heritage (identifier) @name)
"#;
