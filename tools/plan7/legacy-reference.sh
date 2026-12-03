#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
reference=${TERRA_LEGACY_ROOT:-$root}
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cd "$reference"
common=(src/commonMain/kotlin/terra/{GameConfig,IntHeap}.kt src/commonMain/kotlin/terra/{climate,hydrology,simulation,world}/*.kt)
jvm=(src/jvmMain/kotlin/terra/{climate,simulation}/*.kt)
common_arg=$(IFS=,; echo "${common[*]}")
kotlinc -Xmulti-platform "-Xcommon-sources=$common_arg" "${common[@]}" "${jvm[@]}" \
    "$root/tools/plan7/LegacyReference.kt" -include-runtime -d "$scratch/reference.jar"
cd "$root"
java -cp "$scratch/reference.jar" terra.simulation.LegacyReferenceKt "$@"
