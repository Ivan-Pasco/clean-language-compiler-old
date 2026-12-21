#!/usr/bin/env bash
# Seeds the compile_pipeline corpus with the .cln programs from tests/cln
# that need no plugin, so libFuzzer starts from real programs.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dest="$here/corpus/compile_pipeline"
mkdir -p "$dest"
count=0
while IFS= read -r -d '' f; do
    if grep -qE '^(libraries|plugins):' "$f"; then continue; fi
    cp "$f" "$dest/$(echo "${f#"$here/../tests/cln/"}" | tr '/' '_')"
    count=$((count + 1))
done < <(find "$here/../tests/cln" -name '*.cln' -not -path '*/future/*' -print0)
echo "seeded $count programs into $dest"
