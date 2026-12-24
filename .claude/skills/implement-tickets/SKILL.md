---
name: implement-tickets
description: Orchestrate the implementation of a range of tickets from docs/tickets. Plans dependency waves and decides for each wave whether to run tickets one at a time or up to 3 ticket-developer subagents in parallel (each in its own git worktree, on disjoint files), has every result reviewed by a ticket-reviewer subagent and fixed until approved, then commits one commit per ticket on develop. Pauses for approval after each wave. Use when the user types /implement-tickets with a ticket range.
argument-hint: <range> e.g. T-17..T-22 | 17-22 | T-17 T-19 T-22
disable-model-invocation: true
---

# Implement tickets

You are the **orchestrator**. You plan, dispatch, route reports, merge and commit. **You do not write product code yourself.** Implementation and fixes go to `ticket-developer` subagents, and reviews go to `ticket-reviewer` subagents.

Arguments: `$ARGUMENTS`

## Fixed parameters

| Parameter                     | Value                                                                                  |
| ----------------------------- | -------------------------------------------------------------------------------------- |
| Parallel developers           | **your choice per wave, 1 to 3**. Parallelism is allowed, never required               |
| Max review rounds per ticket  | **3**; then stop and ask the user                                                      |
| Findings sent back for fixing | **all** (blocking and nits)                                                            |
| Target branch                 | `develop`, in the main checkout, never pushed                                          |
| Commits                       | one per ticket, made by you                                                            |
| Worktrees                     | `.claude/worktrees/<TICKET>` on branch `feat/<TICKET>`, managed by `scripts/worktree.sh` |
| Checkpoints                   | after planning, and after each wave                                                    |
| Formatting before commits     | `NIGHTLY_FMT` (below), before **every** commit you make                                 |

`NIGHTLY_FMT` is:

```sh
cargo +nightly fmt --all -- --config imports_granularity=Crate,group_imports=StdExternalCrate
```

It merges each file's imports into one `use` per crate (`imports_granularity=Crate`) and groups them as std, then external crates, then `crate`/`self`/`super` (`group_imports=StdExternalCrate`). Both options are unstable, so they need the nightly rustfmt and stay out of a `rustfmt.toml` (stable `cargo fmt` would warn on them). Stable `cargo fmt --check`, which CI runs, accepts the result unchanged.

`REPO` is the main checkout's absolute path (`git rev-parse --show-toplevel`). `WT` is `REPO/.claude/skills/implement-tickets/scripts/worktree.sh`.

## Phase 0: Preflight

1. `git -C REPO branch --show-current` must be `develop` and `git -C REPO status --porcelain` must be empty. If not, stop and tell the user.
2. `.claude/worktrees/` must be gitignored (`git check-ignore -q .claude/worktrees/x`). If it is not, stop and ask the user to add it.
3. `cargo +nightly fmt --version` must succeed. If nightly rustfmt is missing, stop and ask the user to install it (`rustup toolchain install nightly --component rustfmt`).
4. List leftover worktrees (`git worktree list`). If any `feat/T-*` exist from an earlier run, ask whether to resume them or remove them.

## Phase 1: Plan

1. **Resolve the range.** Accept `T-17..T-22`, `T-17-T-22`, `17-22`, or a list of IDs. Select the files in `REPO/docs/tickets/` whose number is in the range. Mention any IDs in the range that have no file.
2. **Read every selected ticket** and extract:
   - the title (`## [T-NN] …`), `**Type**`, `**Depends on**` (every `T-NN` on that line, including the ones in parentheses), and `**Status**` if present.
   - **the planned files**: the paths listed in _Scope_ and _Technical notes_, plus the files they imply (the parent `mod.rs` or `lib.rs` that declares a new module, `Cargo.toml` for new `[[test]]` targets or dependencies, the fixture folders). When a ticket is vague, grep the code to find the real files.
3. **Skip** tickets whose `**Status**` line says `Done`.
4. **Spikes** (`Type: Spike`) are never dispatched. List them as _needs you_. Tickets that depend on an unfinished spike are blocked until the user confirms the spike is done.
5. **External dependencies.** For dependencies outside the range with no `Status: Done`, ask the user to confirm they are done (they are probably from an earlier milestone or run).
6. **Build the waves.** A wave holds tickets whose dependencies are all done or in earlier waves. Within a wave:
   - Two tickets **must not share a substantive file** (any file where both would write logic, types or tests). If they do, move the later ticket to the next wave.
   - Sharing only a _registration point_ (a `pub mod` / `mod` / `pub use` line in `lib.rs` or `mod.rs`, a `[[test]]` block or a dependency line in `Cargo.toml`) is allowed. You resolve those at merge time.
   - At most 3 tickets per wave. If more are ready, keep the lowest numbers and move the rest to the next wave.
7. **Decide whether to parallelize.** The waves only show what _may_ run in parallel. For each wave, choose to run it **in parallel** or **sequentially** (one ticket at a time, each starting from the `develop` that holds the previous ticket's commit). Running one at a time is always a valid choice. Prefer sequential when:
   - the tickets work in the same area, so a later ticket would benefit from seeing the earlier one's code even without a formal dependency (shared helpers, conventions, test fixtures).
   - the tickets share many registration points, so merge conflicts would cost more than the parallelism saves.
   - a ticket is risky or vague (an unclear design, a large _Estimate_, open questions), and the lessons from it should shape the next one.
   - the tickets are small, so the setup cost of worktrees and the fresh workspace builds outweighs the gain.
   - several tickets are heavy on builds (integration tests, release builds), and running them together would strain memory.

   Parallelize when the tickets are independent, touch separate areas, and are each substantial. You may also split the difference: for example, run 2 of 3 ready tickets in parallel and the third after them. A sequential wave runs each ticket through all of Phase 2 (2.1 to 2.4) before the next ticket starts. Its worktree is created from the up-to-date `develop` at that moment.

8. **Planning checkpoint.** Show the user one table: wave, ticket, type, dependencies, the files each ticket owns, the registration points it shares, plus the skipped / spike / blocked tickets and the external dependencies to confirm. For each wave, state **parallel** or **sequential**, with a one-line reason. **Wait for approval** before Phase 2. The user may override any of these choices.

## Phase 2: Run a wave

Run each ticket in the wave through this pipeline, in the mode chosen for the wave:

- **Parallel**: tickets go through the pipeline independently. Start a ticket's review as soon as its developer finishes, without waiting for the rest of the wave.
- **Sequential**: one ticket goes through 2.1 to 2.4 (merged onto `develop`) before the next ticket's 2.1. In `CONTEXT`, tell each developer what the previous ticket of the wave added.

### 2.1 Create the worktree

`bash WT create <TICKET>` returns the worktree path. In a parallel wave, create every worktree of the wave **before** spawning anyone, so they all branch from the same `develop` HEAD. In a sequential wave, create each one only when its ticket starts.

### 2.2 Implement

Spawn one `ticket-developer` per ticket. In a parallel wave, spawn them **all in one message** so they run at the same time:

```
TICKET: <T-NN>
TICKET_FILE: <REPO>/docs/tickets/<file>.md
WORKTREE: <worktree path>
MODE: implement
OWNED_FILES:
- <path>
…
SHARED_REGISTRATION_POINTS (one-line additions only):
- <path>: <what may be added>
CONTEXT: <what the dependency tickets added: modules, public functions, anything the ticket file cannot tell the developer. "none" if nothing.>
```

### 2.3 Review loop

When a developer reports:

- `BLOCKED` → do not review it. Record the blocker for the checkpoint. Leave the worktree in place.
- `DONE` → if it lists _files outside ownership_ that collide with another ticket in the wave, note it for the merge step. Then spawn a `ticket-reviewer`:

```
TICKET: <T-NN>
TICKET_FILE: …
WORKTREE: …
ROUND: <n>
DEVELOPER_REPORT: <the developer's full report>
PREVIOUS_FINDINGS: <the last review's findings plus the developer's responses; "none" in round 1>
```

When the reviewer reports:

- `APPROVE` → go to 2.4.
- `CHANGES_REQUESTED` and the round is below 3 → spawn a **new** `ticket-developer` with `MODE: fix`, the same worktree and owned files, and `FINDINGS:` set to the full list of findings (blocking and nits). When it reports, review again with the round number plus one.
- `CHANGES_REQUESTED` at round 3 → stop the loop for this ticket and keep the worktree. Show the open findings at the checkpoint.

Pass reports along **verbatim**. Do not summarize findings away.

### 2.4 Commit and merge onto develop

Do this for each approved ticket, one at a time, in ascending ticket order:

1. In the worktree: run `NIGHTLY_FMT`, then `git add -A`, then check that `cargo fmt --all --check` (stable, as in CI) passes. Commit with the message below.
2. In REPO on `develop`: `git cherry-pick feat/<TICKET>`.
   - If a conflict involves only shared registration points, resolve it by keeping both sides (keep the ordering sensible, e.g. alphabetical `mod` lines), run `NIGHTLY_FMT` in REPO so the merged imports are regrouped, then `git add` and `git cherry-pick --continue`.
   - Any other conflict → `git cherry-pick --abort`, keep the worktree, and report it at the checkpoint.
3. `bash WT remove <TICKET>`.
4. Mark the ticket done: insert `**Status**: Done (<short sha>)` after the `**Type**` line in the ticket file (it is gitignored, so this is local only).

**Commit message.** The subject comes from the ticket title, in the repo's `type: verb-ing …` style: `Feature` → `feat: adding …`, `Test-only` → `test: adding …`, `Spec update` → `docs: updating …`. The body has 1–3 lines on what changed. **Never put ticket IDs (`T-NN`) or design-decision IDs in the message**, since commits are pushed and tickets are not. End with a blank line and `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Use a heredoc so the formatting survives.

### 2.5 Validate the merged wave

After every approved ticket of the wave is on `develop`, run the `validations-suite` skill in REPO **without fixing anything yourself**: just observe the results.

- All green → go to 2.6.
- Something fails → spawn a `ticket-developer` with `MODE: integration`, `WORKTREE: <REPO>`, `TICKET` set to the merged tickets, `OWNED_FILES` set to the failing files, and `FAILURE` set to the output. Review its staged diff with a `ticket-reviewer` (same loop and cap). Run `NIGHTLY_FMT` in REPO, `git add -A`, then commit the result as `fix: <what was inconsistent>`, without ticket IDs.

### 2.6 Wave checkpoint

Report to the user, then **wait for their go-ahead** before the next wave:

```
## Wave <n> done
| Ticket | Result | Commit | Review rounds | Files |
|---|---|---|---|---|
| T-17 | ✅ merged | abc1234 | 2 (3 blocking, 4 nits fixed) | 6 |
| T-19 | ⛔ blocked: <reason> | — | — | worktree kept |

Validation on develop: ✅ / 🔧 integration fix <sha> / ❌ <summary>
Disputed findings resolved by the reviewer: …
Open questions from developers: …
Next wave: <tickets + owned files>, parallel | sequential: <reason> (re-planned if a ticket failed or blocked)
```

Before showing the next wave, re-plan it: tickets that depend on a failed or blocked ticket move out, and the files a ticket owns may change now that the previous wave has landed. Reconsider the parallel / sequential choice in light of how the last wave went (merge conflicts, review rounds, build times).

## Phase 3: Finish

After the last wave: list the commits made (`git log --oneline <start sha>..develop`), the tickets left as spike / blocked / failed and their worktrees, and remind the user that nothing was pushed.

## Rules for you

- Never edit product code or tests yourself, and never resolve a non-registration conflict yourself. Developers do the work. The only code changes you make are `NIGHTLY_FMT` and registration-point conflict resolutions.
- Never push, force anything, rewrite `develop` history, or touch `main`.
- Never spawn more than 3 developer subagents at once (reviewers do not count, but stay reasonable). Three is a ceiling, not a target: one at a time is fine whenever you judge it better.
- Keep your own context lean: use the reports the subagents send you. Do not read full diffs yourself unless you are resolving a registration conflict.
- If the user interrupts or changes a decision mid-run, follow them. Worktrees and ticket `Status` lines let a later run resume.
