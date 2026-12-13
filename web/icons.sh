#!/bin/sh
#
# Makes the PNG icons of the web remote from icon.svg (needs rsvg-convert,
# from librsvg). Run from anywhere: ./web/icons.sh
#
#   icon-192.png, icon-512.png   manifest icons ("any"): the logo on a square
#   icon-maskable-512.png        manifest icon ("maskable"): full bleed, the
#                                logo inside the safe zone (inner 80 % circle)
#   apple-touch-icon.png         iPhone home screen (180 x 180), full bleed:
#                                iOS rounds the corners itself

set -eu

WEB=$(cd "$(dirname "$0")" && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "${TMP:?}"' EXIT
cp "$WEB/icon.svg" "$TMP/icon.svg"

# wrap NAME SIZE LOGO_SIZE BACKGROUND: the logo (168 x 180) centered on a
# SIZE x SIZE square, LOGO_SIZE high
wrap() {
	h=$3
	w=$((h * 168 / 180))
	x=$((($2 - w) / 2))
	y=$((($2 - h) / 2))
	cat >"$TMP/$1.svg" <<SVG
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="$2" height="$2" viewBox="0 0 $2 $2">
  $4
  <image x="$x" y="$y" width="$w" height="$h" xlink:href="icon.svg"/>
</svg>
SVG
	rsvg-convert "$TMP/$1.svg" -o "$WEB/$1.png"
}

wrap icon-192 192 192 ""
wrap icon-512 512 512 ""
wrap icon-maskable-512 512 340 '<rect width="512" height="512" fill="#16181d"/>'
wrap apple-touch-icon 180 156 '<rect width="180" height="180" fill="#16181d"/>'
