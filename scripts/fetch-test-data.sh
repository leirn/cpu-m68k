#!/usr/bin/env bash
# Download the conformance test data into test-data/ (not stored in this
# repository: SingleStepTests is several hundred MB).
#
#   test-data/68000.official.json   reference decoding of all 65,536 opcodes
#   test-data/sst/*.json.gz         SingleStepTests, one file per instruction
#
# All 124 files of the 68000 suite (about 200 MB); SST_ONLY="NOP MOVE.w"
# fetches a few of them only.
#
# Sources are pinned to a fixed commit.
set -euo pipefail

SST_COMMIT=e0d5ece9670205cc84a0101081837deb446f86a3
SST_FILES=(
    ABCD ADD.b ADD.l ADD.w ADDA.l ADDA.w ADDX.b ADDX.l ADDX.w AND.b AND.l
    AND.w ANDItoCCR ANDItoSR ASL.b ASL.l ASL.w ASR.b ASR.l ASR.w BCHG BCLR
    BSET BSR BTST Bcc CHK CLR.b CLR.l CLR.w CMP.b CMP.l CMP.w CMPA.l CMPA.w
    DBcc DIVS DIVU EOR.b EOR.l EOR.w EORItoCCR EORItoSR EXG EXT.l EXT.w JMP
    JSR LEA LINK LSL.b LSL.l LSL.w LSR.b LSR.l LSR.w MOVE.b MOVE.l MOVE.q
    MOVE.w MOVEA.l MOVEA.w MOVEM.l MOVEM.w MOVEP.l MOVEP.w MOVEfromSR
    MOVEfromUSP MOVEtoCCR MOVEtoSR MOVEtoUSP MULS MULU NBCD NEG.b NEG.l NEG.w
    NEGX.b NEGX.l NEGX.w NOP NOT.b NOT.l NOT.w OR.b OR.l OR.w ORItoCCR
    ORItoSR PEA RESET ROL.b ROL.l ROL.w ROR.b ROR.l ROR.w ROXL.b ROXL.l
    ROXL.w ROXR.b ROXR.l ROXR.w RTE RTR RTS SBCD SUB.b SUB.l SUB.w SUBA.l
    SUBA.w SUBX.b SUBX.l SUBX.w SWAP Scc TAS TRAP TRAPV TST.b TST.l TST.w
    UNLINK
)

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

if [ -n "${SST_ONLY:-}" ]; then
    read -r -a SST_FILES <<< "$SST_ONLY"
fi
for name in "${SST_FILES[@]}"; do
    download "$BASE/68000/v1/${name}.json.gz" "$DATA/sst/${name}.json.gz"
done

echo "Test data ready in $DATA/"
