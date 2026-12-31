#!/usr/bin/env bash
set -euo pipefail

usage() {
	echo "usage: $0 <version> <legato-binary> <output.AppImage>" >&2
	exit 2
}

if [ "$#" -ne 3 ]; then
	usage
fi

version="$1"
binary="$(realpath "$2")"
output="$(realpath -m "$3")"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tools="${LEGATO_APPIMAGE_TOOLS_DIR:-$root/target/appimage-tools}"

linuxdeploy_version="1-alpha-20251107-1"
linuxdeploy_sha256="c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d"
appimagetool_version="1.9.1"
appimagetool_sha256="ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"
gtk_plugin_commit="87d45fbe85bf"
gtk_plugin_sha256="2e5ca25dd35816e963f37f4e98479c928eea841dc75aed1314cb6cccee136207"

fetch_tool() {
	local url="$1"
	local destination="$2"
	local expected="$3"
	if [ ! -f "$destination" ] || ! echo "$expected  $destination" | sha256sum -c - >/dev/null 2>&1; then
		local temporary="$destination.download"
		rm -f "$temporary"
		curl -fsSL "$url" -o "$temporary"
		echo "$expected  $temporary" | sha256sum -c - >/dev/null
		mv -f "$temporary" "$destination"
	fi
}

mkdir -p "$tools"
linuxdeploy="$tools/linuxdeploy-x86_64.AppImage"
appimagetool="$tools/appimagetool-x86_64.AppImage"
gtk_plugin="$tools/linuxdeploy-plugin-gtk.sh"
fetch_tool \
	"https://github.com/linuxdeploy/linuxdeploy/releases/download/$linuxdeploy_version/linuxdeploy-x86_64.AppImage" \
	"$linuxdeploy" \
	"$linuxdeploy_sha256"
fetch_tool \
	"https://github.com/AppImage/appimagetool/releases/download/$appimagetool_version/appimagetool-x86_64.AppImage" \
	"$appimagetool" \
	"$appimagetool_sha256"
fetch_tool \
	"https://raw.githubusercontent.com/linuxdeploy/linuxdeploy-plugin-gtk/$gtk_plugin_commit/linuxdeploy-plugin-gtk.sh" \
	"$gtk_plugin" \
	"$gtk_plugin_sha256"
chmod +x "$linuxdeploy" "$appimagetool" "$gtk_plugin"
ln -sf linuxdeploy-plugin-gtk.sh "$tools/linuxdeploy-plugin-gtk"

appindicator="$(
	ldconfig -p | awk '
		/libayatana-appindicator3\.so\.1 .*x86-64/ && found == "" { found = $NF }
		END { print found }
	'
)"
if [ -z "$appindicator" ] || [ ! -e "$appindicator" ]; then
	echo "libayatana-appindicator3.so.1 (x86-64) is required to package the tray icon" >&2
	exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
appdir="$work/Legato.AppDir"
desktop_id="io.github.e544a064.legato"
desktop_file="$root/packaging/linux/$desktop_id.desktop"
icon_file="$root/crates/legato-desktop/resources/icon.png"

mkdir -p \
	"$appdir/usr/bin" \
	"$appdir/usr/share/applications" \
	"$appdir/usr/share/icons/hicolor/256x256/apps"
install -Dm755 "$binary" "$appdir/usr/bin/legato"
install -Dm644 "$desktop_file" "$appdir/usr/share/applications/$desktop_id.desktop"
install -Dm644 "$icon_file" "$appdir/usr/share/icons/hicolor/256x256/apps/$desktop_id.png"
install -Dm644 "$desktop_file" "$appdir/$desktop_id.desktop"
install -Dm644 "$icon_file" "$appdir/$desktop_id.png"

export APPIMAGE_EXTRACT_AND_RUN=1
export ARCH=x86_64
export PATH="$tools:$PATH"
"$linuxdeploy" \
	--appdir "$appdir" \
	--executable "$appdir/usr/bin/legato" \
	--desktop-file "$appdir/usr/share/applications/$desktop_id.desktop" \
	--icon-file "$appdir/usr/share/icons/hicolor/256x256/apps/$desktop_id.png" \
	--library "$appindicator" \
	--plugin gtk

if [ -z "$(find "$appdir/usr/lib" -name 'libayatana-appindicator3.so*' -print -quit)" ]; then
	echo "the AppDir is missing libayatana-appindicator3, so the tray icon would fail" >&2
	exit 1
fi

mkdir -p "$(dirname "$output")"
rm -f "$output"
"$appimagetool" --no-appstream "$appdir" "$output"
echo "Built Legato $version AppImage at $output"
