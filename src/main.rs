mod gdscript;
mod graph;
mod model;
mod project;
mod resource;
mod select;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use graph::{build_graph, BuildOptions};
use select::{select_affected, SelectOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Parser)]
#[command(
    name = "gdselect",
    version,
    about = "AST-based affected test selection for Godot 4 projects"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Select affected test suites for a set of changed files or a git diff range
    Select {
        /// Path to the Godot project root (containing project.godot)
        #[arg(long, default_value = ".")]
        root: PathBuf,

        /// Git base ref for diffing (used with --head)
        #[arg(long)]
        base: Option<String>,

        /// Git head ref for diffing (defaults to HEAD when --base is set)
        #[arg(long, default_value = "HEAD")]
        head: String,

        /// Explicit changed file path(s), relative to --root (repeatable)
        #[arg(long)]
        changed: Vec<String>,

        /// Directory containing test suites (relative to --root)
        #[arg(long, default_value = "tests")]
        tests_dir: String,

        /// Glob pattern matching test suite filenames
        #[arg(long, default_value = "test_*.gd")]
        test_pattern: String,

        /// Include addons/ directory while indexing the project graph
        #[arg(long, default_value_t = false)]
        include_addons: bool,

        /// Additionally fall back to all tests for any changed file using dynamic load(expr)
        #[arg(long, default_value_t = false)]
        strict_fallback: bool,

        /// Output format
        #[arg(long, value_enum, default_value_t = SelectFormat::Lines)]
        format: SelectFormat,

        /// Print dependency chains / fallback reasons in text output
        #[arg(long, default_value_t = false)]
        explain: bool,
    },
    /// Inspect the indexed project dependency graph
    Graph {
        /// Path to the Godot project root (containing project.godot)
        #[arg(long, default_value = ".")]
        root: PathBuf,

        /// Directory containing test suites (relative to --root)
        #[arg(long, default_value = "tests")]
        tests_dir: String,

        /// Glob pattern matching test suite filenames
        #[arg(long, default_value = "test_*.gd")]
        test_pattern: String,

        /// Include addons/ directory while indexing the project graph
        #[arg(long, default_value_t = false)]
        include_addons: bool,

        /// Output format
        #[arg(long, value_enum, default_value_t = GraphFormat::Summary)]
        format: GraphFormat,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum SelectFormat {
    Lines,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
enum GraphFormat {
    Summary,
    Json,
}

fn git_changed_files(root: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    let range = format!("{base}...{head}");
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["diff", "--name-only", "--no-renames", &range])
        .output()
        .with_context(|| format!("failed to execute git diff for range {range}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git diff --name-only {range} failed: {}", stderr.trim());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Select {
            root,
            base,
            head,
            mut changed,
            tests_dir,
            test_pattern,
            include_addons,
            strict_fallback,
            format,
            explain,
        } => {
            if let Some(base_ref) = base {
                changed.extend(git_changed_files(&root, &base_ref, &head)?);
            }
            let graph = build_graph(
                &root,
                &BuildOptions {
                    tests_dir: &tests_dir,
                    test_pattern: &test_pattern,
                    include_addons,
                },
            )?;
            let result = select_affected(&graph, &changed, &SelectOptions { strict_fallback });
            match format {
                SelectFormat::Json => {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                }
                SelectFormat::Lines => {
                    if explain {
                        if result.run_all {
                            eprintln!(
                                "gdselect: RUN_ALL ({}/{})",
                                result.selected_tests.len(),
                                result.total_tests
                            );
                            for reason in &result.fallback_reasons {
                                eprintln!("  fallback: {reason}");
                            }
                        } else {
                            eprintln!(
                                "gdselect: selected {}/{} tests",
                                result.selected_tests.len(),
                                result.total_tests
                            );
                        }
                    }
                    for test in &result.selected_tests {
                        println!("{test}");
                        if explain {
                            if let Some(reason) = result.reasons.get(test) {
                                eprintln!("  {test} <- {}", reason.chain.join(" -> "));
                            }
                        }
                    }
                }
            }
        }
        Commands::Graph {
            root,
            tests_dir,
            test_pattern,
            include_addons,
            format,
        } => {
            let graph = build_graph(
                &root,
                &BuildOptions {
                    tests_dir: &tests_dir,
                    test_pattern: &test_pattern,
                    include_addons,
                },
            )?;
            match format {
                GraphFormat::Summary => {
                    let s = graph.summary();
                    println!("indexed_files:      {}", s.indexed_files);
                    println!("discovered_tests:   {}", s.discovered_tests);
                    println!("uid_entries:        {}", s.uid_entries);
                    println!("class_names:        {}", s.class_names);
                    println!("autoloads:          {}", s.autoloads);
                    println!("dependency_edges:   {}", s.dependency_edges);
                    println!("parse_error_files:  {}", s.parse_error_files);
                    println!("dynamic_load_files: {}", s.dynamic_load_files);
                }
                GraphFormat::Json => {
                    println!("{}", serde_json::to_string_pretty(&graph)?);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::graph::{build_graph, BuildOptions};
    use super::select::{select_affected, SelectOptions};
    use std::fs;
    use tempfile::TempDir;

    fn write(dir: &TempDir, rel: &str, content: &str) {
        let p = dir.path().join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    #[test]
    fn selects_transitive_deps_via_class_name_uid_and_scene() {
        let tmp = TempDir::new().unwrap();
        write(
            &tmp,
            "project.godot",
            "config_version=5\n\n[autoload]\nGlobalBus=\"*res://src/autoload/GlobalBus.gd\"\n",
        );
        write(&tmp, "src/autoload/GlobalBus.gd", "extends Node\n");
        write(
            &tmp,
            "src/core/MathUtil.gd",
            "class_name MathUtil\nextends RefCounted\n",
        );
        write(&tmp, "src/core/MathUtil.gd.uid", "uid://mathutil123\n");
        write(
            &tmp,
            "src/entities/Hero.gd",
            "extends Node\nconst UTIL := preload(\"uid://mathutil123\")\nfunc f(): return MathUtil.new()\n",
        );
        write(
            &tmp,
            "src/entities/Hero.tscn",
            "[gd_scene load_steps=2 format=3 uid=\"uid://heroscene\"]\n[ext_resource type=\"Script\" path=\"res://src/entities/Hero.gd\" id=\"1\"]\n",
        );
        write(
            &tmp,
            "tests/test_hero.gd",
            "extends Node\nconst HERO := preload(\"res://src/entities/Hero.tscn\")\n",
        );
        write(
            &tmp,
            "tests/test_unrelated.gd",
            "extends Node\nfunc test_ok(): pass\n",
        );

        let graph = build_graph(
            tmp.path(),
            &BuildOptions {
                tests_dir: "tests",
                test_pattern: "test_*.gd",
                include_addons: false,
            },
        )
        .unwrap();

        let res = select_affected(
            &graph,
            &["src/core/MathUtil.gd".to_string()],
            &SelectOptions {
                strict_fallback: false,
            },
        );
        assert!(!res.run_all);
        assert_eq!(res.selected_tests, vec!["tests/test_hero.gd"]);

        // Autoload edits must fall back to run_all.
        let autoload_res = select_affected(
            &graph,
            &["src/autoload/GlobalBus.gd".to_string()],
            &SelectOptions {
                strict_fallback: false,
            },
        );
        assert!(autoload_res.run_all);
        assert_eq!(autoload_res.selected_tests.len(), 2);

        // project.godot edits must fall back to run_all.
        let cfg_res = select_affected(
            &graph,
            &["project.godot".to_string()],
            &SelectOptions {
                strict_fallback: false,
            },
        );
        assert!(cfg_res.run_all);
        assert_eq!(cfg_res.selected_tests.len(), 2);
    }

    #[test]
    fn dynamic_load_triggers_strict_fallback() {
        let tmp = TempDir::new().unwrap();
        write(&tmp, "project.godot", "config_version=5\n");
        write(
            &tmp,
            "src/loader.gd",
            "extends Node\nfunc load_any(p: String): return load(p)\n",
        );
        write(&tmp, "tests/test_a.gd", "extends Node\n");
        write(&tmp, "tests/test_b.gd", "extends Node\n");

        let graph = build_graph(
            tmp.path(),
            &BuildOptions {
                tests_dir: "tests",
                test_pattern: "test_*.gd",
                include_addons: false,
            },
        )
        .unwrap();

        assert!(graph.dynamic_load_files.contains("src/loader.gd"));
        let default_res = select_affected(
            &graph,
            &["src/loader.gd".to_string()],
            &SelectOptions {
                strict_fallback: false,
            },
        );
        assert!(default_res.run_all);
        assert!(default_res
            .fallback_reasons
            .iter()
            .any(|reason| reason.contains("dynamic load target unresolved: src/loader.gd")));
        assert_eq!(default_res.selected_tests.len(), 2);

        let res = select_affected(
            &graph,
            &["src/loader.gd".to_string()],
            &SelectOptions {
                strict_fallback: true,
            },
        );
        assert!(res.run_all);
        assert!(res
            .fallback_reasons
            .iter()
            .any(|reason| reason.contains("file uses dynamic load(expr): src/loader.gd")));
        assert_eq!(res.selected_tests.len(), 2);
    }
}
