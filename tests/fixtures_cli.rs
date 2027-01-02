use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn run_gdselect(args: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gdselect"))
        .args(args)
        .output()
        .expect("failed to run gdselect")
}

fn fixture_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn select_json_with_tests_dir(
    root: &Path,
    tests_dir: &str,
    extra: &[&str],
    changed: &[&str],
) -> Value {
    let mut args = vec![
        "select".to_string(),
        "--root".to_string(),
        fixture_str(root),
        "--tests-dir".to_string(),
        tests_dir.to_string(),
        "--format".to_string(),
        "json".to_string(),
    ];
    args.extend(extra.iter().map(|s| s.to_string()));
    for path in changed {
        args.push("--changed".to_string());
        args.push((*path).to_string());
    }
    let output = run_gdselect(&args);
    assert!(
        output.status.success(),
        "gdselect failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("valid select JSON");
    assert_select_schema(&value);
    value
}

fn select_json(root: &Path, extra: &[&str], changed: &[&str]) -> Value {
    select_json_with_tests_dir(root, "tests/gdunit", extra, changed)
}

fn graph_json(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec![
        "graph".to_string(),
        "--root".to_string(),
        fixture_str(root),
        "--tests-dir".to_string(),
        "tests/gdunit".to_string(),
        "--format".to_string(),
        "json".to_string(),
    ];
    args.extend(extra.iter().map(|s| s.to_string()));
    let output = run_gdselect(&args);
    assert!(
        output.status.success(),
        "gdselect failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid graph JSON")
}

fn assert_select_schema(value: &Value) {
    let object = value.as_object().expect("select result object");
    let expected: BTreeSet<&str> = [
        "run_all",
        "fallback_reasons",
        "changed_files",
        "selected_tests",
        "total_tests",
        "reasons",
    ]
    .into_iter()
    .collect();
    let actual: BTreeSet<&str> = object.keys().map(String::as_str).collect();
    assert_eq!(
        actual, expected,
        "SelectResult JSON key set must stay exact"
    );
    let selected = string_array(value, "selected_tests");
    assert!(
        selected.windows(2).all(|pair| pair[0] <= pair[1]),
        "selected_tests must be sorted"
    );
    let changed = string_array(value, "changed_files");
    assert!(
        changed.windows(2).all(|pair| pair[0] <= pair[1]),
        "changed_files must be sorted"
    );
    let fallback = string_array(value, "fallback_reasons");
    assert!(
        fallback.windows(2).all(|pair| pair[0] <= pair[1]),
        "fallback_reasons must be sorted"
    );
    let reasons = value["reasons"].as_object().expect("reasons object");
    for (test, reason) in reasons {
        let reason_obj = reason.as_object().expect("reason object");
        let reason_keys: BTreeSet<&str> = reason_obj.keys().map(String::as_str).collect();
        let expected_reason_keys: BTreeSet<&str> = ["chain"].into_iter().collect();
        assert_eq!(
            reason_keys, expected_reason_keys,
            "reasons[{test}] must contain only chain"
        );
        let chain = reason["chain"].as_array().expect("chain array");
        assert!(!chain.is_empty(), "reasons[{test}].chain must be non-empty");
        assert!(
            chain.iter().all(|entry| entry.is_string()),
            "reasons[{test}].chain entries must be strings"
        );
    }
}

fn string_array(value: &Value, key: &str) -> Vec<String> {
    value[key]
        .as_array()
        .expect("array field")
        .iter()
        .map(|entry| entry.as_str().expect("string entry").to_string())
        .collect()
}

fn has_reason(value: &Value, needle: &str) -> bool {
    string_array(value, "fallback_reasons")
        .iter()
        .any(|reason| reason.contains(needle))
}

fn assert_run_all(value: &Value) -> Vec<String> {
    assert_eq!(value["run_all"], Value::Bool(true), "expected run_all=true");
    let selected = string_array(value, "selected_tests");
    assert_eq!(
        selected.len() as u64,
        value["total_tests"].as_u64().unwrap()
    );
    assert!(value["reasons"].as_object().unwrap().is_empty());
    selected
}

#[test]
fn audio_bus_stringname_resource_parses_and_falls_back_as_global_resource() {
    let root = fixture("audio_bus");
    let graph = graph_json(&root, &[]);
    assert!(graph["parse_error_files"].as_array().unwrap().is_empty());
    assert_eq!(graph["config"]["has_parse_error"], Value::Bool(false));

    let bus_change = select_json(&root, &[], &["default_bus_layout.tres"]);
    let all = assert_run_all(&bus_change);
    assert_eq!(all.len(), 2);
    assert_eq!(
        string_array(&bus_change, "selected_tests"),
        string_array(&graph, "tests")
    );
    assert!(has_reason(
        &bus_change,
        "global resource from project.godot changed: default_bus_layout.tres"
    ));

    let source_change = select_json(&root, &[], &["src/player/Player.gd"]);
    assert_eq!(source_change["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&source_change, "selected_tests"),
        vec!["tests/gdunit/test_player.gd"]
    );
    let chain = source_change["reasons"]["tests/gdunit/test_player.gd"]["chain"]
        .as_array()
        .unwrap();
    assert!(chain.iter().any(|v| v == "src/player/Player.gd"));
}

#[test]
fn immutable_const_loaders_resolve_bounded_without_run_all() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(
        root,
        "project.godot",
        "config_version=5\n\n[autoload]\nCfg=\"*res://src/cfg/Cfg.gd\"\n",
    );
    write_file(
        root,
        "src/cfg/Cfg.gd",
        "extends Node\nconst AUTOLOAD_PATH := \"res://data/autoload.tres\"\n",
    );
    write_file(
        root,
        "src/cfg/Shared.gd",
        "class_name Shared\nextends RefCounted\nconst DIR := \"res://data/favors\"\nconst MAP := {\"a\": \"res://data/map_a.tres\"}\nconst LIST := [\"res://data/list_0.tres\"]\n",
    );
    write_file(
        root,
        "data/autoload.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/map_a.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/list_0.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/concat.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/favors/one.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/favors_other/two.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/thread.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/chained.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "src/loaders/Loader.gd",
        r#"extends Node
const RL := ResourceLoader
const BASE := "res://data/"
const CONCAT := BASE + "concat.tres"

func load_all():
    load(CONCAT)
    load(Cfg.AUTOLOAD_PATH)
    load(Shared.MAP["a"])
    load(Shared.LIST[0])
    load(Shared.DIR.path_join("one.tres"))
    RL.load_threaded_request("res://data/thread.tres")
    RL.load_threaded_get("res://data/thread.tres")
    ResourceLoader.load("res://data/chained.tres").instantiate()
"#,
    );
    write_file(
        root,
        "tests/gdunit/test_loader.gd",
        "extends Node\nconst L := preload(\"res://src/loaders/Loader.gd\")\n",
    );
    write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

    let graph = graph_json(root, &[]);
    assert!(graph["parse_error_files"].as_array().unwrap().is_empty());
    let loader_deps = string_array(&graph["forward_deps"], "src/loaders/Loader.gd");
    assert!(
        loader_deps.contains(&"data/autoload.tres".to_string()),
        "expected Autoload.CONST edge in Loader.gd deps: {loader_deps:?}"
    );

    // Editing a file referenced by an autoload falls back via autoload dependency rules.
    let autoload_target = select_json(root, &[], &["data/autoload.tres"]);
    assert_run_all(&autoload_target);
    assert!(has_reason(
        &autoload_target,
        "autoload dependency changed: data/autoload.tres (autoload: Cfg)"
    ));

    for target in [
        "data/map_a.tres",
        "data/list_0.tres",
        "data/concat.tres",
        "data/favors/one.tres",
        "data/thread.tres",
        "data/chained.tres",
    ] {
        let res = select_json(root, &[], &[target]);
        assert_eq!(res["run_all"], Value::Bool(false), "{target}");
        assert_eq!(
            string_array(&res, "selected_tests"),
            vec!["tests/gdunit/test_loader.gd"],
            "{target}"
        );
    }

    // Trailing slash on DIR.path_join prefix prevents matching sibling dir data/favors_other/.
    let sibling = select_json(root, &[], &["data/favors_other/two.tres"]);
    assert_eq!(sibling["run_all"], Value::Bool(false));
    assert!(string_array(&sibling, "selected_tests").is_empty());

    // Strict fallback still triggers on a bounded dynamic load when the loader itself changes.
    let bounded_loader = select_json(root, &[], &["src/loaders/Loader.gd"]);
    assert_eq!(bounded_loader["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&bounded_loader, "selected_tests"),
        vec!["tests/gdunit/test_loader.gd"]
    );
    let strict = select_json(root, &["--strict-fallback"], &["src/loaders/Loader.gd"]);
    assert_run_all(&strict);
    assert!(has_reason(
        &strict,
        "file uses dynamic load(expr): src/loaders/Loader.gd"
    ));
}

#[test]
fn conservative_opaque_fallbacks_cover_all_non_immutable_forms() {
    let cases: &[(&str, &str)] = &[
        ("var_binding", "var p := \"res://a.tres\"\nfunc f(): return load(p)\n"),
        ("export_var", "@export var p := \"res://a.tres\"\nfunc f(): return load(p)\n"),
        ("param", "func f(p: String): return load(p)\n"),
        ("call_return", "func g(): return \"res://a.tres\"\nfunc f(): return load(g())\n"),
        ("field_read", "var p := \"res://a.tres\"\nfunc f(): return load(self.p)\n"),
        ("alias", "const A := \"res://a.tres\"\nvar b := A\nfunc f(): return load(b)\n"),
        ("lambda", "func f():\n\tvar fn_ref := func(x): return x\n\treturn load(fn_ref.call(\"res://a.tres\"))\n"),
        ("reflection", "func f(x): return load(self.call(\"g\", x))\n"),
        ("set_call", "func f(x): set(\"p\", x); return load(p)\nvar p := \"res://a.tres\"\n"),
        ("project_settings", "func f(): return load(ProjectSettings.get_setting(\"a/b\"))\n"),
        ("cast_arg", "const P := \"res://a.tres\"\nfunc f(): return load(P as String)\n"),
        ("non_string_concat", "const P := \"res://a/\" + 1\nfunc f(): return load(P)\n"),
        ("non_string_join", "const D := \"res://a\"\nfunc f(): return load(D.path_join(1))\n"),
        ("empty_format_prefix", "func f(x): return load(\"%s.tres\" % x)\n"),
        ("shadowed_const", "const P := \"res://a.tres\"\nfunc f(P): return load(P)\n"),
        ("shadowed_rl", "func f(ResourceLoader): return ResourceLoader.load_threaded_get(\"res://a.tres\")\n"),
        ("unknown_threaded_receiver", "func f(x): return x.load_threaded_request(\"res://a.tres\")\n"),
    ];

    for (name, script) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(root, "a.tres", "[gd_resource type=\"Resource\" format=3]\n");
        write_file(root, "src/L.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");
        write_file(root, "docs/notes.md", "hi\n");

        // Default scoped mode does NOT force run_all for an untouched test-reachable opaque loader.
        let default_res = select_json(root, &[], &["docs/notes.md"]);
        assert_eq!(
            default_res["run_all"],
            Value::Bool(false),
            "{name}: default mode should not fall back for untouched loader"
        );
        assert!(string_array(&default_res, "selected_tests").is_empty());

        // --strict-fallback retains maximal conservatism for test-reachable opaque loaders.
        let res = select_json(root, &["--strict-fallback"], &["docs/notes.md"]);
        assert_run_all(&res);
        assert!(
            has_reason(
                &res,
                "dynamic load target unresolved in test-reachable file: src/L.gd"
            ),
            "{name}: expected opaque unresolved dynamic fallback under --strict-fallback, got {:?}",
            res["fallback_reasons"]
        );

        // Changing the opaque loader itself always forces run_all in default mode.
        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected direct loader fallback, got {:?}",
            loader_edit["fallback_reasons"]
        );
    }
}

#[test]
fn unresolved_dynamic_loads_follow_option_b_scoping() {
    // Untouched opaque loader in global closure (not test-reachable) does NOT force run_all
    // for unrelated changes under Option B.
    let global_dyn = fixture("global_closure_dynamic");
    let unrelated = select_json(&global_dyn, &[], &["docs/notes.md"]);
    assert_eq!(unrelated["run_all"], Value::Bool(false));
    assert!(string_array(&unrelated, "selected_tests").is_empty());

    // Direct edit to that opaque loader forces run_all.
    let loader_edit = select_json(&global_dyn, &[], &["src/autoload/Helper.gd"]);
    assert_run_all(&loader_edit);
    assert!(has_reason(
        &loader_edit,
        "dynamic load target unresolved: src/autoload/Helper.gd"
    ));
    assert!(has_reason(
        &loader_edit,
        "autoload dependency changed: src/autoload/Helper.gd"
    ));

    // Direct edit to the autoload itself or project.godot forces run_all.
    let autoload_edit = select_json(&global_dyn, &[], &["src/autoload/Plugin.gd"]);
    assert_run_all(&autoload_edit);
    assert!(has_reason(
        &autoload_edit,
        "autoload script changed: src/autoload/Plugin.gd"
    ));
    let project_edit = select_json(&global_dyn, &[], &["project.godot"]);
    assert_run_all(&project_edit);
    assert!(has_reason(
        &project_edit,
        "project.godot changed (global configuration)"
    ));

    // Untouched test-reachable opaque loader does NOT force run_all in default scoped mode,
    // but DOES force run_all when the loader itself changes or under --strict-fallback.
    let reachable = fixture("unresolved_dynamic_reachable");
    let loader_change = select_json(&reachable, &[], &["src/loader/BadLoader.gd"]);
    assert_run_all(&loader_change);
    assert!(has_reason(
        &loader_change,
        "dynamic load target unresolved: src/loader/BadLoader.gd"
    ));
    let unrelated_change = select_json(&reachable, &[], &["src/core/Util.gd"]);
    assert_eq!(unrelated_change["run_all"], Value::Bool(false));
    assert!(string_array(&unrelated_change, "selected_tests").is_empty());
    let strict_unrelated = select_json(&reachable, &["--strict-fallback"], &["src/core/Util.gd"]);
    assert_run_all(&strict_unrelated);
    assert!(has_reason(
        &strict_unrelated,
        "dynamic load target unresolved in test-reachable file: src/loader/BadLoader.gd"
    ));

    // Unreachable opaque loader only falls back when directly changed.
    let unreachable = fixture("unresolved_dynamic_unreachable");
    let unused_change = select_json(&unreachable, &[], &["src/loader/UnusedLoader.gd"]);
    assert_run_all(&unused_change);
    assert!(has_reason(
        &unused_change,
        "dynamic load target unresolved: src/loader/UnusedLoader.gd"
    ));
    let util_change = select_json(&unreachable, &[], &["src/core/Util.gd"]);
    assert_eq!(util_change["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&util_change, "selected_tests"),
        vec!["tests/gdunit/test_util.gd"]
    );
}

#[test]
fn resource_loader_static_dynamic_and_alias_edge_cases() {
    let static_root = fixture("resource_loader_static");
    let graph = graph_json(&static_root, &[]);
    assert!(graph["parse_error_files"].as_array().unwrap().is_empty());
    let static_change = select_json(&static_root, &[], &["src/data/StaticTarget.tres"]);
    assert_eq!(static_change["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&static_change, "selected_tests"),
        vec!["tests/gdunit/test_rl_static.gd"]
    );
    let alias_change = select_json(&static_root, &[], &["src/data/AliasTarget.tres"]);
    assert_eq!(alias_change["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&alias_change, "selected_tests"),
        vec!["tests/gdunit/test_rl_static.gd"]
    );
    let thread_change = select_json(&static_root, &[], &["src/data/ThreadTarget.tres"]);
    assert_eq!(thread_change["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&thread_change, "selected_tests"),
        vec!["tests/gdunit/test_rl_static.gd"]
    );

    for (name, unrelated) in [
        ("resource_loader_dynamic", "docs/notes.md"),
        ("resource_loader_alias_dynamic", "docs/notes.md"),
        ("preload_dynamic", "docs/notes.md"),
        ("typed_unresolved", "src/other/other.tres"),
        ("empty_dynamic_targets", "docs/notes.md"),
    ] {
        let root = fixture(name);
        let default_res = select_json(&root, &[], &[unrelated]);
        assert_eq!(
            default_res["run_all"],
            Value::Bool(false),
            "{name}: default mode should not fall back for untouched loader"
        );
        let strict_res = select_json(&root, &["--strict-fallback"], &[unrelated]);
        assert_run_all(&strict_res);
        assert!(
            has_reason(&strict_res, "dynamic load target unresolved"),
            "{name}: expected unresolved dynamic fallback under --strict-fallback"
        );
    }
}

#[test]
fn parse_errors_fall_back_for_changed_global_and_test_reachable_files() {
    let reachable = fixture("parse_error_reachable");
    let malformed_gd = select_json(&reachable, &[], &["src/broken/ReachableBroken.gd"]);
    assert_run_all(&malformed_gd);
    assert!(has_reason(
        &malformed_gd,
        "parse error in changed file: src/broken/ReachableBroken.gd"
    ));

    let malformed_tres = select_json(&reachable, &[], &["src/broken/Broken.tres"]);
    assert_run_all(&malformed_tres);
    assert!(has_reason(
        &malformed_tres,
        "parse error in changed file: src/broken/Broken.tres"
    ));

    let reachable_change = select_json(&reachable, &[], &["src/core/Util.gd"]);
    assert_run_all(&reachable_change);
    assert!(has_reason(
        &reachable_change,
        "parse error in test-reachable file (dependency edges incomplete): src/broken/ReachableBroken.gd"
    ));

    let unreachable = fixture("parse_error_unreachable");
    let util_change = select_json(&unreachable, &[], &["src/core/Util.gd"]);
    assert_eq!(util_change["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&util_change, "selected_tests"),
        vec!["tests/gdunit/test_util.gd"]
    );

    let malformed_unreachable =
        select_json(&unreachable, &[], &["src/broken/UnreachableBroken.gd"]);
    assert_run_all(&malformed_unreachable);
    assert!(has_reason(
        &malformed_unreachable,
        "parse error in changed file: src/broken/UnreachableBroken.gd"
    ));

    let project_error = fixture("project_parse_error");
    let project_change = select_json(&project_error, &[], &["src/core/Util.gd"]);
    assert_run_all(&project_change);
    assert!(has_reason(
        &project_change,
        "project.godot parse error (global configuration incomplete)"
    ));

    let global_error = fixture("global_parse_error");
    let global_change = select_json(&global_error, &[], &["src/core/Util.gd"]);
    assert_run_all(&global_change);
    assert!(has_reason(
        &global_change,
        "parse error in global config file: src/autoload/BrokenAutoload.gd"
    ));
    assert!(has_reason(
        &global_change,
        "parse error in global config file: assets/BrokenTheme.tres"
    ));
}

#[test]
fn global_config_rules_sidecars_deletions_and_addons() {
    let root = fixture("global_rules");

    let gameplay = select_json(&root, &[], &["src/gameplay/Gameplay.gd"]);
    assert_eq!(gameplay["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&gameplay, "selected_tests"),
        vec!["tests/gdunit/test_gameplay.gd"]
    );

    let autoload_dep = select_json(&root, &[], &["src/audio/AudioHelper.gd"]);
    assert_run_all(&autoload_dep);
    assert!(has_reason(
        &autoload_dep,
        "autoload dependency changed: src/audio/AudioHelper.gd (autoload: AudioManager)"
    ));

    let autoload = select_json(&root, &[], &["src/autoload/AudioManager.gd"]);
    assert_run_all(&autoload);
    assert!(has_reason(
        &autoload,
        "autoload script changed: src/autoload/AudioManager.gd"
    ));

    let global_dep = select_json(&root, &[], &["assets/theme_palette.tres"]);
    assert_run_all(&global_dep);
    assert!(has_reason(
        &global_dep,
        "dependency of global resource from project.godot changed: assets/theme_palette.tres (global resource: assets/theme.tres)"
    ));

    let global_direct = select_json(&root, &[], &["assets/theme.tres"]);
    assert_run_all(&global_direct);
    assert!(has_reason(
        &global_direct,
        "global resource from project.godot changed: assets/theme.tres"
    ));

    let uid_sidecar = select_json(&root, &[], &["src/sidecar/Thing.gd.uid"]);
    assert_run_all(&uid_sidecar);
    assert!(has_reason(
        &uid_sidecar,
        "uid/import sidecar changed: src/sidecar/Thing.gd.uid"
    ));

    let import_sidecar = select_json(&root, &[], &["assets/icon.png.import"]);
    assert_run_all(&import_sidecar);
    assert!(has_reason(
        &import_sidecar,
        "uid/import sidecar changed: assets/icon.png.import"
    ));

    let addon = select_json(&root, &[], &["addons/myaddon/plugin.gd"]);
    assert_run_all(&addon);
    assert!(has_reason(
        &addon,
        "changed file under excluded addons/ directory: addons/myaddon/plugin.gd"
    ));

    let addon_included = select_json(&root, &["--include-addons"], &["addons/myaddon/plugin.gd"]);
    assert_eq!(addon_included["run_all"], Value::Bool(false));
    assert!(string_array(&addon_included, "fallback_reasons").is_empty());

    let deleted = select_json(&root, &[], &["src/deleted/Gone.gd"]);
    assert_run_all(&deleted);
    assert!(has_reason(
        &deleted,
        "changed file not present in indexed project (deleted or renamed): src/deleted/Gone.gd"
    ));

    let project = select_json(&root, &[], &["project.godot"]);
    assert_run_all(&project);
    assert!(has_reason(
        &project,
        "project.godot changed (global configuration)"
    ));
}

#[test]
fn uid_import_and_project_uid_rules() {
    let uid_root = fixture("uid_import");
    let graph = graph_json(&uid_root, &[]);
    assert_eq!(
        graph["uid_map"]["uid://targetuid"],
        Value::String("src/uid/Target.gd".to_string())
    );
    assert_eq!(
        graph["uid_map"]["uid://heroimage"],
        Value::String("assets/hero.png".to_string())
    );

    let target = select_json(&uid_root, &[], &["src/uid/Target.gd"]);
    assert_eq!(target["run_all"], Value::Bool(false));
    let selected = string_array(&target, "selected_tests");
    assert!(selected.contains(&"tests/gdunit/test_load_consumer.gd".to_string()));
    assert!(selected.contains(&"tests/gdunit/test_extends_consumer.gd".to_string()));
    assert!(!selected.contains(&"tests/gdunit/test_uid_example.gd".to_string()));

    let image = select_json(&uid_root, &[], &["assets/hero.png"]);
    assert_eq!(image["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&image, "selected_tests"),
        vec!["tests/gdunit/test_hero_image.gd"]
    );

    let unresolved = fixture("unresolved_uid");
    let broken = select_json(&unresolved, &[], &["src/uid/BrokenRef.gd"]);
    assert_run_all(&broken);
    assert!(has_reason(
        &broken,
        "unresolved uid reference in file: src/uid/BrokenRef.gd (uid://missinguid)"
    ));

    let ambiguous = fixture("ambiguous_uid");
    let ambiguous_change = select_json(&ambiguous, &[], &["src/unrelated.gd"]);
    assert_run_all(&ambiguous_change);
    assert!(has_reason(
        &ambiguous_change,
        "unresolved uid reference in test-reachable file: src/loader/Loader.gd (uid://dupuid)"
    ));

    let missing_proj = fixture("project_uid_missing");
    assert_run_all(&select_json(&missing_proj, &[], &["docs/notes.md"]));

    let ambig_proj = fixture("project_uid_ambiguous");
    assert_run_all(&select_json(&ambig_proj, &[], &["docs/notes.md"]));

    let main_scene = fixture("project_uid_main_scene");
    let gameplay = select_json(&main_scene, &[], &["src/gameplay/Gameplay.gd"]);
    assert_eq!(gameplay["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&gameplay, "selected_tests"),
        vec!["tests/gdunit/test_gameplay.gd"]
    );
    assert_run_all(&select_json(&main_scene, &[], &["src/main/Main.tscn"]));

    let closure_uid = fixture("global_closure_uid");
    let closure_uid_res = select_json(&closure_uid, &[], &["docs/notes.md"]);
    assert_run_all(&closure_uid_res);
    assert!(has_reason(
        &closure_uid_res,
        "unresolved uid reference in global dependency closure: src/autoload/Plugin.gd (uid://missinguid)"
    ));

    let closure_parse = fixture("global_closure_parse");
    let closure_parse_res = select_json(&closure_parse, &[], &["docs/notes.md"]);
    assert_run_all(&closure_parse_res);
    assert!(has_reason(
        &closure_parse_res,
        "parse error in global dependency closure: src/main/Broken.gd"
    ));
}

#[test]
fn test_discovery_traversal_cycles_determinism_and_schema() {
    let root = fixture("traversal");
    let graph = graph_json(&root, &[]);
    let graph_keys: BTreeSet<&str> = graph
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let expected_graph_keys: BTreeSet<&str> = [
        "config",
        "uid_map",
        "class_map",
        "forward_deps",
        "reverse_deps",
        "tests",
        "parse_error_files",
        "dynamic_load_files",
        "indexed_files",
    ]
    .into_iter()
    .collect();
    assert_eq!(graph_keys, expected_graph_keys);

    let root_tests = select_json_with_tests_dir(&root, ".", &[], &["src/cycle/B.gd"]);
    assert_eq!(root_tests["run_all"], Value::Bool(false));
    assert_eq!(root_tests["total_tests"], serde_json::json!(3));
    assert_eq!(
        string_array(&root_tests, "selected_tests"),
        vec![
            "tests/gdunit/integration/deep/test_deep.gd",
            "tests/gdunit/unit/test_nested.gd",
        ]
    );

    let ordered_a = select_json(&root, &[], &["src/cycle/B.gd", "src/cycle/A.gd"]);
    let ordered_b = select_json(&root, &[], &["src/cycle/A.gd", "src/cycle/B.gd"]);
    assert_eq!(ordered_a, ordered_b);
    assert_eq!(
        string_array(&ordered_a, "changed_files"),
        vec!["src/cycle/A.gd", "src/cycle/B.gd"]
    );

    let pattern = select_json(&root, &["--test-pattern", "spec_*.gd"], &["src/cycle/A.gd"]);
    assert_eq!(pattern["total_tests"], serde_json::json!(1));
    assert!(string_array(&pattern, "selected_tests").is_empty());
}

#[test]
fn git_rename_reports_deleted_path_and_falls_back() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "project.godot", "config_version=5\n");
    write_file(root, "src/a.gd", "extends Node\n");
    write_file(root, "tests/gdunit/test_a.gd", "extends Node\n");

    let git = |args: &[&str]| {
        let status = Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git args failed: {args:?}");
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test User"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    git(&["mv", "src/a.gd", "src/b.gd"]);
    git(&["commit", "-q", "-am", "rename"]);

    let output = run_gdselect(&[
        "select".to_string(),
        "--root".to_string(),
        fixture_str(root),
        "--tests-dir".to_string(),
        "tests/gdunit".to_string(),
        "--base".to_string(),
        "HEAD~1".to_string(),
        "--head".to_string(),
        "HEAD".to_string(),
        "--format".to_string(),
        "json".to_string(),
    ]);
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_select_schema(&value);
    assert_run_all(&value);
    assert!(has_reason(
        &value,
        "changed file not present in indexed project (deleted or renamed): src/a.gd"
    ));
}

#[test]
fn string_escapes_format_percent_cast_comments_and_triple_strings() {
    let escaped = fixture("escaped_path");
    let escaped_res = select_json(&escaped, &[], &["src/data/EscapedTarget.tres"]);
    assert_eq!(escaped_res["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&escaped_res, "selected_tests"),
        vec!["tests/gdunit/test_escaped.gd"]
    );

    let invalid = fixture("invalid_escape");
    let invalid_default = select_json(&invalid, &[], &["docs/notes.md"]);
    assert_eq!(invalid_default["run_all"], Value::Bool(false));
    let invalid_strict = select_json(&invalid, &["--strict-fallback"], &["docs/notes.md"]);
    assert_run_all(&invalid_strict);
    assert!(has_reason(
        &invalid_strict,
        "dynamic load target unresolved in test-reachable file: src/loader/InvalidEscapeLoader.gd"
    ));
    let invalid_edit = select_json(&invalid, &[], &["src/loader/InvalidEscapeLoader.gd"]);
    assert_run_all(&invalid_edit);
    assert!(has_reason(
        &invalid_edit,
        "dynamic load target unresolved: src/loader/InvalidEscapeLoader.gd"
    ));

    let percent = fixture("format_percent");
    let pct_hit = select_json(&percent, &[], &["data/100%/tile.tres"]);
    assert_eq!(pct_hit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&pct_hit, "selected_tests"),
        vec!["tests/gdunit/test_percent.gd"]
    );
    let pct_miss = select_json(&percent, &[], &["data/1000/other.tres"]);
    assert_eq!(pct_miss["run_all"], Value::Bool(false));
    assert!(string_array(&pct_miss, "selected_tests").is_empty());

    let cast_root = fixture("exact_cast");
    let cast_hit = select_json(&cast_root, &[], &["src/data/ExactTarget.tres"]);
    assert_eq!(cast_hit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&cast_hit, "selected_tests"),
        vec!["tests/gdunit/test_exact_cast.gd"]
    );
    let cast_miss = select_json(&cast_root, &[], &["src/other/Other.gd"]);
    assert_eq!(cast_miss["run_all"], Value::Bool(false));
    assert!(string_array(&cast_miss, "selected_tests").is_empty());

    let comment_root = fixture("comment_argument");
    let comment_graph = graph_json(&comment_root, &[]);
    assert!(comment_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!string_array(&comment_graph, "dynamic_load_files")
        .contains(&"src/loader/Loader.gd".to_string()));
    let comment_hit = select_json(&comment_root, &[], &["src/data/CommentTarget.tres"]);
    assert_eq!(comment_hit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&comment_hit, "selected_tests"),
        vec!["tests/gdunit/test_comment.gd"]
    );

    let triple_root = fixture("triple_strings");
    // `var broad` in triple_strings is conservatively opaque: untouched unrelated change prunes
    // in default mode, while --strict-fallback and editing Loader.gd force run_all.
    let triple_default = select_json(&triple_root, &[], &["src/data/Unrelated.tres"]);
    assert_eq!(triple_default["run_all"], Value::Bool(false));
    let triple_strict = select_json(
        &triple_root,
        &["--strict-fallback"],
        &["src/data/Unrelated.tres"],
    );
    assert_run_all(&triple_strict);
    assert!(has_reason(
        &triple_strict,
        "dynamic load target unresolved in test-reachable file: src/loader/Loader.gd"
    ));
    let triple_edit = select_json(&triple_root, &[], &["src/loader/Loader.gd"]);
    assert_run_all(&triple_edit);
}

#[test]
fn resource_syntax_comments_boundaries_and_header_quotes() {
    let syntax = fixture("resource_syntax_edges");
    let syntax_graph = graph_json(&syntax, &[]);
    assert!(syntax_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        syntax_graph["forward_deps"]["triple.tres"],
        serde_json::json!(["src/a.tres"])
    );
    assert_eq!(
        syntax_graph["forward_deps"]["comment.tres"],
        serde_json::json!(["src/b.tres"])
    );

    let semi_raw = fixture("resource_semicolon_raw");
    let semi_graph = graph_json(&semi_raw, &[]);
    assert!(semi_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        semi_graph["forward_deps"]["semicolon.tres"],
        serde_json::json!(["src/semi.tres"])
    );
    assert_eq!(
        semi_graph["forward_deps"]["raw_edge.tres"],
        serde_json::json!(["src/raw.tres"])
    );

    let raw_comment = fixture("resource_raw_comment");
    let raw_graph = graph_json(&raw_comment, &[]);
    assert_eq!(
        raw_graph["forward_deps"]["src/sample.tres"],
        serde_json::json!(["src/real.tres"])
    );

    let prop_comment = fixture("resource_property_comments");
    let prop_graph = graph_json(&prop_comment, &[]);
    assert_eq!(
        prop_graph["forward_deps"]["src/sample.tscn"],
        serde_json::json!(["src/real.tres"])
    );

    let line_scan = fixture("line_scan_comments");
    let line_graph = graph_json(&line_scan, &[]);
    assert!(line_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());

    let attr_boundary = fixture("resource_attr_boundary");
    let attr_graph = graph_json(&attr_boundary, &[]);
    assert_eq!(
        attr_graph["uid_map"]["uid://realuid"],
        Value::String("src/sample.tscn".to_string())
    );
    assert!(attr_graph["uid_map"].get("uid://fakeuid").is_none());

    let ext_boundary = fixture("sixth_extresource_boundary");
    let ext_graph = graph_json(&ext_boundary, &[]);
    assert!(ext_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());
    let ext_default = select_json(&ext_boundary, &[], &["docs/notes.md"]);
    assert_eq!(ext_default["run_all"], Value::Bool(false));
    let ext_strict = select_json(&ext_boundary, &["--strict-fallback"], &["docs/notes.md"]);
    assert_run_all(&ext_strict);
    assert!(has_reason(
        &ext_strict,
        "dynamic load target unresolved in test-reachable file: src/loader/Loader.gd"
    ));

    let multiline = fixture("sixth_property_array_multiline");
    let multiline_graph = graph_json(&multiline, &[]);
    assert!(multiline_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());

    let whitespace = fixture("sixth_whitespace_attrs");
    let ws_graph = graph_json(&whitespace, &[]);
    assert_eq!(
        ws_graph["uid_map"]["uid://space_scene"],
        Value::String("src/sample.tscn".to_string())
    );

    let triple_esc = fixture("sixth_resource_triple_escape");
    let triple_graph = graph_json(&triple_esc, &[]);
    assert!(triple_graph["parse_error_files"]
        .as_array()
        .unwrap()
        .is_empty());

    let bad_single = fixture("sixth_resource_single_quote");
    let bad_graph = graph_json(&bad_single, &[]);
    assert_eq!(
        bad_graph["parse_error_files"],
        serde_json::json!(["src/sample.tscn"])
    );

    // Double-quoted values containing `='` must not be misread as single-quoted header attrs.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "project.godot", "config_version=5\n");
    write_file(
        root,
        "src/ok.tscn",
        "[gd_scene format=3]\n[ext_resource type=\"Script\" path=\"res://src/a='b'.tres\" id=\"1\"]\n",
    );
    write_file(
        root,
        "src/bad_escaped.tscn",
        "[gd_scene format=3]\n[ext_resource type=\"Script\" path=\"res://src/ends\\\\\" note='bad']\n",
    );
    write_file(
        root,
        "src/bad_single.tscn",
        "[gd_scene format=3 note='bad']\n",
    );
    let q_graph = graph_json(root, &[]);
    let errs = string_array(&q_graph, "parse_error_files");
    assert!(
        !errs.contains(&"src/ok.tscn".to_string()),
        "ok.tscn: {errs:?}"
    );
    assert!(
        errs.contains(&"src/bad_escaped.tscn".to_string()),
        "bad_escaped.tscn: {errs:?}"
    );
    assert!(
        errs.contains(&"src/bad_single.tscn".to_string()),
        "bad_single.tscn: {errs:?}"
    );
}

#[test]
fn top_level_declarations_shadow_class_autoload_and_resourceloader() {
    let cases: &[(&str, &str)] = &[
        ("var_shared", "var Shared\nfunc f(): return load(Shared.PATH)\n"),
        (
            "static_var_shared",
            "static var Shared\nfunc f(): return load(Shared.PATH)\n",
        ),
        (
            "signal_shared",
            "signal Shared\nfunc f(): return load(Shared.PATH)\n",
        ),
        (
            "named_enum_shared",
            "enum Shared { A }\nfunc f(): return load(Shared.PATH)\n",
        ),
        (
            "unnamed_enum_shared",
            "enum { Shared }\nfunc f(): return load(Shared.PATH)\n",
        ),
        (
            "inner_class_shared",
            "class Shared:\n\tpass\nfunc f(): return load(Shared.PATH)\n",
        ),
        (
            "func_shared",
            "func Shared(): pass\nfunc f(): return load(Shared.PATH)\n",
        ),
        (
            "const_dict_shared",
            "const Shared := {\"PATH\": \"res://data/real.tres\"}\nfunc f(): return load(Shared.PATH)\n",
        ),
        ("var_autoload", "var Cfg\nfunc f(): return load(Cfg.PATH)\n"),
        (
            "const_dict_autoload",
            "const Cfg := {\"PATH\": \"res://data/real.tres\"}\nfunc f(): return load(Cfg.PATH)\n",
        ),
        (
            "shadowed_resourceloader_alias",
            "var ResourceLoader\nconst RL := ResourceLoader\nfunc f(): return RL.load_threaded_request(\"res://data/real.tres\")\n",
        ),
    ];

    for (name, script) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(
            root,
            "project.godot",
            "config_version=5\n\n[autoload]\nCfg=\"*res://src/Cfg.gd\"\n",
        );
        write_file(
            root,
            "src/Shared.gd",
            "class_name Shared\nextends RefCounted\nconst PATH := \"res://data/wrong.tres\"\n",
        );
        write_file(
            root,
            "src/Cfg.gd",
            "extends Node\nconst PATH := \"res://data/wrong.tres\"\n",
        );
        write_file(
            root,
            "data/wrong.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(
            root,
            "data/real.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(root, "src/L.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let graph = graph_json(root, &[]);
        assert!(
            graph["parse_error_files"].as_array().unwrap().is_empty(),
            "{name}: unexpected parse errors {:?}",
            graph["parse_error_files"]
        );

        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected opaque dynamic fallback when loader edited, got {:?}",
            loader_edit["fallback_reasons"]
        );
    }
}

#[test]
fn match_pattern_bindings_shadow_consts_and_restore_after_arm() {
    for (name, body) in [
        (
            "direct_pattern",
            "func f(x):\n\tmatch x:\n\t\tvar P:\n\t\t\treturn load(P)\n",
        ),
        (
            "array_pattern",
            "func f(x):\n\tmatch x:\n\t\t[var P]:\n\t\t\treturn load(P)\n",
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "data/safe.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(
            root,
            "src/L.gd",
            &format!("extends Node\nconst P := \"res://data/safe.tres\"\n{body}"),
        );
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: match pattern binding must shadow const P, got {:?}",
            loader_edit["fallback_reasons"]
        );
    }

    // Outside the shadowed match arm, const P still resolves bounded without run_all.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "project.godot", "config_version=5\n");
    write_file(
        root,
        "data/safe.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "src/L.gd",
        "extends Node\nconst P := \"res://data/safe.tres\"\nfunc f(x):\n\tmatch x:\n\t\tvar P:\n\t\t\tprint(P)\n\treturn load(P)\n",
    );
    write_file(
        root,
        "tests/gdunit/test_l.gd",
        "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
    );
    write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");
    let res = select_json(root, &[], &["data/safe.tres"]);
    assert_eq!(res["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&res, "selected_tests"),
        vec!["tests/gdunit/test_l.gd"]
    );
}

#[test]
fn chained_attribute_threaded_loads_are_detected_opaque() {
    for (name, expr) in [
        (
            "call_chain_request",
            "self.get_rl().load_threaded_request(p)",
        ),
        ("field_chain_get", "holder.rl.load_threaded_get(p)"),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "src/L.gd",
            &format!("extends Node\nvar holder\nfunc get_rl(): return ResourceLoader\nfunc f(p):\n\treturn {expr}\n"),
        );
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let graph = graph_json(root, &[]);
        assert!(
            string_array(&graph, "dynamic_load_files").contains(&"src/L.gd".to_string()),
            "{name}: expected src/L.gd in dynamic_load_files, got {:?}",
            graph["dynamic_load_files"]
        );

        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected unresolved dynamic fallback, got {:?}",
            loader_edit["fallback_reasons"]
        );
    }

    // Chained `.instantiate()` after static ResourceLoader.load stays static.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "project.godot", "config_version=5\n");
    write_file(
        root,
        "data/ok.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "src/S.gd",
        "extends Node\nfunc f(): return ResourceLoader.load(\"res://data/ok.tres\").instantiate()\n",
    );
    write_file(
        root,
        "tests/gdunit/test_s.gd",
        "extends Node\nconst S := preload(\"res://src/S.gd\")\n",
    );
    let graph = graph_json(root, &[]);
    assert!(graph["dynamic_load_files"].as_array().unwrap().is_empty());
}

#[test]
fn duplicate_class_name_const_lookup_is_opaque() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "project.godot", "config_version=5\n");
    write_file(
        root,
        "src/A.gd",
        "class_name Dup\nextends RefCounted\nconst PATH := \"res://data/a.tres\"\n",
    );
    write_file(
        root,
        "src/B.gd",
        "class_name Dup\nextends RefCounted\nconst PATH := \"res://data/b.tres\"\n",
    );
    write_file(
        root,
        "data/a.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/b.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "src/L.gd",
        "extends Node\nfunc f(): return load(Dup.PATH)\n",
    );
    write_file(
        root,
        "tests/gdunit/test_l.gd",
        "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
    );
    write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

    let loader_edit = select_json(root, &[], &["src/L.gd"]);
    assert_run_all(&loader_edit);
    assert!(has_reason(
        &loader_edit,
        "dynamic load target unresolved: src/L.gd"
    ));
}

#[test]
fn path_join_with_absolute_or_scheme_child_is_opaque() {
    let cases: &[(&str, &str)] = &[
        (
            "res_scheme_child",
            "const D := \"res://data/dir\"\nconst C := \"res://\" + \"data/other.tres\"\nfunc f(): return load(D.path_join(C))\n",
        ),
        (
            "uid_scheme_child",
            "const D := \"res://data/dir\"\nconst C := \"uid://\" + \"otheruid\"\nfunc f(): return load(D.path_join(C))\n",
        ),
        (
            "user_scheme_child",
            "const D := \"res://data/dir\"\nconst C := \"user://\" + \"other.tres\"\nfunc f(): return load(D.path_join(C))\n",
        ),
        (
            "res_scheme_prefix_child",
            "const D := \"res://data/dir\"\nconst P := \"res://\" + \"data/%s.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "backslash_child",
            "const D := \"res://data/dir\"\nconst C := \"\\\\data\\\\other.tres\"\nfunc f(): return load(D.path_join(C))\n",
        ),
        (
            "leading_slash_child",
            "const D := \"res://data/dir\"\nconst C := \"/data/other.tres\"\nfunc f(): return load(D.path_join(C))\n",
        ),
        (
            "prefix_base_with_scheme_child",
            "const P := \"res://data/dir/%s\"\nconst C := \"res://\" + \"data/other.tres\"\nfunc f(x): return load((P % x).path_join(C))\n",
        ),
    ];

    for (name, script) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "data/other.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(
            root,
            "data/dir/rel.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(root, "src/L.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let graph = graph_json(root, &[]);
        if let Some(deps) = graph["forward_deps"]["src/L.gd"].as_array() {
            assert!(
                deps.iter()
                    .all(|v| !v.as_str().unwrap_or("").contains("data/dir/res:")),
                "{name}: produced bogus concatenated path in {deps:?}"
            );
            assert!(
                deps.iter()
                    .all(|v| !v.as_str().unwrap_or("").contains("data/dir/uid:")),
                "{name}: produced bogus concatenated uid path in {deps:?}"
            );
            assert!(
                deps.iter()
                    .all(|v| !v.as_str().unwrap_or("").contains("data/dir/user:")),
                "{name}: produced bogus concatenated user path in {deps:?}"
            );
        }

        // Editing loader always falls back in default mode.
        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected unresolved dynamic fallback on loader edit, got {:?}",
            loader_edit["fallback_reasons"]
        );

        // Strict fallback forces run_all on target edits too.
        let target_strict = select_json(root, &["--strict-fallback"], &["data/other.tres"]);
        assert_run_all(&target_strict);
        assert!(
            has_reason(
                &target_strict,
                "dynamic load target unresolved in test-reachable file: src/L.gd"
            ),
            "{name}: expected strict fallback on target edit, got {:?}",
            target_strict["fallback_reasons"]
        );

        // Default mode prunes untouched loader on unrelated target edit.
        let target_default = select_json(root, &[], &["data/other.tres"]);
        assert_eq!(target_default["run_all"], Value::Bool(false), "{name}");
    }

    // Control: fully static relative child resolves exact; runtime arg `name` is opaque (no prefix widening).
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(root, "project.godot", "config_version=5\n");
    write_file(
        root,
        "data/dir/rel.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/dir/dyn.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "data/dir_sibling/miss.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        root,
        "src/Rel.gd",
        "extends Node\nconst D := \"res://data/dir\"\nconst C := \"rel.tres\"\nfunc f(): return load(D.path_join(C))\n",
    );
    write_file(
        root,
        "src/Dir.gd",
        "extends Node\nconst D := \"res://data/dir\"\nfunc f(name): return load(D.path_join(name))\n",
    );
    write_file(
        root,
        "tests/gdunit/test_rel.gd",
        "extends Node\nconst Rel := preload(\"res://src/Rel.gd\")\n",
    );
    write_file(
        root,
        "tests/gdunit/test_dir.gd",
        "extends Node\nconst Dir := preload(\"res://src/Dir.gd\")\n",
    );

    let rel_hit = select_json(root, &[], &["data/dir/rel.tres"]);
    assert_eq!(rel_hit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&rel_hit, "selected_tests"),
        vec!["tests/gdunit/test_rel.gd"]
    );
    let dir_edit = select_json(root, &[], &["src/Dir.gd"]);
    assert_run_all(&dir_edit);
    assert!(has_reason(
        &dir_edit,
        "dynamic load target unresolved: src/Dir.gd"
    ));
    let dyn_strict = select_json(root, &["--strict-fallback"], &["data/dir/dyn.tres"]);
    assert_run_all(&dyn_strict);
    assert!(has_reason(
        &dyn_strict,
        "dynamic load target unresolved in test-reachable file: src/Dir.gd"
    ));
    let sibling_miss = select_json(root, &[], &["data/dir_sibling/miss.tres"]);
    assert_eq!(sibling_miss["run_all"], Value::Bool(false));
    assert!(string_array(&sibling_miss, "selected_tests").is_empty());
}

#[test]
fn format_and_path_join_unsafe_cases_stay_opaque_soundly() {
    let cases: &[(&str, &str)] = &[
        // Blocking 1: unsafe format templates passed into D.path_join(...)
        (
            "b1_res_empty_prefix",
            "const D := \"res://data/dir\"\nconst P := \"res://%s/other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_uid_format",
            "const D := \"res://data/dir\"\nconst P := \"uid://%s\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_user_format",
            "const D := \"res://data/dir\"\nconst P := \"user://%s/other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_leading_slash_format",
            "const D := \"res://data/dir\"\nconst P := \"/%s/other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_leading_backslash_format",
            "const D := \"res://data/dir\"\nconst P := \"\\\\%s\\\\other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_res_missing_colon_format",
            "const D := \"res://data/dir\"\nconst P := \"res%s//other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_res_single_slash_format",
            "const D := \"res://data/dir\"\nconst P := \"res:/%s/other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_relative_dotdot_format",
            "const D := \"res://data/dir\"\nconst P := \"sub/%s/../../other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_bare_dotdot_format",
            "const D := \"res://data/dir\"\nconst P := \"%s/../../other.tres\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        (
            "b1_scheme_breakout_format",
            "const D := \"res://data/dir\"\nconst P := \"%s://%s\"\nfunc f(x): return load(D.path_join(P % x))\n",
        ),
        // Blocking 2: Prefix base with static `..` child
        (
            "b2_prefix_literal_dotdot",
            "const P := \"res://data/dir/%s\"\nfunc f(x): return load((P % x).path_join(\"../../other.tres\"))\n",
        ),
        (
            "b2_prefix_concat_dotdot",
            "const B := \"res://data/dir/%s\"\nconst REL := \"../\" + \"../other.tres\"\nfunc f(x): return load((B % x).path_join(REL))\n",
        ),
        // Blocking 3: static `..` hidden in suffix after `%` specifier
        (
            "b3_suffix_dotdot_single_concat",
            "const P := \"res://data/dir/%s/../../\" + \"other.tres\"\nfunc f(x): return load(P % x)\n",
        ),
        (
            "b3_suffix_dotdot_split_concat",
            "const P := \"res://data/dir/\" + \"%s/../../\" + \"other.tres\"\nfunc f(x): return load(P % x)\n",
        ),
        // Windows drive-letter children
        (
            "windows_drive_slash",
            "const D := \"res://data/dir\"\nconst C := \"C:/data/other.tres\"\nfunc f(): return load(D.path_join(C))\n",
        ),
        (
            "windows_drive_backslash",
            "const D := \"res://data/dir\"\nconst C := \"C:\\\\data\\\\other.tres\"\nfunc f(): return load(D.path_join(C))\n",
        ),
    ];

    for (name, script) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "data/other.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(root, "src/L.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected opaque unresolved dynamic fallback on loader edit, got {:?}",
            loader_edit["fallback_reasons"]
        );

        let target_strict = select_json(root, &["--strict-fallback"], &["data/other.tres"]);
        assert_run_all(&target_strict);
        assert!(
            has_reason(
                &target_strict,
                "dynamic load target unresolved in test-reachable file: src/L.gd"
            ),
            "{name}: expected strict fallback on target edit, got {:?}",
            target_strict["fallback_reasons"]
        );

        let target_default = select_json(root, &[], &["data/other.tres"]);
        assert_eq!(target_default["run_all"], Value::Bool(false), "{name}");
    }

    // Duplicate class_name colliding with an autoload name must stay opaque (no autoload fallback).
    let dup = TempDir::new().unwrap();
    let droot = dup.path();
    write_file(
        droot,
        "project.godot",
        "config_version=5\n\n[autoload]\nDup=\"*res://src/Auto.gd\"\n",
    );
    write_file(
        droot,
        "src/Auto.gd",
        "extends Node\nconst PATH := \"res://data/auto.tres\"\n",
    );
    write_file(
        droot,
        "src/A.gd",
        "class_name Dup\nextends RefCounted\nconst PATH := \"res://data/a.tres\"\n",
    );
    write_file(
        droot,
        "src/B.gd",
        "class_name Dup\nextends RefCounted\nconst PATH := \"res://data/b.tres\"\n",
    );
    write_file(
        droot,
        "data/auto.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        droot,
        "src/L.gd",
        "extends Node\nfunc f(): return load(Dup.PATH)\n",
    );
    write_file(
        droot,
        "tests/gdunit/test_l.gd",
        "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
    );
    write_file(droot, "tests/gdunit/test_other.gd", "extends Node\n");
    let dup_res = select_json(droot, &[], &["src/L.gd"]);
    assert_run_all(&dup_res);
    assert!(has_reason(
        &dup_res,
        "dynamic load target unresolved: src/L.gd"
    ));

    // Safe controls: fully static `%` with `%%`, `%s`, `%d`, relative path_join, and plain uid://.
    let ok = TempDir::new().unwrap();
    let oroot = ok.path();
    write_file(oroot, "project.godot", "config_version=5\n");
    write_file(
        oroot,
        "data/100%/tile.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        oroot,
        "data/sub/ok.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        oroot,
        "data/item_3.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        oroot,
        "data/plain.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(oroot, "data/plain.tres.uid", "uid://plainok\n");
    write_file(
        oroot,
        "src/Safe.gd",
        r#"extends Node
const NAME := "tile"
const SUB := "sub"
const IDX := 3
const P1 := "res://data/100%%/%s.tres"
const P2 := "res://data/%s/ok.tres"
const P3 := "res://data/item_%d.tres"
const D := "res://data/sub"
func f():
    load(P1 % NAME)
    load(P2 % SUB)
    load(P3 % IDX)
    load(D.path_join("ok.tres"))
    load("uid://plainok")
"#,
    );
    write_file(
        oroot,
        "tests/gdunit/test_safe.gd",
        "extends Node\nconst Safe := preload(\"res://src/Safe.gd\")\n",
    );
    write_file(oroot, "tests/gdunit/test_other.gd", "extends Node\n");

    let safe_edit = select_json(oroot, &[], &["src/Safe.gd"]);
    assert_eq!(safe_edit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&safe_edit, "selected_tests"),
        vec!["tests/gdunit/test_safe.gd"]
    );
    for hit in [
        "data/100%/tile.tres",
        "data/sub/ok.tres",
        "data/item_3.tres",
        "data/plain.tres",
    ] {
        let res = select_json(oroot, &[], &[hit]);
        assert_eq!(res["run_all"], Value::Bool(false), "{hit}");
        assert_eq!(
            string_array(&res, "selected_tests"),
            vec!["tests/gdunit/test_safe.gd"],
            "{hit}"
        );
    }

    // Runtime `%` and runtime `.path_join` arguments must now be opaque (no prefix widening).
    for (name, script) in [
        (
            "runtime_pct_arg",
            "const P := \"res://data/100%%/%s.tres\"\nfunc f(x): return load(P % x)\n",
        ),
        (
            "runtime_path_join_arg",
            "const D := \"res://data/sub\"\nfunc f(x): return load(D.path_join(x))\n",
        ),
    ] {
        let rt = TempDir::new().unwrap();
        let rroot = rt.path();
        write_file(rroot, "project.godot", "config_version=5\n");
        write_file(rroot, "src/R.gd", &format!("extends Node\n{script}"));
        write_file(
            rroot,
            "tests/gdunit/test_r.gd",
            "extends Node\nconst R := preload(\"res://src/R.gd\")\n",
        );
        write_file(rroot, "tests/gdunit/test_other.gd", "extends Node\n");
        let edit = select_json(rroot, &[], &["src/R.gd"]);
        assert_run_all(&edit);
        assert!(
            has_reason(&edit, "dynamic load target unresolved: src/R.gd"),
            "{name}: expected opaque unresolved dynamic fallback"
        );
    }
}

#[test]
fn allowlist_opaque_unsafe_blocks_b1_through_b4_and_nonblocking_edges() {
    let cases: &[(&str, &str)] = &[
        // B1: compound `+` involving prefix/opaque/scheme/parent/drive inside path_join
        (
            "b1_plus_res_var",
            "const D := \"res://data/dir\"\nfunc f(x): return load(D.path_join(\"res://data/\" + x))\n",
        ),
        (
            "b1_plus_prefix_dotdot",
            "const D := \"res://data/dir\"\nconst P := \"res://data/dir/%s\"\nfunc f(x): return load(D.path_join((P % x) + \"/../../other.tres\"))\n",
        ),
        (
            "b1_plus_uid_var",
            "const D := \"res://data/dir\"\nfunc f(x): return load(D.path_join(\"uid://\" + x))\n",
        ),
        (
            "b1_plus_user_var",
            "const D := \"res://data/dir\"\nfunc f(x): return load(D.path_join(\"user://\" + x))\n",
        ),
        (
            "b1_plus_slash_var",
            "const D := \"res://data/dir\"\nfunc f(x): return load(D.path_join(\"/\" + x))\n",
        ),
        (
            "b1_plus_drive_var",
            "const D := \"res://data/dir\"\nfunc f(x): return load(D.path_join(\"C:/\" + x))\n",
        ),
        (
            "b1_plus_dotdot_var",
            "const D := \"res://data/dir\"\nfunc f(x): return load(D.path_join(\"../\" + x))\n",
        ),
        // B2: `%` RHS inspection
        (
            "b2_pct_rhs_dotdot_str",
            "const P := \"res://data/dir/%s\"\nfunc f(): return load(P % \"../../other.tres\")\n",
        ),
        (
            "b2_pct_rhs_dotdot_array",
            "const P2 := \"res://data/dir/%s/%s\"\nfunc f(): return load(P2 % [\"a\", \"../../../other.tres\"])\n",
        ),
        (
            "b2_pct_rhs_const_binding",
            "const R := \"res://data/dir/%s\" % \"../../other.tres\"\nfunc f(): return load(R)\n",
        ),
        // B3: placeholder-boundary `..` when placeholders expand empty
        (
            "b3_dot_spec_dot",
            "const P := \"res://data/dir/.%s./other.tres\"\nfunc f(x): return load(P % x)\n",
        ),
        (
            "b3_sub_dot_spec_dot",
            "const P := \"res://data/dir/sub/.%s./other.tres\"\nfunc f(x): return load(P % x)\n",
        ),
        (
            "b3_spec_dot_spec_dot",
            "const P := \"res://data/dir/%s.%s./other.tres\"\nfunc f(x): return load(P % x)\n",
        ),
        // B4: allow-list evaluator failure modes inside D.path_join(...)
        (
            "b4_shadowed_const_dict",
            "const D := \"res://data/dir\"\nconst Shared := {\"PATH\": \"../../other.tres\"}\nfunc f(): return load(D.path_join(Shared.PATH))\n",
        ),
        (
            "b4_cyclic_consts",
            "const D := \"res://data/dir\"\nconst A := B\nconst B := A\nfunc f(): return load(D.path_join(A))\n",
        ),
        // Non-blocking: Windows drive-relative path
        (
            "nb_windows_drive_relative",
            "const D := \"res://data/dir\"\nfunc f(): return load(D.path_join(\"C:other.tres\"))\n",
        ),
    ];

    for (name, script) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "data/other.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(root, "src/L.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected opaque unresolved dynamic fallback on loader edit, got {:?}",
            loader_edit["fallback_reasons"]
        );

        let target_strict = select_json(root, &["--strict-fallback"], &["data/other.tres"]);
        assert_run_all(&target_strict);
        assert!(
            has_reason(
                &target_strict,
                "dynamic load target unresolved in test-reachable file: src/L.gd"
            ),
            "{name}: expected strict fallback on target edit, got {:?}",
            target_strict["fallback_reasons"]
        );
    }

    // B4: deep const chain (>32) ending in `../../other.tres` must be OpaqueUnsafe inside path_join.
    let deep = TempDir::new().unwrap();
    let droot = deep.path();
    write_file(droot, "project.godot", "config_version=5\n");
    write_file(
        droot,
        "data/other.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    let mut chain = String::from("extends Node\nconst D := \"res://data/dir\"\n");
    chain.push_str("const C0 := \"../../other.tres\"\n");
    for i in 1..=36 {
        chain.push_str(&format!("const C{i} := C{}\n", i - 1));
    }
    chain.push_str("func f(): return load(D.path_join(C36))\n");
    write_file(droot, "src/L.gd", &chain);
    write_file(
        droot,
        "tests/gdunit/test_l.gd",
        "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
    );
    write_file(droot, "tests/gdunit/test_other.gd", "extends Node\n");
    let deep_edit = select_json(droot, &[], &["src/L.gd"]);
    assert_run_all(&deep_edit);
    assert!(has_reason(
        &deep_edit,
        "dynamic load target unresolved: src/L.gd"
    ));

    // Non-blocking: parenthesized `(ResourceLoader).load(p)` must be detected as dynamic load.
    let paren = TempDir::new().unwrap();
    let proot = paren.path();
    write_file(proot, "project.godot", "config_version=5\n");
    write_file(
        proot,
        "src/L.gd",
        "extends Node\nfunc f(p): return (ResourceLoader).load(p)\n",
    );
    write_file(
        proot,
        "tests/gdunit/test_l.gd",
        "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
    );
    write_file(proot, "tests/gdunit/test_other.gd", "extends Node\n");
    let pgraph = graph_json(proot, &[]);
    assert!(string_array(&pgraph, "dynamic_load_files").contains(&"src/L.gd".to_string()));
    let pedit = select_json(proot, &[], &["src/L.gd"]);
    assert_run_all(&pedit);
    assert!(has_reason(
        &pedit,
        "dynamic load target unresolved: src/L.gd"
    ));

    // Non-blocking: single class_name colliding with autoload name must stay opaque.
    let collide = TempDir::new().unwrap();
    let croot = collide.path();
    write_file(
        croot,
        "project.godot",
        "config_version=5\n\n[autoload]\nShared=\"*res://src/Auto.gd\"\n",
    );
    write_file(
        croot,
        "src/Auto.gd",
        "extends Node\nconst PATH := \"res://data/auto.tres\"\n",
    );
    write_file(
        croot,
        "src/Cls.gd",
        "class_name Shared\nextends RefCounted\nconst PATH := \"res://data/cls.tres\"\n",
    );
    write_file(
        croot,
        "data/cls.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        croot,
        "src/L.gd",
        "extends Node\nfunc f(): return load(Shared.PATH)\n",
    );
    write_file(
        croot,
        "tests/gdunit/test_l.gd",
        "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
    );
    write_file(croot, "tests/gdunit/test_other.gd", "extends Node\n");
    let cedit = select_json(croot, &[], &["src/L.gd"]);
    assert_run_all(&cedit);
    assert!(has_reason(
        &cedit,
        "dynamic load target unresolved: src/L.gd"
    ));
}

#[test]
fn lexical_const_shadowing_and_format_d_i_rules() {
    let shadowed_cases: &[(&str, &str)] = &[
        (
            "inner_method_shadows_outer",
            "const DIR := \"res://data/\"\nconst A := DIR + \"outer.tres\"\nclass Inner:\n\tconst B := A\n\tfunc f():\n\t\tconst A := DIR + \"inner.tres\"\n\t\treturn load(B)\n",
        ),
        (
            "inner_static_method_shadows_outer",
            "const DIR := \"res://data/\"\nconst A := DIR + \"outer.tres\"\nclass Inner:\n\tconst B := A\n\tstatic func f():\n\t\tconst A := DIR + \"inner.tres\"\n\t\treturn load(B)\n",
        ),
        (
            "inner_class_shadows_outer",
            "const DIR := \"res://data/\"\nconst A := DIR + \"outer.tres\"\nclass Inner:\n\tconst B := A\n\tconst A := DIR + \"inner.tres\"\n\tfunc f():\n\t\treturn load(B)\n",
        ),
        (
            "func_decl_order_shadows_outer",
            "const DIR := \"res://data/\"\nconst A := DIR + \"outer.tres\"\nfunc f():\n\tconst B := A\n\tconst A := DIR + \"inner.tres\"\n\treturn load(B)\n",
        ),
        (
            "same_func_redeclared_const",
            "const DIR := \"res://data/\"\nfunc f():\n\tconst A := DIR + \"outer.tres\"\n\tconst B := A\n\tconst A := DIR + \"inner.tres\"\n\treturn load(B)\n",
        ),
    ];

    for (name, script) in shadowed_cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "data/outer.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(
            root,
            "data/inner.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(root, "src/L.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_l.gd",
            "extends Node\nconst L := preload(\"res://src/L.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        // Must never falsely resolve data/inner.tres.
        let inner_edit = select_json(root, &[], &["data/inner.tres"]);
        assert_eq!(inner_edit["run_all"], Value::Bool(false), "{name}");
        assert!(
            string_array(&inner_edit, "selected_tests").is_empty(),
            "{name}: must not select on shadowed inner.tres"
        );

        // Must fall back conservatively as opaque when loader is edited.
        let loader_edit = select_json(root, &[], &["src/L.gd"]);
        assert_run_all(&loader_edit);
        assert!(
            has_reason(&loader_edit, "dynamic load target unresolved: src/L.gd"),
            "{name}: expected opaque fallback on loader edit, got {:?}",
            loader_edit["fallback_reasons"]
        );

        // Under strict fallback, outer.tres edit also falls back safely.
        let outer_strict = select_json(root, &["--strict-fallback"], &["data/outer.tres"]);
        assert_run_all(&outer_strict);
    }

    // Non-shadowed control: inner class referencing outer const resolves exact data/outer.tres.
    let ok = TempDir::new().unwrap();
    let oroot = ok.path();
    write_file(oroot, "project.godot", "config_version=5\n");
    write_file(
        oroot,
        "data/outer.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        oroot,
        "data/inner.tres",
        "[gd_resource type=\"Resource\" format=3]\n",
    );
    write_file(
        oroot,
        "src/Ok.gd",
        "extends Node\nconst DIR := \"res://data/\"\nconst A := DIR + \"outer.tres\"\nclass Inner:\n\tconst B := A\n\tfunc f():\n\t\treturn load(B)\n",
    );
    write_file(
        oroot,
        "tests/gdunit/test_ok.gd",
        "extends Node\nconst Ok := preload(\"res://src/Ok.gd\")\n",
    );
    write_file(oroot, "tests/gdunit/test_other.gd", "extends Node\n");

    let outer_hit = select_json(oroot, &[], &["data/outer.tres"]);
    assert_eq!(outer_hit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&outer_hit, "selected_tests"),
        vec!["tests/gdunit/test_ok.gd"]
    );
    let inner_miss = select_json(oroot, &[], &["data/inner.tres"]);
    assert_eq!(inner_miss["run_all"], Value::Bool(false));
    assert!(string_array(&inner_miss, "selected_tests").is_empty());
    let ok_edit = select_json(oroot, &[], &["src/Ok.gd"]);
    assert_eq!(ok_edit["run_all"], Value::Bool(false));
    assert_eq!(
        string_array(&ok_edit, "selected_tests"),
        vec!["tests/gdunit/test_ok.gd"]
    );

    // Non-blocking format_exact checks: `%d` rejects string args ("007", "+3") and `%i` is rejected.
    for (name, script) in [
        (
            "pct_d_leading_zero_str",
            "const P := \"res://data/item_%d.tres\" % \"007\"\nfunc f(): return load(P)\n",
        ),
        (
            "pct_d_plus_str",
            "const P := \"res://data/item_%d.tres\" % \"+3\"\nfunc f(): return load(P)\n",
        ),
        (
            "pct_i_unsupported",
            "const P := \"res://data/item_%i.tres\" % 3\nfunc f(): return load(P)\n",
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_file(root, "project.godot", "config_version=5\n");
        write_file(
            root,
            "data/item_3.tres",
            "[gd_resource type=\"Resource\" format=3]\n",
        );
        write_file(root, "src/F.gd", &format!("extends Node\n{script}"));
        write_file(
            root,
            "tests/gdunit/test_f.gd",
            "extends Node\nconst F := preload(\"res://src/F.gd\")\n",
        );
        write_file(root, "tests/gdunit/test_other.gd", "extends Node\n");

        let edit = select_json(root, &[], &["src/F.gd"]);
        assert_run_all(&edit);
        assert!(
            has_reason(&edit, "dynamic load target unresolved: src/F.gd"),
            "{name}: expected opaque fallback, got {:?}",
            edit["fallback_reasons"]
        );
    }
}
