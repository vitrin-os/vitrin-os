#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Dependency install for the CI shim job (.github/workflows/ci.yml).
#
# OWNERSHIP: the c-shim track. The PR that lands shim/meson.build (P1.6.1)
# activates the Meson CI steps and runs this script for real for the first
# time -- it MUST adjust this list to the exact build-dependency set of its
# vendored wlroots subproject. CI deliberately delegates the list to this
# file so the workflow and the shim's dependency reality cannot drift apart.
#
# D11 (docs/plan/01-phase-1-mvp.md §6): wlroots is pinned + vendored as a
# Meson subproject. This list therefore contains wlroots's *build*
# dependencies -- NOT libwlroots-dev: Ubuntu 24.04 ships wlroots 0.17.1,
# which would pin the shim to an API the project did not choose and shadow
# the vendored subproject.
#
# libexpat1-dev + libxml2-dev are for wlroots's NESTED wayland subproject:
# Ubuntu 24.04 ships wayland 1.22, below wlroots 0.19's >=1.23.1 floor, so the
# vendored build compiles wayland from source, and its wayland-scanner needs
# expat + libxml2 (DTD-validated protocol parsing). Drop them if the base image
# ever ships wayland >= 1.23.1.
#
# The last two lines add the shim's headless-acceptance tooling (not wlroots
# build deps): wayland-info (wayland-utils) checks the advertised globals and
# weston-terminal (weston) is the blind client; fonts-dejavu-core lets
# weston-terminal render glyphs in the bare container.
#
# libgtk-3-dev is for the P1.6.3 R5 gate -- "héllo→世界 arrives intact in a GTK
# text field". That criterion is about the toolkit's INPUT-METHOD layer, not
# about keysyms, so nothing but a real GtkEntry can prove it; and a criterion
# that only ever reports SKIP in CI is a criterion nobody is holding. It is a
# pure C/GLib package, so the no-Rust invariant below is untouched.
#
# libsystemd-dev + dbus-daemon are the private accessibility bus (P2.1.3,
# issue #325): sd-bus is the client library the shim speaks its own bus with,
# and dbus-daemon is the program it execs to serve that bus. Neither is
# optional -- a shim that cannot bring its bus up refuses to start, so a
# missing daemon fails every acceptance run loudly rather than skipping one.
#
# python3-gi + gir1.2-glib-2.0 are the convergence test's walker (P2.1.4,
# issue #326): tests/a11y_walk.py walks the bus with GDBus, a different
# client library from the collector's sd-bus, so the two cannot agree through
# a shared quirk. Without them `meson test a11y-mirror-convergence` reports
# SKIP, which is why they are installed here rather than left optional.
#
# binutils is for `meson test loader-independence` (issue #283), which reads
# the shim's dynamic section with `readelf` and FAILS rather than skips when
# the tool is absent -- that policy is the point of the test, so the tool has
# to be named here rather than inherited. The container gets binutils
# transitively from gcc today; an unnamed dependency means a change to gcc's
# dependency chain would turn the shim job red with a message about realms.
# `ldd` needs no line of its own: it ships in libc-bin, which is Essential.
#
# Invariant checked by CI after this script runs: nothing here may pull
# rustc/cargo onto PATH (the shim job's no-Rust acceptance criterion).
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
# A stalled archive connection must FAIL, not wait. apt's default has no
# read timeout worth the name, so a backend that accepts the request and
# never answers holds the download open until the JOB's timeout cancels it
# -- 15 minutes, with `-qq` printing nothing, so the log says only "context
# canceled". Measured 2026-09-11: four consecutive runs cancelled that way
# while archive.ubuntu.com was degraded; the same install with a 30 s
# read timeout and retries (each retry reconnects, and the archive is
# several backends) completed in 828 s. So: time out a silent connection
# in 30 s, retry it five times, and let a real outage name the file it
# failed on instead of the budget it consumed.
APT_ACQUIRE=(-o Acquire::http::Timeout=30 -o Acquire::Retries=5)
# On a hosted runner, fetch from the runner's OWN mirror. The stock
# ubuntu:24.04 image points at archive.ubuntu.com because it does not know
# where it runs; the hosted runner image itself uses azure.archive.ubuntu.com,
# the same archive served from inside the runner's cloud. Measured 2026-09-11,
# the day the timeouts above were added: archive.ubuntu.com delivered
# libgtk-3-dev at 34 KB/s -- two hours for this list, so even a 25-minute
# job budget with retries ran out -- while azure.archive.ubuntu.com delivered
# it at 1.9 MB/s. Keyed on GITHUB_ACTIONS so a developer's own container run
# keeps the distro default; security.ubuntu.com is left alone either way.
# deb822 (`ubuntu.sources`) is the 24.04 format; the legacy sources.list is
# handled too in case the base image ever changes shape.
if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
  sed -i 's|http://archive.ubuntu.com/ubuntu|http://azure.archive.ubuntu.com/ubuntu|g' \
    /etc/apt/sources.list.d/ubuntu.sources /etc/apt/sources.list 2>/dev/null || true
  echo "install-deps: on a hosted runner; apt points at azure.archive.ubuntu.com"
fi
apt-get "${APT_ACQUIRE[@]}" update -qq
apt-get "${APT_ACQUIRE[@]}" install -y -qq \
  meson ninja-build pkg-config binutils \
  libwayland-dev wayland-protocols \
  libpixman-1-dev libxkbcommon-dev \
  libdrm-dev libgbm-dev libinput-dev libudev-dev libseat-dev \
  libdisplay-info-dev libliftoff-dev hwdata \
  libexpat1-dev libxml2-dev \
  weston wayland-utils fonts-dejavu-core \
  libgtk-3-dev \
  libsystemd-dev dbus-daemon \
  python3-gi gir1.2-glib-2.0
