#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Install the cargo-deny this repository is checked with, for the two workflows
# that run it: ci.yml (the `deny` job) and dependency-audit.yml.
#
# The project's own release binary, held to a sha256 on every run. It used to be
# `cargo install --locked`, which compiled it whenever the cache missed and ran
# whatever the cache returned when it did not. No installer action for it: this
# is the job that guards the trusted core's supply chain, and curl, sha256sum
# and tar are enough.
#
# The VERSION is pinned on the same reasoning as rust-toolchain.toml and the
# smithay pin: a cargo-deny minor release can add checks or change config
# schema, and the resulting red build would have nothing to do with the PR that
# hit it. What is deliberately NOT pinned is the advisory database -- it is
# fetched fresh every run, which is the whole point of the advisories check.
set -euo pipefail

version="0.20.2"
# Change it together with the version, and take it from the release page, not
# from the error a mismatch prints. Then take testdata/ again: test_advisories.py
# says how.
sha256="9f12ed4c49936e09b48bf862b595cde2fe64fcbd9d74dfacac6131ca824c8d5f"

url="https://github.com/EmbarkStudios/cargo-deny/releases/download"
url="$url/${version}/cargo-deny-${version}-x86_64-unknown-linux-musl.tar.gz"
exec bash "$(dirname "$0")/install.sh" cargo-deny "$sha256" "$url"
