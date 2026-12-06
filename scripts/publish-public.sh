#!/usr/bin/env bash
# Publishes this repository's main to its public mirror, filtered.
#
#   scripts/publish-public.sh [--dry-run] [--rewrite] [--source REPO] [--ref REF] [--remote URL] [--state DIR]
#
# Every run clones REF (main) from REPO (this repository) and rewrites its whole history with
# git filter-repo and the rules in the state directory (default ~/.local/share/vendetta-publish):
#   replace.txt   --replace-text rules for file contents
#   messages.txt  --replace-message rules for commit messages
#   strip.txt     blob IDs to drop (--strip-blobs-with-ids)
#   paths.txt     optional; paths left out of every commit (--invert-paths --paths-from-file)
#   gate.txt      extended regexes, one per line, that must not appear in what is published
#   gitleaks.toml gitleaks config for the new commits
#   last          "<private commit> <public commit>" of the last publish
#   token-command optional; prints the push token when GH_TOKEN is unset
# The rewrite is deterministic, so commits already published keep their IDs. The script
# refuses to publish when the public main is not an ancestor of the rewritten main (a rule or
# history changed), when the new commits' files, paths, or messages match gate.txt, or when
# gitleaks finds anything in them. It pushes only main, as a fast-forward. After a rule
# change, --rewrite checks the whole rewritten history instead and replaces the public main
# (--force-with-lease on the main it read).
# Needs git-filter-repo and gitleaks on PATH.
set -euo pipefail

dry=0
rewrite=0
source_repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
ref=main
remote=https://github.com/vendetta-corp/vendetta.git
state=${VENDETTA_PUBLISH_STATE:-$HOME/.local/share/vendetta-publish}
while [ $# -gt 0 ]; do
  case $1 in
    --dry-run) dry=1 ;;
    --rewrite) rewrite=1 ;;
    --source) source_repo=$2; shift ;;
    --ref) ref=$2; shift ;;
    --remote) remote=$2; shift ;;
    --state) state=$2; shift ;;
    *) echo "usage: $0 [--dry-run] [--rewrite] [--source REPO] [--ref REF] [--remote URL] [--state DIR]" >&2; exit 2 ;;
  esac
  shift
done

die() { echo "publish-public: $*" >&2; exit 1; }
for f in replace.txt messages.txt strip.txt gate.txt gitleaks.toml; do
  [ -s "$state/$f" ] || die "missing $state/$f"
done
command -v git-filter-repo > /dev/null || die "git-filter-repo is not on PATH"
command -v gitleaks > /dev/null || die "gitleaks is not on PATH"

work=$state/work
rm -rf "$work"
git clone -q --no-local --single-branch --branch "$ref" "$source_repo" "$work" 2> /dev/null \
  || git clone -q --no-local "$source_repo" "$work"
git -C "$work" checkout -q -B main "origin/$ref"
private=$(git -C "$work" rev-parse HEAD)
# What the sandbox image is built from (integrations/sandbox/sources.sh), before the rewrite.
sources=$(sh "$work/integrations/sandbox/sources.sh")
drop=()
[ ! -s "$state/paths.txt" ] || drop=(--invert-paths --paths-from-file "$state/paths.txt")
if ! log=$(git -C "$work" filter-repo --force "${drop[@]}" \
  --replace-text "$state/replace.txt" --replace-message "$state/messages.txt" \
  --strip-blobs-with-ids "$state/strip.txt" 2>&1); then
  echo "$log" >&2
  die "git filter-repo failed"
fi
new=$(git -C "$work" rev-parse main)
# Installs use the image CI publishes only when its sources hash is theirs: the rewrite must
# leave those paths as they are.
git -C "$work" checkout -q main
[ "$(sh "$work/integrations/sandbox/sources.sh")" = "$sources" ] \
  || die "the rewrite changes what the sandbox image is built from (integrations/sandbox/sources.sh's paths): use the public wording there in main"

published=$(git ls-remote "$remote" refs/heads/main | cut -f1)
replace=0
if [ -n "$published" ] && git -C "$work" cat-file -e "$published^{commit}" 2> /dev/null \
  && git -C "$work" merge-base --is-ancestor "$published" "$new"; then
  range="$published..$new"
  not=(--not "$published")
elif [ -n "$published" ] && [ $rewrite = 0 ]; then
  die "the public main $published is not in the rewritten history: a rule or the private history changed; nothing published (--rewrite replaces it)"
else
  [ -z "$published" ] || replace=1
  range=$new
  not=()
fi
if [ -f "$state/last" ]; then
  read -r last_private last_public < "$state/last" || true
  [ -z "$published" ] || [ "$last_public" = "$published" ] \
    || echo "publish-public: note: the state says $last_public was published last, the remote has $published" >&2
fi

count=$(git -C "$work" rev-list --count "$range")
echo "private $ref $private -> public $new"
echo "public main: ${published:-none}; new commits: $count"
[ $replace = 0 ] || echo "rewrite: the public main is replaced; checking all $count commits"
if [ "$count" = 0 ]; then
  [ $dry = 1 ] || echo "$private $new" > "$state/last"
  echo "up to date"
  exit 0
fi
git -C "$work" log -n 50 --format='  %h %s' "$range"
[ "$count" -le 50 ] || echo "  ... and $((count - 50)) more"

hits=0
while read -r type id path; do
  [ "$type" = blob ] || continue
  if git -C "$work" cat-file blob "$id" | grep -aiqEf "$state/gate.txt"; then
    echo "gate: ${path:-blob $id} matches gate.txt" >&2; hits=1
  fi
done < <(git -C "$work" rev-list --objects "$new" "${not[@]}" \
  | git -C "$work" cat-file --batch-check='%(objecttype) %(objectname) %(rest)')
if git -C "$work" log --format=%B "$range" | grep -aiqEf "$state/gate.txt"; then
  echo "gate: a commit message matches gate.txt" >&2; hits=1
fi
if git -C "$work" log --format= --name-only "$range" | grep -aiqEf "$state/gate.txt"; then
  echo "gate: a path matches gate.txt" >&2; hits=1
fi
[ $hits = 0 ] || die "the grep gate found matches; nothing published"
echo "gate: clean"
if ! gitleaks git "$work" --log-opts="$range" -c "$state/gitleaks.toml" --no-banner --redact --log-level error; then
  die "gitleaks found something; nothing published"
fi
echo "gitleaks: clean"

if [ $dry = 1 ]; then
  if [ $replace = 1 ]; then echo "dry run: would replace the public main with $new on $remote"
  else echo "dry run: would push $new to $remote main"; fi
  exit 0
fi
token=${GH_TOKEN:-}
if [ -z "$token" ] && [ -x "$state/token-command" ]; then token=$("$state/token-command"); fi
helper='!f(){ test -n "$PUBLISH_TOKEN" && echo username=x-access-token && echo "password=$PUBLISH_TOKEN"; }; f'
PUBLISH_TOKEN=$token git -C "$work" -c credential.helper= -c "credential.helper=$helper" \
  push -q ${published:+"--force-with-lease=refs/heads/main:$published"} "$remote" "$new:refs/heads/main"
[ "$(git ls-remote "$remote" refs/heads/main | cut -f1)" = "$new" ] || die "the remote main is not $new after the push"
echo "$private $new" > "$state/last"
echo "published $new"
