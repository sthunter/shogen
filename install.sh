#!/bin/sh
# Install a prebuilt shogen release binary on macOS or Linux.
#
#   curl -fsSL https://install.shogen.sh | sh
#
# SHOGEN_VERSION      release tag to install, e.g. v0.1.1 (default: latest)
# SHOGEN_INSTALL_DIR  where to put the binary (default: $HOME/.local/bin)

set -eu

die() {
    printf 'shogen install: %s\n' "$1" >&2
    exit 1
}

# Everything runs from main, called on the last line, so a partially
# downloaded script piped into sh does nothing.
main() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os/$arch" in
        Darwin/x86_64 | Darwin/amd64) target=x86_64-apple-darwin ;;
        Darwin/arm64 | Darwin/aarch64) target=aarch64-apple-darwin ;;
        Linux/x86_64 | Linux/amd64) target=x86_64-unknown-linux-musl ;;
        Linux/arm64 | Linux/aarch64) target=aarch64-unknown-linux-musl ;;
        *) die "unsupported platform $os $arch; supported targets:
  x86_64-apple-darwin
  aarch64-apple-darwin
  x86_64-unknown-linux-musl
  aarch64-unknown-linux-musl" ;;
    esac

    if command -v sha256sum >/dev/null 2>&1; then
        sha256=sha256sum
    elif command -v shasum >/dev/null 2>&1; then
        sha256='shasum -a 256'
    else
        die "need sha256sum or shasum to verify the download"
    fi

    if [ -n "${SHOGEN_VERSION:-}" ]; then
        base=https://github.com/sthunter/shogen/releases/download/$SHOGEN_VERSION
    else
        base=https://github.com/sthunter/shogen/releases/latest/download
    fi
    dir=${SHOGEN_INSTALL_DIR:-$HOME/.local/bin}
    staged=$dir/.shogen.$$

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"; rm -f "$staged"' EXIT
    trap 'exit 1' HUP INT TERM

    curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" ||
        die "could not download $base/SHA256SUMS"

    # SHA256SUMS names the archive, so "latest" needs no version number.
    entry=$(awk -v suffix="-$target.tar.gz" '
        index($2, "shogen-") == 1 && substr($2, length($2) - length(suffix) + 1) == suffix {
            print $1, $2
            exit
        }' "$tmp/SHA256SUMS")
    [ -n "$entry" ] || die "no $target archive listed in $base/SHA256SUMS"
    expected=${entry% *}
    archive=${entry#* }

    curl -fsSL "$base/$archive" -o "$tmp/$archive" ||
        die "could not download $base/$archive"

    # $sha256 is unquoted on purpose: it may carry arguments.
    actual=$($sha256 "$tmp/$archive" | awk '{ print $1 }')
    [ "$actual" = "$expected" ] ||
        die "SHA-256 mismatch for $archive (expected $expected, got $actual); nothing installed"

    tar -xzf "$tmp/$archive" -C "$tmp"

    # Rename into place: overwriting a binary in place fails while it runs on
    # Linux, and can get it killed by code-signature checks on macOS.
    mkdir -p "$dir"
    cp "$tmp/shogen" "$staged"
    chmod 0755 "$staged"
    mv -f "$staged" "$dir/shogen"

    version=$("$dir/shogen" --version)
    printf 'Installed %s to %s\n' "$version" "$dir/shogen"

    case ":$PATH:" in
        *":$dir:"*)
            found=$(command -v shogen || true)
            [ "$found" = "$dir/shogen" ] ||
                printf 'Warning: typing shogen runs %s, not the copy just installed.\nRemove that copy, or put %s earlier on your PATH.\n' "$found" "$dir"
            ;;
        *) printf '%s is not on your PATH. Add this to your shell profile:\n  export PATH="%s:$PATH"\n' "$dir" "$dir" ;;
    esac
}

main
