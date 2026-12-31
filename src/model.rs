use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, Serialize)]
pub struct ProjectConfig {
    /// Autoload singleton name -> normalized project-relative path (e.g. "src/autoload/AudioManager.gd").
    pub autoloads: BTreeMap<String, String>,
    /// Global project-wide resource paths referenced in project.godot (main scene, bus layout, theme, hooks, etc.).
    pub global_resources: BTreeSet<String>,
    /// Whether project.godot had syntax/parse errors.
    pub has_parse_error: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ParsedGdScript {
    pub class_name: Option<String>,
    pub extends_path: Option<String>,
    pub extends_symbol: Option<String>,
    pub resource_refs: BTreeSet<String>,
    pub uid_refs: BTreeSet<String>,
    pub identifiers: BTreeSet<String>,
    pub has_dynamic_load: bool,
    pub has_parse_error: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ParsedResource {
    pub self_uid: Option<String>,
    pub resource_refs: BTreeSet<String>,
    pub uid_refs: BTreeSet<String>,
    pub has_parse_error: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectGraph {
    pub config: ProjectConfig,
    /// uid://... -> project-relative path (no "res://").
    pub uid_map: BTreeMap<String, String>,
    /// class_name -> project-relative path.
    pub class_map: BTreeMap<String, String>,
    /// file -> files it directly depends on.
    pub forward_deps: BTreeMap<String, BTreeSet<String>>,
    /// file -> files that directly depend on it.
    pub reverse_deps: BTreeMap<String, BTreeSet<String>>,
    /// All discovered test suite paths (project-relative).
    pub tests: BTreeSet<String>,
    /// Files whose tree-sitter parse contained ERROR/MISSING nodes.
    pub parse_error_files: BTreeSet<String>,
    /// Files containing non-literal load(...) calls.
    pub dynamic_load_files: BTreeSet<String>,
    /// Total number of indexed project files.
    pub indexed_files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphSummary {
    pub indexed_files: usize,
    pub discovered_tests: usize,
    pub uid_entries: usize,
    pub class_names: usize,
    pub autoloads: usize,
    pub dependency_edges: usize,
    pub parse_error_files: usize,
    pub dynamic_load_files: usize,
}

impl ProjectGraph {
    pub fn summary(&self) -> GraphSummary {
        let dependency_edges = self.forward_deps.values().map(BTreeSet::len).sum();
        GraphSummary {
            indexed_files: self.indexed_files,
            discovered_tests: self.tests.len(),
            uid_entries: self.uid_map.len(),
            class_names: self.class_map.len(),
            autoloads: self.config.autoloads.len(),
            dependency_edges,
            parse_error_files: self.parse_error_files.len(),
            dynamic_load_files: self.dynamic_load_files.len(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectionReason {
    /// Shortest discovered chain from a changed file to the selected test.
    pub chain: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectResult {
    pub run_all: bool,
    pub fallback_reasons: Vec<String>,
    pub changed_files: Vec<String>,
    pub selected_tests: Vec<String>,
    pub total_tests: usize,
    pub reasons: BTreeMap<String, SelectionReason>,
}

/// Normalize a Godot `res://` or OS-separated path into a clean project-relative forward-slash path.
pub fn normalize_res_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_scheme = trimmed.strip_prefix("res://").unwrap_or(trimmed);
    let without_leading = without_scheme
        .trim_start_matches("./")
        .trim_start_matches('/');
    let mut parts: Vec<&str> = Vec::new();
    let normalized = without_leading.replace('\\', "/");
    for segment in normalized.split('/') {
        match segment {
            "" | "." => continue,
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Strip matching surrounding quotes (single or double) from a string literal node.
pub fn unquote(raw: &str) -> &str {
    let s = raw.trim();
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return &s[1..s.len() - 1];
        }
    }
    s
}

/// Convert a simple glob pattern supporting `*` and `?` against a filename.
pub fn matches_glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}
