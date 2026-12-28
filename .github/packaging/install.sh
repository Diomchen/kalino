#!/bin/sh
# Kalino on this Linux desktop (or Mac) in one line, its compiled programs:
#     curl -LsSf <this file's raw address> | sh
# It finds this system's newest package in the release's SHA256SUMS, downloads it, checks it against its SHA-256,
# unpacks it into its folder of versions, ~/.kalino/<version>/ by default, and points ~/.local/bin/kalino at it. When
# ~/.local/bin is not on PATH (a Mac's own PATH lacks it), a line in the shell's profile puts it there. No root; run it
# again to update, or to mend an install that lost a file (the link moves to the new version in one step, the old
# version stays until removed). The versions an earlier installer put in ~/.local/share/kalino/ go once the new one is
# in place, each the files its record lists; kalino moves what else is there into its own folder as it starts. Kalino's
# settings, keys and records are kalino's to keep, in its own folder: nothing here writes or moves them.
# To remove Kalino: delete ~/.local/bin/kalino, Kalino's folder ~/.kalino (its settings, keys and records) and the
# folder of versions where it is another, and that line; on Linux, ~/.local/share/applications/kalino.desktop; on a
# Mac, Kalino.app (in /Applications or ~/Applications).
#   KALINO_INSTALL_DIR  the folder the versions go into, each in <version>/ (kalino update names the one its version is
#                 in). Without it nor KALINO_HOME, the folder of versions an earlier install put Kalino in (the kalino
#                 link leads there), else Kalino's folder. For a folder of one's own:
#                 curl -LsSf <this file's raw address> | KALINO_INSTALL_DIR=/path/to/folder sh
#   KALINO_HOME   Kalino's folder, its settings, keys and records in it (~/.kalino by default); the versions go there
#                 too unless KALINO_INSTALL_DIR names another
#   KALINO_FROM   where the release is: a URL or a folder with SHA256SUMS and the packages (GitHub's latest release
#                 by default)
#   KALINO_PACKAGE  a package already unpacked, its files in this folder (the disk image's Kalino.app hands over its
#                 own): installed as a downloaded one is once unpacked, its version the one its kalino says. With it,
#                 KALINO_FROM is refused.
#   KALINO_BIN    where the kalino link goes (~/.local/bin by default)
#   KALINO_NO_MODIFY_PATH   set: no profile is changed
#   KALINO_NEWEST set: the newest version for this system is said, and nothing is installed (kalino update asks so)
#   KALINO_ENTRY  a folder with kalino-agent (an install uv or pipx made): on Linux, Kalino put among the desktop's
#                 applications with it where it is not yet (or its entry's program is gone) and the desktop can show its
#                 window, saying so; nothing else is done, nor said (kalino asks so as it starts)
set -eu

FROM=${KALINO_FROM:-https://github.com/anycua/kalino/releases/latest/download}
VERSIONS=${KALINO_INSTALL_DIR:-${KALINO_HOME:-$HOME/.kalino}}    # the folder of versions: each in it, <version>/
SHARE=${XDG_DATA_HOME:-$HOME/.local/share}      # the user's own data, as the desktop has it
EARLIER=$SHARE/kalino                           # where an installer put the versions before Kalino had its folder
BIN=${KALINO_BIN:-$HOME/.local/bin}
RECORD=installed.txt            # in an install's folder: its package's SHA-256, then the files it put there

say() { printf '%s\n' "$*"; }
fail() { say "$*" >&2; exit 1; }

# a file of the release, to stdout
get() {
    case $FROM in
        http://*|https://*)
            if command -v curl > /dev/null 2>&1; then curl -fsSL "$FROM/$1"
            elif command -v wget > /dev/null 2>&1; then wget -qO- "$FROM/$1"
            else fail "Kalino's installer needs curl or wget."
            fi ;;
        *) cat "$FROM/$1" ;;
    esac
}

sha256() {
    if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
    else shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# Whether the folder $1 holds all that the package with the SHA-256 $2 put there: what it wrote down, every file of it.
whole() {
    [ -f "$1/$RECORD" ] || return 1
    first=1
    while IFS= read -r file; do
        if [ "$first" = 1 ]; then
            [ "$file" = "$2" ] || return 1
            first=0
        else
            [ -f "$1/$file" ] || return 1
        fi
    done < "$1/$RECORD"
    [ "$first" = 0 ]
}

# Puts $BIN on the PATH of every terminal opened from now on, by a line in the file this user's shell reads as it starts
# (not a second time where the line is), and says how to go on.
on_path() {
    dir=$BIN
    case $BIN in "$HOME"/*) dir="\$HOME${BIN#"$HOME"}" ;; esac
    line="export PATH=\"$dir:\$PATH\""
    case ${SHELL:-} in
        */zsh) file=${ZDOTDIR:-$HOME}/.zshrc ;;
        */bash)
            file=$HOME/.bashrc
            if [ "$(uname -s)" = Darwin ]; then     # a Mac's terminal opens a login shell, which reads the first of these
                file=$HOME/.bash_profile
                for f in .bash_profile .bash_login .profile; do
                    if [ -e "$HOME/$f" ]; then file=$HOME/$f; break; fi
                done
            fi ;;
        */fish)
            file=${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/kalino.fish
            line="set -gx PATH \"$dir\" \$PATH" ;;
        *) file=$HOME/.profile ;;
    esac
    if [ -z "${KALINO_NO_MODIFY_PATH:-}" ]; then
        if grep -qsxF -- "$line" "$file" || {
            mkdir -p "${file%/*}" && {
                [ ! -s "$file" ] || say ""           # after a last line with no end, too
                say "# where the kalino command is"
                say "$line"
            } >> "$file"
        } 2> /dev/null; then
            say "A line in $file puts $BIN on your PATH."
            say "Open a new terminal window and run: kalino"
            say "Or start it in this one: $BIN/kalino"
            return
        fi
    fi
    say "$BIN is not on your PATH: add it (for example: $line in your shell's profile), then run: kalino"
}

# Whether this Linux has WebKitGTK 4.1, which Kalino's window needs, as the system's loader lists its libraries
has_webkitgtk() {
    { ldconfig -p 2> /dev/null || /sbin/ldconfig -p 2> /dev/null; } | grep -q 'libwebkit2gtk-4\.1\.so\.0'
}

# Where Kalino's entry among the desktop's applications is
ENTRIES=$SHARE/applications

# Kalino among the desktop's applications (its menu, its grid of apps): an entry that opens the version in $1 as the
# app, which shows its window and runs the core, on a desktop with WebKitGTK 4.1. Without it, the line that gets it
# (none for KALINO_ENTRY); nothing is installed here.
app_entry() {
    if ! has_webkitgtk; then
        [ -n "${KALINO_ENTRY:-}" ] || say "Kalino's window needs WebKitGTK 4.1, which this system lacks. To have it: sudo apt install libwebkit2gtk-4.1-0 (Fedora: sudo dnf install webkit2gtk4.1), then run this installer again. Until then, run kalino in a terminal."
        return 0
    fi
    mkdir -p "$ENTRIES"
    {
        say "[Desktop Entry]"
        say "Type=Application"
        say "Name=Kalino"
        say "Exec=\"$1/kalino-agent\" --app"
        say "Icon=$1/kalino-mark.svg"
        say "Terminal=false"
        say "Categories=Utility;"
    } > "$ENTRIES/kalino.desktop.new" && mv -f "$ENTRIES/kalino.desktop.new" "$ENTRIES/kalino.desktop"
    say "Kalino is among your applications: open it there."
}

# Kalino's entry among the applications for the install in KALINO_ENTRY, where there is none whose program is there
entry_only() {
    [ "$(uname -s)" = Linux ] || return 0
    [ -x "$KALINO_ENTRY/kalino-agent" ] || return 0
    named=$(sed -n 's/^Exec="\([^"]*\)".*/\1/p' "$ENTRIES/kalino.desktop" 2> /dev/null || true)
    [ -n "$named" ] && [ -x "$named" ] && return 0
    app_entry "$KALINO_ENTRY"
}

# The files the record at $1 lists, one a line: those in its folder alone (none with .. in its path).
listed() {
    sed 1d "$1" | while IFS= read -r file || [ -n "$file" ]; do
        case /$file/ in //|*/../*) ;; *) say "$file" ;; esac
    done
}

# The versions an earlier installer put in $EARLIER gone, now that this one is in $VERSIONS. Of each (a folder with a
# record), the files its record lists; then the record, once none of them is left; then each folder they were in that
# is empty now, and so $EARLIER itself (rmdir removes no other). What a record does not list stays, and the folder it is
# in; kalino moves the rest of $EARLIER (the records of runs, spend) into its folder as it starts. Nothing goes where
# $EARLIER is $VERSIONS (KALINO_INSTALL_DIR names it: kalino update of a version installed there). A case in a command
# substitution has each pattern in both parentheses: bash 3.2, a Mac's sh, ends it at the first one left open.
earlier_gone() {
    [ -d "$EARLIER" ] || return 0
    [ "$(CDPATH='' cd -P -- "$EARLIER" && pwd -P)" != "$(CDPATH='' cd -P -- "$VERSIONS" && pwd -P)" ] || return 0
    for record in "$EARLIER"/*/"$RECORD"; do
        [ -f "$record" ] || continue
        dir=${record%/*}
        folders=$(listed "$record" | while IFS= read -r file; do
                      rm -f "$dir/$file" 2> /dev/null || :
                      while case $file in (*/*) ;; (*) false ;; esac; do
                          file=${file%/*}
                          say "$file"
                      done
                  done | LC_ALL=C sort -ru)               # a folder after those in it
        if listed "$record" | while IFS= read -r file; do
               if [ -e "$dir/$file" ] || [ -L "$dir/$file" ]; then exit 1; fi
           done; then
            rm -f "$record" 2> /dev/null || :
        fi
        printf '%s\n' "$folders" | while IFS= read -r folder; do
            [ -z "$folder" ] || rmdir "$dir/$folder" 2> /dev/null || :
        done
        rmdir "$dir" 2> /dev/null || :
    done
    rmdir "$EARLIER" 2> /dev/null || :
}

# All of it in one function, called on the last line: a download cut short runs nothing.
main() {
    if [ -n "${KALINO_ENTRY:-}" ]; then
        entry_only
        return
    fi
    machine=$(uname -m)
    if [ "$(uname -s)" = Darwin ]; then
        version=$(sw_vers -productVersion 2> /dev/null || true)
        major=${version%%.*}
        case $major in ''|*[!0-9]*) major=0 ;; esac     # a version that cannot be read counts as too old
        [ "$major" -ge 15 ] || fail "Kalino needs macOS 15 or later; this Mac has ${version:-an unknown version}."
        # a shell under Rosetta 2 says x86_64 on Apple silicon, where the Mac's own programs run as they are
        if [ "$machine" = x86_64 ] && [ "$(sysctl -n hw.optional.arm64 2> /dev/null || true)" = 1 ]; then
            machine=arm64
        fi
    fi
    case "$(uname -s)-$machine" in
        Linux-x86_64|Linux-amd64) platform=linux-x86_64 ;;
        Linux-aarch64|Linux-arm64) platform=linux-aarch64 ;;
        Darwin-arm64) platform=macos-arm64 ;;
        Darwin-*) fail "Kalino's Mac programs are built for Apple silicon; this Mac is $machine." ;;
        *) fail "Kalino runs on Linux (x86_64 or aarch64) and Macs with Apple silicon; this is $(uname -s) $machine." ;;
    esac
    if [ "$platform" != macos-arm64 ]; then          # the programs are built against glibc 2.28
        glibc=$(getconf GNU_LIBC_VERSION 2> /dev/null | cut -d' ' -f2)
        major=${glibc%%.*} minor=${glibc#*.}
        minor=${minor%%.*}
        case "$major$minor" in ''|*[!0-9]*) fail "Kalino needs glibc 2.28 or later; this system has none that says so." ;; esac
        if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 28 ]; }; then
            fail "Kalino needs glibc 2.28 or later; this system has $glibc."
        fi
    fi
    work=$(mktemp -d)
    # what this run made goes however it ends: dash runs an EXIT trap on exit alone, so a signal exits first
    trap 'rm -rf "$work" ${stage:+"$stage"} ${aside:+"$aside"}' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    if [ -n "${KALINO_PACKAGE:-}" ]; then
        [ -z "${KALINO_FROM:-}" ] || fail "Set one of KALINO_PACKAGE and KALINO_FROM."
        [ -x "$KALINO_PACKAGE/kalino" ] || fail "$KALINO_PACKAGE holds no Kalino package (no kalino in it)."
        version=$("$KALINO_PACKAGE/kalino" --version 2> /dev/null | awk '{ print $NF }')
        case $version in ''|*[!0-9.]*) fail "The kalino in $KALINO_PACKAGE says no version." ;; esac
        want=$(sha256 "$KALINO_PACKAGE/kalino")       # what tells this install apart from another of its version
    else
        get SHA256SUMS > "$work/SHA256SUMS" || fail "No release at $FROM (its SHA256SUMS could not be read)."
        # the newest version: SHA256SUMS goes by name, where 0.10.0 comes before 0.9.0. Each line is sorted by its
        # version alone, every part of it a number of nine digits and the parts it lacks zeros, so 1.2 < 1.2.1 and
        # 1.9.9 < 1.10
        line=$(grep -E "  kalino-[0-9]+(\.[0-9]+)+-$platform\.tar\.xz\$" "$work/SHA256SUMS" \
               | awk '{ v = $2; sub(/^kalino-/, "", v); sub(/-.*$/, "", v); n = split(v, part, ".")
                        key = ""; for (i = 1; i <= 8; i++) key = key sprintf("%09d", i <= n ? part[i] : 0)
                        print key " " $0 }' \
               | LC_ALL=C sort | tail -1 | cut -d' ' -f2-)
        [ -n "$line" ] || fail "The release at $FROM has no package for $platform."
        want=${line%%  *}
        package=${line#*  }
        version=${package#kalino-}
        version=${version%-"$platform".tar.xz}
        case $version in ''|*[!0-9.]*) fail "The release at $FROM names its package oddly: $package" ;; esac
    fi
    if [ -n "${KALINO_NEWEST:-}" ]; then
        say "$version"
        return
    fi
    # The folder of versions: with none named, the one the kalino link leads into, where an installer put Kalino outside
    # the earlier layout (in a folder KALINO_INSTALL_DIR or KALINO_HOME named before); a relative one from here
    if [ -z "${KALINO_INSTALL_DIR:-}" ] && [ -z "${KALINO_HOME:-}" ]; then
        was=$(readlink "$BIN/kalino" 2> /dev/null || true)
        case $was in
            /*/*/*) if [ -f "${was%/*}/$RECORD" ] && [ "${was%/*/*}" != "$EARLIER" ]; then VERSIONS=${was%/*/*}; fi ;;
        esac
    fi
    case $VERSIONS in /*) ;; *) VERSIONS=$(pwd)/$VERSIONS ;; esac
    # a folder of the version's name with no record in it is not Kalino's (the folder named may be one of the user's)
    if { [ -e "$VERSIONS/$version" ] || [ -L "$VERSIONS/$version" ]; } && [ ! -f "$VERSIONS/$version/$RECORD" ]; then
        fail "$VERSIONS/$version is not Kalino's (it has no $RECORD): move it, or set KALINO_INSTALL_DIR to" \
             "another folder."
    fi
    # made readable by the user alone, as kalino makes its own folder: by default the versions go there
    [ -d "$VERSIONS" ] || (umask 077 && mkdir -p "$VERSIONS")
    mkdir -p "$BIN"
    if whole "$VERSIONS/$version" "$want"; then
        say "Kalino $version is already here."
    else
        # unpacked (or copied) beside where it goes, on the same disk, then put in place by a rename: a run cut short
        # leaves no folder half made, as a move from the system's temporary folder (another disk, often) would
        stage=$(mktemp -d "$VERSIONS/.unpacking-XXXXXX")
        unpacked="$stage/kalino-$version-$platform"
        if [ -n "${KALINO_PACKAGE:-}" ]; then
            say "Installing Kalino $version for $platform from $KALINO_PACKAGE..."
            mkdir "$unpacked"
            cp -R "$KALINO_PACKAGE"/. "$unpacked"/ || fail "Kalino could not be copied from $KALINO_PACKAGE."
        else
            case $FROM in
                http://*|https://*) say "Downloading Kalino $version for $platform..." ;;
                *) say "Installing Kalino $version for $platform from $FROM..." ;;
            esac
            get "$package" > "$work/$package" || fail "$package could not be downloaded from $FROM."
            [ "$(sha256 "$work/$package")" = "$want" ] || fail "$package did not come as the release has it (its SHA-256 differs)."
            tar -xJf "$work/$package" -C "$stage" || fail "$package could not be unpacked (tar with xz is needed)."
        fi
        { say "$want"; (cd "$unpacked" && find . -type f ! -name "$RECORD" | sed 's|^\./||' | sort); } > "$unpacked/$RECORD"
        if [ -e "$VERSIONS/$version" ]; then              # Kalino's there before, one that lost a file: gone at the end
            aside=$(mktemp -d "$VERSIONS/.replaced-XXXXXX")
            mv "$VERSIONS/$version" "$aside/"
        fi
        if ! mv "$unpacked" "$VERSIONS/$version"; then
            [ -z "${aside:-}" ] || mv "$aside/$version" "$VERSIONS/$version"    # as it was
            fail "Kalino could not be put in $VERSIONS/$version."
        fi
    fi
    if [ -e "$BIN/kalino" ] || [ -L "$BIN/kalino" ]; then
        case $(readlink "$BIN/kalino" 2> /dev/null || true) in
            "$VERSIONS"/*|"$EARLIER"/*) ;;      # an earlier version of this install
            *) say "$BIN/kalino was another kalino (installed some other way): it now runs this one." ;;
        esac
    fi
    ln -sf "$VERSIONS/$version/kalino" "$BIN/kalino.new"
    mv -f "$BIN/kalino.new" "$BIN/kalino"
    say "Kalino $version is in $VERSIONS/$version, and $BIN/kalino runs it."
    if [ "$platform" = macos-arm64 ]; then
        # Kalino.app where it lives (or in ~/Applications), put there by the version's own agent, the program of the
        # app the package carries: the one thing that does it, which the agent does as kalino starts too (an older
        # installer's update leaves it to that)
        "$VERSIONS/$version/Kalino.app/Contents/MacOS/kalino-agent" --place-app --core "$VERSIONS/$version/kalino" \
            || say "Kalino.app is put in place as kalino starts."
    else
        app_entry "$VERSIONS/$version"
    fi
    earlier_gone
    case ":$PATH:" in
        *":$BIN:"*) say "Run: kalino" ;;
        *) on_path ;;
    esac
}

main "$@"
