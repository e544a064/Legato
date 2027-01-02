#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
	echo "usage: $0 <legato-aarch64-binary> [output.zip]" >&2
	exit 2
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
binary="$(realpath "$1")"
output="$(realpath -m "${2:-$root/dist/Legato-portmaster.zip}")"
packaging="$root/packaging/portmaster"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stage="$work/Legato"

mkdir -p "$stage/legato"
install -Dm755 "$binary" "$stage/legato/legato"
install -Dm755 "$packaging/Legato.sh" "$stage/Legato.sh"
install -Dm644 "$packaging/port.json" "$stage/port.json"
install -Dm644 "$packaging/gameinfo.xml" "$stage/gameinfo.xml"
install -Dm644 "$packaging/legato.gptk" "$stage/legato/legato.gptk"
install -Dm644 "$packaging/default-settings.json" "$stage/legato/default-settings.json"
install -Dm644 "$packaging/README.txt" "$stage/legato/README.txt"
install -Dm644 "$root/docs/screenshot.png" "$stage/legato/screenshot.png"

mkdir -p "$(dirname "$output")"
rm -f "$output"
(
	cd "$stage"
	zip -9 -r -q "$output" .
)
echo "Built PortMaster POC package at $output"
