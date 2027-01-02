---
bump: patch
category: Fixed
summary: Replace the abstract interpreter with an exact immutable-only const resolver (no runtime prefix widening), scope default unresolved dynamic fallbacks to changed loaders (keeping test-reachable unresolved loaders under --strict-fallback), and fix resource header quote parsing and UID/parse hardening (behavior change vs v0.1.2).
---
