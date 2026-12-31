use crate::model::{normalize_res_path, ProjectGraph, SelectResult, SelectionReason};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub struct SelectOptions {
    pub strict_fallback: bool,
}

/// Select all test suites affected by `changed_raw`.
/// Fails safe to `run_all = true` when global config or autoloads change.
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
    let mut fallback_reasons: Vec<String> = Vec::new();
    let autoload_paths: BTreeSet<&str> = graph
        .config
        .autoloads
        .values()
        .map(String::as_str)
        .collect();

    for path in &changed_files {
        if path == "project.godot" {
            fallback_reasons.push("project.godot changed (global configuration)".to_string());
        } else if autoload_paths.contains(path.as_str()) {
            fallback_reasons.push(format!("autoload script changed: {path}"));
        } else if graph.config.global_resources.contains(path) {
            fallback_reasons.push(format!(
                "global resource from project.godot changed: {path}"
            ));
        } else if opts.strict_fallback && graph.dynamic_load_files.contains(path) {
            fallback_reasons.push(format!("file uses dynamic load(expr): {path}"));
        } else if opts.strict_fallback && graph.parse_error_files.contains(path) {
            fallback_reasons.push(format!("file had AST parse errors: {path}"));
        }
    }

    if !fallback_reasons.is_empty() {
        return SelectResult {
            run_all: true,
            fallback_reasons,
            changed_files,
            selected_tests: graph.tests.iter().cloned().collect(),
            total_tests,
            reasons: BTreeMap::new(),
        };
    }

    // Reverse-edge BFS starting from every changed file (also normalize .uid/.import sidecars to their target).
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut parent: BTreeMap<String, Option<String>> = BTreeMap::new();

    for raw_changed in &changed_files {
        let mut seeds = vec![raw_changed.clone()];
        if let Some(base) = raw_changed.strip_suffix(".uid") {
            seeds.push(base.to_string());
        } else if let Some(base) = raw_changed.strip_suffix(".import") {
            seeds.push(base.to_string());
        }
        for seed in seeds {
            if !parent.contains_key(&seed) {
                parent.insert(seed.clone(), None);
                queue.push_back(seed);
            }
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
        fallback_reasons,
        changed_files,
        selected_tests: selected_set.into_iter().collect(),
        total_tests,
        reasons,
    }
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
