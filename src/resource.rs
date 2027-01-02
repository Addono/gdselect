use crate::model::{normalize_res_path, unquote, ParsedResource};
use crate::project::{
    extract_res_literals, extract_uid_literals, mask_resource_literals, strip_resource_line_comment,
};
use tree_sitter::{Node, Parser};

/// Parse a Godot text scene (`.tscn`) or resource (`.tres`) using `tree-sitter-godot-resource`.
pub fn parse_resource(source: &str) -> ParsedResource {
    let mut parsed = ParsedResource::default();

    let masked = mask_resource_literals(source);
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_godot_resource::LANGUAGE.into())
        .is_ok()
    {
        if let Some(tree) = parser.parse(&masked, None) {
            let root = tree.root_node();
            parsed.has_parse_error = root.has_error();
            // Node byte offsets refer to the masked buffer, which has the same byte length
            // and newlines as the original source, so they index the original bytes directly.
            walk_resource(root, source.as_bytes(), &mut parsed);
        } else {
            parsed.has_parse_error = true;
        }
    } else {
        parsed.has_parse_error = true;
    }

    // Supplement with line scan for header self-uid and embedded res:// strings inside properties.
    let mut multiline_string: Option<(u8, bool)> = None;
    for raw_line in source.lines() {
        let starts_inside = multiline_string.is_some();
        let stripped = strip_resource_line_comment(raw_line.trim());
        let line = stripped.trim();
        if !starts_inside {
            if line.starts_with('[') && header_has_single_quoted_value(line) {
                parsed.has_parse_error = true;
            }
            if line.starts_with("[gd_scene") || line.starts_with("[gd_resource") {
                if parsed.self_uid.is_none() {
                    if let Some(uid) = extract_attr_value(line, "uid") {
                        if uid.starts_with("uid://") {
                            parsed.self_uid = Some(uid);
                        }
                    }
                }
            } else if line.starts_with("[ext_resource") {
                if let Some(path) = extract_attr_value(line, "path") {
                    if path.starts_with("res://") {
                        parsed.resource_refs.insert(normalize_res_path(&path));
                    }
                }
                if let Some(uid) = extract_attr_value(line, "uid") {
                    if uid.starts_with("uid://") {
                        parsed.uid_refs.insert(uid.clone());
                        parsed.dependency_uid_refs.insert(uid);
                    }
                }
            } else {
                for path in extract_res_literals(line) {
                    parsed.resource_refs.insert(normalize_res_path(&path));
                }
                for uid in extract_uid_literals(line) {
                    parsed.uid_refs.insert(uid);
                }
            }
        } else {
            for path in extract_res_literals(line) {
                parsed.resource_refs.insert(normalize_res_path(&path));
            }
            for uid in extract_uid_literals(line) {
                parsed.uid_refs.insert(uid);
            }
        }
        scan_resource_triple_state(raw_line, &mut multiline_string);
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

fn resource_byte_escaped(bytes: &[u8], idx: usize) -> bool {
    let mut count = 0usize;
    let mut i = idx;
    while i > 0 && bytes[i - 1] == b'\\' {
        count += 1;
        i -= 1;
    }
    count % 2 == 1
}

fn scan_resource_triple_state(line: &str, state: &mut Option<(u8, bool)>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some((q, raw)) = *state {
            if i + 2 < bytes.len()
                && bytes[i] == q
                && bytes[i + 1] == q
                && bytes[i + 2] == q
                && (raw || !resource_byte_escaped(bytes, i))
            {
                *state = None;
                i += 3;
            } else {
                i += 1;
            }
            continue;
        }
        let b = bytes[i];
        if b == b'#' || b == b';' {
            break;
        }
        if matches!(b, b'"' | b'\'') {
            if i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b {
                *state = Some((b, false));
                i += 3;
                continue;
            }
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == q && !resource_byte_escaped(bytes, i) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if matches!(b, b'r' | b'R') && i + 1 < bytes.len() && matches!(bytes[i + 1], b'"' | b'\'') {
            let q = bytes[i + 1];
            if i + 3 < bytes.len() && bytes[i + 2] == q && bytes[i + 3] == q {
                *state = Some((q, true));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
}

fn header_has_single_quoted_value(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'"' && !resource_byte_escaped(bytes, i) {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_double = true;
            i += 1;
            continue;
        }
        if b == b'=' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j] as char).is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\'' {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn extract_attr_value(header_line: &str, attr: &str) -> Option<String> {
    let bytes = header_line.as_bytes();
    let attr_bytes = attr.as_bytes();
    let mut search = 0usize;
    while let Some(rel) = header_line[search..].find(attr) {
        let idx = search + rel;
        let before_ok =
            idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
        let after_key = idx + attr_bytes.len();
        let after_ok = after_key >= bytes.len()
            || !(bytes[after_key].is_ascii_alphanumeric() || bytes[after_key] == b'_');
        if before_ok && after_ok {
            let mut j = after_key;
            while j < bytes.len() && (bytes[j] as char).is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && (bytes[j] as char).is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let start = j + 1;
                    let rest = &header_line[start..];
                    let end = rest.find('"')?;
                    return Some(rest[..end].to_string());
                }
            }
        }
        search = after_key;
    }
    None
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
