#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Console-literal guard: every word the operator console draws comes from
# its Fluent catalog, and every message of the catalog is in every language
# the console ships (#1056). FerroUI holds its own crate to the first half
# with its stray-literal guard, whose reading this guard shares. No
# specification governs this: our own design.
#
# It reads the hand-written .rs files under app/ferrotask-console/src, up to
# each file's `#[cfg(test)]` module, and any Askama template (.html) under
# app/ferrotask-console/templates, and refuses a string literal that reads
# as words a reader sees:
#
#   1. the value of an attribute a reader sees or hears (`aria-label`,
#      `title`, `placeholder`, `alt`, `data-label`, `aria-description`,
#      `aria-roledescription`, `aria-valuetext`, `label`) holding a letter;
#   2. a literal between two tags (`>"Close"<`) or alone on its line,
#      holding a letter;
#   3. any other literal holding words: an upper-case letter, or a space
#      next to a letter, outside its `{}` placeables, and not a class list;
#      in a literal of markup the tags and attributes are passed over and
#      the text between them read.
#
# A single lower-case word (`=> "active"`) reads as a key or a code and is
# passed over. Lines that speak to a developer are passed over: `expect(`,
# log macros, `write!(f`, `f.write_str(`, a lint's `reason`, assertions and
# attributes. A literal the guard reads wrong is allowed, and a file whose
# words never reach a page is skipped, by a line of
# scripts/checks/console-literals-allow.txt:
#
#   allow <awk regex matched against the literal>                # the reason
#   skip <path or directory prefix from the repository root>     # the reason
#
# It then reads the catalogs under app/ferrotask-console/locales: English
# (`en`) is the reference, and every other language directory holds each of
# its files with every message id English holds, and no file English lacks.
#
#   scripts/checks/console-literals.sh               the checkout
#   scripts/checks/console-literals.sh --root DIR    another checkout
#   scripts/checks/console-literals.sh --self-test
#
# Exit 0 when clean, 1 naming each finding, 2 on a usage error.

set -Eeuo pipefail

console="app/ferrotask-console"
allow_file="scripts/checks/console-literals-allow.txt"

# Prints file:line: "literal" for every stray literal of the .rs files
# under the checkout at $1.
literals() {
  local tree="$1" files=() file allow="/dev/null"
  while IFS= read -r file; do
    files+=("$file")
  done < <(cd "$tree" && find "$console/src" -type f -name '*.rs' | LC_ALL=C sort)
  [[ "${#files[@]}" -gt 0 ]] || return 0
  [[ ! -f "$tree/$allow_file" ]] || allow="$allow_file"
  (
    cd "$tree"
    awk -v allowfile="$allow" '
      function wordy(t,    bare, n, i, toks, plain) {
        bare = t
        gsub(/\\u\{[0-9A-Fa-f]+\}/, "", bare)
        gsub(/\{[^{}]*\}/, "", bare)
        if (bare !~ /[A-Za-z]/) return 0
        if (bare ~ /^ (hidden|disabled|checked|selected|open|required|readonly|multiple|inert)$/) return 0
        if (bare ~ /<\/?[a-z]/ || bare ~ /^ [a-z][a-z-]*=\\"/) {
          if (bare ~ /(^|[ \t])(aria-label|title|placeholder|alt|data-label|aria-description|aria-roledescription|aria-valuetext|label)=\\"[^"]*[A-Za-z]/) return 1
          gsub(/<\/?[a-z][a-z0-9]*([ \t][^<>]*)?\/?>/, " ", bare)
          gsub(/(^|[ \t])[a-z][a-z-]*=\\"[^"]*\\"/, " ", bare)
        }
        n = split(bare, toks, /[ \t]+/)
        plain = 1
        for (i = 1; i <= n; i++) if (toks[i] != "" && toks[i] !~ /^(fui|is|has)-[a-z0-9-]+$/) plain = 0
        if (plain) return 0
        if (bare ~ /[A-Z]/) return 1
        if (bare ~ /[A-Za-z][ \t]/ || bare ~ /[ \t][A-Za-z]/) return 1
        return 0
      }
      function classes(t,    n, i, toks) {
        n = split(t, toks, /[ \t]+/)
        for (i = 1; i <= n; i++) if (toks[i] != "" && toks[i] !~ /^(fui|is|has)-[a-z0-9-]+$/) return 0
        return 1
      }
      BEGIN {
        nallow = 0
        nskip = 0
        while ((getline line < allowfile) > 0) {
          sub(/[ \t]+#.*$/, "", line)
          if (line ~ /^[ \t]*(#|$)/) continue
          if (line ~ /^allow[ \t]+/) {
            sub(/^allow[ \t]+/, "", line)
            sub(/[ \t]+$/, "", line)
            allow[++nallow] = line
          } else if (line ~ /^skip[ \t]+/) {
            sub(/^skip[ \t]+/, "", line)
            sub(/[ \t]+$/, "", line)
            skip[++nskip] = line
          } else {
            print "console-literals: " allowfile ": unreadable line: " line > "/dev/stderr"
            exit 2
          }
        }
        visible = "(^|[^A-Za-z-])(aria-label|title|placeholder|alt|data-label|aria-description|aria-roledescription|aria-valuetext|label)[ \t]*=[ \t]*$"
      }
      FNR == 1 {
        off = 0
        for (i = 1; i <= nskip; i++) if (index(FILENAME, skip[i]) == 1) off = 1
        if ($0 ~ /@generated/) off = 1
      }
      off { next }
      /^#\[cfg\(test\)\]/ { off = 1; next }
      /^[ \t]*\/\// { next }
      /^[ \t]*#!?\[/ { next }
      /reason = "|expect\(|warn!\(|error!\(|info!\(|debug!\(|trace!\(|write!\(f|write_str\(|debug_struct\(|\.field\(|assert|panic!\(|unreachable!\(|include_str!\(|env!\(/ { next }
      {
        code = $0
        while ((s = index(code, "r#\"")) > 0) {
          rest = substr(code, s + 3)
          e = index(rest, "\"#")
          if (e == 0) { code = substr(code, 1, s - 1); break }
          code = substr(code, 1, s - 1) substr(rest, e + 2)
        }
        n = length(code)
        i = 1
        while (i <= n) {
          c = substr(code, i, 1)
          if (c == "'"'"'" && substr(code, i + 2, 1) == "'"'"'") { i += 3; continue }
          if (c != "\"") { i++; continue }
          start = i
          lit = ""
          i++
          while (i <= n) {
            c = substr(code, i, 1)
            if (c == "\\") { lit = lit substr(code, i, 2); i += 2; continue }
            if (c == "\"") break
            lit = lit c
            i++
          }
          pre = substr(code, 1, start - 1)
          after = substr(code, i + 1)
          i++
          hit = 0
          if (pre ~ visible) {
            hit = lit ~ /[A-Za-z]/
          } else if (pre ~ /[A-Za-z:-]=$/) {
            hit = 0
          } else if (pre ~ />[ \t]*$/ && after ~ /^[ \t]*</) {
            hit = lit ~ /[A-Za-z]/
          } else if (pre ~ /^[ \t]*$/ && after ~ /^[ \t]*$/) {
            hit = lit ~ /[A-Za-z]/ && !classes(lit) && (lit !~ /^ |</ || wordy(lit))
          } else {
            hit = wordy(lit)
          }
          if (!hit) continue
          allowed = 0
          for (a = 1; a <= nallow; a++) if (lit ~ allow[a]) allowed = 1
          if (!allowed) print FILENAME ":" FNR ": \"" lit "\""
        }
      }
    ' ${files[@]+"${files[@]}"}
  )
}

# Prints file:line for every text of a template under the checkout at $1.
templates() {
  local tree="$1" files=() file
  [[ -d "$tree/$console/templates" ]] || return 0
  while IFS= read -r file; do
    files+=("$file")
  done < <(cd "$tree" && find "$console/templates" -type f -name '*.html' | LC_ALL=C sort)
  [[ "${#files[@]}" -gt 0 ]] || return 0
  (
    cd "$tree"
    awk '
      {
        text = $0
        gsub(/\{\{[^}]*\}\}|\{%[^%]*%\}|\{#[^#]*#\}/, "", text)
        if (text ~ /(^|[ \t])(aria-label|title|placeholder|alt|data-label|aria-description|aria-roledescription|aria-valuetext|label)="[^"]*[A-Za-z]/) {
          print FILENAME ":" FNR ": a reader\x27s attribute holds words"
          next
        }
        gsub(/<[^<>]*>/, " ", text)
        gsub(/&[a-z]+;|&#[0-9]+;/, " ", text)
        if (text ~ /[A-Za-z]/) print FILENAME ":" FNR ": \"" text "\""
      }
    ' ${files[@]+"${files[@]}"}
  )
}

# Prints the message ids of the Fluent file $1, sorted.
ids() {
  sed -n 's/^\([a-z][a-z0-9-]*\) =.*/\1/p' "$1" | LC_ALL=C sort -u
}

# Prints each message of English that another language under the checkout
# at $1 lacks, each file of English it lacks, and each file it holds that
# English does not.
catalogs() {
  local tree="$1" locales reference dir tag file name
  locales="$tree/$console/locales"
  reference="$locales/en"
  if [[ ! -d "$reference" ]]; then
    echo "$console/locales/en: the reference catalog is missing"
    return 0
  fi
  for dir in "$locales"/*/; do
    tag="$(basename "$dir")"
    [[ "$tag" != en ]] || continue
    for file in "$reference"/*.ftl; do
      name="$(basename "$file")"
      if [[ ! -f "$dir$name" ]]; then
        echo "$console/locales/$tag/$name: missing; English holds it"
        continue
      fi
      LC_ALL=C comm -23 <(ids "$file") <(ids "$dir$name") |
        sed "s|^|$console/locales/$tag/$name: no message |"
    done
    for file in "$dir"*.ftl; do
      [[ -f "$file" ]] || continue
      name="$(basename "$file")"
      [[ -f "$reference/$name" ]] || echo "$console/locales/$tag/$name: English holds no such file"
    done
  done
}

check() {
  local tree="$1" found missing status=0
  found="$(
    literals "$tree"
    templates "$tree"
  )"
  missing="$(catalogs "$tree")"
  if [[ -n "$found" ]]; then
    status=1
    echo "console-literals: a word the console draws is not in its catalog:" >&2
    printf '%s\n' "$found" | sed 's/^/  /' >&2
    echo "move each string into $console/locales/en/ferrotask-console.ftl and draw it through Msg, or allow a literal no reader sees in $allow_file with the reason." >&2
  fi
  if [[ -n "$missing" ]]; then
    status=1
    echo "console-literals: a language the console ships lacks a message:" >&2
    printf '%s\n' "$missing" | sed 's/^/  /' >&2
    echo "add each message to that language's catalog, and each file English holds." >&2
  fi
  [[ "$status" -eq 0 ]] || return 1
  echo "console-literals: OK, every word the console draws is in its catalog, and every language holds every message."
}

# Writes the line $2 as the body of a function into the file $1.
drawn() {
  printf 'fn drawn() {\n%s\n}\n' "$2" > "$1"
}

self_test() {
  local work tree pages bad
  work="$(mktemp -d)"
  trap 'rm -rf "${work:?}"' RETURN
  fail() {
    echo "console-literals: self-test FAILED: $*" >&2
    exit 1
  }
  tree="$work/repo"
  pages="$tree/$console/src/pages"
  mkdir -p "$pages" "$tree/$console/src/config" "$tree/$console/locales/en" \
    "$tree/$console/locales/nl" "$tree/scripts/checks"
  {
    echo 'skip app/ferrotask-console/src/config/   # start-up errors, never on a page'
    echo 'allow ^[A-Z][A-Z0-9_]+$                 # an environment variable or a class name'
  } > "$tree/$allow_file"
  cat > "$pages/clean.rs" << 'EOF'
fn page(locale: &Locale) -> Html {
    let state = match status {
        "active" => Mark::Ok,
        _ => Mark::Neutral,
    };
    let class = "fui-card is-open";
    let markup = format!("<td class=\"{}\">{}</td>", class, tr(locale, Msg::Title));
    let key = "RECORD_EVENT";
    tracing::warn!("the call failed: {error}");
    let found = value.expect("the value should have been read");
    markup
}

#[cfg(test)]
mod tests {
    const SHOWN: &str = "Words only a test reads";
}
EOF
  drawn "$tree/$console/src/config/settings.rs" '    "must name a host"'
  printf '# The title.\ntitle = Instances\n# The lead.\nlead = Running executions\n' > "$tree/$console/locales/en/ferrotask-console.ftl"
  printf 'title = Instanties\nlead = Lopende uitvoeringen\n' > "$tree/$console/locales/nl/ferrotask-console.ftl"
  check "$tree" > /dev/null 2> "$work/err" || fail "a clean tree was refused: $(cat "$work/err")"
  for bad in \
    '    let words = "Running executions";' \
    '    let html = "<p>No executions</p>";' \
    '    let html = format!("<button aria-label=\"close\">{x} </button>");' \
    '    let title = "Instances";' \
    '    let lead = format!("{count} executions shown");'; do
    drawn "$pages/bad.rs" "$bad"
    if check "$tree" > /dev/null 2> "$work/err"; then
      fail "a stray literal passed: $bad"
    fi
    grep -qF "$console/src/pages/bad.rs:2:" "$work/err" || fail "the refusal did not name bad.rs:2 for $bad: $(cat "$work/err")"
  done
  rm "${pages:?}/bad.rs"
  mkdir -p "$tree/$console/templates"
  printf '<section>{{ title }}</section>\n<p>Every status</p>\n' > "$tree/$console/templates/page.html"
  if check "$tree" > /dev/null 2> "$work/err"; then
    fail "a word in a template passed"
  fi
  grep -qF "$console/templates/page.html:2:" "$work/err" || fail "the refusal did not name page.html:2: $(cat "$work/err")"
  rm "${tree:?}/$console/templates/page.html"
  check "$tree" > /dev/null 2> "$work/err" || fail "the tree was refused once the template was gone: $(cat "$work/err")"
  printf 'title = Instanties\n' > "$tree/$console/locales/nl/ferrotask-console.ftl"
  if check "$tree" > /dev/null 2> "$work/err"; then
    fail "a language lacking a message passed"
  fi
  grep -qF "locales/nl/ferrotask-console.ftl: no message lead" "$work/err" || fail "the refusal did not name the missing message: $(cat "$work/err")"
  mv "$tree/$console/locales/nl/ferrotask-console.ftl" "$tree/$console/locales/nl/other.ftl"
  if check "$tree" > /dev/null 2> "$work/err"; then
    fail "a language lacking a file passed"
  fi
  grep -qF "locales/nl/ferrotask-console.ftl: missing" "$work/err" || fail "the refusal did not name the missing file: $(cat "$work/err")"
  grep -qF "locales/nl/other.ftl: English holds no such file" "$work/err" || fail "the refusal did not name the extra file: $(cat "$work/err")"
  echo "console-literals: self-test OK (words in code, in markup, in a reader's attribute and in a template refused by file and line; keys, classes, codes, log lines, test modules and skipped files passed; a missing message, a missing file and an extra file of a language refused)."
}

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
case "${1:-}" in
  "") check "$root" ;;
  --root) check "${2:?--root needs a directory}" ;;
  --self-test) self_test ;;
  *)
    echo "usage: $0 [--root DIR | --self-test]" >&2
    exit 2
    ;;
esac
