# gdselect

Fast, AST-based affected test selection for Godot 4 projects — no Godot binary required.

`gdselect` parses `.gd` scripts (via `tree-sitter-gdscript`), `.tscn`/`.tres`/`project.godot` files (via `tree-sitter-godot-resource`), and `.uid`/`.import` sidecars to build a transitive dependency graph across your project. Given a list of changed files (or a Git ref range), it reports which test suites are affected and **fails safe** to running all tests when global/untraceable changes are detected.

## Why?

- **Runner-agnostic:** Works with `gdUnit4`, `GUT`, or custom test scripts.
- **No engine boot:** Runs in milliseconds in CI before Godot is ever invoked.
- **Conservative by default:** Unknown global config changes, autoload edits, and untracked dynamic loads trigger a safe fallback instead of silently skipping tests.

## Installation

Download a prebuilt archive from [GitHub Releases](https://github.com/Addono/gdselect/releases), or build from source:

```bash
cargo install --path .
```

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

- `--tests-dir` defaults to `tests` and `--test-pattern` defaults to `test_*.gd`.
- When `select` outputs `run_all: true` (in JSON) or prints all discovered tests (in text/lines mode), the tool intentionally fell back because a change touched a global trigger (for example `project.godot`, an autoload script, or a file outside the static graph when `--strict-fallback` is active).
- Use `--explain` with text output to see *why* each test was selected or why a full fallback triggered.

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
