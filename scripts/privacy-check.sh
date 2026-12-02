#!/usr/bin/env bash
# Blocks personal or machine-identifying data from entering this public repository.
#
# Usage:
#   scripts/privacy-check.sh --staged          scan lines added in the staged diff (pre-commit)
#   scripts/privacy-check.sh --all             scan every tracked file (CI / manual audit)
#   scripts/privacy-check.sh --message <file>  scan a commit message (commit-msg)
#
# Extra private terms (project names, usernames, domains...) go in `.privacy-denylist`
# at the repository root, one per line. That file is gitignored so the terms
# themselves never get published. CI can supply it through PRIVACY_DENYLIST.

set -euo pipefail

mode="${1:---staged}"
root="$(git rev-parse --show-toplevel)"
self="scripts/privacy-check.sh"

patterns=(
  'abs-windows-user-path|[A-Za-z]:[\\/]+Users[\\/]+[A-Za-z0-9_]'
  'abs-unix-home-path|/home/[A-Za-z0-9_]'
  'abs-macos-user-path|/Users/[A-Za-z0-9_]'
  'email|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}'
  # Not preceded by a digit/letter/dot, so semver build metadata (1.0.0+20240101) is not a phone.
  'phone|(^|[^0-9A-Za-z.])\+[0-9]{8,15}'
  'ipv4|(^|[^0-9.])([0-9]{1,3}\.){3}[0-9]{1,3}([^0-9.]|$)'
  'private-key|-----BEGIN [A-Z ]*PRIVATE KEY-----'
)

# Placeholders that are safe to publish: RFC 2606 example domains (and subdomains), loopback,
# and the RFC 5737 documentation address ranges (192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24).
allow='@([A-Za-z0-9-]+\.)*example\.(com|org|net)|noreply@|\+1555[0-9]*|(^|[^0-9.])(127\.0\.0\.1|0\.0\.0\.0)([^0-9.]|$)|(^|[^0-9.])(192\.0\.2|198\.51\.100|203\.0\.113)\.[0-9]{1,3}([^0-9.]|$)'

denylist=()
if [[ -f "$root/.privacy-denylist" ]]; then
  while IFS= read -r term; do
    term="${term%$'\r'}"
    [[ -z "$term" || "$term" == \#* ]] && continue
    denylist+=("$term")
  done < "$root/.privacy-denylist"
fi
# An undefined Azure Pipelines variable arrives as the literal "$(NAME)": treat it as unset.
if [[ -n "${PRIVACY_DENYLIST:-}" && "$PRIVACY_DENYLIST" != '$('* ]]; then
  IFS=',' read -ra extra <<< "$PRIVACY_DENYLIST"
  for term in "${extra[@]}"; do [[ -n "$term" ]] && denylist+=("$term"); done
fi

denyfile="$(mktemp)"
# Terms and text are lower-cased and matched without -i: Git for Windows' grep aborts on -i with -f.
printf '%s\n' "${denylist[@]}" | tr '[:upper:]' '[:lower:]' > "$denyfile"
(( ${#denylist[@]} == 0 )) && : > "$denyfile"

findings=0

report() { # location, rule
  echo "privacy-check: [$2] $1" >&2
  findings=$((findings + 1))
}

scan_line() { # location, text
  local loc="$1" text="$2" entry rule regex term hit
  for entry in "${patterns[@]}"; do
    rule="${entry%%|*}"
    regex="${entry#*|}"
    hit="$(grep -oE -- "$regex" <<< "$text" || true)"
    [[ -z "$hit" ]] && continue
    hit="$(grep -vE -- "$allow" <<< "$hit" || true)"
    [[ -n "$hit" ]] && report "$loc" "$rule"
  done
  [[ -s "$denyfile" ]] && tr '[:upper:]' '[:lower:]' <<< "$text" | grep -qF -f "$denyfile" && report "$loc" "denylisted-term"
  return 0
}

# Scans many lines with one grep per rule (forking per line is far too slow on Windows).
# $1 = file of locations, $2 = file of texts; line N of one describes line N of the other.
scan_batch() {
  local locs="$1" texts="$2" entry rule regex term hit n text matches
  for entry in "${patterns[@]}"; do
    rule="${entry%%|*}"
    regex="${entry#*|}"
    while IFS= read -r hit; do
      n="${hit%%:*}"
      text="${hit#*:}"
      matches="$(grep -oE -- "$regex" <<< "$text" | grep -vE -- "$allow" || true)"
      [[ -n "$matches" ]] && report "$(sed -n "${n}p" "$locs")" "$rule"
    done < <(grep -nE -- "$regex" "$texts" || true)
  done
  if [[ -s "$denyfile" ]]; then
    while IFS= read -r loc; do
      report "$loc" "denylisted-term"
    done < <(tr '[:upper:]' '[:lower:]' < "$texts" | grep -nF -f "$denyfile" | cut -d: -f1 | awk 'NR==FNR { want[$1]; next } FNR in want' - "$locs" || true)
  fi
  return 0
}

work="$(mktemp -d)"
trap 'rm -rf "$work" "$denyfile"' EXIT

case "$mode" in
  --staged)
    git diff --cached -U0 --no-color --diff-filter=ACMR | awk -v self="$self" \
      -v locs="$work/locs" -v texts="$work/texts" '
        /^\+\+\+ b\// { file = substr($0, 7); next }
        /^\+\+\+ /    { file = ""; next }
        /^@@/         { match($0, /\+[0-9]+/); line = substr($0, RSTART + 1, RLENGTH - 1) + 0; next }
        /^\+/         { if (file != "" && file != self) { print file ":" line > locs; print substr($0, 2) > texts }; line++ }
      '
    touch "$work/locs" "$work/texts"
    scan_batch "$work/locs" "$work/texts"
    # Commit metadata is published too: the author email must be a no-reply address.
    author_email="$(git var GIT_AUTHOR_IDENT | sed -E 's/.*<([^>]*)>.*/\1/')"
    if ! grep -qE -- '(^|[.+])noreply@|@users\.noreply\.github\.com$|@example\.(com|org|net)$' <<< "$author_email"; then
      report "git config user.email" "author-email-not-noreply"
    fi
    # Staged file names can leak too.
    while IFS= read -r name; do scan_line "path:$name" "$name"; done \
      < <(git diff --cached --name-only --diff-filter=ACR)
    if command -v gitleaks >/dev/null 2>&1; then
      gitleaks git --pre-commit --staged --redact --no-banner "$root" || findings=$((findings + 1))
    fi
    ;;
  --all)
    # One grep pass per rule over the whole tree; per-line scanning is too slow here.
    cd "$root"
    files=()
    while IFS= read -r name; do
      [[ "$name" == "$self" ]] && continue
      files+=("$name")
    done < <(git ls-files --cached --others --exclude-standard)
    printf '%s\n' "${files[@]}" > "$work/names"
    sed 's/^/path:/' "$work/names" > "$work/namelocs"
    scan_batch "$work/namelocs" "$work/names"
    (( ${#files[@]} == 0 )) && exit 0
    for entry in "${patterns[@]}"; do
      rule="${entry%%|*}"
      regex="${entry#*|}"
      while IFS= read -r hit; do
        # hit = file:line:match
        match="${hit#*:*:}"
        grep -qE -- "$allow" <<< "$match" && continue
        report "${hit%:"$match"}" "$rule"
      done < <(grep -nHoIE -- "$regex" "${files[@]}" || true)
    done
    if [[ -s "$denyfile" ]]; then
      while IFS= read -r hit; do
        report "$(cut -d: -f1,2 <<< "$hit")" "denylisted-term"
      done < <(for f in "${files[@]}"; do grep -Iq . "$f" 2>/dev/null || continue; tr '[:upper:]' '[:lower:]' < "$f" | grep -nF -f "$denyfile" | sed "s|^|$f:|"; done || true)
    fi
    ;;
  --message)
    # Comment lines (git's template) are blanked so line numbers stay aligned.
    sed -E 's/^#.*//' "$2" > "$work/texts"
    awk '{ print "commit-message:" NR }' "$work/texts" > "$work/locs"
    scan_batch "$work/locs" "$work/texts"
    ;;
  *)
    echo "usage: $0 --staged | --all | --message <file>" >&2
    exit 2
    ;;
esac

if (( findings > 0 )); then
  echo "privacy-check: $findings finding(s). Remove personal paths/data before committing." >&2
  exit 1
fi
