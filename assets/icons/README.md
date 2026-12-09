# rlogg icons

- `rlogg.svg` – main icon (R made of log lines, one line highlighted); used for 32 px and up
- `rlogg-small.svg` – simplified variant for 16 and 24 px
- `rlogg-*.png`, `rlogg.ico` – generated, do not edit by hand

Regenerate after changing an SVG (needs Inkscape and ImageMagick):

```sh
cd assets/icons
for s in 16 24; do inkscape rlogg-small.svg -w $s -h $s -o rlogg-$s.png; done
for s in 32 48 64 128 256 512; do inkscape rlogg.svg -w $s -h $s -o rlogg-$s.png; done
magick rlogg-16.png rlogg-24.png rlogg-32.png rlogg-48.png rlogg-64.png rlogg-128.png rlogg-256.png rlogg.ico
```

The icon deliberately does not use the Rust logo (a trademark of the Rust Foundation).
