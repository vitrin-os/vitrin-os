#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Install one cargo subcommand from its project's release tarball.
#
#   .github/cargo-tools/install.sh <binary> <sha256 of the tarball> <url>
#
# The sha256 is the identity; the URL is only where the bytes are found.
# Nothing is unpacked before the two agree.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: $0 <binary> <sha256 of the tarball> <url>" >&2
  exit 2
fi
name="$1" want="$2" url="$3"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

curl -fsSL --retry 3 -o "$work/tarball" "$url"
got="$(sha256sum "$work/tarball" | cut -d' ' -f1)"
if [ "$got" != "$want" ]; then
  echo "::error::$url has sha256 $got, and the workflow pins $want. Nothing was unpacked."
  exit 1
fi

mkdir "$work/unpacked"
tar -xzf "$work/tarball" -C "$work/unpacked"
binary="$(find "$work/unpacked" -type f -name "$name")"
if [ ! -f "$binary" ]; then
  echo "::error::$url does not hold exactly one file named $name: '${binary}'"
  exit 1
fi

# Into cargo's own bin directory, over whatever a cache restore put there: one
# copy on the machine, and it is the one checked above.
dest="${CARGO_HOME:-$HOME/.cargo}/bin"
install -D -m 0755 "$binary" "$dest/$name"
"$dest/$name" --version
