use crate::model::{normalize_res_path, ProjectGraph, SelectResult, SelectionReason};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub struct SelectOptions {
    pub strict_fallback: bool,
}

/// Select all test suites affected by `changed_raw`.
/// Applies conservative safe fallbacks by default; `strict_fallback` adds extra strictness.
pub fn select_affected(
    graph: &ProjectGraph,
    changed_raw: &[String],
    opts: &SelectOptions,
) -> SelectResult {
    let mut changed_files: Vec<String> = changed_raw
        .iter()
        .map(|p| normalize_res_path(p))
        .filter(|p| !p.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    changed_files.sort();

    let total_tests = graph.tests.len();
    let autoload_paths: BTreeSet<&str> = graph
        .config
        .autoloads
        .values()
        .map(String::as_str)
        .collect();
    let mut fallback_reasons: BTreeSet<String> = BTreeSet::new();

    if !changed_files.is_empty() {
        if graph.config.has_parse_error {
            fallback_reasons
                .insert("project.godot parse error (global configuration incomplete)".to_string());
        }
        for uid in &graph.project_unresolved_uid_refs {
            fallback_reasons.insert(format!(
                "unresolved or ambiguous uid reference in project.godot: {uid}"
            ));
        }
        for parse_error_file in &graph.parse_error_files {
            if parse_error_file == "project.godot" {
                continue;
            }
            if autoload_paths.contains(parse_error_file.as_str())
                || graph.config.global_resources.contains(parse_error_file)
            {
                fallback_reasons.insert(format!(
                    "parse error in global config file: {parse_error_file}"
                ));
            }
        }

        for path in &changed_files {
            let is_autoload = autoload_paths.contains(path.as_str());
            let is_global_direct = graph.config.global_resources.contains(path);

            if path == "project.godot" {
                fallback_reasons.insert("project.godot changed (global configuration)".to_string());
            } else if is_autoload {
                fallback_reasons.insert(format!("autoload script changed: {path}"));
            } else if is_global_direct {
                fallback_reasons.insert(format!(
                    "global resource from project.godot changed: {path}"
                ));
            }

            if !is_autoload {
                if let Some(names) = graph.autoload_dependency_map.get(path) {
                    let joined = names.iter().cloned().collect::<Vec<_>>().join(", ");
                    fallback_reasons.insert(format!(
                        "autoload dependency changed: {path} (autoload: {joined})"
                    ));
                }
            }
            if !is_global_direct && !is_autoload {
                if let Some(roots) = graph.global_resource_dependency_map.get(path) {
                    let joined = roots.iter().cloned().collect::<Vec<_>>().join(", ");
                    fallback_reasons.insert(format!(
                        "dependency of global resource from project.godot changed: {path} (global resource: {joined})"
                    ));
                }
            }

            if path.ends_with(".uid") || path.ends_with(".import") {
                fallback_reasons.insert(format!("uid/import sidecar changed: {path}"));
            }
            if !graph.include_addons && path.starts_with("addons/") {
                fallback_reasons.insert(format!(
                    "changed file under excluded addons/ directory: {path}"
                ));
            }
            if !graph.all_files.contains(path) {
                fallback_reasons.insert(format!(
                    "changed file not present in indexed project (deleted or renamed): {path}"
                ));
            }
            if graph.parse_error_files.contains(path) {
                fallback_reasons.insert(format!("parse error in changed file: {path}"));
            }
            if let Some(uids) = graph.unresolved_uid_files.get(path) {
                let joined = uids.iter().cloned().collect::<Vec<_>>().join(", ");
                fallback_reasons.insert(format!(
                    "unresolved uid reference in file: {path} ({joined})"
                ));
            }
            if opts.strict_fallback && graph.dynamic_load_files.contains(path) {
                fallback_reasons.insert(format!("file uses dynamic load(expr): {path}"));
            }
            if graph.unresolved_dynamic_files.contains(path) {
                fallback_reasons.insert(format!("dynamic load target unresolved: {path}"));
            }
        }

        for file in &graph.global_dependency_closure {
            if graph.parse_error_files.contains(file) {
                fallback_reasons
                    .insert(format!("parse error in global dependency closure: {file}"));
            }
            if let Some(uids) = graph.unresolved_uid_files.get(file) {
                let joined = uids.iter().cloned().collect::<Vec<_>>().join(", ");
                fallback_reasons.insert(format!(
                    "unresolved uid reference in global dependency closure: {file} ({joined})"
                ));
            }
        }

        let reachable = test_reachable_files(graph);
        for parse_error_file in &graph.parse_error_files {
            if reachable.contains(parse_error_file) {
                fallback_reasons.insert(format!(
                    "parse error in test-reachable file (dependency edges incomplete): {parse_error_file}"
                ));
            }
        }
        if opts.strict_fallback {
            for loader in &graph.unresolved_dynamic_files {
                if reachable.contains(loader) {
                    fallback_reasons.insert(format!(
                        "dynamic load target unresolved in test-reachable file: {loader}"
                    ));
                }
            }
        }
        for (file, uids) in &graph.unresolved_uid_files {
            if reachable.contains(file) {
                let joined = uids.iter().cloned().collect::<Vec<_>>().join(", ");
                fallback_reasons.insert(format!(
                    "unresolved uid reference in test-reachable file: {file} ({joined})"
                ));
            }
        }
    }

    if !fallback_reasons.is_empty() {
        return SelectResult {
            run_all: true,
            fallback_reasons: fallback_reasons.into_iter().collect(),
            changed_files,
            selected_tests: graph.tests.iter().cloned().collect(),
            total_tests,
            reasons: BTreeMap::new(),
        };
    }

    // Reverse-edge BFS starting from every changed file.
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut parent: BTreeMap<String, Option<String>> = BTreeMap::new();

    for seed in &changed_files {
        if !parent.contains_key(seed) {
            parent.insert(seed.clone(), None);
            queue.push_back(seed.clone());
        }
    }

    let mut selected_set: BTreeSet<String> = BTreeSet::new();
    let mut reasons: BTreeMap<String, SelectionReason> = BTreeMap::new();

    while let Some(node) = queue.pop_front() {
        if graph.tests.contains(&node) && selected_set.insert(node.clone()) {
            let chain = reconstruct_chain(&node, &parent);
            reasons.insert(node.clone(), SelectionReason { chain });
        }
        if let Some(dependents) = graph.reverse_deps.get(&node) {
            for dep in dependents {
                if !parent.contains_key(dep) {
                    parent.insert(dep.clone(), Some(node.clone()));
                    queue.push_back(dep.clone());
                }
            }
        }
    }

    SelectResult {
        run_all: false,
        fallback_reasons: Vec::new(),
        changed_files,
        selected_tests: selected_set.into_iter().collect(),
        total_tests,
        reasons,
    }
}

/// Files reachable from tests by following forward dependency edges (including the tests themselves).
fn test_reachable_files(graph: &ProjectGraph) -> BTreeSet<String> {
    let mut reachable = BTreeSet::new();
    let mut stack: Vec<String> = graph.tests.iter().cloned().collect();
    while let Some(current) = stack.pop() {
        if !reachable.insert(current.clone()) {
            continue;
        }
        if let Some(deps) = graph.forward_deps.get(&current) {
            for dep in deps {
                if !reachable.contains(dep) {
                    stack.push(dep.clone());
                }
            }
        }
    }
    reachable
}

fn reconstruct_chain(target: &str, parent: &BTreeMap<String, Option<String>>) -> Vec<String> {
    let mut chain = vec![target.to_string()];
    let mut cur = target;
    while let Some(Some(prev)) = parent.get(cur) {
        chain.push(prev.clone());
        cur = prev;
    }
    chain.reverse();
    chain
}
