#!/usr/bin/env bash
# Download the conformance test data into test-data/ (not stored in this
# repository: SingleStepTests is several hundred MB).
#
#   test-data/68000.official.json   reference decoding of all 65,536 opcodes
#   test-data/sst/*.json.gz         SingleStepTests, one file per instruction
#
# By default only the instructions already executed are fetched (see
# SST_FILES). Set SST_ALL=1 for all of them.
#
# Sources are pinned to a fixed commit.
set -euo pipefail

SST_COMMIT=e0d5ece9670205cc84a0101081837deb446f86a3
SST_FILES=(NOP MOVE.q)

cd "$(dirname "$0")/.."
DATA=test-data
BASE="https://raw.githubusercontent.com/SingleStepTests/680x0/${SST_COMMIT}"

download() {
    local url="$1" target="$2"
    if [ ! -s "$target" ]; then
        mkdir -p "$(dirname "$target")"
        curl -sSfL --retry 3 -o "$target.part" "$url"
        mv "$target.part" "$target"
    fi
}

download "$BASE/map/68000.official.json" "$DATA/68000.official.json"

if [ "${SST_ALL:-0}" = 1 ]; then
    mapfile -t SST_FILES < <(curl -sSfL "https://api.github.com/repos/SingleStepTests/680x0/contents/68000/v1?ref=${SST_COMMIT}" \
        | grep -o '"name": *"[^"]*\.json\.gz"' | sed 's/.*"\([^"]*\)\.json\.gz"/\1/')
fi
for name in "${SST_FILES[@]}"; do
    download "$BASE/68000/v1/${name}.json.gz" "$DATA/sst/${name}.json.gz"
done

echo "Test data ready in $DATA/"
