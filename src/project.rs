use crate::model::{normalize_res_path, unquote, ProjectConfig};
use tree_sitter::Parser;

/// Parse `project.godot` using `tree-sitter-godot-resource` to detect syntax errors,
/// plus extract `[autoload]` entries, the main scene, and global `res://`/`uid://` references.
pub fn parse_project_godot(source: &str) -> ProjectConfig {
    let mut cfg = ProjectConfig::default();

    let masked = mask_resource_literals(source);
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_godot_resource::LANGUAGE.into())
        .is_ok()
    {
        if let Some(tree) = parser.parse(&masked, None) {
            cfg.has_parse_error = tree.root_node().has_error();
        } else {
            cfg.has_parse_error = true;
        }
    } else {
        cfg.has_parse_error = true;
    }

    let mut section = String::new();
    for raw_line in source.lines() {
        let stripped = strip_resource_line_comment(raw_line.trim());
        let line = stripped.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = rest.trim().to_string();
            continue;
        }
        if section == "autoload" {
            if let Some((key, val)) = line.split_once('=') {
                let name = key.trim();
                let raw_path = unquote(val.trim());
                let cleaned = raw_path.strip_prefix('*').unwrap_or(raw_path);
                if !name.is_empty() && cleaned.starts_with("res://") {
                    cfg.autoloads
                        .insert(name.to_string(), normalize_res_path(cleaned));
                }
            }
        }
        if section == "application" {
            if let Some((key, val)) = line.split_once('=') {
                if key.trim() == "run/main_scene" {
                    let raw_path = unquote(val.trim());
                    if raw_path.starts_with("res://") {
                        cfg.main_scene = Some(normalize_res_path(raw_path));
                    } else if raw_path.starts_with("uid://") {
                        cfg.main_scene = Some(raw_path.to_string());
                    }
                }
            }
        }
        // Track any quoted res:// paths in project.godot as global resources.
        for path in extract_res_literals(line) {
            cfg.global_resources.insert(normalize_res_path(&path));
        }
        for uid in extract_uid_literals(line) {
            cfg.uid_refs.insert(uid);
        }
    }

    cfg
}

/// Strip a `;` or `#` comment outside quoted strings from a single resource line.
pub fn strip_resource_line_comment(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut triple = false;
    let mut raw = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if triple {
                if i + 2 < bytes.len()
                    && bytes[i] == q
                    && bytes[i + 1] == q
                    && bytes[i + 2] == q
                    && (raw || !is_escaped_byte(bytes, i))
                {
                    quote = None;
                    triple = false;
                    raw = false;
                    i += 3;
                } else {
                    i += 1;
                }
            } else if !raw && escaped {
                escaped = false;
                i += 1;
            } else if !raw && b == b'\\' {
                escaped = true;
                i += 1;
            } else if b == q {
                quote = None;
                raw = false;
                i += 1;
            } else {
                i += 1;
            }
        } else if matches!(b, b'r' | b'R')
            && i + 1 < bytes.len()
            && matches!(bytes[i + 1], b'"' | b'\'')
            && (i == 0 || !is_identifier_byte(bytes[i - 1]))
        {
            let q = bytes[i + 1];
            if i + 3 < bytes.len() && bytes[i + 2] == q && bytes[i + 3] == q {
                quote = Some(q);
                triple = true;
                raw = true;
                i += 4;
            } else {
                quote = Some(q);
                triple = false;
                raw = true;
                i += 2;
            }
        } else if b == b'"' || b == b'\'' {
            if i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b {
                quote = Some(b);
                triple = true;
                raw = false;
                i += 3;
            } else {
                quote = Some(b);
                triple = false;
                raw = false;
                i += 1;
            }
        } else if b == b';' || b == b'#' {
            return line[..i].to_string();
        } else {
            i += 1;
        }
    }
    line.to_string()
}

/// Mask/rewrite Godot resource literals and comments into a tree-sitter-safe buffer.
/// The output has the exact same byte length and newline positions as the input so
/// tree-sitter node byte offsets continue to index the original source.
pub fn mask_resource_literals(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut masked = bytes.to_vec();
    let mut raw_string = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'#' || b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                masked[i] = b' ';
                i += 1;
            }
            continue;
        }
        let prev_is_ident = i > 0 && is_identifier_byte(bytes[i - 1]);
        if !prev_is_ident
            && matches!(b, b'&' | b'^' | b'r' | b'R')
            && i + 1 < bytes.len()
            && (bytes[i + 1] == b'"' || bytes[i + 1] == b'\'')
        {
            masked[i] = b' ';
            raw_string = b == b'r' || b == b'R';
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let is_raw = raw_string;
            raw_string = false;
            if i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b {
                let mut close = None;
                let mut j = i + 3;
                while j + 2 < bytes.len() {
                    if bytes[j] == b
                        && bytes[j + 1] == b
                        && bytes[j + 2] == b
                        && (is_raw || !is_escaped_byte(bytes, j))
                    {
                        close = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(close) = close {
                    masked[i] = b'"';
                    masked[i + 1] = b' ';
                    masked[i + 2] = b' ';
                    for k in (i + 3)..close {
                        if bytes[k] == b'"' || bytes[k] == b'\'' || (is_raw && bytes[k] == b'\\') {
                            masked[k] = b' ';
                        }
                    }
                    masked[close] = b' ';
                    masked[close + 1] = b' ';
                    masked[close + 2] = b'"';
                    i = close + 3;
                    continue;
                }
            }
            let quote = b;
            let mut close = None;
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == quote && (is_raw || !is_escaped_byte(bytes, j)) {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close) = close {
                if quote == b'"' {
                    if is_raw {
                        for k in (i + 1)..close {
                            if bytes[k] == b'\\' {
                                masked[k] = b' ';
                            }
                        }
                    } else {
                        let run = count_preceding_backslashes(bytes, close);
                        if run > 0 && run % 2 == 0 {
                            masked[close - 1] = b' ';
                        }
                    }
                } else {
                    masked[i] = b'"';
                    masked[close] = b'"';
                    for k in (i + 1)..close {
                        if bytes[k] == b'"' || (is_raw && bytes[k] == b'\\') {
                            masked[k] = b' ';
                        }
                    }
                    if !is_raw {
                        let run = count_preceding_backslashes(bytes, close);
                        if run > 0 && run % 2 == 0 {
                            masked[close - 1] = b' ';
                        }
                    }
                }
                i = close + 1;
                continue;
            }
        }
        if b == b',' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j] as char).is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b']' | b'}' | b')') {
                masked[i] = b' ';
                i += 1;
                continue;
            }
        }
        i += 1;
    }
    // Only ASCII bytes were replaced by ASCII bytes/spaces, so UTF-8 validity is preserved.
    String::from_utf8(masked).expect("masking resource literals preserves UTF-8")
}

fn count_preceding_backslashes(bytes: &[u8], idx: usize) -> usize {
    let mut count = 0usize;
    let mut k = idx;
    while k > 0 && bytes[k - 1] == b'\\' {
        count += 1;
        k -= 1;
    }
    count
}

fn is_escaped_byte(bytes: &[u8], idx: usize) -> bool {
    count_preceding_backslashes(bytes, idx) % 2 == 1
}

fn is_identifier_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub fn extract_res_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(idx) = rest.find("res://") {
        let after = &rest[idx..];
        let end = after
            .find(['"', '\'', ')', ' ', '\t', '\r', '\n', ','])
            .unwrap_or(after.len());
        let candidate = &after[..end];
        if candidate.len() > "res://".len() {
            out.push(candidate.to_string());
        }
        rest = &after[end..];
    }
    out
}

pub fn extract_uid_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(idx) = rest.find("uid://") {
        let after = &rest[idx..];
        let end = after
            .find(['"', '\'', ')', ' ', '\t', '\r', '\n', ','])
            .unwrap_or(after.len());
        let candidate = &after[..end];
        if candidate.len() > "uid://".len() {
            out.push(candidate.to_string());
        }
        rest = &after[end..];
    }
    out
}
