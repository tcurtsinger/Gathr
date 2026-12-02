use super::{Def, Spec, def, each, field, first_child_of_kind, member, named, split};
use tree_sitter::Node;

pub static SPEC: Spec = Spec::new(
    "C#",
    || tree_sitter_c_sharp::LANGUAGE.into(),
    (&["comment"], &[]),
    classify,
    USES,
)
.scoped(&["file_scoped_namespace_declaration"]);

fn classify<'t>(n: Node<'t>, src: &[u8]) -> Vec<Def<'t>> {
    match n.kind() {
        // `namespace A.B` is `A/B`. `namespace X;` has no body: what follows it in the file is
        // its content (`scoping`), so it is a symbol of one line.
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            let container = n.kind() == "namespace_declaration";
            let defs = named(n, src, "namespace", container);
            defs.into_iter().map(|d| split(d, ".")).collect()
        }
        "class_declaration" | "record_declaration" => named(n, src, "class", true),
        "struct_declaration" => named(n, src, "struct", true),
        "interface_declaration" => named(n, src, "interface", true),
        "enum_declaration" => named(n, src, "enum", true),
        "enum_member_declaration" => member(n, src),
        "delegate_declaration" => named(n, src, "type", false),
        "method_declaration" | "constructor_declaration" | "destructor_declaration" => {
            let mut defs = named(n, src, "method", false);
            let arrow = first_child_of_kind(n, &["arrow_expression_clause"]);
            defs.iter_mut()
                .for_each(|d| d.body = field(n, "body").or(arrow));
            defs
        }
        "property_declaration" => {
            let mut defs = named(n, src, "field", false);
            let arrow = first_child_of_kind(n, &["arrow_expression_clause"]);
            defs.iter_mut()
                .for_each(|d| d.body = field(n, "accessors").or(arrow));
            defs
        }
        "field_declaration" | "event_field_declaration" => {
            let Some(v) = first_child_of_kind(n, &["variable_declaration"]) else {
                return Vec::new();
            };
            let mut c = v.walk();
            let declarators = v
                .named_children(&mut c)
                .filter(|d| d.kind() == "variable_declarator");
            let defs = declarators.filter_map(|d| {
                let name = field(d, "name").or_else(|| first_child_of_kind(d, &["identifier"]))?;
                Some((def("field", name, src, None, false), d))
            });
            each(defs.collect())
        }
        _ => Vec::new(),
    }
}

const USES: &str = r#"
(invocation_expression function: (identifier) @name)
(invocation_expression function: (member_access_expression name: (identifier) @name))
(invocation_expression function: (generic_name (identifier) @name))
(member_access_expression name: (identifier) @name)
(object_creation_expression type: (identifier) @name)
(base_list (identifier) @name)
(generic_name (identifier) @name)
(attribute name: (identifier) @name)
(parameter type: (identifier) @name)
(variable_declaration type: (identifier) @name)
(method_declaration returns: (identifier) @name)
(property_declaration type: (identifier) @name)
(type_argument_list (identifier) @name)
(type_parameter_constraints_clause (identifier) @name)
"#;
