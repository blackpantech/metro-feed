#!/usr/bin/env bash
# Manage per-ticket git worktrees for the implement-tickets workflow.
#
#   worktree.sh create <TICKET>   -> worktree at .claude/worktrees/<TICKET> on branch feat/<TICKET>,
#                                    branched from the current develop HEAD, with target/ seeded
#                                    by a copy-on-write clone of the main checkout's target/.
#   worktree.sh remove <TICKET>   -> delete the worktree (including its target/) and its branch.
#   worktree.sh path <TICKET>     -> print the absolute worktree path.
#
# Run from anywhere inside the main checkout.
set -euo pipefail

usage() { echo "usage: $0 {create|remove|path} <TICKET>" >&2; exit 2; }
[[ $# -eq 2 ]] || usage
action=$1
ticket=$2
[[ $ticket =~ ^T-[0-9]+$ ]] || { echo "ticket must look like T-17, got '$ticket'" >&2; exit 2; }

# Resolve the main checkout even when called from inside a worktree.
repo=$(cd "$(git rev-parse --git-common-dir)/.." && pwd)
wt="$repo/.claude/worktrees/$ticket"
branch="feat/$ticket"

case $action in
  path)
    echo "$wt"
    ;;
  create)
    if [[ -e $wt ]]; then
      echo "worktree already exists: $wt" >&2
      exit 1
    fi
    mkdir -p "$repo/.claude/worktrees"
    git -C "$repo" worktree add -q -b "$branch" "$wt" develop
    if [[ -d $repo/target ]]; then
      # With GNU cp on btrfs/XFS this is a near-free reflink clone; elsewhere it is a full copy.
      # Registry dependencies are reused as-is; workspace crates rebuild because their path changed.
      # The cp of macOS has no --reflink option.
      copy=(cp -a)
      if [[ $(cp --help 2>&1 || true) == *--reflink* ]]; then
        copy+=(--reflink=auto)
      fi
      # The copy only saves build time. It can fail when the disk is full or when a build is
      # changing target/: drop what was copied, and let the worktree build from scratch.
      if ! "${copy[@]}" "$repo/target" "$wt/target"; then
        echo "warning: could not copy target/, the first build in $wt will be a full one" >&2
        rm -rf "$wt/target"
      fi
    fi
    echo "$wt"
    ;;
  remove)
    if [[ -e $wt ]]; then
      git -C "$repo" worktree remove --force "$wt"
    fi
    git -C "$repo" worktree prune
    if git -C "$repo" show-ref --verify --quiet "refs/heads/$branch"; then
      git -C "$repo" branch -D -q "$branch"
    fi
    ;;
  *)
    usage
    ;;
esac
