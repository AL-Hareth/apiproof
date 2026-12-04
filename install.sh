#!/bin/sh
# apiproof installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.sh | sh
#
# Downloads the apiproof binary for this platform from GitHub Releases,
# verifies it against the release's SHA256SUMS, and installs it. Also installs
# the matching agent skill for Claude Code when ~/.claude exists.
#
# Environment variables (all optional):
#   APIPROOF_VERSION       Release to install, e.g. v0.1.0 (default: latest)
#   APIPROOF_INSTALL_DIR   Where the binary goes (default: ~/.local/bin)
#   APIPROOF_SKILL_DIR     Where the skill goes (default: ~/.claude/skills/apiproof,
#                          only if ~/.claude exists)
#   APIPROOF_NO_SKILL=1    Don't install the skill
#   APIPROOF_DOWNLOAD_URL  Base URL or local directory holding the release
#                          assets (for mirrors and testing)
#
# Nothing outside those two directories is touched: no sudo, no shell
# profile edits.

set -eu

REPO="AL-Hareth/apiproof"

say() {
    printf 'apiproof installer: %s\n' "$1"
}

fail() {
    printf 'apiproof installer: error: %s\n' "$1" >&2
    exit 1
}

# Prints the Rust target triple for this machine.
detect_target() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$arch" in
        x86_64 | amd64) arch="x86_64" ;;
        arm64 | aarch64) arch="aarch64" ;;
        *) fail "unsupported CPU architecture '$arch'. Build from source instead: cargo install --git https://github.com/$REPO apiproof-cli --locked" ;;
    esac
    case "$os" in
        Linux)
            echo "$arch-unknown-linux-musl"
            ;;
        Darwin)
            # An x86_64 shell under Rosetta on Apple silicon: use the native build.
            if [ "$arch" = "x86_64" ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = "1" ]; then
                arch="aarch64"
            fi
            echo "$arch-apple-darwin"
            ;;
        *)
            fail "unsupported OS '$os'. On Windows, use install.ps1. Otherwise build from source: cargo install --git https://github.com/$REPO apiproof-cli --locked"
            ;;
    esac
}

# Prints the base URL (or local directory) the assets are fetched from.
base_url() {
    if [ -n "${APIPROOF_DOWNLOAD_URL:-}" ]; then
        echo "${APIPROOF_DOWNLOAD_URL%/}"
        return
    fi
    version="${APIPROOF_VERSION:-latest}"
    if [ "$version" = "latest" ]; then
        echo "https://github.com/$REPO/releases/latest/download"
        return
    fi
    case "$version" in
        v*) ;;
        *) version="v$version" ;;
    esac
    echo "https://github.com/$REPO/releases/download/$version"
}

# fetch NAME DEST: copies one release asset to DEST.
fetch() {
    case "$BASE" in
        file://*)
            cp "${BASE#file://}/$1" "$2" || fail "can't find $1 in ${BASE#file://}"
            ;;
        *://*)
            if command -v curl >/dev/null 2>&1; then
                curl -fsSL --retry 3 -o "$2" "$BASE/$1" || fail "download failed: $BASE/$1"
            elif command -v wget >/dev/null 2>&1; then
                wget -q -O "$2" "$BASE/$1" || fail "download failed: $BASE/$1"
            else
                fail "need curl or wget to download apiproof"
            fi
            ;;
        *)
            cp "$BASE/$1" "$2" || fail "can't find $1 in $BASE"
            ;;
    esac
}

# Prints the SHA-256 of a file.
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        fail "need sha256sum or shasum to verify the download"
    fi
}

# verify NAME: checks TMP/NAME against TMP/SHA256SUMS.
verify() {
    expected=$(awk -v name="$1" '$2 == name || $2 == "*" name {print $1}' "$TMP/SHA256SUMS")
    [ -n "$expected" ] || fail "$1 isn't listed in SHA256SUMS"
    actual=$(sha256_of "$TMP/$1")
    [ "$expected" = "$actual" ] || fail "checksum mismatch for $1 (expected $expected, got $actual). Nothing was installed."
}

# Installs the binary into INSTALL_DIR.
install_binary() {
    archive="apiproof-$TARGET.tar.gz"
    fetch "$archive" "$TMP/$archive"
    verify "$archive"
    tar -xzf "$TMP/$archive" -C "$TMP"
    [ -f "$TMP/apiproof-$TARGET/apiproof" ] || fail "$archive doesn't contain apiproof-$TARGET/apiproof"
    mkdir -p "$INSTALL_DIR"
    # Copy then rename, so a running apiproof is replaced cleanly.
    cp "$TMP/apiproof-$TARGET/apiproof" "$INSTALL_DIR/.apiproof.new"
    chmod 755 "$INSTALL_DIR/.apiproof.new"
    mv -f "$INSTALL_DIR/.apiproof.new" "$INSTALL_DIR/apiproof"
    say "installed $INSTALL_DIR/apiproof"
}

# Prints the skill directory, or nothing when the skill should be skipped.
skill_dir() {
    if [ "${APIPROOF_NO_SKILL:-}" = "1" ]; then
        return
    fi
    if [ -n "${APIPROOF_SKILL_DIR:-}" ]; then
        echo "${APIPROOF_SKILL_DIR%/}"
        return
    fi
    if [ -d "$HOME/.claude" ]; then
        echo "$HOME/.claude/skills/apiproof"
    fi
}

# Refuses to go on if $1 holds something other than an apiproof skill.
check_skill_dir() {
    if [ -e "$1" ] && [ ! -f "$1/SKILL.md" ] && [ -n "$(ls -A "$1" 2>/dev/null)" ]; then
        fail "$1 exists and isn't an apiproof skill; not replacing it. Set APIPROOF_SKILL_DIR to another directory, or APIPROOF_NO_SKILL=1"
    fi
}

# Installs the agent skill into $1.
install_skill() {
    dest="$1"
    fetch "apiproof-skill.tar.gz" "$TMP/apiproof-skill.tar.gz"
    verify "apiproof-skill.tar.gz"
    mkdir -p "$TMP/skill"
    tar -xzf "$TMP/apiproof-skill.tar.gz" -C "$TMP/skill"
    [ -f "$TMP/skill/apiproof/SKILL.md" ] || fail "apiproof-skill.tar.gz doesn't contain apiproof/SKILL.md"
    rm -rf "$dest"
    mkdir -p "$(dirname "$dest")"
    cp -R "$TMP/skill/apiproof" "$dest"
    say "installed the agent skill in $dest"
}

main() {
    TARGET=$(detect_target)
    BASE=$(base_url)
    INSTALL_DIR="${APIPROOF_INSTALL_DIR:-$HOME/.local/bin}"
    INSTALL_DIR="${INSTALL_DIR%/}"
    TMP=$(mktemp -d 2>/dev/null || mktemp -d -t apiproof)
    trap 'rm -rf "$TMP"' EXIT INT TERM

    SKILL_DEST=$(skill_dir)
    if [ -n "$SKILL_DEST" ]; then
        check_skill_dir "$SKILL_DEST"
    fi

    say "installing apiproof for $TARGET from $BASE"
    fetch "SHA256SUMS" "$TMP/SHA256SUMS"
    install_binary

    if [ -n "$SKILL_DEST" ]; then
        install_skill "$SKILL_DEST"
    else
        say "skipped the agent skill (no ~/.claude). Set APIPROOF_SKILL_DIR to install it, or read https://github.com/$REPO/tree/main/skill/apiproof"
    fi

    say "done: $("$INSTALL_DIR/apiproof" --version)"
    case ":$PATH:" in
        *":$INSTALL_DIR:"*)
            found=$(command -v apiproof 2>/dev/null || true)
            if [ "$found" != "$INSTALL_DIR/apiproof" ]; then
                say "note: another apiproof comes first on your PATH ($found)"
            fi
            ;;
        *)
            say "$INSTALL_DIR isn't on your PATH. Add it with:"
            printf '    export PATH="%s:$PATH"\n' "$INSTALL_DIR"
            ;;
    esac
}

main "$@"
