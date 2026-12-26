#!/usr/bin/env bash
# Downloads the firmware that a Raspberry Pi 3 or Zero 2 W needs to start, for `./delta.sh card`:
#
#   tools/raspi-firmware.sh [folder, default target/raspi-firmware]
#
# About 3 MB from https://github.com/raspberrypi/firmware, always the same version. The files belong
# to Broadcom and Raspberry Pi. Everybody may pass them on for use on a Raspberry Pi, together with
# LICENCE.broadcom. They are not part of this repository.
set -euo pipefail
cd "$(dirname "$0")/.."

COMMIT=46c2fa49622d28b4d48f2c536f9693831b824f8f # 2026-11-25
# File and its number in Git, which is a digest of what is in it.
FILES="bootcode.bin 5eb50e817862ac1c2d075d2f2bb2f4b3fbe3dffc
start.elf 4067ca56fff15617506113903058bca4ec5434ca
fixup.dat 4ad0938b8740ab1f3b95d402cc44d88195e612dc
LICENCE.broadcom d5793b5ffd637a0f19f991d461d9d032e2fc163a"

folder="${1:-target/raspi-firmware}"
mkdir -p "$folder"
while read -r name digest; do
  file="$folder/$name"
  if [ ! -f "$file" ] || [ "$(git hash-object "$file")" != "$digest" ]; then
    echo "Downloading $name"
    curl -fsSL --retry 3 --connect-timeout 20 -o "$file.part" \
      "https://raw.githubusercontent.com/raspberrypi/firmware/$COMMIT/boot/$name"
    [ "$(git hash-object "$file.part")" = "$digest" ] || { rm "$file.part"; echo "Not the right file: $name" >&2; exit 1; }
    mv "$file.part" "$file"
  fi
done <<< "$FILES"
echo "The firmware is in $folder"
