#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
	echo "usage: $0 <Legato.AppImage>" >&2
	exit 2
fi
if [ -z "${DISPLAY:-}" ]; then
	echo "DISPLAY must be set (run this under xvfb-run on a headless machine)" >&2
	exit 2
fi

appimage="$(realpath "$1")"
work="$(mktemp -d)"
pids=()

cleanup() {
	local pid
	for pid in "${pids[@]}"; do
		kill "$pid" >/dev/null 2>&1 || true
	done
	for pid in "${pids[@]}"; do
		wait "$pid" >/dev/null 2>&1 || true
	done
	rm -rf "$work"
}
trap cleanup EXIT

wait_alive() {
	local pid="$1"
	local log="$2"
	for _ in $(seq 1 40); do
		if ! kill -0 "$pid" >/dev/null 2>&1; then
			echo "Legato exited during startup" >&2
			cat "$log" >&2 || true
			return 1
		fi
		sleep 0.25
	done
}

export XDG_RUNTIME_DIR="$work/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
export APPIMAGE_EXTRACT_AND_RUN=1

same_data="$work/data-same"
other_data="$work/data-other"

LEGATO_DATA_DIR="$same_data" "$appimage" >"$work/first.log" 2>&1 &
first_pid=$!
pids+=("$first_pid")
wait_alive "$first_pid" "$work/first.log"

if ! timeout 20 env LEGATO_DATA_DIR="$same_data" "$appimage" >"$work/second.log" 2>&1; then
	echo "a second launch for the same data folder did not activate the existing instance" >&2
	cat "$work/second.log" >&2 || true
	exit 1
fi
kill -0 "$first_pid" >/dev/null 2>&1

LEGATO_DATA_DIR="$other_data" "$appimage" >"$work/other.log" 2>&1 &
other_pid=$!
pids+=("$other_pid")
wait_alive "$other_pid" "$work/other.log"
kill -0 "$first_pid" >/dev/null 2>&1

echo "AppImage single-instance smoke test passed"
