#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Watches for a republished Task Planning text (#371), so the re-pin of
# docs/architecture.md section 2.1 ("Moving to a republished text") starts
# from a filed issue. It reads three sources:
#   1. the tags of openEHR/specifications-PROC: any tag outside KNOWN_TAGS;
#   2. the licence statements at the head of the default branch: LICENSE and
#      each rendered document, for the statements scripts/vendor/proc.sh
#      checks at the pin;
#   3. the consultation topic on discourse.openehr.org: any post after
#      LAST_POST.
# Each signal files one issue titled "Task Planning republication: <signal>",
# deduplicated by that exact title over open and closed issues.
#
# Run colour: a transport failure or an unexpected JSON shape exits non-zero;
# a quiet poll and a poll that files are both green.
#
# Usage: scripts/watch/tp-republication.sh [--self-test]
# Env: DRY_RUN=1 (report, file nothing), GH_TOKEN for gh.
# No specification governs the watcher: FerroTASK's own design.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# ---- data ---------------------------------------------------------------
REPO="openEHR/specifications-PROC"
KNOWN_TAGS=(
  Release-1.0.0 Release-1.0.0v1 Release-1.0.0v2
  Release-1.5.0 Release-1.5.0v1 Release-1.5.0v2 Release-1.5.0v3
  Release-1.6.0 Release-1.6.0v1 Release-1.6.0v2
  Release-1.7.0
)
LICENCE_STATEMENT="Attribution-ShareAlike 3.0 Unported"
DOC_STATEMENT="Creative Commons Attribution-NoDerivs 3.0 Unported."
DOCS=(overview task_planning decision_language tp_vml process_examples)
TOPIC_URL="https://discourse.openehr.org/t/17430.json"
TOPIC_PAGE="https://discourse.openehr.org/t/community-consultation-task-planning-specification-licensing-change/17430"
LAST_POST=6

DRY_RUN="${DRY_RUN:-0}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "tp-republication: $*" >&2
  exit 1
}

# Prints each tag of the JSON array of tag names in $1 that KNOWN_TAGS lacks.
new_tags() {
  local file=$1 tag known
  jq -e 'type == "array" and all(.[]; type == "string")' "$file" >/dev/null ||
    fail "the tag list is not an array of names"
  local names
  names=$(jq -r '.[]' "$file" | LC_ALL=C sort) || return 1
  while IFS= read -r tag; do
    [[ -n "$tag" ]] || continue
    known=0
    for k in "${KNOWN_TAGS[@]}"; do
      [[ "$tag" == "$k" ]] && known=1
    done
    [[ "$known" == 1 ]] || printf '%s\n' "$tag"
  done <<<"$names"
}

# Prints the post numbers after LAST_POST in the topic JSON in $1.
new_posts() {
  local file=$1
  jq -e '.post_stream.posts | type == "array" and all(.[]; (.post_number | type) == "number")' \
    "$file" >/dev/null 2>&1 || fail "the topic JSON has no post_stream.posts with post numbers"
  jq -e '(.highest_post_number | type) == "number"' "$file" >/dev/null ||
    fail "the topic JSON has no highest_post_number"
  local highest
  highest=$(jq -r '.highest_post_number' "$file")
  local n
  for ((n = LAST_POST + 1; n <= highest; n++)); do
    printf '%s\n' "$n"
  done
}

# Prints the signals the three sources raise, one per line, from the files
# under $1: tags.json, LICENSE, <doc>.html for each of DOCS, topic.json.
signals() {
  local dir=$1 tags posts tag doc n
  tags=$(new_tags "$dir/tags.json") || return 1
  posts=$(new_posts "$dir/topic.json") || return 1
  while IFS= read -r tag; do
    [[ -n "$tag" ]] && printf 'new PROC tag %s\n' "$tag"
  done <<<"$tags"
  grep -qF "$LICENCE_STATEMENT" "$dir/LICENSE" ||
    printf 'LICENSE no longer says %s\n' "$LICENCE_STATEMENT"
  for doc in "${DOCS[@]}"; do
    grep -qF "$DOC_STATEMENT" "$dir/$doc.html" ||
      printf '%s.html no longer says %s\n' "$doc" "${DOC_STATEMENT%.}"
  done
  while IFS= read -r n; do
    [[ -n "$n" ]] && printf 'post %s on the consultation topic\n' "$n"
  done <<<"$posts"
  return 0
}

# Fetches the three sources into $1; any transport failure is fatal.
fetch() {
  local dir=$1 doc branch
  gh api "repos/$REPO/tags?per_page=100" --paginate --jq '[.[].name]' >"$dir/tags.raw" ||
    fail "the tags of $REPO could not be read"
  jq -s 'add' "$dir/tags.raw" >"$dir/tags.json" || fail "the tag pages did not join"
  branch=$(gh api "repos/$REPO" --jq '.default_branch') ||
    fail "the default branch of $REPO could not be read"
  [[ -n "$branch" ]] || fail "$REPO names no default branch"
  gh api -H "Accept: application/vnd.github.raw" "repos/$REPO/contents/LICENSE?ref=$branch" \
    >"$dir/LICENSE" || fail "LICENSE could not be read"
  for doc in "${DOCS[@]}"; do
    gh api -H "Accept: application/vnd.github.raw" "repos/$REPO/contents/docs/$doc.html?ref=$branch" \
      >"$dir/$doc.html" || fail "docs/$doc.html could not be read"
  done
  curl -fsS --max-time 60 -A "ferrotask-tp-republication-watcher" "$TOPIC_URL" >"$dir/topic.json" ||
    fail "the consultation topic could not be read"
}

# Returns the open milestone with the earliest due date.
milestone() {
  gh api "repos/{owner}/{repo}/milestones?state=open&sort=due_on&direction=asc&per_page=100" \
    --jq '[.[] | select(.due_on != null)][0].title // empty'
}

# Writes the issue body for one signal into $2.
body() {
  local signal=$1 out=$2
  cat >"$out" <<EOF
The Task Planning republication watcher found: **$signal**.

Sources: the tags of https://github.com/$REPO, the licence statements at the head of its default branch, and the consultation topic $TOPIC_PAGE.

Under the openEHR Licensing Changes Policy v1.0 only an explicit republication carries a new licence. Check whether this is one. If it is, the owner picks the line FerroTASK follows (OC8), and the re-pin of \`docs/architecture.md\` section 2.1 runs one pull request per repository:

- [ ] **The pin.** The PROC row of \`docs/VERSIONS.md\` names the republished text by repository, commit and tag, with a new tree digest. \`scripts/vendor/proc.sh\` checks the republished licence and status statements, and \`PROVENANCE.md\` states them.
- [ ] **The patches.** \`scripts/vendor/apply-patches.sh proc\` runs over the new text, and each patch stays, is deleted with its \`errata\` issue recording the correcting pin, or is rebased at its new lines under the same name.
- [ ] **FerroEHR.** Its PROC pin and its copies of the patches move in a FerroEHR issue filed beside this one, and \`openehr-proc\` moves first if the class tables changed.
- [ ] **The record.** The status FerroTASK quotes changes from RETIRED in sections 2, 2.1 and 3, the README and the corpus row of section 14.
- [ ] **The licence consequences.** Under CC BY or CC0 the owner revisits the patch format of owner decision 12 and section 14.1's residual risk paragraph; under CC BY-SA the patched text may be shared only under CC BY-SA.

If it is no republication, record why here and update the data at the top of \`scripts/watch/tp-republication.sh\` so the watcher stays quiet.

_Opened by \`.github/workflows/tp-republication-watcher.yml\`._
EOF
}

# Files one issue per signal, unless an issue with the exact title exists.
file_signals() {
  local list=$1 signal title found due filed=0
  due=""
  while IFS= read -r signal; do
    [[ -n "$signal" ]] || continue
    title="Task Planning republication: $signal"
    gh issue list --state all --limit 1000 --search "in:title \"$title\"" --json title \
      >"$tmp/found.json" || fail "the issue search failed"
    found=$(jq --arg t "$title" '[.[] | select(.title == $t)] | length' "$tmp/found.json") ||
      fail "the issue search answered an unexpected shape"
    if [[ "$found" != 0 ]]; then
      echo "  $title: already filed"
      continue
    fi
    body "$signal" "$tmp/body.md"
    if [[ "$DRY_RUN" == 1 ]]; then
      echo "  would file: $title"
      sed 's/^/    | /' "$tmp/body.md"
      continue
    fi
    if [[ -z "$due" ]]; then
      due=$(milestone) || fail "the milestones could not be read"
      [[ -n "$due" ]] || fail "no open milestone has a due date"
    fi
    bash "$root/scripts/gh/fields.sh" new task high medium --title "$title" \
      --body-file "$tmp/body.md" --label spec:PROC --label chore --milestone "$due"
    filed=$((filed + 1))
  done <"$list"
  echo "tp-republication: $filed issue(s) filed."
}

# ---- self-test ----------------------------------------------------------
self_test() {
  local dir="$tmp/fixture" doc got
  mkdir -p "$dir"
  quiet() {
    jq -n '$ARGS.positional' --args "${KNOWN_TAGS[@]}" >"$dir/tags.json"
    printf 'Creative Commons\n%s (CC BY-SA 3.0)\n' "$LICENCE_STATEMENT" >"$dir/LICENSE"
    for doc in "${DOCS[@]}"; do
      printf '<p>%s</p>\n' "$DOC_STATEMENT" >"$dir/$doc.html"
    done
    jq -n --argjson n "$LAST_POST" \
      '{highest_post_number: $n, post_stream: {posts: [range(1; $n + 1) | {post_number: .}]}}' \
      >"$dir/topic.json"
  }
  expect() {
    local name=$1 want=$2
    got=$(signals "$dir")
    [[ "$got" == "$want" ]] || {
      printf 'tp-republication: self-test FAILED (%s)\ngot:\n%s\nwant:\n%s\n' "$name" "$got" "$want" >&2
      exit 1
    }
  }
  quiet
  expect "quiet" ""

  jq '. + ["Republished-2027"]' "$dir/tags.json" >"$dir/t" && mv "$dir/t" "$dir/tags.json"
  expect "a new tag of any name" "new PROC tag Republished-2027"

  quiet
  printf 'Creative Commons Attribution 4.0 International\n' >"$dir/LICENSE"
  expect "a changed LICENSE" "LICENSE no longer says $LICENCE_STATEMENT"

  quiet
  printf '<p>Creative Commons Zero</p>\n' >"$dir/tp_vml.html"
  expect "a changed document statement" "tp_vml.html no longer says ${DOC_STATEMENT%.}"

  quiet
  jq '.highest_post_number = 8' "$dir/topic.json" >"$dir/t" && mv "$dir/t" "$dir/topic.json"
  expect "new consultation posts" "post 7 on the consultation topic
post 8 on the consultation topic"

  quiet
  printf '{"tags": []}\n' >"$dir/tags.json"
  if (signals "$dir" >/dev/null 2>&1); then
    echo "tp-republication: self-test FAILED (a tag list of the wrong shape passed)" >&2
    exit 1
  fi
  quiet
  printf '{"post_stream": {}}\n' >"$dir/topic.json"
  if (signals "$dir" >/dev/null 2>&1); then
    echo "tp-republication: self-test FAILED (a topic of the wrong shape passed)" >&2
    exit 1
  fi
  echo "tp-republication: self-test OK (quiet, each of the three signals, and two refused shapes)."
}

case "${1:-}" in
  "") ;;
  --self-test)
    command -v jq >/dev/null 2>&1 || fail "jq is required"
    self_test
    exit 0
    ;;
  *)
    echo "usage: $0 [--self-test]" >&2
    exit 2
    ;;
esac

for bin in jq gh curl; do
  command -v "$bin" >/dev/null 2>&1 || fail "$bin is required"
done
fetch "$tmp"
signals "$tmp" >"$tmp/signals"
if [[ ! -s "$tmp/signals" ]]; then
  echo "tp-republication: quiet, no sign of a republished Task Planning text."
  exit 0
fi
sed 's/^/  signal: /' "$tmp/signals"
file_signals "$tmp/signals"
