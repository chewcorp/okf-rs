# okf-rs proposal

4 December 2026. Written by the knowledge-management project, which uses okf in
its curation pipeline and sets the requirements for the okf ports. This
proposal says what okf-rs must do and how it proves it. How to build it is for
the kitchen cooks who pick up the tickets.

## 1. Why okf-rs

okf-core is the Python prototype. Installing it means Python 3.10+, a venv
(about 35 MB) and a self-hosted package index, and each consumer repo finds the
binary at `.venv/bin/okf` or on PATH. Agents install tools many times a day in
fresh containers, so the tool that installs in one step wins. okf-go and okf-rs
are the two "workhorse" ports meant to win that: one static `okf` binary per
platform. okf-ts is a proof of concept.

okf-go goes first. okf-rs follows the same requirements and the same tiers, one
step behind, so lessons from okf-go and the shared conformance corpus land
before okf-rs starts.

## 2. Requirements

okf-rs meets the shared parity requirements in okf-core
[`docs/ports/PARITY-REQUIREMENTS.md`](https://github.com/chewcorp/okf-core/blob/main/docs/ports/PARITY-REQUIREMENTS.md)
in full. In short:

- **Parity (P1–P7).** Same commands, flags, config, JSON output, exit codes and
  written files as the okf-core version it pins, so a consumer swaps the binary
  and changes nothing else.
- **Proof.** okf-core's language-neutral conformance corpus (CCP-1230) is the
  test of parity. okf-rs pins a corpus release and runs all of it in CI.
- **Distribution (R1–R5).** One binary called `okf`, no runtime, for linux
  x86_64 and aarch64, macOS arm64 and x86_64, Windows x86_64, installed by one
  unattended command from GitHub release assets with checksums.

Out of scope unless Russell decides otherwise: okf-core's Python library API
and its pluggy hooks. okf-rs may offer a Rust library API of its own.

## 3. Packaging and testing expectations

These are the outcomes the pipeline needs. The tools are the cook's choice; the
options column is there to save research, not to choose.

| Need | Expected outcome | Options a cook might use |
|---|---|---|
| Build | `cargo build --release` gives the `okf` binary; `Cargo.lock` committed; minimum Rust version declared | a library crate plus a thin binary crate, or one crate |
| Static linux binary | No shared libraries beyond the OS (`ldd` says "not a dynamic executable") | musl targets; `cross`; zig-based linkers |
| SQLite with FTS5 | Same search ranking as okf-core (FTS5 bm25), compiled in, not linked from the system | a bundled SQLite build |
| Release | Tag → five binaries + checksum file on the GitHub release; no new secrets | cargo-dist; a hand-written Actions matrix |
| Install | One line, unattended, verifies the checksum, puts `okf` on PATH | a shell installer from the release; `cargo binstall` metadata; Homebrew tap later |
| Unit and property tests | `cargo test` runs everything; parsing and canonical writes have property tests (idempotence, parse-equal) | built-in tests; snapshot tests; property-test crates |
| Conformance | CI runs the pinned CCP-1230 corpus against the release binary | a small runner in the test suite |
| Hygiene | `cargo fmt --check` and `cargo clippy -D warnings` gate CI | standard |

Publishing to crates.io needs an account and a token, so it waits for Russell.

## 4. Roadmap

Each step is a ticket in the Linear project
[okf-rs: Rust workhorse](https://linear.app/chewcorp/project/okf-rs-rust-workhorse-f29785facfe7).

```mermaid
flowchart LR
  P[CCP-1233<br/>kitchen prep]
  C[CCP-1230<br/>okf-core corpus]
  G[CCP-1235<br/>okf-go reaches T1]
  T1[CCP-1234<br/>T1 read and gate]
  R[CCP-1236<br/>release and install]
  T2[CCP-1238<br/>T2 curation helpers]
  D[CCP-1239<br/>drop-in trial in<br/>agentic-engineering-wiki CI]
  T3[CCP-1241<br/>T3 writers<br/>needs O1]
  T4[CCP-1243<br/>T4 graph-report, orient, serve]
  C --> G --> T1
  P --> T1
  T1 --> R
  T1 --> T2
  R --> D
  T2 --> D
  T2 --> T3
  T2 --> T4
```

| Step | Ticket | What the pipeline gets |
|---|---|---|
| 0 | CCP-1233 | The repo is ready for cooks: cook block, `coder@minime`, this proposal |
| 1 | CCP-1234 | The six commands behind about 95% of today's calls: every CI gate and consult skill |
| 2 | CCP-1236 | One-line install of a single binary on five platforms |
| 3 | CCP-1238 | `similar`, `index`, `migrate-db`, `unlinked-mentions`, `scan`, and the cache |
| 4 | CCP-1239 | Evidence from a real consumer's CI, side by side with okf-core |
| 5 | CCP-1241 | The writers curation uses, once Russell decides O1 |
| 6 | CCP-1243 | Full command coverage |

## 5. Open calls for Russell

O1 to O4 are in the shared requirements: write fidelity (byte-identical or
canonical-form equal), shared SQLite cache or not, which port the pipeline
switches to first, and whether ports chase okf-core main or pin releases.

One more for okf-rs:

- **O5 Two workhorses.** okf-go and okf-rs have the same requirements. (a) Ship
  both and let install numbers decide. (b) Make one canonical once both reach
  T1 and keep the other as a learning project. (c) Pause okf-rs after T1 until
  okf-go has reached T4.
