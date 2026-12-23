#!/bin/sh
# Рисует blik.ico через ffmpeg: тёмная плитка с оранжевым знаком «играть».
cd "$(dirname "$0")" || exit 1
in="gte(X,384)*lte(X,384+340*(1-abs(Y-512)/220))"
ffmpeg -v error -y -f lavfi -i "color=black:s=1024x1024,format=rgba,geq=r='if($in,255,28)':g='if($in,138,28)':b='if($in,76,31)':a='255*lte(hypot(max(abs(X-512)-262,0),max(abs(Y-512)-262,0)),220)'" -frames:v 1 icon.png
set --
for s in 16 24 32 48 256; do
  ffmpeg -v error -y -i icon.png -vf scale=$s:$s:flags=area i$s.png
  set -- "$@" -i i$s.png
done
ffmpeg -v error -y "$@" -map 0 -map 1 -map 2 -map 3 -map 4 -c:v bmp -pix_fmt bgra blik.ico
rm -f icon.png i16.png i24.png i32.png i48.png i256.png
