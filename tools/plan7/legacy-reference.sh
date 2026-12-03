#!/usr/bin/env bash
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
