"""Writes themes.json beside this script: grit's bundled themes.

Each theme's colours are copied from the theme's own published VS Code theme
file, mapped onto GPUI Kit's theme keys. Translucent colours are flattened
onto the editor background, the way VS Code draws them. Neon is grit's own.

Run it from anywhere with Python 3, after a cargo build so GPUI Kit's source
is in the cargo registry:

    python crates/grit/resources/gen_themes.py [-v]

It downloads the theme files each time; -v prints the colours it picked.
"""
import copy
import glob
import json
import os
import re
import sys
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))


def gpui_component_version():
    lock = open(os.path.join(ROOT, "Cargo.lock"), encoding="utf-8").read()
    return re.search(r'name = "gpui-component"\r?\nversion = "([^"]+)"', lock).group(1)


registry = glob.glob(os.path.join(
    os.path.expanduser(os.environ.get("CARGO_HOME", "~/.cargo")),
    "registry", "src", "*", f"gpui-component-{gpui_component_version()}",
    "src", "theme", "default-theme.json"))[0]
default = json.load(open(registry, encoding="utf-8"))
default_highlight = {t["mode"]: t["highlight"] for t in default["themes"]}


def parse_jsonc(text):
    """JSON with comments and trailing commas, as VS Code theme files allow."""
    out, i, n, in_string = [], 0, len(text), False
    while i < n:
        ch = text[i]
        if in_string:
            out.append(ch)
            if ch == "\\":
                out.append(text[i + 1])
                i += 2
                continue
            if ch == '"':
                in_string = False
            i += 1
        elif ch == '"':
            in_string = True
            out.append(ch)
            i += 1
        elif text.startswith("//", i):
            end = text.find("\n", i)
            i = n if end < 0 else end
        elif text.startswith("/*", i):
            i = text.find("*/", i) + 2
        else:
            out.append(ch)
            i += 1
    return json.loads(re.sub(r",(?=\s*[}\]])", "","".join(out)))


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "grit-gen-themes"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return parse_jsonc(response.read().decode("utf-8-sig"))


O = "https://open-vsx.org/vscode/unpkg"
G = "https://raw.githubusercontent.com"
# name, mode, where the theme file is published
SOURCES = [
    ("GitHub Dark", "dark", f"{O}/GitHub/github-vscode-theme/6.3.5/extension/themes/dark-default.json"),
    ("GitHub Light", "light", f"{O}/GitHub/github-vscode-theme/6.3.5/extension/themes/light-default.json"),
    ("One Dark Pro", "dark", f"{O}/zhuangtongfa/Material-theme/3.20.7/extension/themes/OneDark-Pro.json"),
    ("One Light", "light", f"{O}/akamud/vscode-theme-onelight/2.3.0/extension/themes/OneLight.json"),
    ("Dracula", "dark", f"{O}/dracula-theme/theme-dracula/2.25.1/extension/theme/dracula.json"),
    ("Monokai", "dark", f"{G}/microsoft/vscode/main/extensions/theme-monokai/themes/monokai-color-theme.json"),
    ("Ayu Dark", "dark", f"{O}/teabyii/ayu/1.6.0/extension/ayu-dark.json"),
    ("Ayu Mirage", "dark", f"{O}/teabyii/ayu/1.6.0/extension/ayu-mirage.json"),
    ("Ayu Light", "light", f"{O}/teabyii/ayu/1.6.0/extension/ayu-light.json"),
    ("Night Owl", "dark", f"{G}/sdras/night-owl-vscode-theme/main/themes/Night%20Owl-color-theme.json"),
    ("Night Owl Light", "light", f"{G}/sdras/night-owl-vscode-theme/main/themes/Night%20Owl-Light-color-theme.json"),
    ("Tokyo Night", "dark", f"{O}/enkia/tokyo-night/1.1.2/extension/themes/tokyo-night-color-theme.json"),
    ("Catppuccin Mocha", "dark", f"{O}/Catppuccin/catppuccin-vsc/3.19.0/extension/themes/mocha.json"),
    ("Catppuccin Latte", "light", f"{O}/Catppuccin/catppuccin-vsc/3.19.0/extension/themes/latte.json"),
    ("Nord", "dark", f"{O}/arcticicestudio/nord-visual-studio-code/0.19.0/extension/themes/nord-color-theme.json"),
    ("Gruvbox Dark", "dark", f"{O}/jdinhlife/gruvbox/1.29.2/extension/themes/gruvbox-dark-medium.json"),
    ("Gruvbox Light", "light", f"{O}/jdinhlife/gruvbox/1.29.2/extension/themes/gruvbox-light-medium.json"),
    ("Solarized Dark", "dark", f"{G}/microsoft/vscode/main/extensions/theme-solarized-dark/themes/solarized-dark-color-theme.json"),
    ("Solarized Light", "light", f"{G}/microsoft/vscode/main/extensions/theme-solarized-light/themes/solarized-light-color-theme.json"),
]

# grit's own: black-violet ground, signs in hot pink, cyan and lime.
NEON = {
    "bg": "#0c0a1f", "alt": "#08061a", "hi": "#1d1840", "sel": "#3a1650", "border": "#2a2160",
    "fg": "#f2eeff", "muted": "#9a8fd6", "primary": "#ff2fd6", "primary_fg": "#0c0a1f",
    "ring": "#00f0ff", "blue": "#00f0ff", "red": "#ff3864", "green": "#39ff14",
    "yellow": "#fff01f", "magenta": "#ff2fd6", "cyan": "#00f0ff", "orange": "#ff9e2c",
    "created": "#39ff14", "modified": "#fff01f", "deleted": "#ff3864",
}


def rgba(c):
    c = c.lstrip("#").lower()
    if c in ("white",):
        c = "ffffff"
    if len(c) in (3, 4):
        c = "".join(ch * 2 for ch in c)
    a = int(c[6:8], 16) / 255 if len(c) == 8 else 1.0
    return [int(c[i:i + 2], 16) for i in (0, 2, 4)], a


def flat(c, base):
    """`c` drawn over the opaque `base`, as #rrggbb."""
    (r, g, b), a = rgba(c)
    (br, bg, bb), _ = rgba(base)
    mix = [round(x * a + y * (1 - a)) for x, y in ((r, br), (g, bg), (b, bb))]
    return "#" + "".join(f"{v:02x}" for v in mix)


def alpha(c):
    return rgba(c)[1]


def lum(c):
    def ch(v):
        v /= 255
        return v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4
    (r, g, b), _ = rgba(c)
    return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)


def contrast(a, b):
    la, lb = sorted((lum(a), lum(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


def token(theme, scope):
    """The colour the theme's syntax rules give `scope`."""
    found = None
    for rule in theme.get("tokenColors", []):
        scopes = rule.get("scope", [])
        if isinstance(scopes, str):
            scopes = [s.strip() for s in scopes.split(",")]
        if scope in scopes and rule.get("settings", {}).get("foreground"):
            found = rule["settings"]["foreground"]
    return found


def slots(name, mode, theme):
    c = {k: v for k, v in theme.get("colors", {}).items() if isinstance(v, str) and v.startswith("#")}
    dark = mode == "dark"
    bg = c["editor.background"]
    f = lambda v: flat(v, bg)
    fg = f(c.get("editor.foreground") or c.get("foreground") or ("#cccccc" if dark else "#616161"))
    alt = f(c.get("sideBar.background", bg))

    def first(keys, ok=lambda v: True):
        for k in keys:
            v = c.get(k)
            if v and alpha(v) > 0.12 and ok(f(v)):
                return f(v)
        return None

    muted = first(["descriptionForeground", "tab.inactiveForeground", "sideBar.foreground", "foreground"],
                  lambda v: 2.8 <= contrast(v, bg) <= 0.8 * contrast(fg, bg)) or flat(fg[:7] + "b3", bg)
    hi = first(["list.hoverBackground", "list.inactiveSelectionBackground"], lambda v: v != bg and v != alt) \
        or first(["list.activeSelectionBackground"])
    sel = first(["list.activeSelectionBackground", "list.inactiveSelectionBackground"],
                lambda v: contrast(v, fg) >= min(3, 0.5 * contrast(fg, bg)) and v != bg) or hi
    border = first(["sideBar.border", "tab.border", "editorGroup.border", "panel.border", "editorGroupHeader.tabsBorder"],
                   lambda v: v != bg and v != alt) or hi
    ring = first(["focusBorder"]) or f("#007fd4" if dark else "#0090f1")
    primary = first(["button.background"]) or f("#0e639c" if dark else "#007acc")
    primary_fg = flat(c.get("button.foreground", "#ffffff"), primary)

    ansi = {k: c.get("terminal.ansi" + k.capitalize()) for k in ("blue", "red", "green", "yellow", "magenta", "cyan")}
    if not any(ansi.values()):
        # No terminal colours: take them from the syntax colours.
        ansi = {
            "blue": token(theme, "entity.name.function"), "red": token(theme, "variable"),
            "green": token(theme, "string"), "yellow": token(theme, "entity.name.type"),
            "magenta": token(theme, "keyword"), "cyan": token(theme, "support.type"),
        }
    missing = [k for k, v in ansi.items() if not v]
    assert not missing, (name, missing)
    acc = {k: f(v) for k, v in ansi.items()}
    git = lambda key, fallback: f(c[key]) if c.get(key) else fallback
    return {
        "bg": bg.lower()[:7], "alt": alt, "hi": hi, "sel": sel, "border": border, "fg": fg, "muted": muted,
        "primary": primary, "primary_fg": primary_fg, "ring": ring, **acc,
        "orange": git("gitDecoration.conflictingResourceForeground", acc["yellow"]),
        "created": git("gitDecoration.addedResourceForeground", acc["green"]),
        "modified": git("gitDecoration.modifiedResourceForeground", acc["yellow"]),
        "deleted": git("gitDecoration.deletedResourceForeground", acc["red"]),
    }


def theme(name, mode, s, source):
    dark = mode == "dark"
    bg, alt, hi, sel, border, fg, muted = (s[k] for k in ("bg", "alt", "hi", "sel", "border", "fg", "muted"))
    blue, red, green, yellow, magenta, cyan = (s[k] for k in ("blue", "red", "green", "yellow", "magenta", "cyan"))
    primary, primary_fg, ring = s["primary"], s["primary_fg"], s["ring"]
    on = lambda c: "#000000" if contrast(c, "#000000") > contrast(c, "#ffffff") else "#ffffff"
    colors = {
        "background": bg, "foreground": fg, "border": border, "caret": fg,
        "input.border": border, "ring": ring, "window.border": border,
        "muted.background": hi, "muted.foreground": muted,
        "accent.background": hi, "accent.foreground": fg,
        "primary.background": primary, "primary.foreground": primary_fg,
        "primary.hover.background": primary + "e6", "primary.active.background": primary + "cc",
        "secondary.background": hi, "secondary.foreground": fg,
        "secondary.hover.background": sel, "secondary.active.background": sel,
        "popover.background": alt, "popover.foreground": fg,
        "sidebar.background": alt, "sidebar.foreground": fg, "sidebar.border": border,
        "sidebar.accent.background": hi, "sidebar.accent.foreground": fg,
        "sidebar.primary.background": primary, "sidebar.primary.foreground": primary_fg,
        "list.background": bg, "list.even.background": bg, "list.head.background": alt,
        "list.hover.background": hi, "list.active.background": sel,
        "list.active.border": ring, "list.highlight.foreground": blue,
        "table.background": bg, "table.head.foreground": muted, "table.row.border": border,
        "tab.background": alt, "tab.foreground": muted, "tab.active.background": bg,
        "tab.active.foreground": fg, "tab_bar.background": alt, "tab_bar.segmented.background": hi,
        "title_bar.background": alt, "title_bar.border": border,
        "status_bar.background": alt, "status_bar.border": border,
        "scrollbar.background": bg + "00", "scrollbar.thumb.background": muted + "80",
        "scrollbar.thumb.hover.background": muted,
        "selection.background": blue + "4d", "drag_border": ring, "drop_target.background": blue + "26",
        "link": blue, "link.hover": blue, "link.active": blue,
        "danger.background": red, "danger.foreground": on(red),
        "success.background": green, "success.foreground": on(green),
        "warning.background": yellow, "warning.foreground": on(yellow),
        "info.background": cyan, "info.foreground": on(cyan),
        "skeleton.background": hi, "switch.background": sel,
        "slider.bar.background": primary, "slider.thumb.background": bg,
        "progress_bar.background": primary, "overlay": "#00000066" if dark else "#0000001a",
        "group_box.background": alt, "group_box.foreground": fg, "accordion.background": bg,
        "description_list_label.background": alt, "description_list_label.foreground": fg,
        "chart.1": blue, "chart.2": green, "chart.3": yellow, "chart.4": magenta, "chart.5": cyan,
        "chart.bullish": green, "chart.bearish": red, "chart.grid": border,
    }
    for key in ("red", "green", "blue", "yellow", "magenta", "cyan"):
        colors["base." + key] = s[key]
        colors["base." + key + ".light"] = s[key] + "33"
    highlight = copy.deepcopy(default_highlight[mode])
    highlight.update({
        "editor.background": bg, "editor.foreground": fg,
        "editor.active_line.background": hi, "editor.line_number": muted,
        "editor.active_line_number": fg, "editor.invisible": muted,
        "created": s["created"], "created.background": s["created"] + "26",
        "deleted": s["deleted"], "deleted.background": s["deleted"] + "26",
        "modified": s["modified"], "modified.background": s["modified"] + "26",
        "conflict": s["orange"], "hidden": muted, "hint": muted,
    })
    out = {"name": name, "mode": mode, "colors": colors, "highlight": highlight}
    if source:
        out["_source"] = source
    return out


themes = []
for name, mode, url in SOURCES:
    s = slots(name, mode, fetch(url))
    if "-v" in sys.argv:
        print(f"{name:18}", " ".join(f"{k}={v}" for k, v in s.items()))
    themes.append(theme(name, mode, s, url))
themes.append(theme("Neon", "dark", NEON, None))

out = {
    "name": "grit",
    "author": "grit",
    "_ref": "Colours copied from each theme's published VS Code theme file (see _source). Neon is grit's own.",
    "themes": themes,
}
path = os.path.join(HERE, "themes.json")
with open(path, "w", encoding="utf-8", newline="\n") as fh:
    json.dump(out, fh, indent=2)
    fh.write("\n")
print(len(themes), "themes")
