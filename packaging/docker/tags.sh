#!/usr/bin/env bash
# Prints the image tags for a release, one per line, without the repository name.
# Usage: packaging/docker/tags.sh <version> <latest-release-tag>
#   packaging/docker/tags.sh 1.2.3 v1.2.3       -> 1.2.3, 1.2, 1, latest
#   packaging/docker/tags.sh 1.2.3-rc.1 v1.2.3  -> 1.2.3-rc.1
#   packaging/docker/tags.sh 1.2.2 v1.3.0       -> 1.2.2
# X.Y, X and latest move only for a stable release that is the repository's latest release, so a
# pre-release, or an older release published again by hand, never moves them.
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 <version> <latest-release-tag>" >&2
  exit 2
fi
version="$1"
latest="${2#v}"

if [[ ! "$version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "tags.sh: '$version' is not a version like 1.2.3 or 1.2.3-rc.1" >&2
  exit 1
fi
major="${BASH_REMATCH[1]}"
minor="${BASH_REMATCH[2]}"
suffix="${BASH_REMATCH[4]}"

echo "$version"
if [[ -z "$suffix" && "$version" == "$latest" ]]; then
  echo "$major.$minor"
  echo "$major"
  echo "latest"
fi
