use crate::model::{normalize_res_path, unquote, ParsedGdScript};
use tree_sitter::{Node, Parser};

/// Parse a `.gd` file using `tree-sitter-gdscript` and extract declarations,
/// static `res://`/`uid://` references, dynamic `load(expr)` calls, and identifiers.
pub fn parse_gdscript(source: &str) -> ParsedGdScript {
    let mut parsed = ParsedGdScript::default();

    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_gdscript::LANGUAGE.into())
        .is_err()
    {
        parsed.has_parse_error = true;
        return parsed;
    }

    let Some(tree) = parser.parse(source, None) else {
        parsed.has_parse_error = true;
        return parsed;
    };

    let root = tree.root_node();
    parsed.has_parse_error = root.has_error();
    let bytes = source.as_bytes();

    walk_node(root, bytes, &mut parsed);
    parsed
}

fn node_text<'a>(node: Node<'a>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

fn walk_node(node: Node<'_>, bytes: &[u8], out: &mut ParsedGdScript) {
    match node.kind() {
        "class_name_statement" => {
            if let Some(name_node) = node
                .child_by_field_name("name")
                .or_else(|| first_child_of_kind(node, "name"))
                .or_else(|| first_child_of_kind(node, "identifier"))
            {
                let name = node_text(name_node, bytes).trim();
                if !name.is_empty() {
                    out.class_name = Some(name.to_string());
                }
            }
        }
        "extends_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "string" => {
                        let s = unquote(node_text(child, bytes));
                        if s.starts_with("res://") {
                            out.extends_path = Some(normalize_res_path(s));
                            out.resource_refs.insert(normalize_res_path(s));
                        } else if s.starts_with("uid://") {
                            out.uid_refs.insert(s.to_string());
                        }
                    }
                    "type" | "identifier" | "name" => {
                        let sym = node_text(child, bytes).trim();
                        if !sym.is_empty() && out.extends_symbol.is_none() {
                            out.extends_symbol = Some(sym.to_string());
                            out.identifiers.insert(sym.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        "call" => {
            if let Some(func_node) = node
                .child_by_field_name("function")
                .or_else(|| node.child(0))
            {
                let func_name = node_text(func_node, bytes).trim();
                if func_name == "load"
                    || func_name == "preload"
                    || func_name == "ResourceLoader.load"
                {
                    let args_node = node
                        .child_by_field_name("arguments")
                        .or_else(|| first_child_of_kind(node, "arguments"));
                    if let Some(args) = args_node {
                        let first_arg = {
                            let mut cursor = args.walk();
                            let found = args.named_children(&mut cursor).next();
                            found
                        };
                        if let Some(first_arg) = first_arg {
                            if first_arg.kind() == "string" {
                                let s = unquote(node_text(first_arg, bytes));
                                if s.starts_with("res://") {
                                    out.resource_refs.insert(normalize_res_path(s));
                                } else if s.starts_with("uid://") {
                                    out.uid_refs.insert(s.to_string());
                                }
                            } else if func_name == "load" || func_name == "ResourceLoader.load" {
                                out.has_dynamic_load = true;
                            }
                        }
                    }
                }
            }
        }
        "string" => {
            let s = unquote(node_text(node, bytes));
            if s.starts_with("res://") {
                out.resource_refs.insert(normalize_res_path(s));
            } else if s.starts_with("uid://") {
                out.uid_refs.insert(s.to_string());
            }
        }
        "identifier" | "type" => {
            let text = node_text(node, bytes).trim();
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                out.identifiers.insert(text.to_string());
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, bytes, out);
    }
}

fn first_child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}
