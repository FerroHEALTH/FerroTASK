#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# .claude/hooks/worker_discipline.sh
#
# Claude Code PreToolUse hook (matcher: Bash). Refuses the commands the
# family's agents ran into trouble with (.claude/rules/worker-discipline.md,
# .claude/memory/lessons-from-the-family.md):
#
#   update-branch  `gh pr update-branch` and the update-branch REST endpoint,
#                  which write an unsigned merge commit the ruleset refuses
#   force push     every force push: --force, -f, --force-with-lease,
#                  --force-if-includes and a +refspec
#   rebase         `git rebase` of a branch that has an upstream, which
#                  rewrites history someone else may hold
#   unsigned       a commit or merge with --no-gpg-sign or
#                  commit.gpgsign=false, and a commit made through the GitHub
#                  API (git/commits, contents, createCommitOnBranch)
#   header words   a commit message line that opens with a git header word
#                  (tree, parent, author, committer, gpgsig, encoding,
#                  mergetag), which breaks the queue's signed squash commit
#   sweep          `git add -A`, `git add --all`, `git add .` and
#                  `git commit -a` in a tree other sessions share
#   worktree       `git worktree remove --force`
#   kill by name   pkill, killall, kill %job and kill $(pgrep …): stop a
#                  process by the PID you started
#   wait loop      an until or while loop that sleeps, unless it runs under
#                  `timeout`
#   containers     removing podman or docker containers, volumes, pods,
#                  images or networks, and `compose down`, without the podman
#                  lock held (.claude/memory/podman-load-lock.md)
#
# Reads the tool-call JSON on stdin. Exit 2 blocks; exit 0 allows.
#
#   .claude/hooks/worker_discipline.sh --self-test   # run the built-in cases
#
# The command is split into simple commands by lib/tokenize.pl, so the words
# inside an argument (an issue body, a sed string) are never judged. The
# command a `bash -c`, `eval`, `xargs`, `sudo`, `env`, `nohup` or `timeout`
# runs is judged too.

set -euo pipefail

TOKENIZER="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/tokenize.pl"
readonly TOKENIZER

# The directory a git command runs in, moved by a `cd` earlier in the same
# command; the podman lock files the hook looks for; and, in the self-test,
# the branches that have an upstream and the checked-out branch.
work_dir="$PWD"
lock_glob="${FERRO_PODMAN_LOCK:-}"
test_upstreams=""
test_current=""
self_testing=0
lock_inline=0

# Prints the simple commands of $1, words joined by 0x1f, commands by 0x1e.
tokenize() {
  local text="$1"
  printf '%s' "$text" | perl "$TOKENIZER"
}

# Prints the reason and returns 2.
refuse() {
  echo "BLOCKED: $1 (worker_discipline hook, .claude/rules/worker-discipline.md)."
  return 2
}

# Succeeds when the branch $1 (empty for the checked-out one) has an upstream.
has_upstream() {
  local branch="$1"
  if [[ "$self_testing" -eq 1 ]]; then
    [[ -n "$branch" ]] || branch="$test_current"
    [[ "$test_upstreams" == *" $branch "* ]]
    return
  fi
  git -C "$work_dir" rev-parse --abbrev-ref --symbolic-full-name "${branch}@{upstream}" > /dev/null 2>&1
}

# Succeeds when a non-empty podman lock file exists.
lock_held() {
  local f
  [[ "$lock_inline" -eq 1 ]] && return 0
  if [[ -z "$lock_glob" ]]; then
    for f in /private/tmp/claude-*/*/*/scratchpad/podman-load.lock /tmp/claude-*/*/*/scratchpad/podman-load.lock; do
      [[ -s "$f" ]] && return 0
    done
    return 1
  fi
  [[ -s "$lock_glob" ]]
}

# Prints the reason and returns 2 when a line of the commit message $1 opens
# with a git header word.
check_message() {
  local message="$1" line
  while IFS= read -r line; do
    if [[ "$line" =~ ^(tree|parent|author|committer|gpgsig|encoding|mergetag)([[:space:]]|$) ]]; then
      refuse "a commit message line opens with the git header word '${BASH_REMATCH[1]}', which breaks the merge queue's signed squash commit; reword it"
      return 2
    fi
  done <<< "$message"
  return 0
}

# Judges the arguments of `git <subcommand> …`; $1 is the subcommand.
judge_git() {
  local sub="$1" w n i positional=0 branch="" next_is=""
  shift
  case "$sub" in
    push)
      for w in "$@"; do
        case "$w" in
          --force | --force-with-lease | --force-with-lease=* | --force-if-includes)
            refuse "a force push is never allowed; bring a branch up to date with a signed 'git merge origin/main' and a plain push"
            return 2
            ;;
          --*) ;;
          -*f*)
            refuse "a force push is never allowed; bring a branch up to date with a signed 'git merge origin/main' and a plain push"
            return 2
            ;;
          +*)
            refuse "a +refspec is a force push, which is never allowed"
            return 2
            ;;
          *) ;;
        esac
      done
      ;;
    rebase)
      for w in "$@"; do
        case "$w" in
          --abort | --continue | --skip | --quit | --edit-todo | --show-current-patch) return 0 ;;
          *) ;;
        esac
      done
      for w in "$@"; do
        if [[ -n "$next_is" ]]; then
          next_is=""
          continue
        fi
        case "$w" in
          --onto | -s | --strategy | -X | --strategy-option | --exec | -x) next_is=1 ;;
          -*) ;;
          *)
            positional=$((positional + 1))
            [[ "$positional" -eq 2 ]] && branch="$w"
            ;;
        esac
      done
      if has_upstream "$branch"; then
        refuse "rebasing a branch that has an upstream rewrites pushed history; merge origin/main in with a signed merge commit instead"
        return 2
      fi
      ;;
    commit | merge)
      n=$#
      local -a a=("$@")
      i=0
      while [[ "$i" -lt "$n" ]]; do
        w="${a[$i]}"
        case "$w" in
          --no-gpg-sign)
            refuse "every commit is signed; drop --no-gpg-sign"
            return 2
            ;;
          -m | --message)
            if [[ $((i + 1)) -lt "$n" ]]; then
              check_message "${a[$((i + 1))]}" || return $?
            fi
            i=$((i + 1))
            ;;
          --message=*) check_message "${w#--message=}" || return $? ;;
          --*) ;;
          -*)
            if [[ "$sub" == commit && "$w" =~ ^-[A-Za-z]*a ]]; then
              refuse "'git commit -a' sweeps every tracked change in a shared tree; stage explicit paths"
              return 2
            fi
            if [[ "$w" =~ ^-[A-Za-z]*m(.+)$ ]]; then
              check_message "${BASH_REMATCH[1]}" || return $?
            elif [[ "$w" =~ ^-[A-Za-z]*m$ && $((i + 1)) -lt "$n" ]]; then
              check_message "${a[$((i + 1))]}" || return $?
              i=$((i + 1))
            fi
            ;;
          *) ;;
        esac
        [[ "$sub" == commit && "$w" == --all ]] && {
          refuse "'git commit --all' sweeps every tracked change in a shared tree; stage explicit paths"
          return 2
        }
        i=$((i + 1))
      done
      ;;
    add)
      for w in "$@"; do
        case "$w" in
          -A | --all | . | ./ | :/)
            refuse "'git add $w' sweeps other sessions' files in a shared tree; stage explicit paths"
            return 2
            ;;
          *) ;;
        esac
      done
      ;;
    config)
      for w in "$@"; do
        case "$w" in
          --get | --get-all | -l | --list) return 0 ;;
          *) ;;
        esac
      done
      for w in "$@"; do
        case "$w" in
          commit.gpgsign | tag.gpgsign)
            refuse "commit and tag signing stays on; never change $w"
            return 2
            ;;
          *) ;;
        esac
      done
      ;;
    worktree)
      if [[ "${1:-}" == remove ]]; then
        for w in "$@"; do
          case "$w" in
            --force | -f)
              refuse "remove a worktree with plain 'git worktree remove' after 'cargo clean', never --force"
              return 2
              ;;
            *) ;;
          esac
        done
      fi
      ;;
    *) ;;
  esac
  return 0
}

# Judges the arguments of `gh …`.
judge_gh() {
  local w writes=0 commit_api=0
  if [[ "${1:-}" == pr && "${2:-}" == update-branch ]]; then
    refuse "'gh pr update-branch' writes an unsigned commit; merge origin/main in locally with a signed merge commit and push"
    return 2
  fi
  [[ "${1:-}" == api ]] || return 0
  for w in "$@"; do
    case "$w" in
      *update-branch*)
        refuse "the update-branch endpoint writes an unsigned commit; merge origin/main in locally with a signed merge commit and push"
        return 2
        ;;
      *createCommitOnBranch*)
        refuse "a commit made through the GitHub API is unsigned for the owner's account; commit locally"
        return 2
        ;;
      */git/commits | */git/commits/ | */contents/*) commit_api=1 ;;
      -f | -F | --field | --raw-field | --input | -XPOST | -XPUT | POST | PUT) writes=1 ;;
      *) ;;
    esac
  done
  if [[ "$commit_api" -eq 1 && "$writes" -eq 1 ]]; then
    refuse "a commit made through the GitHub API is unsigned for the owner's account; commit locally"
    return 2
  fi
  return 0
}

# Judges the arguments of `podman …` or `docker …`; $1 is the program.
judge_containers() {
  shift
  local -a w=("$@")
  local n=$# i=0 sub obj=""
  while [[ "$i" -lt "$n" && "${w[$i]}" == -* ]]; do
    case "${w[$i]}" in
      --connection | -c | --url | --context | --host | -H) i=$((i + 2)) ;;
      *) i=$((i + 1)) ;;
    esac
  done
  [[ "$i" -lt "$n" ]] || return 0
  sub="${w[$i]}"
  [[ $((i + 1)) -lt "$n" ]] && obj="${w[$((i + 1))]}"
  case "$sub" in
    rm | rmi) ;;
    container | volume | pod | image | network)
      case "$obj" in rm | prune) ;; *) return 0 ;; esac
      ;;
    system)
      case "$obj" in prune | reset) ;; *) return 0 ;; esac
      ;;
    compose)
      [[ "$obj" == down ]] || return 0
      ;;
    *) return 0 ;;
  esac
  lock_held && return 0
  refuse "removing shared containers, volumes or images needs the podman lock held first (.claude/memory/podman-load-lock.md)"
  return 2
}

# Prints the reason and returns 2 when the simple command whose words are the
# arguments must be refused. $1 is 1 when a `timeout` encloses the command.
judge_command() {
  local guarded="$1"
  shift
  local -a w=("$@")
  local n=$# i=0 j word base
  while [[ "$i" -lt "$n" ]]; do
    word="${w[$i]}"
    case "$word" in
      '!' | '{' | '}' | then | do | else | elif | if | while | until | time | command | builtin | exec | nohup)
        i=$((i + 1))
        ;;
      sudo | doas | env | nice | xargs | timeout)
        [[ "$word" == timeout ]] && guarded=1
        i=$((i + 1))
        while [[ "$i" -lt "$n" ]] && [[ "${w[$i]}" == -* || "${w[$i]}" =~ ^[A-Za-z_][A-Za-z0-9_]*= ]]; do
          case "${w[$i]}" in
            -n | -P | -I | -L | -s | -d | -E | -u | -g | -C | -a | -k) i=$((i + 2)) ;;
            *) i=$((i + 1)) ;;
          esac
        done
        [[ "$word" == timeout ]] && i=$((i + 1))
        ;;
      *)
        [[ "$word" =~ ^[A-Za-z_][A-Za-z0-9_]*= ]] || break
        i=$((i + 1))
        ;;
    esac
  done
  [[ "$i" -lt "$n" ]] || return 0
  word="${w[$i]#\\}"
  base="${word##*/}"
  j=$((i + 1))
  case "$base" in
    cd)
      [[ "$j" -lt "$n" ]] && work_dir="${w[$j]}"
      ;;
    git)
      while [[ "$j" -lt "$n" ]] && [[ "${w[$j]}" == -* ]]; do
        case "${w[$j]}" in
          -C)
            work_dir="${w[$((j + 1))]:-$work_dir}"
            j=$((j + 2))
            ;;
          -c)
            case "${w[$((j + 1))]:-}" in
              commit.gpgsign=false | commit.gpgSign=false | tag.gpgsign=false)
                refuse "every commit is signed; never set ${w[$((j + 1))]}"
                return 2
                ;;
              *) ;;
            esac
            j=$((j + 2))
            ;;
          *) j=$((j + 1)) ;;
        esac
      done
      [[ "$j" -lt "$n" ]] || return 0
      judge_git "${w[@]:$j}" || return $?
      ;;
    gh)
      judge_gh "${w[@]:$j}" || return $?
      ;;
    pkill | killall)
      refuse "'$base' stops every process with that name, other workers' too; stop the PID you started"
      return 2
      ;;
    kill)
      while [[ "$j" -lt "$n" ]]; do
        case "${w[$j]}" in
          %*)
            refuse "'kill %job' names a job of some shell; stop the PID you started"
            return 2
            ;;
          *pgrep* | *pidof*)
            refuse "a kill that looks its target up by name can hit other workers' processes; stop the PID you started"
            return 2
            ;;
          *) ;;
        esac
        j=$((j + 1))
      done
      ;;
    podman | docker)
      judge_containers "${w[@]:$i}" || return $?
      ;;
    podman-compose | docker-compose)
      if [[ "$j" -lt "$n" && "${w[$j]}" == down ]] && ! lock_held; then
        refuse "removing shared containers needs the podman lock held first (.claude/memory/podman-load-lock.md)"
        return 2
      fi
      ;;
    eval)
      judge_string "$guarded" "${w[*]:$j}" || return $?
      ;;
    bash | sh | zsh | dash | ksh)
      while [[ "$j" -lt "$n" ]]; do
        if [[ "${w[$j]}" =~ ^-[a-zA-Z]*c[a-zA-Z]*$ && $((j + 1)) -lt "$n" ]]; then
          judge_string "$guarded" "${w[$((j + 1))]}" || return $?
          break
        fi
        j=$((j + 1))
      done
      ;;
    *) ;;
  esac
  return 0
}

# Prints the reason and returns 2 when the shell text $2 holds a refused
# command or a loop that sleeps unguarded; $1 is 1 under a `timeout`.
judge_string() {
  local guarded="$1" text="$2" rec word depth=0 k
  local -a cmds=() words
  IFS=$'\x1e' read -r -d '' -a cmds < <(tokenize "$text") || true
  for rec in "${cmds[@]+"${cmds[@]}"}"; do
    words=()
    IFS=$'\x1f' read -r -d '' -a words < <(printf '%s' "$rec") || true
    [[ "${#words[@]}" -gt 0 ]] || continue
    k=0
    while [[ "$k" -lt "${#words[@]}" ]]; do
      word="${words[$k]}"
      case "$word" in
        while | until) depth=$((depth + 1)) ;;
        done) [[ "$depth" -gt 0 ]] && depth=$((depth - 1)) ;;
        '!' | '{' | '}' | then | do | else | elif | if | time) ;;
        *) break ;;
      esac
      k=$((k + 1))
    done
    if [[ "$k" -lt "${#words[@]}" && "${words[$k]##*/}" == sleep && "$depth" -gt 0 && "$guarded" -eq 0 ]]; then
      refuse "a wait loop that sleeps needs a bound: run it as timeout <seconds> bash -c 'until …; do sleep …; done'"
      return 2
    fi
    if [[ "$k" -lt "${#words[@]}" && "${words[$k]##*/}" == ln ]] && [[ "$rec" == *podman-load.lock* ]]; then
      lock_inline=1
    fi
    judge_command "$guarded" "${words[@]+"${words[@]}"}" || return $?
  done
  return 0
}

# Prints the reason and returns 2 when the command $1 must be blocked.
verdict() {
  local cmd="$1"
  work_dir="$PWD"
  lock_inline=0
  judge_string 0 "$cmd"
}

# Runs every case: the exit status the hook must give, the lock state
# (`held` or `-`) and the command. A literal \n in a case is a newline.
self_test() {
  local failed=0 count=0 expected lock cmd got held
  self_testing=1
  test_upstreams=" feat/pushed main "
  test_current="feat/pushed"
  held="$(mktemp)"
  printf 'w1 now\n' > "$held"
  while IFS=$'\t' read -r expected lock cmd; do
    [[ -n "$expected" ]] || continue
    count=$((count + 1))
    cmd="${cmd//\\n/$'\n'}"
    if [[ "$lock" == held ]]; then lock_glob="$held"; else lock_glob=/nonexistent/podman-load.lock; fi
    got=0
    verdict "$cmd" > /dev/null || got=$?
    if [[ "$got" != "$expected" ]]; then
      echo "worker_discipline: FAIL: expected $expected, got $got: $cmd" >&2
      failed=1
    fi
  done << 'CASES'
2	-	gh pr update-branch 12
2	-	gh pr update-branch 12 --rebase
2	-	gh api -X PUT repos/o/r/pulls/12/update-branch
2	-	git push --force origin feat/x
2	-	git push --force-with-lease origin feat/x
2	-	git push --force-with-lease=feat/x:abc origin feat/x
2	-	git push --force-if-includes origin feat/x
2	-	git push -f origin feat/x
2	-	git push -uf origin feat/x
2	-	git push origin +feat/x
2	-	git -C /repo push --force origin HEAD:main
2	-	cd /repo && git push --force-with-lease
2	-	bash -c 'git push --force origin feat/x'
2	-	git rebase origin/main
2	-	git rebase -i origin/main
2	-	git rebase --onto origin/main abc123
2	-	git rebase origin/main feat/pushed
2	-	git commit --no-gpg-sign -m "fix: x"
2	-	git -c commit.gpgsign=false commit -m "fix: x"
2	-	git merge --no-gpg-sign origin/main
2	-	git config commit.gpgsign false
2	-	gh api repos/o/r/git/commits -f message=x -f tree=abc
2	-	gh api -X PUT repos/o/r/contents/README.md -f content=eA==
2	-	gh api graphql -f query='mutation { createCommitOnBranch(input: {}) { commit { oid } } }'
2	-	git commit -m "fix: x\n\nauthor of the change"
2	-	git commit -m 'tree walk fixed'
2	-	git commit --message="parent pointer"
2	-	git add -A
2	-	git add --all
2	-	git add .
2	-	git commit -a -m "fix: x"
2	-	git commit -am "fix: x"
2	-	git commit --all -m "fix: x"
2	-	git worktree remove --force .claude/worktrees/x
2	-	pkill -f cargo
2	-	killall node
2	-	kill %1
2	-	kill $(pgrep -f nextest)
2	-	sudo pkill cargo
2	-	until gh pr view 1 --json state | grep -q MERGED; do sleep 30; done
2	-	while true; do sleep 5; done
2	-	while ! test -f done.txt\ndo\n  sleep 10\ndone
2	-	bash -c 'until test -f x; do sleep 1; done'
2	-	nohup bash -c 'until test -f x; do sleep 1; done' &
2	-	podman rm -f ferro-pg
2	-	podman container rm ferro-pg
2	-	podman volume rm ferro-data
2	-	podman volume prune -f
2	-	podman system prune -a
2	-	podman rmi ferro:latest
2	-	docker rm -f ferro-pg
2	-	podman compose down -v
2	-	docker-compose down
2	-	cd /x && podman pod rm p1
0	held	podman rm -f ferro-pg
0	held	podman compose down -v
0	-	l=/tmp/s/podman-load.lock; printf 'w1\n' > "$l.w1" && ln "$l.w1" /tmp/s/podman-load.lock; unlink "$l.w1"; podman rm -f ferro-pg
0	-	podman ps -a
0	-	podman run --rm -d postgres
0	-	podman volume ls
0	-	git push origin feat/x
0	-	git push -u origin feat/x
0	-	git rebase --continue
0	-	git rebase --abort
0	-	git rebase origin/main feat/local
0	-	git commit -m "fix: refuse the tree walk"
0	-	git commit -m "chore: x\n\nThe author list is unchanged."
0	-	git add .claude/hooks/worker_discipline.sh scripts/checks/x.sh
0	-	git add -p src/lib.rs
0	-	git commit --amend --no-edit
0	-	git worktree remove .claude/worktrees/x
0	-	git merge origin/main
0	-	git config --get commit.gpgsign
0	-	gh pr merge 12 --auto
0	-	gh api repos/o/r/git/commits/abc123
0	-	gh api repos/o/r/contents/README.md
0	-	gh issue create --body "never run gh pr update-branch or git push --force or pkill cargo"
0	-	gh issue comment 1 --body 'until x; do sleep 1; done'
0	-	kill 12345
0	-	kill -TERM "$pid"
0	-	timeout 3600 bash -c 'until gh pr view 1 --json state | grep -q MERGED; do sleep 30; done'
0	-	timeout 600 bash -c 'while ! test -f x; do sleep 5; done'
0	-	for i in 1 2 3; do sleep 1; done
0	-	while read -r line; do echo "$line"; done < notes.txt
0	-	sleep 5
0	-	grep -n "pkill\|update-branch" .claude/hooks/worker_discipline.sh
0	-	git commit -m "fix: refuse git push --force"
0	-	cat > notes.md <<'EOF'\nuntil x; do sleep 1; done\ngit push --force\nEOF\necho done
CASES
  rm -f "$held"
  if [[ "$failed" -ne 0 ]]; then
    exit 1
  fi
  echo "worker_discipline: self-test OK ($count cases)."
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
  exit 0
fi

payload="$(cat)"
if command -v jq > /dev/null 2>&1; then
  cmd="$(printf '%s' "$payload" | jq -r '.tool_input.command // empty' 2> /dev/null || true)"
else
  cmd="$payload"
fi
[[ -n "${cmd:-}" ]] || exit 0

status=0
reason="$(verdict "$cmd")" || status=$?
if [[ "$status" -ne 0 ]]; then
  echo "$reason" >&2
  exit 2
fi
exit 0
