# okf-rs

One `okf` binary for working with Open Knowledge Format (OKF) bundles: folders
of Markdown notes with YAML frontmatter. See [docs/ROADMAP.md](docs/ROADMAP.md)
for what comes next, and [AGENTS.md](AGENTS.md) for how work is done here.

## Install

Each release has static `okf` binaries for linux x86_64 and aarch64, macOS arm64
and x86_64, and Windows x86_64, with a `SHA256SUMS` file:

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
| Fetching | `pull` (needs git) |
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

### Pulling a bundle

```toml
[bundles.gold]
bundle_root = "memory/gold"

[bundles.gold.source]
url = "https://github.com/example/notes.git"
ref = "main"              # branch, tag or full commit; default: the source's default branch
subpath = "bundles/gold"  # default: the whole repository
```

`okf pull --bundle gold` copies that folder of the source into `memory/gold`, as
committed. It needs `git` on the PATH and uses whatever sign-in git already has.
It prints `bundle`, `commit` and `changed`, and writes the commit to
`memory/gold/.okf.lock`. When there is nothing new, it writes nothing.

- The folder is a copy, so don't edit it. A pull replaces the whole folder,
  including a search cache inside it, which the next `search` rebuilds.
- `pull` stops if the folder has files it didn't put there or that have changed.
  Move them elsewhere, delete the folder and pull again.
- If a pull fails, the earlier copy stays. A pull that is killed may leave a
  `.okf-pull-*` folder beside the copy. Delete it, and pull again if the copy is
  missing.
- A link in the source that leads outside the pulled folder is refused.
  Submodules aren't fetched.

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

Merging a new `version` in `Cargo.toml` to main tags and publishes that release.

The CLI tests run the binary on the small bundles in `tests/fixtures`. Each
expected result is worked out from the fixture and the OKF format, and the test
says how.
