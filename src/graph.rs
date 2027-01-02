use crate::gdscript::{parse_gdscript_unit, ConstResolver, GdUnit};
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

fn register_uid(
    uid_map: &mut BTreeMap<String, String>,
    ambiguous_uids: &mut BTreeSet<String>,
    uid: &str,
    target: &str,
) {
    if let Some(existing) = uid_map.get(uid) {
        if existing != target {
            ambiguous_uids.insert(uid.to_string());
        }
    } else {
        uid_map.insert(uid.to_string(), target.to_string());
    }
}

fn resolve_uid<'a>(
    uid_map: &'a BTreeMap<String, String>,
    ambiguous_uids: &BTreeSet<String>,
    uid: &str,
) -> Option<&'a String> {
    if ambiguous_uids.contains(uid) {
        None
    } else {
        uid_map.get(uid)
    }
}

fn add_edge(
    forward_deps: &mut BTreeMap<String, BTreeSet<String>>,
    reverse_deps: &mut BTreeMap<String, BTreeSet<String>>,
    from: &str,
    to: &str,
) {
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
}

fn forward_closure(
    root: &str,
    forward_deps: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(current) = stack.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        if let Some(deps) = forward_deps.get(&current) {
            for dep in deps {
                if !seen.contains(dep) {
                    stack.push(dep.clone());
                }
            }
        }
    }
    seen
}

pub fn build_graph(root: &Path, opts: &BuildOptions<'_>) -> Result<ProjectGraph> {
    let project_godot_path = root.join("project.godot");
    let mut config = if project_godot_path.is_file() {
        let content = fs::read_to_string(&project_godot_path)
            .with_context(|| format!("failed to read {}", project_godot_path.display()))?;
        parse_project_godot(&content)
    } else {
        Default::default()
    };

    let norm_tests_dir = normalize_res_path(opts.tests_dir);
    let mut uid_map: BTreeMap<String, String> = BTreeMap::new();
    let mut ambiguous_uids: BTreeSet<String> = BTreeSet::new();
    let mut class_map: BTreeMap<String, String> = BTreeMap::new();
    let mut ambiguous_classes: BTreeSet<String> = BTreeSet::new();
    let mut gd_files: BTreeMap<String, ParsedGdScript> = BTreeMap::new();
    let mut gd_units: BTreeMap<String, GdUnit> = BTreeMap::new();
    let mut res_files: BTreeMap<String, ParsedResource> = BTreeMap::new();
    let mut tests: BTreeSet<String> = BTreeSet::new();
    let mut parse_error_files: BTreeSet<String> = BTreeSet::new();
    let mut dynamic_load_files: BTreeSet<String> = BTreeSet::new();
    let mut all_files: BTreeSet<String> = BTreeSet::new();
    let mut indexed_files = 0usize;

    if config.has_parse_error {
        parse_error_files.insert("project.godot".to_string());
    }

    let walker = WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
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
        all_files.insert(rel.clone());

        let file_name = entry.file_name().to_string_lossy();
        let in_tests_dir = norm_tests_dir.is_empty()
            || rel == norm_tests_dir
            || rel.starts_with(&format!("{norm_tests_dir}/"));
        if in_tests_dir && matches_glob(opts.test_pattern, &file_name) {
            tests.insert(rel.clone());
        }

        if let Some(target_rel) = rel.strip_suffix(".uid") {
            if let Ok(content) = fs::read_to_string(abs) {
                if let Some(uid) = parse_uid_sidecar(&content) {
                    register_uid(&mut uid_map, &mut ambiguous_uids, &uid, target_rel);
                }
            }
            continue;
        }

        if let Some(target_rel) = rel.strip_suffix(".import") {
            if let Ok(content) = fs::read_to_string(abs) {
                if let Some(uid) = parse_import_sidecar(&content) {
                    register_uid(&mut uid_map, &mut ambiguous_uids, &uid, target_rel);
                }
            }
            continue;
        }

        match abs.extension().and_then(|e| e.to_str()) {
            Some("gd") => {
                if let Ok(content) = fs::read_to_string(abs) {
                    let (parsed, unit) = parse_gdscript_unit(&content);
                    if parsed.has_parse_error {
                        parse_error_files.insert(rel.clone());
                    }
                    if parsed.has_dynamic_load {
                        dynamic_load_files.insert(rel.clone());
                    }
                    if let Some(ref cname) = parsed.class_name {
                        if let Some(existing) = class_map.get(cname) {
                            if existing != &rel {
                                ambiguous_classes.insert(cname.clone());
                            }
                        } else {
                            class_map.insert(cname.clone(), rel.clone());
                        }
                    }
                    gd_files.insert(rel.clone(), parsed);
                    gd_units.insert(rel, unit);
                }
            }
            Some("tscn") | Some("tres") => {
                if let Ok(content) = fs::read_to_string(abs) {
                    let parsed = parse_resource(&content);
                    if parsed.has_parse_error {
                        parse_error_files.insert(rel.clone());
                    }
                    if let Some(ref uid) = parsed.self_uid {
                        register_uid(&mut uid_map, &mut ambiguous_uids, uid, &rel);
                    }
                    res_files.insert(rel, parsed);
                }
            }
            _ => {}
        }
    }

    // Resolve project.godot uid references and main scene after the uid map is built.
    let mut project_unresolved_uid_refs: BTreeSet<String> = BTreeSet::new();
    let project_uid_refs: Vec<String> = config.uid_refs.iter().cloned().collect();
    for uid in project_uid_refs {
        if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, &uid) {
            config.global_resources.insert(target.clone());
        } else {
            project_unresolved_uid_refs.insert(uid);
        }
    }
    if let Some(ref main_scene) = config.main_scene {
        if main_scene.starts_with("uid://") {
            if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, main_scene) {
                config.main_scene = Some(target.clone());
                config.global_resources.insert(target.clone());
            } else {
                project_unresolved_uid_refs.insert(main_scene.clone());
            }
        }
    }

    let resolver = ConstResolver::new(
        gd_units,
        class_map.clone(),
        ambiguous_classes,
        config.autoloads.clone(),
    );
    for (file, parsed) in gd_files.iter_mut() {
        parsed.dynamic_sites = resolver.resolve_dynamic_sites(file);
    }

    let mut forward_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut reverse_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut unresolved_dynamic_files: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_uid_files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for (file, parsed) in &gd_files {
        for target in &parsed.resource_refs {
            add_edge(&mut forward_deps, &mut reverse_deps, file, target);
        }
        for uid in &parsed.uid_refs {
            if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, uid) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            }
        }
        for uid in &parsed.dependency_uid_refs {
            if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, uid) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            } else {
                unresolved_uid_files
                    .entry(file.clone())
                    .or_default()
                    .insert(uid.clone());
            }
        }
        if let Some(ref sym) = parsed.extends_symbol {
            if let Some(target) = class_map.get(sym) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            }
        }
        for ident in &parsed.identifiers {
            if let Some(target) = class_map.get(ident) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            }
            if let Some(target) = config.autoloads.get(ident) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            }
        }
        for (name, target) in &config.autoloads {
            let root_pattern = format!("/root/{name}");
            if parsed
                .string_literals
                .iter()
                .any(|literal| literal == name || literal.contains(&root_pattern))
            {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            }
        }

        for site in &parsed.dynamic_sites {
            for exact in &site.exact_refs {
                if exact.starts_with("uid://") {
                    if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, exact) {
                        add_edge(&mut forward_deps, &mut reverse_deps, file, target);
                    } else {
                        unresolved_uid_files
                            .entry(file.clone())
                            .or_default()
                            .insert(exact.clone());
                    }
                } else {
                    add_edge(&mut forward_deps, &mut reverse_deps, file, exact);
                }
            }
            if site.opaque {
                unresolved_dynamic_files.insert(file.clone());
            }
        }
    }

    for (file, parsed) in &res_files {
        for target in &parsed.resource_refs {
            add_edge(&mut forward_deps, &mut reverse_deps, file, target);
        }
        for uid in &parsed.uid_refs {
            if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, uid) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            }
        }
        for uid in &parsed.dependency_uid_refs {
            if let Some(target) = resolve_uid(&uid_map, &ambiguous_uids, uid) {
                add_edge(&mut forward_deps, &mut reverse_deps, file, target);
            } else {
                unresolved_uid_files
                    .entry(file.clone())
                    .or_default()
                    .insert(uid.clone());
            }
        }
    }

    let mut autoload_dependency_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, path) in &config.autoloads {
        for file in forward_closure(path, &forward_deps) {
            if file == "project.godot" {
                continue;
            }
            autoload_dependency_map
                .entry(file)
                .or_default()
                .insert(name.clone());
        }
    }

    let autoload_paths: BTreeSet<&str> = config.autoloads.values().map(String::as_str).collect();
    let main_scene = config.main_scene.as_deref();
    let mut global_resource_dependency_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for root_path in &config.global_resources {
        if Some(root_path.as_str()) == main_scene || autoload_paths.contains(root_path.as_str()) {
            continue;
        }
        for file in forward_closure(root_path, &forward_deps) {
            if file == "project.godot" {
                continue;
            }
            if Some(file.as_str()) == main_scene {
                continue;
            }
            global_resource_dependency_map
                .entry(file)
                .or_default()
                .insert(root_path.clone());
        }
    }

    let mut global_roots: BTreeSet<String> = config.autoloads.values().cloned().collect();
    global_roots.extend(config.global_resources.iter().cloned());
    if let Some(ref main_scene) = config.main_scene {
        global_roots.insert(main_scene.clone());
    }
    let mut global_dependency_closure: BTreeSet<String> = BTreeSet::new();
    for root_path in &global_roots {
        for file in forward_closure(root_path, &forward_deps) {
            if file != "project.godot" {
                global_dependency_closure.insert(file);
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
        all_files,
        unresolved_dynamic_files,
        unresolved_uid_files,
        autoload_dependency_map,
        global_resource_dependency_map,
        global_dependency_closure,
        project_unresolved_uid_refs,
        include_addons: opts.include_addons,
    })
}
