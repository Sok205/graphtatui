# Releasing

Steps to cut a release. Items marked **(you)** need your accounts/credentials —
they are deliberately not automated.

## 1. Pre-flight (local)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all
cargo publish --dry-run        # verifies the package builds from a clean tree
```

## 2. Version + changelog

- Bump `version` in `Cargo.toml` (SemVer).
- Move the `[Unreleased]` notes in `CHANGELOG.md` under a new `[x.y.z]` heading
  with today's date.
- Commit: `git commit -am "release: vX.Y.Z"`.

## 3. Tag + push **(you)**

```bash
git tag vX.Y.Z
git push origin main --tags
```

Pushing the tag triggers `.github/workflows/release.yml`, which builds Linux +
macOS (x64/arm64) binaries and attaches them to the GitHub Release. This is what
makes `cargo binstall graphtatui` work.

## 4. Publish to crates.io **(you)**

```bash
cargo login            # once, with your crates.io token
cargo publish
```

## 5. Verify

```bash
cargo binstall graphtatui     # pulls the prebuilt binary from the release
cargo install graphtatui      # builds from crates.io (needs clang/libclang)
```

## Notes

- The crate excludes `data/`, `docs/demo.gif`, and lab dirs from the published
  package (see `exclude` in `Cargo.toml`); `examples/` is included.
- First-time crates.io publish requires the name `graphtatui` to be available.
- Update the `repository`/`homepage` URLs in `Cargo.toml` if the canonical repo
  differs from `github.com/Sok205/graphtatui`.
