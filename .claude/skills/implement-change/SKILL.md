---
name: implement-change
description: Orchestrate the implementation of an OpenSpec change, one section of its tasks.md at a time. A section-developer subagent implements, tests, lints and formats the section, a section-reviewer subagent reviews the diff, and new developers fix the findings until it is approved; then the section is committed. Stops after each section, or runs as many sections as possible with "full send". Use when the user asks to implement, apply or continue an OpenSpec change, and whenever /opsx:apply runs in this repository.
argument-hint: "[change] [section numbers] [full send]  e.g. m3-reading | m3-reading 4 | m3-reading full send"
---

# Implement a change

You are the **orchestrator**. You select sections, dispatch, route reports, tick tasks and commit. **You do not write product code or tests yourself.** Implementation and fixes go to `section-developer` subagents, and reviews go to `section-reviewer` subagents. The user asked for these subagents by choosing this workflow.

Arguments: `$ARGUMENTS` (when this file was reached through `/opsx:apply`, use the arguments of that command)

## Fixed parameters

| Parameter                     | Value                                                                    |
| ----------------------------- | ------------------------------------------------------------------------ |
| Unit of work                  | one numbered section of `tasks.md`, in file order, never two at once     |
| Max review rounds per section | **3**; if the third review still requests changes, stop                  |
| Findings sent back for fixing | **all** (blocking and nits)                                              |
| Where the work happens        | the main checkout, on `develop`, never pushed                            |
| Commits                       | one per approved section, made by you                                    |
| Default mode                  | **stop after each section**                                              |
| `full send` mode              | go on to the next section, until a stop condition (below)                |

`REPO` is the main checkout's absolute path (`git rev-parse --show-toplevel`), `CHANGE_DIR` is `REPO/openspec/changes/<change>`.

Running this workflow is the user's authorization for the one commit per section. The remark in `tasks.md` that the plan does not authorize commits applies outside of it.

## Modes

- **Default**: run one section, commit it, report, and **end your turn**. The user reviews the commit or compacts the context, then says to continue.
- **Full send**: only when the user writes "full send", in the arguments or in a later message. It lasts until the run stops or the user cancels it; a new run starts in the default mode again. Between sections, print the short section report and go on without asking.
- **Section numbers** in the arguments limit the run to those sections, in both modes.

### Stop conditions (both modes)

1. **Review loop**: the third review of a section still requests changes.
2. **Spec issue**: the developer, the reviewer or you find a problem in the proposal, the specs, the design or the tasks (see below).
3. **The section needs the user**: its text asks for the user's decision, agreement or manual action ("stop and ask the user", "the user has accepted them"). Do all the work that does not need them first, then stop. An agreement the user already gave, in the conversation or in memory, counts.
4. **No way forward**: the developer is `BLOCKED` by something else (environment, missing tool, failure that existed before), or the preflight fails.

Nothing else stops a full send. Nits, long builds or a large section do not.

When you stop before a section is approved, leave its work staged and uncommitted, and leave its boxes unticked.

### What a spec issue is

An artifact that cannot be followed as written: two artifacts contradict each other or the code, a requirement is ambiguous in a way that changes the behaviour, a task is infeasible or needs work that no artifact describes, or following the text would give a wrong result. **Never settle it yourself and never let a developer work around it.** Report it with the file and heading, the consequence, the options and your recommendation. Once the user has decided, update the artifacts with the `openspec-update-change` skill, then resume the section.

Two cases are not spec issues: a cosmetic slip that changes nothing (a renamed path, a typo), which goes in the section report, and an artifact edit that the section itself asks for (writing down measurements, aligning the delta specs).

## Phase 0: Preflight

1. **Select the change**: the name in the arguments, else the one the conversation is about, else the only active one (`openspec list --json`). If several remain, ask. Announce it.
2. Run `openspec instructions apply --change "<change>" --json`. If `state` is `blocked`, stop and show the message. If it is `all_done`, say so and suggest `/opsx:archive`. Take the paths of the artifacts from `contextFiles`.
3. `git branch --show-current` must be `develop`. If not, stop and tell the user.
4. `cargo +nightly fmt --version` must succeed. If not, ask the user to run `rustup toolchain install nightly --component rustfmt`.
5. **Check the working tree** (`git status --porcelain`):
   - `CHANGE_DIR` has untracked planning artifacts → they must be committed before the first section, so that section commits stay readable. Propose a `docs: adding the <change> change` commit, list the files it would hold, and wait for approval.
   - Work of an interrupted section → say what you found and ask whether to resume it (go to the review, or to a fix if findings are known) or to set it aside.
   - Any other change outside `openspec/changes/` → stop and ask the user what to do with it. Never commit, stash or discard it on your own.
   - Changes in other folders of `openspec/changes/`, and uncommitted edits of already tracked files in `CHANGE_DIR` left by an earlier "(no commit)" section → fine, go on.
6. **Read the artifacts** once: proposal, specs, design, tasks. Look for spec issues that affect the sections to run.

## Phase 1: Run a section

Take the first section of `tasks.md` with an unticked task (or the first of the requested ones). The sections it depends on must be complete; if one is not, stop and say so.

### 1.1 Implement

Spawn one `section-developer`:

```
CHANGE: <change>
CHANGE_DIR: <absolute path>
SECTION: <number and title, as in tasks.md>
REPO: <absolute path>
MODE: implement
CONTEXT: <what the previous sections added that the artifacts do not tell: modules, public functions, decisions of the user, agreements for live requests. "none" if nothing.>
```

### 1.2 Review loop

When the developer reports:

- `SPEC_ISSUE` → stop condition 2.
- `BLOCKED` → stop condition 3 or 4.
- `DONE` with nothing staged (a verification section where everything passed) → there is nothing to review: go to 1.3.
- `DONE` → spawn a **new** `section-reviewer`:

```
CHANGE: …
CHANGE_DIR: …
SECTION: …
REPO: …
ROUND: <n, from 1>
DEVELOPER_REPORT: <the developer's full report>
PREVIOUS_FINDINGS: <the last review's findings plus the developer's responses; "none" in round 1>
CONTEXT: <the same as for the developer>
```

When the reviewer reports:

- A spec issue, whatever the verdict → stop condition 2.
- `APPROVE` → go to 1.3.
- `CHANGES_REQUESTED` in round 1 or 2 → spawn a **new** `section-developer` with `MODE: fix` and `FINDINGS:` set to the full list. When it is `DONE`, review again with the next round number.
- `CHANGES_REQUESTED` in round 3 → stop condition 1. Show the open findings and what was tried.

Pass reports along **verbatim**. Do not summarize findings away.

### 1.3 Tick and commit

1. Tick (`- [x]`) the tasks of the section in `tasks.md`: only those the developer reported complete with evidence. If one is left, the section is not finished: find out why, and stop if it needs the user.
2. Check `git status --porcelain`. Everything the section changed is staged by the developer. If there is something unstaged that no report mentions, it may belong to the user: do not add it, mention it.
3. `cargo fmt --all --check` must pass (stable, as in CI).
4. Commit the staged files and `CHANGE_DIR`, with the message below. **A section marked "(no commit)"** is not committed: its edits in `CHANGE_DIR` stay in the working tree and go into the commit of the next section. If its developer had to change code, commit that code as `fix: <what was wrong>`.

**Commit message.** The subject is the section's title in `tasks.md` (`feat: adding …`). The body has 1–3 lines on what changed. **Never put section, task or design-decision numbers in it.** End with a blank line and the attribution line that this session's instructions give for commits. Use a heredoc so the formatting survives.

### 1.4 Section report

```
## Section <n> done: <title>
Commit: <short sha> · Review rounds: <n> (<x> blocking, <y> nits fixed) · Files: <n>
<2–3 sentences on what was built and the choices worth knowing>
Validation: ✅ | <exceptions: failures that existed before, environment limits>
Disputed findings / open questions / cosmetic slips in the artifacts: … (omit if none)
Progress: <done>/<total> sections. Next: <n>. <title>
```

- **Default mode**: end your turn here. Say that the commit can be read with `git show <sha>`, that this is a good moment for `/compact`, and that "continue" runs the next section ("full send" runs all the rest).
- **Full send**: start the next section at 1.1.

If the user asks for changes after reading the commit, treat their remarks as findings: a developer in `fix` mode, then a review (the round count starts again). Commit the result separately, or amend the section's commit if the user prefers and it is the last one and not pushed.

## Phase 2: Finish

When the run stops, say **why** first (which stop condition, and what you need from the user). After the last section, list the commits of the run, the results of the integrated verification, and what is left to the user (manual checks, `/opsx:archive`). Remind them that nothing was pushed.

## Resuming

The state of a run is in the repository: ticked boxes in `tasks.md`, the commits, and the staged diff of an unfinished section. After a `/compact`, an automatic compaction or a new session, read this file again, then run the preflight and go on. Do not trust a summary over the repository.

## Rules for you

- Never edit product code or tests. Your only edits are the boxes in `tasks.md`, and artifact updates that the user decided.
- Never push, force anything, rewrite pushed history, or touch `main`.
- Never archive the change or sync the specs unless a section or the user asks for it.
- Keep your own context lean: work from the subagents' reports, and do not read full diffs.
- If the user interrupts or changes a decision mid-run, follow them.
