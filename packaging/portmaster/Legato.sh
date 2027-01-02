#!/bin/bash

XDG_DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
ESUDO=${ESUDO:-}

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
ROMS_ROOT="$(cd "$GAMEDIR/../.." 2>/dev/null && pwd)"
if [ -z "$ROMS_ROOT" ]; then
	ROMS_ROOT="/roms"
fi
MUSIC_DIR="$ROMS_ROOT/music"
export LEGATO_DATA_DIR="$GAMEDIR/data"
export LEGATO_CACHE_DIR="$GAMEDIR/data/cache"
mkdir -p "$LEGATO_DATA_DIR" "$LEGATO_CACHE_DIR"
if [ ! -f "$LEGATO_DATA_DIR/settings.json" ]; then
	sed "s|\"/roms/music\"|\"$MUSIC_DIR\"|g" "$GAMEDIR/default-settings.json" >"$LEGATO_DATA_DIR/settings.json"
fi
LOG="$LEGATO_DATA_DIR/legato.log"
: > "$LOG"
echo "Data folder: $LEGATO_DATA_DIR" >>"$LOG"
if [ -d "$MUSIC_DIR" ]; then
	echo "Music folder: $MUSIC_DIR (found)" >>"$LOG"
else
	echo "Music folder: $MUSIC_DIR (not found)" >>"$LOG"
fi
if [ -f "$LEGATO_DATA_DIR/settings.json" ]; then
	echo "Using settings file: $LEGATO_DATA_DIR/settings.json" >>"$LOG"
else
	echo "Settings file was not seeded." >>"$LOG"
fi

BACKLIGHT_PATH=""
BACKLIGHT_RESTORE=""
for candidate in /sys/class/backlight/*/brightness /sys/class/disp/disp/attr/lcdbl /sys/devices/virtual/disp/disp/attr/lcdbl; do
	if [ -r "$candidate" ]; then
		value="$(cat "$candidate" 2>/dev/null | tr -d '[:space:]')"
		if [ -n "$value" ]; then
			BACKLIGHT_PATH="$candidate"
			BACKLIGHT_RESTORE="$value"
			break
		fi
	fi
done
if [ -n "$BACKLIGHT_PATH" ]; then
	echo "Backlight control: $BACKLIGHT_PATH (initial $BACKLIGHT_RESTORE)" >>"$LOG"
else
	echo "Backlight control not found." >>"$LOG"
fi

weston_dir="/tmp/legato-weston"
weston_runtime="weston_pkg_0.2"
weston_mounted="0"
GPID=""

cleanup() {
	if [ -n "$GPID" ]; then
		$ESUDO kill "$GPID" 2>/dev/null
		GPID=""
	fi
	# GPTOKEYB is usually a sudo wrapper, so $! is not necessarily gptokeyb itself.
	if command -v pidof >/dev/null 2>&1; then
		gptokeyb_pids="$(pidof gptokeyb 2>/dev/null)"
		if [ -n "$gptokeyb_pids" ]; then
			$ESUDO kill -9 $gptokeyb_pids 2>/dev/null
		fi
	fi
	if [ -n "$BACKLIGHT_PATH" ] && [ -n "$BACKLIGHT_RESTORE" ]; then
		current="$(cat "$BACKLIGHT_PATH" 2>/dev/null | tr -d '[:space:]')"
		if [ "$current" = "0" ] && [ "$BACKLIGHT_RESTORE" != "0" ]; then
			echo "Restoring backlight control." >>"$LOG"
			$ESUDO sh -c "printf '%s' '$BACKLIGHT_RESTORE' > '$BACKLIGHT_PATH'" 2>/dev/null
		fi
	fi
	if [ "$weston_mounted" = "1" ]; then
		echo "Stopping Westonpack runtime." >>"$LOG"
		$ESUDO "$weston_dir/westonwrap.sh" cleanup >>"$LOG" 2>&1
		if [ "${PM_CAN_MOUNT:-Y}" != "N" ]; then
			echo "Unmounting Westonpack runtime." >>"$LOG"
			$ESUDO umount "$weston_dir" >>"$LOG" 2>&1
		fi
		weston_mounted="0"
	fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [ -z "$controlfolder" ]; then
	echo "PortMaster runtime folder was not found." >>"$LOG"
	PM_ERROR="PortMaster runtime folder was not found."
else
	PM_ERROR=""
fi

if [ -z "$PM_ERROR" ] && [ ! -f "$controlfolder/libs/${weston_runtime}.squashfs" ]; then
	harbourmaster="$controlfolder/harbourmaster"
	if [ -x "$harbourmaster" ]; then
		$ESUDO "$harbourmaster" --quiet --no-check runtime_check "${weston_runtime}.squashfs"
	fi
fi
if [ -z "$PM_ERROR" ] && [ ! -f "$controlfolder/libs/${weston_runtime}.squashfs" ]; then
	PM_ERROR="PortMaster Westonpack runtime ${weston_runtime} is missing."
fi
if [ -n "$PM_ERROR" ]; then
	echo "$PM_ERROR" >>"$LOG"
	type pm_message >/dev/null 2>&1 && pm_message "$PM_ERROR"
	sleep 3
	exit 1
fi

$ESUDO mkdir -p "$weston_dir"
if [ "${PM_CAN_MOUNT:-Y}" != "N" ]; then
	$ESUDO umount "$weston_dir" >/dev/null 2>&1
fi
if ! $ESUDO mount "$controlfolder/libs/${weston_runtime}.squashfs" "$weston_dir"; then
	echo "Could not mount Westonpack runtime." >>"$LOG"
	type pm_message >/dev/null 2>&1 && pm_message "Legato could not mount the Westonpack runtime."
	sleep 3
	exit 1
fi
weston_mounted="1"

if [ ! -x "$weston_dir/westonwrap.sh" ]; then
	echo "Westonpack launcher was not found after mounting." >>"$LOG"
	exit 1
fi

SCREEN_WIDTH=${DISPLAY_WIDTH:-720}
SCREEN_HEIGHT=${DISPLAY_HEIGHT:-480}

if [ -n "${GPTOKEYB:-}" ]; then
	echo "Starting gptokeyb: $GPTOKEYB" >>"$LOG"
	$GPTOKEYB "legato" -c "$GAMEDIR/legato.gptk" >>"$LOG" 2>&1 &
	GPID=$!
elif command -v gptokeyb >/dev/null 2>&1; then
	echo "Starting gptokeyb from PATH." >>"$LOG"
	gptokeyb "legato" -c "$GAMEDIR/legato.gptk" >>"$LOG" 2>&1 &
	GPID=$!
else
	echo "gptokeyb was not found; controls will not be mapped." >>"$LOG"
fi

echo "Launching Legato through Westonpack (${SCREEN_WIDTH}x${SCREEN_HEIGHT}, GLES)." >>"$LOG"
$ESUDO env CRUSTY_RESOLUTION="${SCREEN_WIDTH}x${SCREEN_HEIGHT}" \
	"$weston_dir/westonwrap.sh" headless noop kiosk crusty_x11egl \
	XDG_DATA_HOME="$LEGATO_DATA_DIR" \
	LEGATO_DATA_DIR="$LEGATO_DATA_DIR" \
	LEGATO_CACHE_DIR="$LEGATO_CACHE_DIR" \
	LEGATO_BACKLIGHT_PATH="$BACKLIGHT_PATH" \
	WINIT_X11_SCALE_FACTOR=1 \
	LEGATO_WGPU_BACKEND=gl \
	RUST_LOG=error,legato_engine=info,legato=info,wgpu_hal=debug,wgpu_core=debug \
	EGL_LOG_LEVEL=debug \
	RUST_BACKTRACE=1 \
	"$GAMEDIR/legato" >>"$LOG" 2>&1
STATUS=$?
echo "Legato exited with status $STATUS." >>"$LOG"
cleanup
trap - EXIT INT TERM
if type pm_finish >/dev/null 2>&1; then
	echo "Finishing PortMaster launch." >>"$LOG"
	pm_finish
	echo "PortMaster finish completed." >>"$LOG"
fi
exit "$STATUS"
