#!/bin/bash

XDG_DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}

if [ -d "/opt/system/Tools/PortMaster/" ]; then
	controlfolder="/opt/system/Tools/PortMaster"
elif [ -d "/opt/tools/PortMaster/" ]; then
	controlfolder="/opt/tools/PortMaster"
elif [ -d "$XDG_DATA_HOME/PortMaster/" ]; then
	controlfolder="$XDG_DATA_HOME/PortMaster"
elif [ -d "/roms/ports/PortMaster/" ]; then
	controlfolder="/roms/ports/PortMaster"
elif [ -d "/roms2/ports/PortMaster/" ]; then
	controlfolder="/roms2/ports/PortMaster"
else
	controlfolder=""
fi

if [ -n "$controlfolder" ] && [ -f "$controlfolder/control.txt" ]; then
	source "$controlfolder/control.txt"
	[ -f "${controlfolder}/mod_${CFW_NAME}.txt" ] && source "${controlfolder}/mod_${CFW_NAME}.txt"
	get_controls
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
DEFAULT_GAMEDIR="$SCRIPT_DIR/legato"
GAMEDIR=""
if [ -n "${directory:-}" ]; then
	GAMEDIR="/$directory/ports/legato"
fi
if [ -z "$GAMEDIR" ] || [ ! -d "$GAMEDIR" ]; then
	GAMEDIR="$DEFAULT_GAMEDIR"
fi
cd "$GAMEDIR" || exit 1

chmod +x "$GAMEDIR/legato" 2>/dev/null
export WINIT_X11_SCALE_FACTOR=1
export LEGATO_DATA_DIR="$GAMEDIR/data"
export LEGATO_CACHE_DIR="$GAMEDIR/data/cache"
mkdir -p "$LEGATO_DATA_DIR" "$LEGATO_CACHE_DIR"
if [ ! -f "$LEGATO_DATA_DIR/settings.json" ]; then
	cp "$GAMEDIR/default-settings.json" "$LEGATO_DATA_DIR/settings.json"
fi
LOG="$LEGATO_DATA_DIR/legato.log"
: > "$LOG"

GPID=""
APP_PID=""
cleanup() {
	if [ -n "$GPID" ]; then
		kill "$GPID" 2>/dev/null
		wait "$GPID" 2>/dev/null
	fi
	if [ -n "$APP_PID" ]; then
		kill "$APP_PID" 2>/dev/null
		wait "$APP_PID" 2>/dev/null
	fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [ -n "${GPTOKEYB:-}" ]; then
	"$GPTOKEYB" "legato" -c "$GAMEDIR/legato.gptk" >/dev/null 2>&1 &
	GPID=$!
elif command -v gptokeyb >/dev/null 2>&1; then
	gptokeyb "legato" -c "$GAMEDIR/legato.gptk" >/dev/null 2>&1 &
	GPID=$!
fi

"$GAMEDIR/legato" >>"$LOG" 2>&1 &
APP_PID=$!
wait "$APP_PID"
STATUS=$?
APP_PID=""
cleanup
trap - EXIT INT TERM
type pm_finish >/dev/null 2>&1 && pm_finish
exit "$STATUS"
