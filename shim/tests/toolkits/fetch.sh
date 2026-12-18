#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Fetch and verify the pinned toolkit fixtures (P2.1.11, issue #333).
#
# Reads toolkits.pin beside this file and leaves under its
# VITRIN_TOOLKITS_DIR (gitignored):
#   chrome-<version>/chrome-linux64/chrome   Chrome for Testing, unpacked
#                                            from a zip whose sha256 matched
#   qt6-venv/                                a venv holding exactly the
#                                            pinned PyQt6 wheels
#   gpui-target/debug/vitrin-gpui-form       the GPUI fixture, built with
#                                            --locked from gpui_form/
# GTK 4 comes from the distribution, so nothing is fetched for it. Its
# version is checked here so a wrong runner fails before any fixture runs.
#
# Idempotent: what is already there and verifies is kept. Every check that
# fails exits non-zero. Nothing is skipped, because a fixture that cannot be
# built has to fail the matrix (the issue's third criterion).
#
# Usage: shim/tests/toolkits/fetch.sh [gtk4] [qt6] [chromium] [gpui]   (default: all)
set -Eeuo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
# shellcheck source=toolkits.pin
source "$HERE/toolkits.pin"
DIR="$ROOT/$VITRIN_TOOLKITS_DIR"
mkdir -p "$DIR"

say() { echo "fetch-toolkits: $*"; }
die() { echo "fetch-toolkits: $*" >&2; exit 1; }

fetch_gtk4() {
	local got image
	image="$(. /etc/os-release && echo "$ID:$VERSION_ID")"
	[[ "$image" == "$VITRIN_TOOLKITS_RUNNER" ]] ||
		die "this is $image, the GTK 4 pin is the build in $VITRIN_TOOLKITS_RUNNER"
	got="$(python3 -I -c '
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk
print("%d.%d.%d" % (Gtk.get_major_version(), Gtk.get_minor_version(), Gtk.get_micro_version()))
')" || die "GTK 4 is not importable through python3-gi (gir1.2-gtk-4.0 missing?)"
	[[ "$got" == "$VITRIN_GTK4_VERSION" ]] ||
		die "GTK 4 is $got, the pin says $VITRIN_GTK4_VERSION (runner: $VITRIN_TOOLKITS_RUNNER)"
	say "gtk4 $got (distribution build: $(dpkg-query -W -f='${Version}' libgtk-4-1 2>/dev/null || echo unknown))"
}

fetch_qt6() {
	local venv="$DIR/qt6-venv" got want="$VITRIN_QT6_VERSION $VITRIN_PYQT6_VERSION"
	if [[ -x "$venv/bin/python" ]] && got="$("$venv/bin/python" -I -c \
		'from PyQt6.QtCore import qVersion, PYQT_VERSION_STR; print(qVersion(), PYQT_VERSION_STR)' \
		2>/dev/null)" && [[ "$got" == "$want" ]]; then
		say "qt6 already there: Qt $VITRIN_QT6_VERSION, PyQt6 $VITRIN_PYQT6_VERSION"
		return
	fi
	rm -rf "$venv"
	python3 -m venv "$venv" || die "python3 -m venv failed (python3-venv missing?)"
	local req="$DIR/qt6-requirements.txt"
	cat >"$req" <<-EOF
		PyQt6==$VITRIN_PYQT6_VERSION --hash=sha256:$VITRIN_PYQT6_SHA256
		PyQt6-Qt6==$VITRIN_QT6_VERSION --hash=sha256:$VITRIN_PYQT6_QT6_SHA256
		PyQt6-sip==$VITRIN_PYQT6_SIP_VERSION --hash=sha256:$VITRIN_PYQT6_SIP_SHA256
	EOF
	# --no-deps: the three lines above are the whole closure, and with
	# --require-hashes pip refuses any file whose hash is not listed.
	"$venv/bin/python" -m pip install --quiet --disable-pip-version-check \
		--require-hashes --only-binary :all: --no-deps -r "$req" ||
		die "the pinned PyQt6 wheels did not install (hash or platform mismatch?)"
	got="$("$venv/bin/python" -I -c \
		'from PyQt6.QtCore import qVersion, PYQT_VERSION_STR; print(qVersion(), PYQT_VERSION_STR)')" ||
		die "PyQt6 installed but does not import"
	[[ "$got" == "$want" ]] || die "PyQt6 reports '$got', the pin says '$want'"
	say "qt6 Qt $VITRIN_QT6_VERSION, PyQt6 $VITRIN_PYQT6_VERSION (hash-pinned wheels)"
}

fetch_chromium() {
	local zip="$DIR/chrome-linux64-$VITRIN_CHROME_VERSION.zip"
	local out="$DIR/chrome-$VITRIN_CHROME_VERSION"
	local bin="$out/chrome-linux64/chrome" got
	if ! echo "$VITRIN_CHROME_SHA256  $zip" | sha256sum -c --status 2>/dev/null; then
		rm -f "$zip"
		say "downloading Chrome for Testing $VITRIN_CHROME_VERSION"
		curl -fL --retry 3 --retry-delay 5 -o "$zip.part" "$VITRIN_CHROME_URL" ||
			die "download failed: $VITRIN_CHROME_URL"
		echo "$VITRIN_CHROME_SHA256  $zip.part" | sha256sum -c --status ||
			die "Chrome for Testing zip does not hash to the pin: $(sha256sum "$zip.part")"
		mv "$zip.part" "$zip"
		rm -rf "$out"
	fi
	if [[ ! -x "$bin" ]]; then
		rm -rf "$out"
		mkdir -p "$out"
		unzip -q "$zip" -d "$out" || die "unzip failed"
	fi
	got="$("$bin" --version 2>/dev/null)" || die "$bin --version failed (a missing shared library?)"
	[[ "$got" == *" $VITRIN_CHROME_VERSION"* ]] ||
		die "the unpacked Chrome says '$got', the pin says $VITRIN_CHROME_VERSION"
	say "chromium $got"
}

fetch_gpui() {
	local src="$HERE/gpui_form" bin="$DIR/gpui-target/debug/vitrin-gpui-form" got want
	echo "$VITRIN_GPUI_LOCK_SHA256  $src/Cargo.lock" | sha256sum -c --status ||
		die "gpui_form/Cargo.lock does not hash to VITRIN_GPUI_LOCK_SHA256: $(sha256sum "$src/Cargo.lock")"
	grep -qx "channel = \"$VITRIN_GPUI_RUST\"" "$src/rust-toolchain.toml" ||
		die "gpui_form/rust-toolchain.toml does not name Rust $VITRIN_GPUI_RUST"
	command -v cargo >/dev/null || die "cargo is needed to build the GPUI fixture (rustup)"
	# From inside gpui_form: rustup takes the toolchain from the nearest
	# rust-toolchain.toml to the working directory, not to --manifest-path.
	(
		cd "$src"
		if command -v rustup >/dev/null; then
			rustup toolchain install --no-self-update --profile minimal "$VITRIN_GPUI_RUST" >/dev/null || exit 1
		fi
		[[ "$(rustc --version)" == "rustc $VITRIN_GPUI_RUST "* ]] ||
			{ echo "rustc here is '$(rustc --version)', not $VITRIN_GPUI_RUST" >&2; exit 1; }
		CARGO_TARGET_DIR="$DIR/gpui-target" cargo build --locked --quiet
	) || die "the GPUI fixture did not build"
	want="gpui $VITRIN_GPUI_VERSION, gpui_platform_linux $VITRIN_GPUI_VERSION, accesskit $VITRIN_GPUI_ACCESSKIT_VERSION, accesskit_unix $VITRIN_GPUI_ACCESSKIT_UNIX_VERSION"
	got="$("$bin" --version)" || die "$bin --version failed"
	[[ "$got" == "$want" ]] || die "the GPUI fixture was built from '$got', the pin says '$want'"
	say "gpui $got (Rust $VITRIN_GPUI_RUST)"
}

(($# > 0)) || set -- gtk4 qt6 chromium gpui
for t in "$@"; do
	case "$t" in
	gtk4) fetch_gtk4 ;;
	qt6) fetch_qt6 ;;
	chromium) fetch_chromium ;;
	gpui) fetch_gpui ;;
	*) die "unknown toolkit '$t' (gtk4, qt6, chromium, gpui)" ;;
	esac
done
