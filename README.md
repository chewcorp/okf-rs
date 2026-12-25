# okf-rs

One `okf` binary for working with Open Knowledge Format (OKF) bundles: folders
of Markdown notes with YAML frontmatter. See [docs/ROADMAP.md](docs/ROADMAP.md)
for what comes next, and [AGENTS.md](AGENTS.md) for how work is done here.

## Install

Each `v*` tag publishes static `okf` binaries for linux x86_64 and aarch64,
macOS arm64 and x86_64, and Windows x86_64, with a `SHA256SUMS` file:

```sh
curl -fsSL https://raw.githubusercontent.com/chewcorp/okf-rs/main/install.sh | sh
```

It installs to `~/.local/bin/okf` (set `OKF_INSTALL_DIR` to change), checks
the checksum, and takes an optional tag (`| sh -s v0.1.0`). On Windows,
download `okf-x86_64-pc-windows-msvc.exe` from the release.

## Commands

| For | Commands |
|---|---|
| Reading | `list-bundles`, `list-concepts`, `search`, `context`, `graph`, `similar`, `serve`, `orient` |
| Checking | `validate`, `scan`, `graph-report` |
| Writing | `index`, `move`, `log-append`, `source-add`, `stamp-generated`, `stamp-verified`, `stamp-status`, `stamp-stale-after`, `stable-id --write`, `unlinked-mentions --apply` |
| Upkeep | `graph-repair` (reports only), `migrate-db` |

`okf <command> --help` lists the flags. Scripts can rely on this contract:

- Results go to stdout, as JSON for most commands. A one-line summary goes to
  stderr.
- Exit code 0 means success, 1 means the command failed or `validate` found
  errors, and 2 means bad usage or a bad config file.
- `graph --broken` exits 0 even when it lists broken links, so read the JSON.
- A writer changes only what it was asked to change. `index` leaves an
  `index.md` alone when its entries already match.

## Configuration

`okf` looks for `okf-core.toml` in the working directory and then in each parent.
Unknown keys are an error. Relative paths start from the config file's folder,
except `okf_cache_dir`, which starts from the bundle root.

| Key | Where | Meaning (default) |
|---|---|---|
| `bundle_root` | both | Folder that holds the notes (`.`) |
| `include`, `exclude` | both | Glob patterns for note files (`["**/*.md"]`, `[]`) |
| `reserved_filenames` | both | Files that aren't notes (`["index.md", "log.md"]`) |
| `listing_fields` | both | Extra frontmatter fields for `list-concepts` to show (`[]`) |
| `directory_metadata_file` | both | File with a folder's own metadata (`_directory.yml`) |
| `okf_version` | both | OKF version the bundle declares, up to `0.3` |
| `concept_path_strategy` | both | How IDs are made; only `relative-path` exists |
| `profile` | bundle | Name of a `[profiles.<name>]` table to validate against |
| `okf_cache_dir` | bundle | Folder for the search cache; `search`, `similar` and `unlinked-mentions` need it |
| `stable_id_field` | bundle | Frontmatter field that holds a note's permanent ID |
| `source` | bundle | Upstream of the bundle: `url`, and optionally `ref` and `subpath` |

"Both" means `[defaults]` and `[bundles.<name>]`, where the bundle's value wins.
A profile takes `required_frontmatter`, `optional_frontmatter`, `taxonomy`
(`known_types`, `allowed_types`) and `type_fields.<type>`, which has its own
required and optional lists. A top-level `[taxonomy]` fills in the lists a
profile leaves out.
No command fetches a `source` yet; that is the first item on the roadmap.

The `okf-core.toml` name and cache schema version 2 come from
[okf-core](https://github.com/chewcorp/okf-core) 0.7.0, which okf-rs was first
ported from. Newer okf-core versions use a later cache schema, which okf-rs can't
read, and config keys that okf-rs rejects. To run both on one bundle, give each
tool its own config file with its own `okf_cache_dir`.

## Build and test

```sh
cargo build --release      # target/release/okf
cargo test                 # unit tests, and the CLI tests in tests/
```

The CLI tests run the binary on the small bundles in `tests/fixtures`. Each
expected result is worked out from the fixture and the OKF format, and the test
says how.
