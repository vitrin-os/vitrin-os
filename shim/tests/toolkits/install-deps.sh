#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Distribution packages the toolkit fixtures need (P2.1.11, issue #333), on
# top of shim/ci/install-deps.sh. Run as root on the image toolkits.pin names
# (VITRIN_TOOLKITS_RUNNER); the a11y-toolkits CI job runs it there.
#
#   GTK 4     gir1.2-gtk-4.0 is the pinned fixture itself (its version is
#             checked by fetch.sh and a11y_toolkits.py); python3-gi runs it
#             and the bus walker.
#   Qt 6      python3-venv for the hash-pinned PyQt6 wheels, and the system
#             libraries those wheels expect the host to have.
#   Chromium  unzip and curl for the pinned zip, and the system libraries
#             Chrome for Testing links against.
#   GPUI      rustup, which installs the compiler gpui_form/rust-toolchain.toml
#             names; a C toolchain and the -dev packages GPUI's crates build
#             against (fontconfig and freetype for its fonts; xkbcommon comes
#             with shim/ci/install-deps.sh); and Mesa's lavapipe with the
#             Vulkan loader, the CPU device wgpu renders on in a headless shim.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get -o Acquire::http::Timeout=30 -o Acquire::Retries=5 update -qq
apt-get -o Acquire::http::Timeout=30 -o Acquire::Retries=5 install -y -qq \
	gir1.2-gtk-4.0 python3-gi python3-venv \
	unzip curl ca-certificates \
	libnss3 libatk-bridge2.0-0t64 libcups2t64 libgbm1 libasound2t64 \
	libxcomposite1 libxdamage1 libxrandr2 libxkbcommon0 libdrm2 \
	libxkbcommon-x11-0 libxcb-cursor0 libegl1 libgl1 libfontconfig1 libdbus-1-3 \
	rustup build-essential pkg-config libfontconfig-dev libfreetype-dev \
	libvulkan1 mesa-vulkan-drivers
