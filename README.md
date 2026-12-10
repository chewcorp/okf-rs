# okf-rs

A Rust port of [okf-core](https://github.com/chewcorp/okf-core): one `okf`
binary for working with Open Knowledge Format bundles. See
[docs/PROPOSAL.md](docs/PROPOSAL.md) for the requirements and roadmap, and
[AGENTS.md](AGENTS.md) for how work is done here.

## Status

Read and gate commands (tier T1): `list-bundles`, `validate`, `list-concepts`,
`search`, `context`, `graph`. Curation and CI commands (T2): `scan`, `index`
(`--recurse`), `similar`, `unlinked-mentions` (listing only), `migrate-db`.
Same flags, JSON shapes and exit codes as okf-core 0.7.0 (`okf --version`
names it).

`okf index` leaves an `index.md` alone when its entries already match, so an
index okf-core wrote is not rewritten, and okf-core accepts the ones okf-rs
writes.

The bar is mutual acceptance, not byte-identical output: okf-rs reads what
okf-core writes, and its own output is stable and accepted by the other
variants. Message wording may differ.

## Install

Each `v*` tag publishes static `okf` binaries for linux x86_64 and aarch64,
macOS arm64 and x86_64, and Windows x86_64, with a `SHA256SUMS` file. The
repository is private, so the installer uses your logged-in `gh`, or `curl`
with `GH_TOKEN`:

```sh
gh api repos/chewcorp/okf-rs/contents/install.sh -H 'Accept: application/vnd.github.raw' | sh
```

It installs to `~/.local/bin/okf` (set `OKF_INSTALL_DIR` to change), checks
the checksum, and takes an optional tag (`| sh -s v0.1.0`). On Windows,
download `okf-x86_64-pc-windows-msvc.exe` from the release.

## Build and test

```sh
cargo build --release      # target/release/okf
cargo test                 # unit tests and the conformance corpus
```

`tests/conformance/` is a vendored copy of
[okf-conformance](https://github.com/chewcorp/okf-conformance) at the commit in
`tests/conformance/PINNED`. To move the pin, copy `fixtures/`, `recorded/`,
`stamp.json` and `README.md` from the new commit and update `PINNED`.

`search` needs `okf_cache_dir` and uses the okf-core cache schema (version 2),
so okf-rs and okf-core can share one `okf-cache.db`.
