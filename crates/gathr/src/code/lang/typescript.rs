//! TypeScript and TSX take the JavaScript rules: the node kinds the TS grammar adds (interfaces,
//! type aliases, enums, namespaces, signatures) are in the shared `classify`.

use super::Spec;

const ATTACHED: &[&str] = &["comment", "decorator"];
const WRAPPERS: &[&str] = &["export_statement", "ambient_declaration"];

pub static SPEC_TS: Spec = Spec::new(
    "TypeScript",
    || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
    (ATTACHED, WRAPPERS),
    super::javascript::classify,
    USES,
);

pub static SPEC_TSX: Spec = Spec::new(
    "TSX",
    || tree_sitter_typescript::LANGUAGE_TSX.into(),
    (ATTACHED, WRAPPERS),
    super::javascript::classify,
    USES_TSX,
);

const USES: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (member_expression property: (property_identifier) @name))
(new_expression constructor: (identifier) @name)
(member_expression property: (property_identifier) @name)
(import_specifier name: (identifier) @name)
(extends_clause value: (identifier) @name)
(type_identifier) @name
"#;

const USES_TSX: &str = r#"
(call_expression function: (identifier) @name)
(call_expression function: (member_expression property: (property_identifier) @name))
(new_expression constructor: (identifier) @name)
(member_expression property: (property_identifier) @name)
(import_specifier name: (identifier) @name)
(extends_clause value: (identifier) @name)
(type_identifier) @name
(jsx_opening_element name: (identifier) @name (#match? @name "^[A-Z]"))
(jsx_self_closing_element name: (identifier) @name (#match? @name "^[A-Z]"))
"#;
