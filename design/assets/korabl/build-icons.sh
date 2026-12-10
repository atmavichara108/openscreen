#!/usr/bin/env bash
# Rasterise the Корабль icon from its editable sources.
#
# WHY A SCRIPT. The PNG set has nine sizes and they must all come from the same SVG:
# an icon re-drawn at each size drifts, and the drift is invisible until the sizes sit
# side by side in a dock. `rsvg-convert` is used rather than ImageMagick's SVG delegate
# because it honours the SVG's own gradients and stroke-linecaps; `magick` alone renders
# `url(#brass)` as black on some builds.
#
# THE TRAY IS A SEPARATE SOURCE, and that is the lesson of 10.12: a macOS template image
# is a mask (shape in alpha, colour black, system tints it). Deriving it from the app icon
# made a solid black square — the icon's deck fills the canvas — so the tray would have
# been an empty blob. `korabl-tray-template.svg` is wheel-only for that reason.
#
# Output: korabl-<size>.png here, korabl.ico (Windows), korabl-tray-template.png + @2x (macOS).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
svg="$here/korabl-icon.svg"
tray_svg="$here/korabl-tray-template.svg"
sizes=(16 24 32 48 64 128 256 512 1024)

command -v rsvg-convert >/dev/null || { echo "rsvg-convert is required (librsvg)" >&2; exit 1; }
[[ -f "$tray_svg" ]] || { echo "missing $tray_svg" >&2; exit 1; }

for size in "${sizes[@]}"; do
	rsvg-convert --width "$size" --height "$size" --keep-aspect-ratio "$svg" -o "$here/korabl-${size}.png"
done

# macOS menu bar: 22 pt, so 22 px at 1x and 44 px at 2x. Black on transparent — the
# system supplies the colour. No -negate and no -colorize: both destroyed the shape.
rsvg-convert --width 22 --height 22 --keep-aspect-ratio "$tray_svg" -o "$here/korabl-tray-template.png"
rsvg-convert --width 44 --height 44 --keep-aspect-ratio "$tray_svg" -o "$here/korabl-tray-template@2x.png"

# Windows wants a single multi-resolution .ico.
if command -v magick >/dev/null; then
	magick "$here/korabl-256.png" "$here/korabl-64.png" "$here/korabl-48.png" \
		"$here/korabl-32.png" "$here/korabl-16.png" "$here/korabl.ico"
fi

# A mask with no shape is the defect this script walked into once; refuse to leave it on
# disk silently. The spread is measured on the alpha channel, which is where the shape is.
for mask in "$here/korabl-tray-template.png" "$here/korabl-tray-template@2x.png"; do
	if command -v magick >/dev/null; then
		spread="$(magick "$mask" -alpha extract -format "%[fx:standard_deviation]" info:)"
		if awk -v s="$spread" 'BEGIN { exit !(s < 0.05) }'; then
			echo "tray mask $mask has no shape (alpha sd=$spread)" >&2
			exit 1
		fi
	fi
done

echo "wrote ${#sizes[@]} PNG sizes + tray mask (22/44) into $here"
