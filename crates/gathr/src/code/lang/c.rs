use super::{Def, Spec, def, each, field, fields, member, named};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "C",
    || tree_sitter_c::LANGUAGE.into(),
    (&["comment"], &[]),
    classify,
    USES,
);

pub struct Declarator<'t> {
    pub name: Node<'t>,
    pub qualifier: Vec<String>,
    pub is_function: bool,
}

/// Follows a declarator down to its name: `*foo(int)`, `bar[3]`, `x = 1`, and in C++ `Foo::bar()`.
pub fn declarator<'t>(mut n: Node<'t>, src: &[u8]) -> Option<Declarator<'t>> {
    let mut is_function = false;
    let mut qualifier = vec![];
    loop {
        match n.kind() {
            "function_declarator" => {
                is_function = true;
                n = field(n, "declarator")?;
            }
            "pointer_declarator"
            | "array_declarator"
            | "init_declarator"
            | "attributed_declarator" => n = field(n, "declarator")?,
            "parenthesized_declarator" | "reference_declarator" => n = n.named_child(0)?,
            "qualified_identifier" => {
                if let Some(s) = field(n, "scope") {
                    let s = match s.kind() {
                        "template_type" => field(s, "name").unwrap_or(s),
                        _ => s,
                    };
                    qualifier.push(super::text(s, src).to_string());
                }
                n = field(n, "name")?;
            }
            "template_function" => n = field(n, "name")?,
            "identifier" | "field_identifier" | "type_identifier" | "destructor_name"
            | "operator_name" | "primitive_type" => {
                return Some(Declarator {
                    name: n,
                    qualifier,
                    is_function,
                });
            }
            _ => return None,
        }
    }
}

/// A symbol for each declarator of `n`: `function`, `method` or `constant` by `kind_of`.
pub fn declared<'t>(
    n: Node<'t>,
    src: &[u8],
    kind_of: impl Fn(&Declarator) -> &'static str,
) -> Vec<Def<'t>> {
    let defs = fields(n, "declarator").into_iter().filter_map(|at| {
        let d = declarator(at, src)?;
        let mut out = def(kind_of(&d), d.name, src, None, false);
        out.qualifier = d.qualifier;
        Some((out, at))
    });
    each(defs.collect())
}

pub fn top_level(n: Node) -> bool {
    n.parent().is_some_and(|p| {
        matches!(
            p.kind(),
            "translation_unit"
                | "preproc_ifdef"
                | "preproc_if"
                | "preproc_else"
                | "preproc_elif"
                | "declaration_list"
        )
    })
}

/// `struct Foo {...} foo;`: the declaration is left to the struct.
pub fn with_body(n: Node) -> bool {
    field(n, "type").is_some_and(|t| field(t, "body").is_some())
}

/// The C rules. C++ calls this for what it doesn't handle itself.
pub fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        "function_definition" => {
            let Some(d) = field(n, "declarator").and_then(|d| declarator(d, src)) else {
                return Vec::new();
            };
            let kind = if d.qualifier.is_empty() {
                "function"
            } else {
                "method"
            };
            let mut out = def(kind, d.name, src, field(n, "body"), false);
            out.qualifier = d.qualifier;
            vec![out]
        }
        "declaration" if top_level(n) && !with_body(n) => {
            declared(n, src, |d| match d.is_function {
                true => "function",
                false => "constant",
            })
        }
        "struct_specifier" | "union_specifier" if field(n, "body").is_some() => {
            named(n, src, "struct", true)
        }
        "enum_specifier" if field(n, "body").is_some() => named(n, src, "enum", true),
        "enumerator" => member(n, src),
        "type_definition" => {
            let ty = field(n, "type");
            let Some(d) = field(n, "declarator").and_then(|d| declarator(d, src)) else {
                return Vec::new();
            };
            let body = ty.and_then(|t| field(t, "body"));
            let kind = match ty.map(|t| t.kind()) {
                Some("struct_specifier" | "union_specifier") if body.is_some() => "struct",
                Some("enum_specifier") if body.is_some() => "enum",
                _ => "type",
            };
            // `typedef struct {..} Foo;` walks the struct's fields under `Foo`.
            vec![def(kind, d.name, src, body, kind != "type")]
        }
        "preproc_def" | "preproc_function_def" => named(n, src, "macro", false),
        "field_declaration" => declared(n, src, |d| match d.is_function {
            true => "method",
            false => "field",
        }),
        _ => Vec::new(),
    }
}

const USES: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (field_expression field: (field_identifier) @name))
(field_expression field: (field_identifier) @name)
(type_identifier) @name
"#;
