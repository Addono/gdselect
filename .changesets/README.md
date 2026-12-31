# Changesets

For each user-facing change, add a uniquely named Markdown file in this directory.
Use a short, single-line summary describing the change:

```markdown
---
bump: patch
category: Fixed
summary: Handle trailing commas in resource headers.
---
```

Choose `patch` for fixes, `minor` for backwards-compatible features, or `major`
for incompatible changes. Use short categories such as `Added`, `Changed`,
`Fixed`, or `Performance`. Do not commit an example `.md` changeset here:
pending files are consumed by the release process.

Preview a release with `python3 scripts/release.py --dry-run`. Run
`python3 scripts/release.py --prepare` to bump the version in `Cargo.toml`,
prepend to `CHANGELOG.md`, and consume pending files. Commit those changes,
then run `python3 scripts/release.py --tag` on the clean release commit.

Pushing a release tag (`vX.Y.Z`) triggers `.github/workflows/release.yml`,
which builds release binaries on public GitHub Actions runners and attaches
them with SHA-256 checksums to the GitHub Release.
