# OpenRig logo

The pedal mark, in amber on a transparent background. Use it for announcements,
posts, slides or a partner's page.

| File | What |
|---|---|
| `logo.svg` | The mark, amber `#f0a43c`, for dark backgrounds (the app's dark theme) |
| `logo-on-light.svg` | The same in the light theme's amber `#c47712`, for light backgrounds |
| `png/logo-{128,256,512,1024}.png` | `logo.svg` as PNG, transparent, that many pixels high |
| `png/logo-on-light-{128,256,512,1024}.png` | `logo-on-light.svg` as PNG, transparent |
| `png/icon-dark-{512,1024}.png` | Square icon: the mark on the app's dark background `#050506` |
| `png/icon-light-{512,1024}.png` | Square icon: the mark on the light theme's background `#e7e6e2` |

`logo.svg` is the same file as the documentation site's `src/assets/logo-mark.svg` and
the favicon of docs.openrig.eu and openrig.eu: change them together.

To make another size (needs `rsvg-convert` from librsvg):

```sh
rsvg-convert -h 2048 --keep-aspect-ratio brand/logo.svg -o logo-2048.png
```

The square icons put the mark at 70% of the height:

```sh
rsvg-convert -h 717 --keep-aspect-ratio brand/logo.svg -o /tmp/mark.png
magick -size 1024x1024 xc:'#050506' /tmp/mark.png -gravity center -composite -depth 8 -strip icon.png
```
