# gdselect

Fast, AST-based affected test selection for Godot 4 projects — no Godot binary required.

`gdselect` parses `.gd` scripts (via `tree-sitter-gdscript`), `.tscn`/`.tres`/`project.godot` files (via `tree-sitter-godot-resource`), and `.uid`/`.import` sidecars to build a transitive dependency graph across your project. Given a list of changed files (or a Git ref range), it reports which test suites are affected and **fails safe** to running all tests when global config, parse errors, unresolved UIDs, or untraceable dynamic loads apply.

## Why?

- **Runner-agnostic:** Works with `gdUnit4`, `GUT`, or custom test scripts.
- **No engine boot:** Runs in milliseconds in CI before Godot is ever invoked.
- **Conservative by default:** Safe fallbacks for global config, autoloads, parse errors, unresolved UIDs, unresolved dynamic loads, sidecars, and deletions are always on. `--strict-fallback` only adds extra strictness.

## Installation

Download a prebuilt archive from [GitHub Releases](https://github.com/Addono/gdselect/releases), or build from source:

```bash
cargo install --path .
```

### Compatibility note (v0.1.3)

Conservative default fallbacks are a behavior change compared with v0.1.2: parse-error, unresolved-UID, changed dynamic-loader, deletion, and sidecar changes may return `run_all: true` where v0.1.2 defaults pruned. Dynamic loads are resolved using an immutable-only `const` evaluator, and default scoped mode only triggers dynamic-load fallbacks when the unresolved loader file itself changes (untouched test-reachable or global-closure loaders do not by themselves force `run_all`). Pass `--strict-fallback` to also force `run_all` for untouched test-reachable unresolved dynamic loaders and any changed dynamic-load file. This is a patch release (v0.1.3) with a stable CLI and JSON contract.

## Usage

```bash
# Select affected test files between a base git ref and HEAD
gdselect select --root . --base origin/main --head HEAD

# Pass explicit changed paths (relative to --root)
gdselect select --root . --changed src/player/Player.gd

# JSON output for CI pipelines (includes fallback reasons and dependency chains)
gdselect select --root . --base origin/main --head HEAD --format json

# Inspect the dependency graph and reverse edges
gdselect graph --root . --format summary
gdselect graph --root . --format json
```

### Exit behavior & safety guarantees

- `--tests-dir` defaults to `tests` (`.` indexes from the project root) and `--test-pattern` defaults to `test_*.gd`. Nested test directories are traversed.
- When `select` outputs `run_all: true` (in JSON) or prints all discovered tests (in text/lines mode), the tool intentionally fell back because a change could not be bounded statically. Exit code remains `0` on successful selection, including `run_all`; errors exit non-zero.
- `--strict-fallback` additionally falls back when a changed file uses any non-literal load call (even when statically bounded from immutable `const` expressions) or when any untouched test-reachable file contains an unresolved dynamic load.
- Use `--explain` with text output to see *why* each test was selected or why a full fallback triggered.
- With no changed files, `select` returns no tests and `run_all: false` even if the graph contains parse errors.

### Conservative selection rules (default-on)

Fallback reasons are deterministic, sorted, and deduplicated. When any apply, all discovered tests are selected and `reasons` is empty. With non-empty changed files, gdselect falls back for:

- `project.godot` changes, parse errors in `project.godot`, or parse errors in global config files (autoloads and global resources from `project.godot`).
- Unresolved or ambiguous UID references in `project.godot`.
- Direct autoload script changes, and transitive dependencies of autoload scripts (`autoload dependency changed`).
- Direct global resource changes from `project.godot`, and transitive dependencies of non-main-scene global resources (`dependency of global resource from project.godot changed`). The application `main_scene` is not expanded for dependency fallbacks; direct main scene edits still fall back as global resources.
- `.uid` / `.import` sidecar changes.
- Changed files under `addons/` when `--include-addons` is not set.
- Changed paths missing from the indexed project (deleted or renamed files). The Git diff helper passes `--no-renames` so renames report both old and new paths.
- Parse errors in a changed file, in any file reachable from tests, or in the global config dependency closure.
- Unresolved or ambiguous dependency-context UID references in a changed file, in any file reachable from tests, or in the global config dependency closure.
- Unresolved (opaque) dynamic load calls when the loader file itself is changed (`dynamic load target unresolved`). Untouched opaque loaders in test-reachable files or the global config closure do not by themselves force `run_all` in default scoped mode; editing them (or their autoload/global root) still falls back.
- `--strict-fallback` additionally falls back when a changed file contains any non-literal load call (`file uses dynamic load(expr)`) or when any test-reachable file contains an unresolved dynamic load (`dynamic load target unresolved in test-reachable file`).

### Immutable-only dynamic load resolution

`gdselect` recognizes `load(...)`, `preload(...)`, `ResourceLoader.load(...)`, `ResourceLoader.load_threaded_request(...)`, and `ResourceLoader.load_threaded_get(...)` (plus immutable `const` aliases of `ResourceLoader`, and unknown receivers calling `load_threaded_request`/`load_threaded_get` are marked opaque). Leading comments and trivia inside argument lists are skipped before inspecting the target argument.

Only fully static, genuinely immutable expressions are resolved to exact paths:

- String literals (single-, double-, raw, triple-, and raw-triple-quoted), `StringName` (`&"..."`), and `NodePath` (`^"..."`) with supported Godot escapes (`\\`, `\"`, `\'`, `\n`, `\r`, `\t`, `\b`, `\f`, `\v`, `\0`, `\a`, `\uXXXX`). Unsupported escapes mark the target opaque.
- `const` bindings (same-file, local `const`, unambiguous `ClassName.CONST`, and `Autoload.CONST`, with cycle, local/top-level shadowing, and class-vs-autoload collision guards) built purely from literals, immutable arrays/dictionaries, exact constant subscript lookups, fully static `+` concatenation, fully static `.path_join(...)`, and fully static `%` formatting (`%%`, `%s`, and integer-only `%d` with immutable literal/`const` operands).

There is no runtime prefix widening: any `%`, `.path_join(...)`, or `+` involving runtime arguments (`var`, `@export`, parameter, call/return, field read, alias, lambda, reflection, `set*`, `ProjectSettings.get_setting(...)`, cast, etc.), any absolute/scheme/drive-letter/backslash/`..` path component, or any unsupported format modifier is immediately marked `opaque: true`.

### Resource and literal parsing

Before tree-sitter parses `.tscn`, `.tres`, or `project.godot`, `gdselect` rewrites a same-length, newline-preserving buffer that masks `StringName`/`NodePath`/raw prefixes, `#` and `;` comments outside strings, triple-quoted/raw-triple strings, trailing commas before `]`/`}`/`)`, even backslash runs before closing quotes, and backslashes inside raw strings. Line scans strip `;`/`#` comments outside quoted/raw/triple strings, match resource header attributes (`uid`, `path`, `id`) by exact key boundaries with whitespace around `=`, reject malformed single-quoted header attribute values outside double-quoted strings and multiline triple strings, and require a non-identifier boundary before `ExtResource(...)`.

UID references in dependency contexts (GDScript `load`/`preload`/`ResourceLoader*`/`extends`, `.tscn`/`.tres` `[ext_resource ... uid="..."]`, and `project.godot`) are tracked separately from broad string scans. Duplicate UIDs mapped to different files are treated as ambiguous/unresolved.

### JSON schema stability

- `select --format json` always emits exactly the six top-level keys: `run_all`, `fallback_reasons`, `changed_files`, `selected_tests`, `total_tests`, and `reasons` (each mapping a test path to `{"chain": [...]}` with a non-empty list of strings).
- `graph --format json` emits exactly nine keys: `config`, `uid_map`, `class_map`, `forward_deps`, `reverse_deps`, `tests`, `parse_error_files`, `dynamic_load_files`, and `indexed_files`.
- `graph --format summary` keeps the same summary lines.

### Limitations

- Analysis is static and heuristic: it does not execute GDScript or Godot. Non-`const` bindings, runtime/OS-derived paths, helper calls, and dynamic container lookups are intentionally marked opaque and trigger conservative fallbacks when changed (and also when test-reachable under `--strict-fallback`).
- In default scoped mode, unrelated leaf edits can prune cleanly even when untouched test files or test-reachable scripts call `load(var)`/`load(param)`. If you need maximal conservatism across untouched dynamic loaders, pass `--strict-fallback` (which triggers `run_all` when any test-reachable file contains an unresolved dynamic load).
- Rename/deletion detection relies on Git's file paths; `--no-renames` intentionally reports deletes as missing paths, which triggers the safe fallback.
- `addons/` is excluded from indexing by default; use `--include-addons` to index it.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

### Agent skills (APM)

This repository uses [APM](https://github.com/danielmeppiel/apm) to manage agent skills. See `apm.yml` and run `apm install` locally.

### Releases & Changesets

Changes are tracked in `.changesets/` as Markdown files. See [.changesets/README.md](.changesets/README.md) for the release workflow. Pushing a `vX.Y.Z` tag builds Linux and macOS release archives on public GitHub Actions runners and attaches them with SHA-256 checksums to the GitHub Release.

## License

MIT
