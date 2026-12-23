# Programming Tessel — Chapter 21: tpm: the package manager

tpm manages dependencies with a manifest and a lock file:

```bash
tesselc tpm init                  # creates Tessel.toml ([package] name/version)
tesselc tpm add tessel-json       # adds the dependency + Tessel.lock
tesselc tpm build                 # builds the project
tesselc tpm test                  # runs the tests
tesselc tpm publish               # publishes (dry-run offline)
tesselc tpm search json           # searches the registry
tesselc tpm update                # updates + regenerates Tessel.lock
```

`Tessel.toml`: `[package]` (name, version, description) and `[dependencies]` sections. `Tessel.lock`: name/version/sha256 per package, generated — do not edit.

Honesty: the registry is **local** (`TESSEL_REGISTRY` or `build/.tpm/registry.json`, `.tar.gz` tarballs alongside, seeded with `tessel-json 1.0.0` and `tessel-math 1.2.0`); publish works in dry-run. The crates.io-like network registry (`registry.tessel-lang.org`) is reserved for Phase 7. Security: sha256 verified at install time, protected extraction (rejects absolute paths, `..`, symlinks), no code execution on fetch.
