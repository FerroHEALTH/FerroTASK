<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# FerroTASK brand

FerroTASK follows the FerroHEALTH family system and takes its own mark and its
own hue, as every product in the family does. The file set, the naming and the
variants are shared with the family; the mark and the palette are FerroTASK's
own. Everything here is under the Business Source License 1.1 with the rest of
the repository.

## The mark

A decision diamond with a tick in it. A guideline decides, and the plan carries out the task that follows. The diamond is the full hue and the tick the light value, so the decision reads as one shape at favicon sizes.

## Palette, "Emerald & Iron"

| Token | Hex | Use |
|---|---|---|
| emerald | `#065F46` | primary mark and accents; text on light |
| emerald-light | `#34D399` | the same voice on a dark ground; highlights in the mark |
| ink | `#0F172A` | text on light |
| mist | `#F1F5F9` | text on dark |
| tile | `#0B1020` | dark tile background |
| surface | `#F8FAFC` | light surface background |

The hue was chosen by measurement against the hues the family already owns:
worst-case CIEDE2000 distance over both grounds and normal, protanope and
deuteranope vision. The numbers and the bar are recorded in the family
repository's `assets/brand/README.md`, and the family site copies the two hue
values from `tokens.css` here verbatim.

## Files

| File | What it is |
|---|---|
| `ferrotask-icon.svg` | primary icon, full colour, transparent background, 64-unit viewBox at a 512 intrinsic size |
| `ferrotask-icon-dark.svg` | the icon for a dark ground: the diamond in emerald-light (`#34D399`), the tick in `#D1FAE5` |
| `favicon.svg` | the tightened mark on an emerald tile, for browser tabs; intrinsic size 64 |
| `favicon-32.png`, `favicon-16.png`, `favicon.ico` | raster favicons |
| `ferrotask-lockup-auto.svg` | the mark and the wordmark side by side, switching between the light and dark tones on `prefers-color-scheme`, for the README and any page that serves one file to both themes |
| `tokens.css` | the palette as CSS custom properties |

The wordmark is set in Bricolage Grotesque (700) with a system-sans fallback,
as across the family. The social card follows when the product needs it.

## Regenerating the rasters

The PNG and ICO files derive from `favicon.svg`. Run these from the
repository root after any change to it:

```bash
rsvg-convert -w 32 -h 32 assets/brand/favicon.svg -o assets/brand/favicon-32.png
rsvg-convert -w 16 -h 16 assets/brand/favicon.svg -o assets/brand/favicon-16.png
magick assets/brand/favicon-32.png assets/brand/favicon-16.png assets/brand/favicon.ico
```
