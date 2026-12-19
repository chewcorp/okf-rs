# okf-rs

okf-rs is a Rust port of [okf-core](https://github.com/chewcorp/okf-core), the
Python prototype of the Open Knowledge Format toolkit. It ships as one `okf`
binary that behaves like okf-core's `okf`. okf-core is the oracle: where the two
differ, okf-rs is wrong unless okf-core changes first.

## Read first

- [docs/PROPOSAL.md](docs/PROPOSAL.md): what okf-rs must do, the roadmap, and
  the open calls that are Russell's.
- The parity requirements shared by okf-go, okf-rs and okf-ts:
  okf-core [`docs/ports/PARITY-REQUIREMENTS.md`](https://github.com/chewcorp/okf-core/blob/main/docs/ports/PARITY-REQUIREMENTS.md),
  and the conformance corpus okf-core publishes (CCP-1230).
- Linear project [okf-rs: Rust workhorse](https://linear.app/chewcorp/project/okf-rs-rust-workhorse-f29785facfe7)
  (CCP team).

## Working here

- Put the Linear ticket identifier (CCP-…) in the pull request title, the
  done-check evidence in the body, and open one pull request per ticket.
- Never push `main`. Work on a branch and open a PR.
- Implementation choices (crates, test tools, release tooling) are yours,
  within the requirements. Requirements and the open calls in the proposal are
  not: raise a change on the ticket.
- The [minime](https://github.com/chewcorp/minime) `coder` plugin is enabled for
  Claude Code in `.claude/settings.json`. Other clients install it from the
  minime marketplace (see its README); `deliver` keeps loop state in the
  gitignored `.minime/`. On a fresh Claude Code setup, after trusting the
  workspace, run `claude plugin install coder@minime --scope project`, then
  restart, so `deliver` is available.

<!-- kitchen-cook-block v10 (source: chewcorp/kitchen docs/cook-block.md; copy verbatim) -->

## Cook rules

- Post your plan, then keep building in the same session. Do not wait for a
  "go". Exception: where this repo's AGENTS.md or plan skill requires human
  sign-off for a change's tier, wait for that sign-off on that change only.
- If something blocks you, comment on the PR (or the Linear card if there is no
  PR yet). Say what blocks you, the options, and which one you recommend. Then
  carry on with every part that is not blocked. Never end a session on a
  question you only asked yourself.
- Before writing a parser, encoder, or escaper, use an existing repo helper, the
  standard library, or an installed dependency. If none fits, name the closest
  API and show the input where it fails in the PR done-check.
- Treat every review finding as a claim to test, not a fact. Before you change
  code or reply, check the claimed behaviour with a test or against the live
  system, and put that evidence in your reply. A finding that doesn't reproduce
  is declined with that evidence, not fixed. If you can't check it, say so and
  leave it for a human reviewer, unfixed. The held-for-a-human-reviewer reply
  after the bot cap needs no check.
- Before fixing a finding, post one observable example of the supported
  behaviour in the PR. Replay the whole path with existing tests or fixtures:
  the failing case and one adjacent behaviour that must still work.
- Fix a reproduced finding only when the fix is in proportion. Judge how likely
  its trigger is in this repo's real use (one user, one machine, the normal
  workflow) and what a failure costs. If the trigger is rare and the failure is
  visible and fixed by a rerun or a manual step, don't add code: reply that it
  is declined as out of proportion, name the trigger and why it is rare, and
  leave the thread for a human reviewer. Never add locks, retries or repair
  paths for concurrency or branch states nobody has hit.
  A broken config or unsupported layout is the caller's; document the intended
  setup instead of guarding against it. When Russell calls a guard unrealistic
  or out of proportion, remove the guard and its tests, not just the test.
- A design that needs Russell to add a secret, token, permission or setting is
  his decision before you build it. Offer a design that needs no setup first.
- Don't start a card whose Linear `blocked by` card is not Done or Canceled,
  unless you are building that blocker too. Say so on the card and stop.
- When a change builds on another unmerged PR in the same repo, link them as
  a native GitHub stack rooted at main (`gh stack submit`, or `gh stack link`
  for PRs already open): each PR bases on the branch below it, so its diff is
  only its own change. A chain of bases alone is not a stack. Mark each PR
  ready as soon as it is reviewable. The stack lands on main from its top PR
  with GitHub's stack merge, in dependency order. Never merge a child into its
  parent's branch or rely on branch deletion to retarget it.
- A draft PR exists only while you run its checks in this session. Before the
  session ends, mark it ready (green, merges into its base as it stands) or
  fix it. If it waits on something outside your stack, add that as a
  `blocked by` relation on the card and say so on the PR. Never close built
  work to tidy up, and never hand over a red PR.
- Answer every review finding on the GitHub PR, as a reply in its thread. Linear
  gets one line at most.
- Resolve a thread only when you fixed what it raised. To decline, reply with
  the reason and leave the thread unresolved.
- When a review bot flags code your own review fix just added, revert that fix
  or hold the thread for a human; do not fix the fix.
- A rail or coordinator ruling is bounded. Follow its named check and stop
  condition. Take only the named outcome: one minimal patch for verified
  blockers, revert a repair that widened the change, or decline or defer
  without a patch. Reopen only with evidence that a later finding contradicts
  the same acceptance example. A ruling does not reset the bot review cap.
- When you add a retry after a stateful observation, replay the failed step,
  not the observation.
- Bot review cap: at most 3 bot rounds. A round gives every review bot on the
  PR (Bugbot, Devin Review, Graphify) one chance to review its head: the head
  when the PR opens, or the push that answered the previous round. It closes
  when each bot has reviewed that head, or an hour after the round opened for a
  bot that hasn't. Don't push mid-round: answer the whole round, every bot's
  findings, in one push. A slow bot's review of that head belongs to that
  round, not past the cap. Once round 3 has closed and is answered, by a push
  or by replies, stop pushing, and reply to any new bot finding that it is held
  for a human reviewer. Comments from a human reviewer are always acted on and don't count
  toward the cap.
- Do not merge.
- If this repo's AGENTS.md lacks the marker line above, or carries an older
  version of this block, add or replace this block verbatim in the story's own
  PR. Do not open a separate PR for it.

<!-- /kitchen-cook-block -->
