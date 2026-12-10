#!/usr/bin/env bash
# Rasterise the Корабль icon from its one editable source (korabl-icon.svg).
#
# WHY A SCRIPT. The PNG set has seven sizes and they must all come from the same SVG:
# an icon re-drawn at each size drifts, and the drift is invisible until the sizes sit
# side by side in a dock. `rsvg-convert` is used rather than ImageMagick's SVG delegate
# because it honours the SVG's own gradients and stroke-linecaps; `magick` alone renders
# `url(#brass)` as black on some builds.
#
# Output: korabl-<size>.png in this directory, plus korabl.ico (Windows) and the tray
# template (macOS menu bar, forced to monochrome so the system can tint it).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
svg="$here/korabl-icon.svg"
sizes=(16 24 32 48 64 128 256 512 1024)

command -v rsvg-convert >/dev/null || { echo "rsvg-convert is required (librsvg)" >&2; exit 1; }

for size in "${sizes[@]}"; do
	rsvg-convert --width "$size" --height "$size" --keep-aspect-ratio "$svg" -o "$here/korabl-${size}.png"
done

# Windows wants a single multi-resolution .ico; macOS wants 512@1x/2x for the dock.
if command -v magick >/dev/null; then
	magick "$here/korabl-256.png" "$here/korabl-64.png" "$here/korabl-48.png" \
		"$here/korabl-32.png" "$here/korabl-16.png" "$here/korabl.ico"
	# Tray: same silhouette, no colour, so the menu bar can tint it like every other item.
	magick "$here/korabl-32.png" -colorspace Gray -negate \
		-fill black -colorize 100 -alpha off "$here/korabl-tray-template.png"
fi

echo "wrote ${#sizes[@]} PNG sizes into $here"
ls -1 "$here"/korabl-*.png | wc -l
