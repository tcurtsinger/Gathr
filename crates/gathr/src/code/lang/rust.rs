use super::{Def, Spec, def, field, member, named, text};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "Rust",
    || tree_sitter_rust::LANGUAGE.into(),
    (&["line_comment", "block_comment", "attribute_item"], &[]),
    classify,
    USES,
);

fn in_impl_or_trait(n: Node) -> bool {
    let grand = n.parent().and_then(|p| p.parent());
    grand.is_some_and(|g| matches!(g.kind(), "impl_item" | "trait_item"))
}

/// `Timer` from `Timer`, `Timer<T>`, `crate::x::Timer`, `&Timer`.
fn base_type(n: Node) -> Node {
    match n.kind() {
        "generic_type" | "reference_type" | "pointer_type" => field(n, "type").map_or(n, base_type),
        "scoped_type_identifier" => field(n, "name").unwrap_or(n),
        _ => n,
    }
}

fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        "function_item" | "function_signature_item" => {
            let kind = if in_impl_or_trait(n) {
                "method"
            } else {
                "function"
            };
            named(n, src, kind, false)
        }
        "struct_item" | "union_item" => named(n, src, "struct", true),
        "enum_item" => named(n, src, "enum", true),
        "enum_variant" => member(n, src),
        "trait_item" => named(n, src, "trait", true),
        // `mod x;` only says where a module's file is.
        "mod_item" if field(n, "body").is_some() => named(n, src, "module", true),
        "type_item" | "associated_type" => named(n, src, "type", false),
        "const_item" | "static_item" => named(n, src, "constant", false),
        "macro_definition" => named(n, src, "macro", false),
        "field_declaration" => named(n, src, "field", false),
        "impl_item" => {
            let Some(ty) = field(n, "type").map(base_type) else {
                return Vec::new();
            };
            let mut d = def("impl", ty, src, field(n, "body"), true);
            // The type's name in an impl is a use of the type.
            d.name_node = None;
            d.name = text(ty, src).to_string();
            vec![d]
        }
        _ => Vec::new(),
    }
}

const USES: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (field_expression field: (field_identifier) @name))
(call_expression function: (scoped_identifier name: (identifier) @name))
(generic_function function: (identifier) @name)
(generic_function function: (field_expression field: (field_identifier) @name))
(generic_function function: (scoped_identifier name: (identifier) @name))
(macro_invocation macro: (identifier) @name)
(macro_invocation macro: (scoped_identifier name: (identifier) @name))
(scoped_identifier path: (identifier) @name)
(scoped_identifier name: (identifier) @name)
(use_list (identifier) @name)
(field_expression field: (field_identifier) @name)
(type_identifier) @name
; Inside a macro call the arguments are bare tokens: a name followed by `(...)` is taken as a call.
(token_tree (identifier) @name . (token_tree))
"#;
