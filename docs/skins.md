# Skins

A skin changes how grit looks: colours, a picture behind the panels, frames around them, fonts, stickers and lines of text. It cannot change what grit does or where things are.

grit comes with no skins; you add them to a folder. Pick one from the palette button above the repo list, under **Skins**. Pick any other theme to turn it off.

## Where skins go

Each skin is a folder with a `skin.json` in it, inside the `skins` folder next to grit's repo list:

- Windows: `%APPDATA%\grit\skins\<name>\skin.json`
- macOS: `~/Library/Application Support/grit/skins/<name>/skin.json`

Right-click a skin in the theme list and choose **Show in Explorer** (Finder on macOS) to open its folder.

grit reads skins when it starts, so restart it after adding or changing one. If a skin has a mistake, grit says what it is in the status bar and leaves that skin out.

Pictures and fonts are named by their path inside the skin's folder. They cannot come from outside it.

## A small skin

```json
{
  "name": "Sunset",
  "theme": {
    "mode": "dark",
    "colors": { "background": "#00000000", "foreground": "#fff3e6" }
  },
  "background": { "image": "sunset.jpg", "fit": "cover" },
  "frames": {
    "default": { "background": "#20101cc0", "border": "#ff9a5a", "border_width": 1, "radius": 8, "gap": 4 }
  },
  "texts": [
    { "text": "on {branch}", "slot": "bottom-right", "x": 12, "y": 8, "color": "#ffd2a8" }
  ]
}
```

Make the theme's panel colours see-through (`#00000000`) to let the frames and the background show.

## Fields

Colours are `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`. Sizes are pixels at the normal UI size; they grow and shrink with Ctrl+plus and minus. A gradient is `{ "from": colour, "to": colour, "angle": degrees }`, where the angle works as in CSS: 180, the default, runs top to bottom and 90 runs left to right.

| Field | What it does |
| --- | --- |
| `name` | The name in the theme list. It must not be empty. |
| `theme` | The colour theme, in GPUI Kit's theme format, the same as the entries in dg-ui's `themes.json` (in dg-app-kit's `crates/dg-ui`). `mode` must be `"light"` or `"dark"`. |
| `fonts` | `.ttf` or `.otf` files to load, so the theme and texts can name their families. |
| `heading_font` | The font for the repo name in the header. |
| `background` | What fills the window: `color`, `gradient` and `image` (`.png` or `.jpg`), drawn in that order. `fit` is `cover` (the default), `contain` or `fill`. |
| `frames` | The frame around each panel, by part. `default` applies to every part, and a part's own fields win. |
| `margins` | `top`, `right`, `bottom`, `left`: space kept free around the panels for stickers and texts, 0 to 240 each. |
| `stickers` | Pictures over or under the panels. |
| `texts` | Lines of text, with live values filled in. |

### Frames

The parts are `sidebar`, `header`, `refs`, `commits`, `details`, `changes`, `terminal` and `status_bar`.

| Field | What it does |
| --- | --- |
| `background`, `gradient` | Fill the frame. A gradient wins over a colour. |
| `border`, `border_width` | The border colour and width, 0 to 8. |
| `radius` | Rounded corners, 0 to 32. |
| `glow`, `glow_size` | A soft light around the frame, 0 to 48. |
| `gap` | Space around the frame, so the background shows between panels, 0 to 24. |
| `strip`, `strip_height` | A gradient band along the top inside the frame, behind the panel's own header, 0 to 64 tall. |

grit warns when a mostly opaque frame makes the theme's text hard to read.

### Stickers

| Field | What it does |
| --- | --- |
| `image` | A `.png` or `.jpg` file. Draw it at twice its size on screen so it stays sharp on high-DPI screens. |
| `width`, `height` | Its size on screen, 1 to 4000. The picture fits inside without stretching. |
| `slot`, `x`, `y` | Where it goes; see below. |
| `above` | `true` draws it over the panels; the default draws it under them. |

Stickers never take clicks, even over the panels.

### Texts

| Field | What it does |
| --- | --- |
| `text` | The words, with live values such as `{branch}`. |
| `slot`, `x`, `y` | Where it goes; see below. |
| `size` | Text size, 6 to 96. The default is 14. |
| `color`, `font`, `bold` | How the words look. |
| `background`, `gradient`, `border`, `radius`, `glow` | A box around the words, like a frame. `radius` is 0 to 48. |
| `padding` | Space inside the box, 0 to 32. |
| `when` | The name of a value. The text shows only while that value is there and not 0, such as `"when": "behind"`. |

The values are:

| Value | What it is |
| --- | --- |
| `repo` | The open repo's name. |
| `branch` | The checked-out branch, or `detached`. |
| `commits` | How many commits the history shows. |
| `ahead`, `behind` | Commits to push and to pull. Only when the branch has an upstream. |
| `changes` | Files with local changes, staged or not. |

A text that needs a value grit does not have, such as when no repo is open, is hidden.

### Slots

`slot` anchors a sticker or text to a corner, an edge or the middle of the window: `top-left` (the default), `top`, `top-right`, `left`, `center`, `right`, `bottom-left`, `bottom`, `bottom-right`. `x` and `y` move it in from that corner or edge; for the middle ones, they move it right and down.

## Limits

- Each picture or font file is at most 16 MB.
- A skin has at most 64 stickers and 64 texts.
- Unknown fields are mistakes, so a typo is reported rather than ignored.
