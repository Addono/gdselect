use crate::model::{normalize_res_path, unquote, ParsedResource};
use crate::project::{extract_res_literals, extract_uid_literals};
use tree_sitter::{Node, Parser};

/// Parse a Godot text scene (`.tscn`) or resource (`.tres`) using `tree-sitter-godot-resource`.
pub fn parse_resource(source: &str) -> ParsedResource {
    let mut parsed = ParsedResource::default();

    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_godot_resource::LANGUAGE.into())
        .is_ok()
    {
        if let Some(tree) = parser.parse(source, None) {
            let root = tree.root_node();
            parsed.has_parse_error = root.has_error();
            walk_resource(root, source.as_bytes(), &mut parsed);
        } else {
            parsed.has_parse_error = true;
        }
    } else {
        parsed.has_parse_error = true;
    }

    // Supplement with line scan for header self-uid and embedded res:// strings inside properties.
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.starts_with("[gd_scene") || line.starts_with("[gd_resource") {
            if parsed.self_uid.is_none() {
                if let Some(uid) = extract_attr_value(line, "uid") {
                    if uid.starts_with("uid://") {
                        parsed.self_uid = Some(uid);
                    }
                }
            }
            continue;
        }
        if line.starts_with("[ext_resource") {
            if let Some(path) = extract_attr_value(line, "path") {
                if path.starts_with("res://") {
                    parsed.resource_refs.insert(normalize_res_path(&path));
                }
            }
            if let Some(uid) = extract_attr_value(line, "uid") {
                if uid.starts_with("uid://") {
                    parsed.uid_refs.insert(uid);
                }
            }
            continue;
        }
        for path in extract_res_literals(line) {
            parsed.resource_refs.insert(normalize_res_path(&path));
        }
        for uid in extract_uid_literals(line) {
            parsed.uid_refs.insert(uid);
        }
    }

    parsed
}

fn walk_resource(node: Node<'_>, bytes: &[u8], out: &mut ParsedResource) {
    if node.kind() == "string" {
        let text = node.utf8_text(bytes).unwrap_or("");
        let s = unquote(text);
        if s.starts_with("res://") {
            out.resource_refs.insert(normalize_res_path(s));
        } else if s.starts_with("uid://") {
            out.uid_refs.insert(s.to_string());
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_resource(child, bytes, out);
    }
}

fn extract_attr_value(header_line: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = header_line.find(&needle)? + needle.len();
    let rest = &header_line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// Extract a `uid://...` value from a `.uid` sidecar file.
pub fn parse_uid_sidecar(source: &str) -> Option<String> {
    let trimmed = source.trim();
    if trimmed.starts_with("uid://") {
        Some(
            trimmed
                .split_whitespace()
                .next()
                .unwrap_or(trimmed)
                .to_string(),
        )
    } else {
        extract_uid_literals(trimmed).into_iter().next()
    }
}

/// Extract a `uid://...` value from a `.import` sidecar file's `[remap]` section.
pub fn parse_import_sidecar(source: &str) -> Option<String> {
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if let Some(val) = line.strip_prefix("uid=") {
            let unq = unquote(val);
            if unq.starts_with("uid://") {
                return Some(unq.to_string());
            }
        }
    }
    None
}
