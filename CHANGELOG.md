# Changelog

## v0.1.3

- **Fixed:** Replace the abstract interpreter with an exact immutable-only const resolver (no runtime prefix widening), scope default unresolved dynamic fallbacks to changed loaders (keeping test-reachable unresolved loaders under --strict-fallback), and fix resource header quote parsing and UID/parse hardening (behavior change vs v0.1.2).
- **Fixed:** Mask Godot StringName, NodePath, and raw string literal prefixes before resource parsing so resource files parse cleanly without shifting byte offsets.

## v0.1.2

- **Fixed:** Sync Cargo.lock during release preparation so locked release builds succeed.

## v0.1.1

- **Added:** Initial MVP CLI with AST-based Godot 4 dependency graph indexing, UID/import sidecar resolution, conservative global fallbacks, and JSON/text affected test selection.

All notable changes to `gdselect` are documented in this file.
