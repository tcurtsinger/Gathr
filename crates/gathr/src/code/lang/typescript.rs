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
    USES,
);

const USES: &str = r#"
(identifier) @name
(member_expression property: (property_identifier) @name)
(shorthand_property_identifier) @name
(shorthand_property_identifier_pattern) @name
(type_identifier) @name
"#;
