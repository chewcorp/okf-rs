# okf-rs roadmap

okf-rs is a standalone tool for Open Knowledge Format (OKF) bundles. It ships as
one static `okf` binary that installs in one step, so an agent in a fresh
container can read, check and edit a bundle without a language runtime.

Russell set this direction on 24 December 2026: "Okf-rs is now standalone.
Remove the oracle. From now on it has its own roadmap."

## How work gets on this list

- It names a person, repository or plugin that will use it.
- Its done-check is a run of the `okf` binary that shows that use working.
- A feature in another OKF tool is not a reason to add it here.

## Next

| Order | Card | Who needs it | What it gives them |
|---|---|---|---|
| 1 | [CCP-1474](https://linear.app/chewcorp/issue/CCP-1474) | The query plugin below | `okf pull` fetches a bundle from the source named in the config and records the commit it got. It ships in a tagged release. |
| 2 | [CCP-1475](https://linear.app/chewcorp/issue/CCP-1475) | Agents that ask questions of a wiki bundle | A small plugin with the query skills and the installer. It pulls the notes when needed, so it carries no notes or binary. |

Nothing is planned after these two. What the plugin needs once someone uses it
decides what comes next.

## What stays true

- **The format.** okf-rs reads and writes the published OKF format, up to
  version 0.3.
- **The commands.** Scripts depend on the flags, JSON fields, exit codes and
  `okf-core.toml` config file. Changing one needs its own card that says who is
  affected.
- **The release.** A new version on main is tagged and published as five binaries
  with checksums, and `install.sh` installs one without a prompt.
- **Other OKF tools.** okf-rs checks that it works with another tool only where a
  named user runs both on the same bundle.

Publishing to crates.io needs an account and a token, so it waits for Russell.

## History

okf-rs began in December 2026 as a Rust port of
[okf-core](https://github.com/chewcorp/okf-core) 0.7.0. The port was finished
under CCP-1234, CCP-1236, CCP-1238, CCP-1239, CCP-1241 and CCP-1243. Its proposal
and the recorded okf-core outputs it was tested against are in the git history
before CCP-1476. The `okf-core.toml` name and the search cache layout come from
that port. They stay as they are because existing bundles use them.
