use crate::gdscript::parse_gdscript;
use crate::model::{
    matches_glob, normalize_res_path, ParsedGdScript, ParsedResource, ProjectGraph,
};
use crate::project::parse_project_godot;
use crate::resource::{parse_import_sidecar, parse_resource, parse_uid_sidecar};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use walkdir::{DirEntry, WalkDir};

pub struct BuildOptions<'a> {
    pub tests_dir: &'a str,
    pub test_pattern: &'a str,
    pub include_addons: bool,
}

fn should_skip_dir(entry: &DirEntry, include_addons: bool) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    matches!(name.as_ref(), ".git" | ".godot" | "target" | "node_modules")
        || (!include_addons && name == "addons")
}

pub fn build_graph(root: &Path, opts: &BuildOptions<'_>) -> Result<ProjectGraph> {
    let project_godot_path = root.join("project.godot");
    let config = if project_godot_path.is_file() {
        let content = fs::read_to_string(&project_godot_path)
            .with_context(|| format!("failed to read {}", project_godot_path.display()))?;
        parse_project_godot(&content)
    } else {
        Default::default()
    };

    let norm_tests_dir = normalize_res_path(opts.tests_dir);
    let mut uid_map: BTreeMap<String, String> = BTreeMap::new();
    let mut class_map: BTreeMap<String, String> = BTreeMap::new();
    let mut gd_files: BTreeMap<String, ParsedGdScript> = BTreeMap::new();
    let mut res_files: BTreeMap<String, ParsedResource> = BTreeMap::new();
    let mut tests: BTreeSet<String> = BTreeSet::new();
    let mut parse_error_files: BTreeSet<String> = BTreeSet::new();
    let mut dynamic_load_files: BTreeSet<String> = BTreeSet::new();
    let mut indexed_files = 0usize;

    if config.has_parse_error {
        parse_error_files.insert("project.godot".to_string());
    }

    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !should_skip_dir(e, opts.include_addons));

    for entry in walker.filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let abs = entry.path();
        let Ok(rel_os) = abs.strip_prefix(root) else {
            continue;
        };
        let rel = normalize_res_path(&rel_os.to_string_lossy());
        if rel.is_empty() {
            continue;
        }
        indexed_files += 1;

        let file_name = entry.file_name().to_string_lossy();
        if (rel == norm_tests_dir || rel.starts_with(&format!("{norm_tests_dir}/")))
            && matches_glob(opts.test_pattern, &file_name)
        {
            tests.insert(rel.clone());
        }

        if let Some(target_rel) = rel.strip_suffix(".uid") {
            if let Ok(content) = fs::read_to_string(abs) {
                if let Some(uid) = parse_uid_sidecar(&content) {
                    uid_map.insert(uid, target_rel.to_string());
                }
            }
            continue;
        }

        if let Some(target_rel) = rel.strip_suffix(".import") {
            if let Ok(content) = fs::read_to_string(abs) {
                if let Some(uid) = parse_import_sidecar(&content) {
                    uid_map.insert(uid, target_rel.to_string());
                }
            }
            continue;
        }

        match abs.extension().and_then(|e| e.to_str()) {
            Some("gd") => {
                if let Ok(content) = fs::read_to_string(abs) {
                    let parsed = parse_gdscript(&content);
                    if parsed.has_parse_error {
                        parse_error_files.insert(rel.clone());
                    }
                    if parsed.has_dynamic_load {
                        dynamic_load_files.insert(rel.clone());
                    }
                    if let Some(ref cname) = parsed.class_name {
                        class_map.insert(cname.clone(), rel.clone());
                    }
                    gd_files.insert(rel, parsed);
                }
            }
            Some("tscn") | Some("tres") => {
                if let Ok(content) = fs::read_to_string(abs) {
                    let parsed = parse_resource(&content);
                    if parsed.has_parse_error {
                        parse_error_files.insert(rel.clone());
                    }
                    if let Some(ref uid) = parsed.self_uid {
                        uid_map.insert(uid.clone(), rel.clone());
                    }
                    res_files.insert(rel, parsed);
                }
            }
            _ => {}
        }
    }

    let mut forward_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut reverse_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    let mut add_edge = |from: &str, to: &str| {
        if from == to || to.is_empty() {
            return;
        }
        forward_deps
            .entry(from.to_string())
            .or_default()
            .insert(to.to_string());
        reverse_deps
            .entry(to.to_string())
            .or_default()
            .insert(from.to_string());
    };

    for (file, parsed) in &gd_files {
        for target in &parsed.resource_refs {
            add_edge(file, target);
        }
        for uid in &parsed.uid_refs {
            if let Some(target) = uid_map.get(uid) {
                add_edge(file, target);
            }
        }
        if let Some(ref sym) = parsed.extends_symbol {
            if let Some(target) = class_map.get(sym) {
                add_edge(file, target);
            }
        }
        for ident in &parsed.identifiers {
            if let Some(target) = class_map.get(ident) {
                add_edge(file, target);
            }
            if let Some(target) = config.autoloads.get(ident) {
                add_edge(file, target);
            }
        }
    }

    for (file, parsed) in &res_files {
        for target in &parsed.resource_refs {
            add_edge(file, target);
        }
        for uid in &parsed.uid_refs {
            if let Some(target) = uid_map.get(uid) {
                add_edge(file, target);
            }
        }
    }

    Ok(ProjectGraph {
        config,
        uid_map,
        class_map,
        forward_deps,
        reverse_deps,
        tests,
        parse_error_files,
        dynamic_load_files,
        indexed_files,
    })
}
