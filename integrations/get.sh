#!/usr/bin/env bash
# Installs Vendetta from a GitHub release: curl -fsSL https://vendetta.sh/install.sh | bash
#
# Fetches the release's kit (install.sh, its lists and services, the web client built),
# checks it against the release's SHA256SUMS, keeps it in ~/.local/share/vendetta/kit, and
# runs its install.sh, which downloads the plugins you pick. Arguments go to install.sh:
#   curl -fsSL https://vendetta.sh/install.sh | bash -s -- --plugins app,telegram --yes
# VENDETTA_VERSION picks a release (default: the latest); VENDETTA_RELEASE_URL serves
# another copy of one.
set -euo pipefail

main() {
    local repository=https://github.com/vendetta-corp/vendetta tag="${VENDETTA_VERSION:-}" url
    for tool in curl tar; do
        command -v "$tool" >/dev/null 2>&1 || { printf 'Vendetta needs %s\n' "$tool" >&2; return 1; }
    done
    if [[ -z "$tag" ]]; then
        # The latest release's page is where releases/latest redirects.
        url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$repository/releases/latest")"
        tag="${url##*/}"
        if [[ -z "$tag" || "$tag" == latest ]]; then
            printf 'Found no release at %s/releases\n' "$repository" >&2
            return 1
        fi
    fi
    url="${VENDETTA_RELEASE_URL:-$repository/releases/download/$tag}"
    local data="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta" staging kit want have
    mkdir -p -- "$data"
    staging="$(mktemp -d "$data/kit.tmp.XXXXXXXX")"
    # Expanded now: at exit, main's locals are gone.
    trap "rm -rf -- $(printf %q "$staging")" EXIT
    printf 'Vendetta %s\n' "$tag"
    curl -fsSL --retry 3 -o "$staging/SHA256SUMS" "$url/SHA256SUMS"
    curl -fsSL --retry 3 -o "$staging/kit.tar.gz" "$url/vendetta-kit.tar.gz"
    want="$(awk '$2 == "vendetta-kit.tar.gz" || $2 == "*vendetta-kit.tar.gz" { print $1 }' "$staging/SHA256SUMS")"
    if command -v sha256sum >/dev/null 2>&1; then
        have="$(sha256sum -- "$staging/kit.tar.gz" | cut -d' ' -f1)"
    else
        have="$(shasum -a 256 -- "$staging/kit.tar.gz" | cut -d' ' -f1)"
    fi
    if [[ -z "$want" || "$have" != "$want" ]]; then
        printf 'The kit does not match the release'"'"'s SHA256SUMS\n' >&2
        return 1
    fi
    mkdir -p -- "$staging/kit"
    tar -xzf "$staging/kit.tar.gz" -C "$staging/kit"
    # The kit `vendetta plugin install` downloads more plugins with: this release's.
    kit="$data/kit"
    rm -rf -- "$kit.old"
    # An install that stops, as at its questions or a download, leaves the old programs, and so their kit.
    trap "$(printf '[[ ! -e %q ]] || { rm -rf -- %q; mv -- %q %q; }; rm -rf -- %q' \
        "$kit.old" "$kit" "$kit.old" "$kit" "$staging")" EXIT
    [[ ! -e "$kit" ]] || mv -- "$kit" "$kit.old"
    mv -- "$staging/kit" "$kit"
    # At a terminal, install.sh asks which plugins to install: its input is the terminal's,
    # not this script's pipe.
    if [[ -t 1 ]] && { : </dev/tty; } 2>/dev/null; then
        bash "$kit/install.sh" --release "$tag" "$@" </dev/tty
    else
        bash "$kit/install.sh" --release "$tag" "$@"
    fi
    # Installed: the old kit goes with the staging folder. A purge took both.
    [[ ! -e "$kit.old" ]] || mv -- "$kit.old" "$staging/old"
}

main "$@"
