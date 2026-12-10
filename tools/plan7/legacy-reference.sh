#!/usr/bin/env bash
# Compile the archived Kotlin physics and run its reference harness.
#
# Usage:
#   tools/plan7/legacy-reference.sh export <output-directory>
#   tools/plan7/legacy-reference.sh benchmark
#
# `export` writes, for seeds/frequencies (31742,1), (60821,2), (-17,8),
# (31742,35) and (60821,35), one gzip CSV per sampled time plus a legacy
# `.terra` checkpoint when frequency <= 8. Frequencies 1, 2 and 35 sample year 0,
# one geological quantum and five quanta; frequency 8 also samples 100 Myr and
# 1 Gyr. `benchmark` runs three 20–80 Myr trials and prints Myr/s for each.
#
# Inputs:
#   The archived Kotlin sources at commit
#   f79fc431eeea7c4976345d6ce5ee6180095c79e2, read from Git or from
#   TERRA_LEGACY_ROOT, plus tools/plan7/LegacyReference.kt.
#
# Outputs:
#   export: <output-directory>/<seed>-f<frequency>-y<years>.csv.gz and, for
#   frequency <= 8, .terra. benchmark: timing lines on stdout. The temporary
#   build directory is removed on exit.
#
# Environment:
#   TERRA_LEGACY_ROOT — an existing checkout containing `src/` for the archived
#   commit. When unset, the script reconstructs it with `git archive` into a
#   temporary directory.
#   Requires `kotlinc` and `java` on PATH. The script does not build, test or
#   modify the Rust workspace.
#
# Deep explanation: docs/06-cli-and-tools.md §3–4; CSV schema:
# docs/07-data-formats.md §2. Do not regenerate checked-in fixtures unless a
# task explicitly allows it.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
if [[ -n ${TERRA_LEGACY_ROOT:-} ]]; then
    reference=$TERRA_LEGACY_ROOT
else
    reference=$scratch/legacy
    mkdir "$reference"
    git -C "$root" archive f79fc431eeea7c4976345d6ce5ee6180095c79e2 src | tar -xf - -C "$reference"
fi
cd "$reference"
common=(src/commonMain/kotlin/terra/{GameConfig,IntHeap}.kt src/commonMain/kotlin/terra/{climate,hydrology,simulation,world}/*.kt)
jvm=(src/jvmMain/kotlin/terra/{climate,simulation}/*.kt)
common_arg=$(IFS=,; echo "${common[*]}")
kotlinc -Xmulti-platform "-Xcommon-sources=$common_arg" "${common[@]}" "${jvm[@]}" \
    "$root/tools/plan7/LegacyReference.kt" -include-runtime -d "$scratch/reference.jar"
cd "$root"
java -cp "$scratch/reference.jar" terra.simulation.LegacyReferenceKt "$@"
