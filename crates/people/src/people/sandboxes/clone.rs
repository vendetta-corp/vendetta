//! The clone of a sandbox that mounts nothing of this host's (an SSH host's,
//! a VM's): a volume there, made inside once from a bundle of the owner's
//! repository, read inside, its branches moved as bundles. The scripts run
//! the image's own programs, by its own `PATH`, and what a sandbox answers is
//! only ever parsed. An answer that did not come is an error, never "none".

use super::{
    HOME, Sandbox, TOOLS,
    provisioner::{Output, RunOnce, Runtime},
    ssh_hosts::{BUNDLE_TIME, Sent, run, send},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use vendetta_provision::{Bind, Volume};

/// How long reading the clone may take: a stopped VM's boots a VM first.
const READ_TIME: Duration = Duration::from_secs(60);

/// Whether the clone is there, as each start asks: only `made` says so, and
/// anything else leaves it to [`MAKE`], which looks for itself.
const LOOK: &str = r#"PATH=/usr/bin:/bin
cd "$1" 2>/dev/null && [ -e .git ] && ! [ -e .vendetta-clone.whole ] && echo made
exit 0"#;

/// Makes the clone in `$1`, its origin `$2`, from the bundle `$f`. One at a
/// time, by a lock on the folder that a run whose connection is gone holds
/// too, and a clone already there is left as it is. It is made whole aside,
/// its origin set, then moved in, `.git` last: a folder with a `.git` holds a
/// finished clone, and the sandbox's worker never sees one naming the bundle,
/// which it would file as a local project. A try cut off while cloning is made
/// again; one cut off while moving goes on. A file already in the way stays:
/// what is missing under it is written.
const MAKE: &str = r#"PATH=/usr/bin:/bin
cd "$1" && exec 9<. && flock 9 || exit 1
p=.vendetta-clone t=.vendetta-clone.whole
if [ -e .git ] || [ -L .git ]; then rm -rf "$p" "$t"; exit; fi
if ! [ -e "$t" ]; then
  rm -rf "$p" && git clone --quiet --no-tags "$f" "$p" \
    && git -C "$p" remote set-url origin "$2" && mv -T "$p" "$t" || exit 1
fi
for e in "$t"/* "$t"/.[!.]* "$t"/..?*; do
  n=${e##*/}
  [ "$n" != .git ] && ! [ -e "./$n" ] && ! [ -L "./$n" ] || continue
  [ -e "$e" ] || [ -L "$e" ] || continue
  mv -T -- "$e" "./$n" || exit 1
done
in_it() { git --git-dir="$t/.git" --work-tree=. "$@"; }
in_it ls-files -z --deleted | in_it checkout-index -z --stdin
left=$(in_it ls-files --deleted) && [ -z "$left" ] || exit 1
mv -T "$t/.git" .git && rm -rf "$t""#;

/// Set before [`READ`] in a sandbox: its own programs, and none of its user's
/// git settings, which a run on the clone alone does not have. A file only
/// those ignore counts as a change, whoever reads.
const INSIDE: &str = "export PATH=/usr/bin:/bin HOME=/dev/null XDG_CONFIG_HOME=/dev/null \
     GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.excludesFile GIT_CONFIG_VALUE_0=/dev/null\n";

/// Says what the folder `$1` holds: `none` when no clone was ever finished
/// there, else `clone` and its branches as `SHA<tab>REF`. With `$2`, also what
/// no fetch brings, one line for each: `commit SHA`, which no branch or remote
/// has, whatever tag, other ref or worktree's HEAD does; `unpushed SHA`, a
/// submodule's, which no remote has, some of them twice; `stash SHA`;
/// `unfinished` for a rebase or a merge; and `changes N FOLDER` for a
/// worktree's or submodule's uncommitted ones. A worktree that is not all in
/// the clone or the volume `$share`, itself or the repository it is of, is there
/// only in the sandbox, `$2` then `running`: anywhere else it is `unseen
/// FOLDER`. With `$2` as `folder` it is a project's own, and `unpushed` says its
/// branches' too, and those a sandbox's fetch brought. `end` closes every
/// answer, so one cut short is never taken for a shorter one. Files that are not
/// the clone's, with no `.git` beside them, are nobody's to call nothing, and
/// neither is a repository git cannot read whole. With a `$3` it is another
/// repository, maybe a bare one, read as a submodule is: those lines alone.
const READ: &str = r#"cd "$1" && here=$(pwd -P) || exit 1
# Its own repository alone: git takes the one above for a damaged one. And any byte is text, in any encoding.
export GIT_CEILING_DIRECTORIES="${here%/*}" LC_ALL=C
if [ -z "$3" ] && ! [ -e .git ]; then
  t=.vendetta-clone.whole
  # The owner's git reads none a sandbox left half made.
  if [ "$2" != folder ] && [ -e "$t" ]; then
    there=$(git --git-dir="$t/.git" --work-tree=. --no-optional-locks status --porcelain) || exit 1
    other=$(printf "%s\n" "$there" | grep -vxE -e "" -e " D .*" -e "[?]{2} (lost[+]found|[.]vendetta-clone([.]whole)?)/")
  else
    there=$(ls -A) || exit 1
    other=$(printf "%s\n" "$there" | grep -vxF -e "" -e lost+found -e .vendetta-clone)
  fi
  [ -z "$other" ] || { echo "its folder holds files that are no clone's" >&2; exit 1; }
  echo none; echo end; exit 0
fi
# Of a ref it cannot read git only warns, and goes on without it.
sound() {
  said=$("$1" for-each-ref 2>&1 > /dev/null) && [ -z "$said" ] || { printf "%s\n" "$said" >&2; return 1; }
}
sound git || exit 1
[ -n "$3" ] || { echo clone; git for-each-ref --format="%(objectname)%09%(refname)" refs/heads/; } || exit 1
[ -n "$2" ] || { echo end; exit 0; }
what=$2 own=$(git rev-parse --absolute-git-dir) || exit 1
root=$own kept=--remotes; [ -z "$3" ] || root=
# With a project's folder goes no ref of a worktree's repository: that is outside it, or read itself.
[ "$what" != folder ] || kept="--glob=refs/*"
# Git on the git folder this is in. It would go to the worktree of a submodule first, which may be gone.
repo() { git --git-dir=. --work-tree=. "$@"; }
# Its refs are files here, and some gits ask which is meant.
commits() { kind=$1; shift; listed "$kind %H" "$@"; }
# A commit counts as pushed when a remote that stays can have it: --remotes is what is known here of those.
listed() {
  format=$1; shift
  for arg; do
    shift
    if [ "$arg" = --remotes ]; then set -- "$@" $theirs $lent; else set -- "$@" "$arg"; fi
  done
  repo rev-list --no-commit-header --format="$format" "$@" --
}
# Of each remote of the git folder $1, the names its branches get here: `far GLOB` for one that stays, `near GLOB` for one
# at a path that goes too, or is gone, and `goes FOLDER` where that is read itself. The owner's repository stays.
remotes() {
  from=${1%/.git}
  git --git-dir="$1" --work-tree=. remote | while IFS= read -r name; do
    kind=far
    urls=$(git --git-dir="$1" --work-tree=. remote get-url --all -- "$name" 2> /dev/null
      git --git-dir="$1" --work-tree=. remote get-url --push --all -- "$name" 2> /dev/null)
    while IFS= read -r url; do
      case $url in
        "") kind=near; continue ;;
        "${owner:--}") continue ;;
        file://*) url=${url#file://} ;;
        *://*) continue ;;
        *:*) case ${url%%:*} in */*) ;; *) continue ;; esac ;;
      esac
      case $url in /*) ;; *) url=$from/$url ;; esac
      d=$(cd "$url" 2> /dev/null && pwd -P) || d=
      p=$d; [ ! -e "$p/.git" ] || d=$p/.git
      if [ -n "$p" ] && git --git-dir="$d" --work-tree=. rev-parse --git-dir > /dev/null 2>&1; then
        case $p/ in
          "${whole:-$here}"/* | "${share:--}"/projects/* | "${share:--}"/vendetta/chats/*) printf "goes %s\n" "$d" ;;
          *) [ "$what" != folder ] || continue ;;
        esac
      fi
      kind=near
    done <<LIST
$urls
LIST
    git --git-dir="$1" --work-tree=. config --get-all "remote.$name.fetch" | sed -n "s,^[^:]*:refs/remotes/,$kind ,p"
  done
}
# The options that name what $1, an answer of that, knows of the remotes that stay.
staying() {
  near=$(printf "%s\n" "$1" | sed -n "s/^near //p")
  [ "$what" != folder ] || near="$near sandbox/* sandbox-kept/*"
  for glob in $(printf "%s\n" "$1" | sed -n "s/^far //p"); do
    [ -z "$near" ] || printf -- "--exclude=%s\n" $near
    # Without one of its own git would add a "/*".
    case $glob in *"*"*) ;; *) start=${glob%?} glob="${start}[${glob#"$start"}]" ;; esac
    printf -- "--remotes=%s\n" "$glob"
  done
}
# What the repository in $1, which goes too, has from those of its own.
lends() {
  options=$(staying "$(remotes "$1")")
  [ -z "$options" ] || git --git-dir="$1" --work-tree=. rev-parse $options
}
unreadable() { echo "git cannot read the repository in $1" >&2; exit 1; }
count() { printf "changes %s %s\n" "$(printf %s "$1" | grep -c "")" "$2"; }
# In a project's folder this is the owner's git. Only that folder itself, by its path, keeps its filters: what any other
# there says of its repository is its own word, and a filter of the owner's may do what its config says.
tame() {
  [ "$what" = folder ] || return 0
  [ -z "$root" ] || [ "$at" != "$here" ] || return 0
  n=${GIT_CONFIG_COUNT:-0}
  filters=$(git -C "$at" config --name-only --get-regexp "^filter[.]") || [ "$?" = 1 ] || return 1
  while IFS= read -r key; do
    [ -n "$key" ] || continue
    for set in clean= process= required=false; do
      export "GIT_CONFIG_KEY_$n=${key%.*}.${set%%=*}" "GIT_CONFIG_VALUE_$n=${set#*=}"
      n=$((n + 1))
    done
  done <<LIST
$filters
LIST
  export GIT_CONFIG_COUNT="$n"
}
# Those of the worktree $1, less the worktrees inside it, which are read as their own.
changes() {
  at=$1 GIT_CEILING_DIRECTORIES=${1%/*}; set -- .
  trees=$(git -C "$at" worktree list --porcelain) || return 1
  while IFS= read -r tree; do
    case $tree in
      "worktree $at/"*) [ ! -e "${tree#worktree }/.git" ] || set -- "$@" ":(exclude,literal)${tree#"worktree $at/"}" ;;
    esac
  done <<LIST
$trees
LIST
  s=$(tame && git -C "$at" --no-optional-locks status --porcelain --untracked-files=all --ignore-submodules=dirty -- "$@") || return 1
  count "$s" "$at"
}
# Each repository in the git folder $1, the submodules' it keeps too, and each worktree of theirs: all have a HEAD.
repositories() (
  set -f
  heads=$(find "$1" ! -type d -name HEAD) || exit 1
  [ -n "$heads" ] || unreadable "$1"
  while IFS= read -r g; do
    case $g in "$1"/HEAD | "$1"/*/HEAD) g=${g%/HEAD} ;; *) exit 1 ;; esac
    cd "$g" || exit 1
    known=$(remotes "$g" 2> /dev/null)
    theirs=$(staying "$known")
    # Not more than a program's arguments may be: less of it only names more.
    lent=$(printf "%s\n" "$known" | sed -n "s/^goes //p" | while IFS= read -r d; do lends "$d"; done | sort -u \
      | head -n 500 | repo cat-file --batch-check="%(objectname)" 2> /dev/null | grep -v missing)
    if [ -f gitdir ]; then
      sound repo && t=$(cat gitdir) && t=${t%/.git} || exit 1
      if [ "$g" = "$own" ]; then
        # The folder itself is one, and may have been moved.
        t=$here
        ! repo rev-parse --quiet --verify HEAD > /dev/null || commits unpushed HEAD --not "$kept" || exit 1
      fi
    elif [ -d objects ] && [ -d refs ]; then
      sound repo && bare=$(repo config --type=bool --default=false core.bare) || exit 1
      if [ "$g" = "$root" ] && [ "$what" != folder ]; then
        commits commit --exclude=refs/stash --exclude="refs/prefetch/*" --all --not --branches --remotes || exit 1
      else
        if [ "$g" = "$root" ]; then
          commits unpushed --exclude="refs/[!h]*" --all --remotes=sandbox --remotes=sandbox-kept \
            --not --remotes
        else
          # Its tags came with it, and so did a commit that was fetched by name, but from a path: that may go too.
          fetched=$(sed -n "/[	 ]file:/d
s/^\([^	]*\)	[^	]*	\([a-z -]*'[^ ]*' of \)\{0,1\}[^/:]*:.*/\1/p" FETCH_HEAD 2> /dev/null | repo cat-file --batch-check="^%(objectname)" | grep -v missing)
          # A tag hides no branch's, as it may be made here: a release that is on no remote's branch counts too.
          printf "%s\n" "$fetched" | commits unpushed --stdin --branches --not --remotes \
            && printf "%s\n" "$fetched" | commits unpushed --stdin --exclude=refs/stash --all --not --remotes --tags
        fi || exit 1
        # What a tag alone has came with it too, but for what a HEAD's log has at the commit's own time: that was
        # made here.
        tagged=$(listed "%H %ct" \
          --tags --not --remotes) || exit 1
        {
          set +f; sed -n "s/^[^ ]* \([^ ]*\) [^	]*> \([0-9]*\) .*/\1 \2/p" logs/HEAD worktrees/*/logs/HEAD 2> /dev/null | sort -u
          printf "%s\n" "$tagged"
        } | sort | uniq -d | sed -n "s/^\([^ ]*\) .*/unpushed \1/p"
        # None came with one that was made here, nor with a bare one without worktrees: a copy, or pushed to.
        [ -n "$theirs" ] && { [ "$bare" = false ] || [ -d worktrees ]; } \
          || commits unpushed --tags --not --remotes || exit 1
      fi
      if repo rev-parse --quiet --verify refs/stash > /dev/null; then
        some=$(commits stash --walk-reflogs refs/stash) || exit 1
        # Its log expired, and the last one is still there.
        [ -n "$some" ] || some=$(commits stash --max-count=1 refs/stash) || exit 1
        printf "%s\n" "$some"
      fi
      case $g in "$own") t=$here; [ -n "$root" ] || { [ -e "$here/.git" ] && [ "$bare" = false ]; } || t= ;; */.git) t=.. ;; *) t=$(repo config core.worktree) ;; esac
    else
      # A branch's, or a log's.
      case ${g#"$1"} in */refs | */refs/* | */logs | */logs/*) continue ;; esac
      unreadable "$g"
    fi
    for o in rebase-merge rebase-apply MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD sequencer; do
      [ ! -e "$o" ] || { echo unfinished; break; }
    done
    if [ -z "$t" ]; then continue
    # A folder without it is no worktree any more: what is in it, the one around it counts.
    elif [ -e "$t/.git" ]; then
      t=$(cd "$t" && pwd -P) || exit 1
      # Outside the folder that goes, it stays.
      case $what$t/ in "folder$here"/* | running* | stopped*) ;; *) continue ;; esac
      changes "$t" || exit 1
      git -C "$t" -c core.quotePath=false ls-files --stage | sed -n "s/^160000 [^	]*	//p" | while IFS= read -r p; do
        # A name git only says in its own quotes.
        case $p in \"*) unreadable "$p" ;; esac
        # A repository added as it was keeps its own git folder.
        if [ -d "$t/$p/.git" ]; then repositories "$t/$p/.git" || exit 1
        elif [ -e "$t/$p/.git" ]; then
          # A submodule's is found with the others here; else this is a worktree of some other repository, which
          # may be there only in the sandbox itself.
          if of=$(git -C "$t/$p" rev-parse --absolute-git-dir); then
            case $of in "$1"/*) ;; *) changes "$t/$p" || exit 1 ;; esac
          elif [ "$what" = stopped ]; then printf "unseen %s\n" "$t/$p"
          else exit 1
          fi
        # Of what is in a folder that has none git says nothing.
        elif [ -d "$t/$p" ]; then
          s=$(ls -A "$t/$p") || exit 1
          [ -z "$s" ] || count "$s" "$t/$p"
        fi
      done || exit 1
    elif [ "$what" != folder ]; then
      t=$(realpath -m -- "$t") || exit 1
      case $what$t in running* | "stopped$here"/* | "stopped${share:--}"/*) printf "changes 0 %s\n" "$t" ;; *) printf "unseen %s\n" "$t" ;; esac
    fi
  done <<LIST
$heads
LIST
)
repositories "$own" || exit 1
[ -n "$3" ] || echo end"#;

/// Runs [`READ`], its text `$1`, on the clone `$2`, `$3` as its own, and then
/// `beside CODE`; and with a `$3` on every other repository in the clone, an
/// ignored folder's too, and in `~/projects` and the chats' folders, both in the
/// volume `$4`. What it says comes after `beside PLACE`, `count N` for its
/// `unpushed` ones. So does `files N` for those in no repository, of each folder
/// in `~/projects` and of all chats, and `unread WHY` for what was not looked
/// at: `$5` seconds are for all of it, and none keeps the clone from being
/// read. `$6` is the owner's repository. `end` closes the answer. An empty `$2` or `$4` is not there.
const ALL: &str = r#"export LC_ALL=C share=$4 owner=$6 whole=
[ -z "$2" ] || whole=$(cd "$2" 2> /dev/null && pwd -P)
stop=$(($(date +%s) + $5)) script=$1 what=$3 late="unread it takes too long" clone= folders= inside= over= nl="
"
said="none${nl}end" code=0
[ -z "$2" ] || { said=$(/bin/sh -c "$1" sh "$2" "$3"); code=$?; }
printf "%s\n\nbeside %s\n" "$said" "$code"
[ -n "$3" ] || { echo end; exit 0; }
# Not every system that has a project's own folder has these.
command -v timeout > /dev/null || timeout() {
  perl -e '$t = shift; $p = fork; defined $p or exit 1; if (!$p) { setpgrp; exec @ARGV; exit 127 }
    $SIG{ALRM} = sub { kill KILL => -$p; exit 124 }; alarm $t; waitpid $p, 0; exit($? >> 8 || ($? ? 1 : 0))' "$@"
}
closed="-type d ( ! -readable -o ! -executable ) -prune"
if find / -prune -readable > /dev/null 2>&1; then closed="-ignore_readdir_race $closed"; else closed=; fi
# A program in what is left of the time.
within() { left=$((stop - $(date +%s))); [ "$left" -gt 0 ] || return 124; timeout "$left" "$@"; }
why() { [ "$1" = 124 ] && echo "$late" || echo "unread it cannot be opened"; }
say() {
  case $1 in
    projects*) printf "beside ~/%s\n" "$1" ;;
    vendetta/*) printf "beside %s\n" "${1#vendetta/}" ;;
    "$clone"/*) [ "$what" = folder ] && printf "beside %s\n" "$1" || printf "beside clone%s\n" "${1#"$clone"}" ;;
    *) printf "beside %s\n" "$1" ;;
  esac
  printf "%s\n" "$2"
}
# The folders an answer names.
known=$nl
knows() { known=$known$(printf "%s\n" "$1" | sed -n "s/^changes [0-9]* //p")$nl; }
knows "$said"
[ ! -e "$2/.git" ] || clone=$(cd "$2" && pwd -P) || exit 1
set -- ${clone:+"$clone"}
if [ -n "$share" ]; then
  cd "$share" && share=$(pwd -P) || exit 1
  for d in projects vendetta/chats; do
    if [ -e "$d" ]; then folders="$folders $d"
    elif [ -L "$d" ]; then say "$d" "unread it cannot be opened"
    fi
  done
fi
[ -n "$clone$folders" ] || { echo end; exit 0; }
# Each .git, and each bare repository by its objects; a line break in a name is none that is there.
found=$({ within find -H "$@" $folders $closed ${closed:+-print0 -o} -name .git -prune -print0 -o -type d -name objects -print0; printf "%s\0" "$?"; } \
  2> /dev/null | tr "\n\0" "?\n")
[ "${found##*"$nl"}" = 0 ] || say "other folders" "$(why "${found##*"$nl"}")"
# Worktrees and submodules last: the others name theirs.
list=$(printf "%s\n" "$found" | sed "\$d" | while IFS= read -r g; do
  if [ ! -r "$g" ] || { [ -d "$g" ] && [ ! -x "$g" ]; }; then k=x
  elif [ -f "$g" ]; then k=c
  elif [ "${g##*/}" = .git ]; then k=a
  elif [ -f "${g%/*}/HEAD" ] || { [ -d "${g%/*}/refs" ] && [ -f "${g%/*}/config" ]; }; then k=b
  else continue
  fi
  printf "%s%s\n" "$k" "$g"
done | sort)
while IFS= read -r g; do
  k=${g%"${g#?}"} g=${g#?}
  t=${g%/*} own=
  [ -n "$k" ] || continue
  [ "$k" != x ] || { say "$g" "unread it cannot be opened"; continue; }
  [ -z "$over" ] || { say "$t" "$late"; continue; }
  if [ "$k" = b ]; then
    # One in the files of the repository around it, which says what changed in them.
    ! within git --literal-pathspecs -C "${t%/*}" ls-files --error-unmatch "./${t##*/}/HEAD" > /dev/null 2>&1 || continue
  else own=$(within git --git-dir="$g" rev-parse --is-bare-repository --absolute-git-dir 2> /dev/null) || own=
  fi
  # What is around a bare one is in no repository.
  case $own in true*) ;; *) inside="$inside$nl//$t/" ;; esac
  [ "$t" != "$clone" ] || continue
  if [ "$k" = c ]; then
    here=$(cd "$t" && pwd -P)
    # Read with its repository, if that is one of these and knows that it is here.
    case /${own#*/} in
      "${clone:--}"/* | "$share"/projects/* | "$share"/vendetta/chats/*) case $known in *"$nl$here$nl"*) continue ;; esac ;;
    esac
    [ "$what$own" != stopped ] || { say "$t" "unseen $here"; continue; }
  fi
  said=$(within /bin/sh -c "$script" sh "$t" "$what" beside 2> /dev/null)
  case $? in
    0) knows "$said"; say "$t" "count $(printf "%s\n" "$said" | sort -u | grep -c "^unpushed ")"; printf "%s\n" "$said" | grep -v "^unpushed " ;;
    124) over=1; say "$t" "$late" ;;
    *) say "$t" "unread git cannot read it whole" ;;
  esac
done <<LIST
$list
LIST
[ -z "$folders" ] || {
  within find -H $folders $closed ${closed:+-o} -name .git -prune -o ! -type d ! -type l -printf "//%p\0" || printf "//%s\0" "$?"
} 2> /dev/null | tr "\n\0" "?\n" | grep -vF -f /dev/fd/3 3<<LIST \
  | sed "s,^//\(vendetta/chats\)/.*,\1,;s,^//\(projects/[^/]*\)/.*,\1,;s,^//\(projects\)/.*,\1," \
  | sort | uniq -c | while read -r n t; do
///$inside
LIST
  case $t in //*) say "other folders" "$(why "${t#//}")" ;; *) say "$t" "files $n" ;; esac
done
echo end"#;
/// Why [`ALL`] did not read what it had no time for.
pub(crate) const LATE: &str = "it takes too long";
/// How long [`ALL`] reads, from its start: a little less than a call to a
/// running sandbox may take.
const BESIDE_TIME: &str = "25";
/// How long a project's own folder may take, all of it: what it reads there may
/// never answer, as a pipe or a dead mount does not.
const FOLDER_TIME: Duration = Duration::from_secs(40);

/// The bundle of its branches on stdout, its length last on stderr; exit 3,
/// alone, says it has none.
const BUNDLE: &str = r#"PATH=/usr/bin:/bin
cd "$1" || exit 1
any=$(git for-each-ref --count=1 --format=x refs/heads/) || exit 1
[ -n "$any" ] || exit 3
f=$(mktemp) || exit 1
trap "rm -f $f" EXIT
git bundle create --quiet "$f" --branches && cat "$f" && wc -c < "$f" >&2 || exit 1"#;
const NO_BRANCHES: i32 = 3;

/// Fetches `$2` from the bundle `$f`.
const FETCH: &str = r#"PATH=/usr/bin:/bin
cd "$1" && git fetch --quiet --no-tags "$f" "$2""#;

/// Where the clone is read.
#[derive(Clone, Copy)]
pub(crate) enum At<'a> {
    /// In the sandbox, which runs.
    Running,
    /// In a throwaway run of this image, with no network, on what is there: the
    /// clone, the volume of `~/projects` and the chats.
    Image {
        image: &'a str,
        clone: bool,
        tools: bool,
    },
}

/// What a finished clone holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Holds {
    /// Its branches, as `SHA<tab>refs/heads/NAME` lines.
    pub heads: String,
    /// What no fetch brings, when asked for.
    pub loose: Loose,
}

/// What a clone, or a project's folder, holds that no fetch of its branches
/// brings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loose {
    /// Each worktree's uncommitted changes, by its folder.
    pub changes: BTreeMap<String, usize>,
    pub stashes: usize,
    /// How many of its worktrees are in a rebase or a merge.
    pub unfinished: usize,
    /// The commits no branch has.
    pub commits: Vec<String>,
    /// The commits no remote has, where a branch does not help: a
    /// submodule's, and a folder's that goes.
    pub unpushed: BTreeSet<String>,
    /// How many such one beside it has: there may be more than an answer holds.
    pub unpushed_beside: usize,
    /// Worktrees not all in the clone and the volume of `~/projects`, which only
    /// the running sandbox can read.
    pub unseen: Vec<String>,
    /// How many files are in no repository.
    pub files: usize,
    /// Why some of it was not read.
    pub unread: Option<String>,
}

/// What is beside the clone, by its place: `~/projects/NAME`, `chats/ID/NAME`,
/// and `clone/NAME` for a repository in it, or its path in a project's folder.
pub(crate) type Beside = BTreeMap<String, Loose>;

/// What a sandbox holds: its clone, as [`read`] says, and what is beside it.
/// One that cannot be read says nothing of the other.
pub(crate) type All = (Result<Option<Holds>>, Result<Beside>);

/// Whether the running sandbox has its clone, finished.
pub(crate) fn made(runtime: &Runtime, sandbox: &Sandbox) -> Result<bool> {
    let clone = sandbox.clone.display().to_string();
    let looked = ["/bin/sh", "-c", LOOK, "sh", &clone];
    let made = runtime.exec(&sandbox.container, None, &looked)?;
    Ok(made.checked("Looking for the clone")?.trim() == "made")
}

/// Makes the clone in the running sandbox, its origin `origin`, else the
/// owner's repository's path, as a local clone's. A clone there already is
/// left as it is.
pub(crate) fn make(runtime: &Runtime, sandbox: &Sandbox, origin: Option<&str>) -> Result<()> {
    let clone = sandbox.clone.display().to_string();
    let container = &sandbox.container;
    // The volume's folder is root's when made; the clone is the image user's.
    // A VM's volume is ext4, with its own empty lost+found.
    runtime
        .exec_root(
            container,
            &[
                "/bin/sh",
                "-c",
                "rmdir \"$1/lost+found\" 2>/dev/null; chown agent:agent \"$1\"",
                "sh",
                &clone,
            ],
        )?
        .checked("Giving the clone's volume to the image's user")?;
    let bundle = bundle_file(&sandbox.directory, "clone");
    let result = (|| {
        bundle_all(&sandbox.repo, &bundle)?;
        let origin = origin
            .map(str::to_owned)
            .unwrap_or_else(|| sandbox.repo.display().to_string());
        send(
            runtime,
            sandbox,
            Sent {
                input: &bundle,
                script: MAKE,
                args: &[&clone, &origin],
                root: false,
                deadline: BUNDLE_TIME,
                what: "Cloning inside the sandbox",
            },
        )
    })();
    let _ = std::fs::remove_file(&bundle);
    result
}

/// Bundles all of `repo`'s branches in `into`.
fn bundle_all(repo: &Path, into: &Path) -> Result<()> {
    let mut shallow = owner_git(repo);
    shallow.args(["rev-parse", "--is-shallow-repository"]);
    ensure!(
        super::container::run(shallow, "Reading your repository")?.trim() != "true",
        "{0} is a shallow repository, which only a sandbox that mounts its clone can have: \
         git -C {0} fetch --unshallow gets the rest of its history",
        repo.display()
    );
    let mut create = owner_git(repo);
    create
        .args(["bundle", "create", "--quiet"])
        .arg(into)
        .args(["HEAD", "--branches"]);
    super::container::run(create, "Bundling your repository").map(|_| ())
}

/// What the sandbox holds: `all` of it, or its clone's branches alone.
pub(crate) fn read(runtime: &Runtime, sandbox: &Sandbox, at: At<'_>, all: bool) -> Result<All> {
    let clone = sandbox.clone.display().to_string();
    let volume = format!("{HOME}/{TOOLS}");
    let (what, cloned, beside) = match at {
        _ if !all => ("", true, false),
        At::Running => ("running", true, true),
        At::Image { clone, tools, .. } => ("stopped", clone, tools),
    };
    let script = format!("{INSIDE}{ALL}");
    let owner = sandbox.repo.display().to_string();
    let arguments = [
        "-c",
        &script,
        "sh",
        READ,
        if cloned { clone.as_str() } else { "" },
        what,
        if beside { volume.as_str() } else { "" },
        BESIDE_TIME,
        &owner,
    ];
    let ran = match at {
        At::Running => {
            let mut command = vec!["/bin/sh"];
            command.extend(arguments);
            runtime.exec(&sandbox.container, None, &command)?
        }
        At::Image { image, .. } => runtime.run_once(RunOnce {
            user: None,
            image,
            entrypoint: "/bin/sh",
            args: &arguments,
            binds: (cloned && sandbox.mounts())
                .then(|| Bind {
                    source: sandbox.clone.clone(),
                    path: sandbox.clone.clone(),
                    read_only: true,
                })
                .into_iter()
                .collect(),
            volumes: (cloned && !sandbox.mounts())
                .then(|| Volume {
                    volume: sandbox.clone_volume.clone(),
                    path: clone.clone(),
                })
                .into_iter()
                .chain(beside.then(|| Volume {
                    volume: sandbox.tools_volume.clone(),
                    path: volume.clone(),
                }))
                .collect(),
            network: false,
            deadline: READ_TIME,
        })?,
    };
    answers(ran)
}

/// [`ALL`]'s two answers.
fn answers(ran: Output) -> Result<All> {
    let Some((clone, beside)) = ran.stdout.split_once("\nbeside ") else {
        ran.checked("Reading the sandbox")?;
        bail!("The sandbox's answer was not whole");
    };
    let clone = Output {
        code: beside.lines().next().unwrap_or_default().parse()?,
        stdout: clone.to_owned(),
        stderr: ran.stderr.clone(),
    };
    let clone = clone.checked("Reading it");
    let beside = ran.checked("Reading what is beside the clone");
    Ok((
        clone.and_then(|said| holds(&said)),
        beside.and_then(|said| neighbours(&said)),
    ))
}

/// The second of [`ALL`]'s answers, in the whole that it ends.
fn neighbours(said: &str) -> Result<Beside> {
    let whole = said
        .strip_suffix("\nend\n")
        .context("The list of what is beside the clone was not whole")?;
    let (_, list) = whole.split_once("\nbeside ").unwrap_or_default();
    let mut beside = Beside::new();
    let mut name = "";
    // The owner reads the names.
    let list = list.replace(|c: char| c.is_control() && c != '\n', "?");
    for line in list.lines().skip(1).filter(|line| !line.is_empty()) {
        if let Some(next) = line.strip_prefix("beside ") {
            name = next;
            beside.entry(name.to_owned()).or_default();
        } else {
            let one = beside.get_mut(name).and_then(|one| one.add(line));
            one.context("The list of what is beside the clone cannot be read")?;
        }
    }
    Ok(beside)
}

/// What only `folder` has, a project's own: read here, as a clone is, by the
/// owner's git and its settings, but nothing a repository in it names is run.
/// Nothing when it is gone.
pub(crate) fn read_folder(folder: &Path) -> Result<All> {
    if !folder.try_exists()? {
        return Ok((Ok(None), Ok(Beside::new())));
    }
    answer_within(folder_command(folder, BESIDE_TIME), FOLDER_TIME)
}

/// [`ALL`] on a project's own `folder`, `seconds` long.
fn folder_command(folder: &Path, seconds: &str) -> Command {
    let mut read = owners("/bin/sh");
    read.args(["-c", ALL, "sh", READ]).arg(folder);
    read.args(["folder", "", seconds]);
    read.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_0", "false")
        .env("GIT_CONFIG_KEY_1", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_1", "/dev/null");
    read
}

/// Its answers, all it started ended past `deadline`.
fn answer_within(read: Command, deadline: Duration) -> Result<All> {
    answers(vendetta_provision::bounded_whole(read, deadline)?)
}

/// [`READ`]'s answer. One cut short, wherever that is, is an error.
fn holds(said: &str) -> Result<Option<Holds>> {
    let whole = said
        .strip_suffix("\nend\n")
        .context("The clone's answer was not whole")?;
    let mut lines = whole.lines();
    match (lines.next(), whole) {
        (_, "none") => return Ok(None),
        (Some("clone"), _) => {}
        _ => bail!("The clone's answer cannot be read"),
    }
    let mut holds = Holds::default();
    for line in lines {
        // A folder's name may have a tab too.
        let branch = line.split_once('\t');
        if branch.is_some_and(|(sha, _)| is_commit(sha).is_some()) {
            holds.heads.push_str(line);
            holds.heads.push('\n');
        } else {
            holds
                .loose
                .add(line)
                .context("The clone's answer cannot be read")?;
        }
    }
    Ok(Some(holds))
}

impl Loose {
    /// One line of [`READ`]'s; `None` when it is none of them.
    fn add(&mut self, line: &str) -> Option<()> {
        let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
        match what {
            "commit" => self.commits.push(is_commit(rest)?.to_owned()),
            "unpushed" => {
                self.unpushed.insert(is_commit(rest)?.to_owned());
            }
            "stash" => self.stashes += is_commit(rest).map(|_| 1)?,
            "unfinished" if rest.is_empty() => self.unfinished += 1,
            // The owner reads these.
            _ if rest.contains(char::is_control) => return None,
            "changes" => {
                let (count, folder) = rest.split_once(' ')?;
                self.changes.insert(folder.to_owned(), count.parse().ok()?);
            }
            "unseen" => self.unseen.push(rest.to_owned()),
            "count" => self.unpushed_beside += rest.parse::<usize>().ok()?,
            "files" => self.files += rest.parse::<usize>().ok()?,
            "unread" => self.unread = Some(rest.to_owned()),
            _ => return None,
        }
        Some(())
    }
}

/// A commit's whole name.
fn is_commit(name: &str) -> Option<&str> {
    (matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
}

/// A bundle of the clone's branches in `into`, made inside the running
/// sandbox; `false` when it has none, which only the clone itself says.
pub(crate) fn bundle_out(runtime: &Runtime, sandbox: &Sandbox, into: &Path) -> Result<bool> {
    let clone = sandbox.clone.display().to_string();
    let command = runtime.pipe_command(
        &sandbox.container,
        false,
        &["/bin/sh", "-c", BUNDLE, "sh", &clone],
    )?;
    let what = "Bundling the sandbox's branches";
    let ended = run(
        command,
        Stdio::null(),
        File::create(into)?.into(),
        BUNDLE_TIME,
        what,
    )?;
    let came = std::fs::metadata(into)?.len();
    if ended.code == NO_BRANCHES && came == 0 {
        return Ok(false);
    }
    let sent = ended.last().parse();
    ended.checked(what)?;
    ensure!(sent == Ok(came), "{what} failed: they came cut short");
    Ok(true)
}

/// Sends `bundle` in, where the sandbox fetches `refspec` from it itself.
pub(crate) fn bundle_in(
    runtime: &Runtime,
    sandbox: &Sandbox,
    bundle: &Path,
    refspec: &str,
) -> Result<()> {
    let clone = sandbox.clone.display().to_string();
    send(
        runtime,
        sandbox,
        Sent {
            input: bundle,
            script: FETCH,
            args: &[&clone, refspec],
            root: false,
            deadline: BUNDLE_TIME,
            what: "The sandbox's fetch",
        },
    )
}

/// The branches of `heads` (`SHA<tab>refs/heads/NAME` lines), each its commit
/// and name. A line that is no branch is an error: what it stood for is not
/// known.
pub(crate) fn branches(heads: &str) -> Result<Vec<(&str, &str)>> {
    heads
        .lines()
        .map(|line| {
            line.split_once('\t')
                .and_then(|(sha, name)| {
                    let name = name.strip_prefix("refs/heads/")?;
                    (!name.contains(char::is_control)).then_some((is_commit(sha)?, name))
                })
                .context("The sandbox's list of its branches cannot be read")
        })
        .collect()
}

/// The branches of `heads` whose commits `repo` lacks.
pub(crate) fn unknown_heads(repo: &Path, heads: &str) -> Result<Vec<String>> {
    let branches = branches(heads)?;
    let commits: Vec<&str> = branches.iter().map(|(sha, _)| *sha).collect();
    let lacking = lacking(repo, &commits);
    Ok(branches
        .into_iter()
        .filter(|(sha, _)| lacking.iter().any(|lacks| lacks == sha))
        .map(|(_, name)| name.to_owned())
        .collect())
}

/// Those of `commits` that `repo` does not keep, as [`held`] says of one: git
/// is asked once for all of them.
pub(crate) fn lacking(repo: &Path, commits: &[&str]) -> Vec<String> {
    if commits.is_empty() {
        return Vec::new();
    }
    let list = |more: &[&str]| {
        let mut list = owner_git(repo);
        // A partial clone would ask its remote for each it lacks.
        list.env("GIT_NO_LAZY_FETCH", "1");
        list.args(["rev-list", "--ignore-missing"]);
        let listed = list.args(commits).args(more).output().ok()?;
        let listed = listed.status.success().then_some(listed.stdout)?;
        let listed = String::from_utf8(listed).ok()?;
        Some(listed.lines().map(str::to_owned).collect::<HashSet<_>>())
    };
    let there = list(&["--no-walk"]).unwrap_or_default();
    let loose = list(&["--not", "--glob=refs/*"]);
    let keeps = |commit: &str| {
        there.contains(commit) && loose.as_ref().is_some_and(|loose| !loose.contains(commit))
    };
    commits
        .iter()
        .filter(|commit| !keeps(commit))
        .map(|&commit| commit.to_owned())
        .collect()
}

/// Whether `repo` keeps the commit `sha`: one of its refs but `except`, or of
/// the commits `besides`, has it. An object there that none of them has goes
/// with git's next cleaning, a HEAD on it with the next checkout, and what git
/// cannot say is no.
pub(crate) fn held(repo: &Path, sha: &str, except: &[&str], besides: &[&str]) -> bool {
    let mut lacking = owner_git(repo);
    lacking.args(["rev-list", "--max-count=1", sha, "--not"]);
    lacking.args(besides);
    lacking
        .args(except.iter().map(|except| format!("--exclude={except}")))
        .arg("--glob=refs/*")
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout.is_empty())
}

/// Where this process puts its bundle of `what` in `folder`. What processes
/// killed before they deleted theirs left goes: each is as large as the
/// branches, and git's lock on one would refuse the next.
pub(crate) fn bundle_file(folder: &Path, what: &str) -> PathBuf {
    let start = format!(".{what}-");
    let own = std::process::id();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|name| name.strip_prefix(&start)?.split('.').next()?.parse().ok());
        if pid.is_some_and(|pid: u32| {
            pid == own || vendetta_protocol_rt::process::process_start(pid).is_empty()
        }) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    folder.join(format!("{start}{own}.bundle"))
}

/// Git in the owner's repository: trusted, never in a clone.
pub(crate) fn owner_git(repo: &Path) -> Command {
    let mut command = owners("git");
    command.arg("-C").arg(repo);
    command
}

/// A program of the owner's that git's own variables here say nothing to.
fn owners(program: &str) -> Command {
    let mut command = vendetta_instance::command(program);
    command
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS");
    command
}

#[cfg(test)]
mod tests;
