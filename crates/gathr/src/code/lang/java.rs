use super::{Def, Spec, children_of_kind, def, each, field, member, named};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "Java",
    || tree_sitter_java::LANGUAGE.into(),
    (&["line_comment", "block_comment"], &[]),
    classify,
    USES,
);

fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        "class_declaration" | "record_declaration" => named(n, src, "class", true),
        "interface_declaration" | "annotation_type_declaration" => named(n, src, "interface", true),
        "enum_declaration" => named(n, src, "enum", true),
        "enum_constant" => member(n, src),
        "method_declaration"
        | "constructor_declaration"
        | "compact_constructor_declaration"
        | "annotation_type_element_declaration" => named(n, src, "method", false),
        "field_declaration" | "constant_declaration" => {
            let kind = if n.kind() == "constant_declaration" {
                "constant"
            } else {
                "field"
            };
            let declarators = children_of_kind(n, "variable_declarator");
            let defs = declarators
                .into_iter()
                .filter_map(|d| Some((def(kind, field(d, "name")?, src, None, false), d)));
            each(defs.collect())
        }
        _ => Vec::new(),
    }
}

const USES: &str = r#"
(method_invocation name: (identifier) @name)
(object_creation_expression type: (type_identifier) @name)
(type_identifier) @name
(field_access field: (identifier) @name)
(marker_annotation name: (identifier) @name)
(annotation name: (identifier) @name)
(method_reference (identifier) @name .)
"#;
