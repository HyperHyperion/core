#!/usr/bin/env bash
# SPDX-License-Identifier: QPL-1.0
#
# Puts the archives of one commit in the "latest" release on GitHub.
#
# Usage: publish_latest.sh DIRECTORY
#
# DIRECTORY contains the archives. The script needs GH_TOKEN, GITHUB_REPOSITORY
# and GITHUB_SHA, and replaces the files of the previous build.
set -euo pipefail

cd "$1"
shopt -s nullglob
archives=(*.tar.gz)
if [ ${#archives[@]} -eq 0 ]; then
  echo "There are no archives to publish."
  exit 0
fi

# An earlier build that stops late must not replace a later build.
head=$(gh api "repos/$GITHUB_REPOSITORY/commits/main" --jq .sha)
if [ "$head" != "$GITHUB_SHA" ]; then
  echo "Main is now at $head. The build of that commit publishes the files."
  exit 0
fi

sha256sum "${archives[@]}" > SHA256SUMS

notes="Development build of commit $GITHUB_SHA. It is not a stable release.

Each merge to main replaces these files. HyperHyperion is under the Q Public License 1.0. You can get the [complete source code](https://github.com/$GITHUB_REPOSITORY/tree/$GITHUB_SHA) without charge."

# The first build makes the release. Later builds move its tag.
if gh release view latest --repo "$GITHUB_REPOSITORY" > /dev/null 2>&1; then
  gh api --silent -X PATCH "repos/$GITHUB_REPOSITORY/git/refs/tags/latest" -f sha="$GITHUB_SHA" -F force=true
  gh release edit latest --repo "$GITHUB_REPOSITORY" --title "Latest build" --notes "$notes" --prerelease
else
  gh release create latest --repo "$GITHUB_REPOSITORY" --target "$GITHUB_SHA" \
    --title "Latest build" --notes "$notes" --prerelease
fi

# The upload removes each old file before it sends the new one. Thus an error of GitHub must not
# end the script, because the release then has no files.
for delay in 5 20 60 0; do
  if gh release upload latest --repo "$GITHUB_REPOSITORY" --clobber "${archives[@]}" SHA256SUMS; then
    exit 0
  fi
  echo "The upload was not successful."
  sleep "$delay"
done
exit 1
