use crate::model::{normalize_res_path, unquote, ProjectConfig};
use tree_sitter::Parser;

/// Parse `project.godot` using `tree-sitter-godot-resource` to detect syntax errors,
/// plus extract `[autoload]` entries and global `res://` references.
pub fn parse_project_godot(source: &str) -> ProjectConfig {
    let mut cfg = ProjectConfig::default();

    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_godot_resource::LANGUAGE.into())
        .is_ok()
    {
        if let Some(tree) = parser.parse(source, None) {
            cfg.has_parse_error = tree.root_node().has_error();
        } else {
            cfg.has_parse_error = true;
        }
    }

    let mut section = String::new();
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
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
        // Track any quoted res:// paths in project.godot as global resources.
        for path in extract_res_literals(line) {
            cfg.global_resources.insert(normalize_res_path(&path));
        }
    }

    cfg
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
