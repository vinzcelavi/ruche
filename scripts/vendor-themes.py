#!/usr/bin/env python3
"""Downloads the Zed themes embedded in Ruche into assets/themes/zed/.

Each comes from a pinned commit, with its license next to it. Only the colors
Ruche reads are kept (see src/theme.rs): Zed's files are mostly syntax
highlighting. Run from the repository root: `python3 scripts/vendor-themes.py`.
"""
import json
import pathlib
import re
import urllib.request

ZED = ("zed-industries/zed", "a95b361b224c3066dedbe6a08a55de2807076af7")

# Output name, (repository, commit), license path, theme family paths.
SOURCES = [
    ("one", ZED, "assets/themes/one/LICENSE", ["assets/themes/one/one.json"]),
    ("ayu", ZED, "assets/themes/ayu/LICENSE", ["assets/themes/ayu/ayu.json"]),
    ("gruvbox", ZED, "assets/themes/gruvbox/LICENSE", ["assets/themes/gruvbox/gruvbox.json"]),
    ("catppuccin", ("catppuccin/zed", "4314cb05c74d141b7962290a41d6087e8c0ad02f"),
     "LICENSE", ["themes/catppuccin-mauve.json"]),
    ("tokyo-night", ("ssaunderss/zed-tokyo-night", "43d436251e5246647d3a0da0d710c04df9cd68f7"),
     "LICENSE", ["themes/tokyo-night.json"]),
    ("github", ("PyaeSoneAungRgn/github-zed-theme", "e76635cac62edaa1c66070e46f8a393008f2869a"),
     "LICENSE", ["themes/github_theme.json"]),
    ("dracula", ("dracula/zed", "c419d710e77f22ec4e4e8481324b93ef0916d368"),
     "LICENSE", ["themes/dracula.json"]),
    ("nord", ("mikasius/zed-nord-theme", "d0b459c49797aec598622bed992537e4a83688da"),
     "LICENSE", ["themes/nord.json"]),
    ("rose-pine", ("rose-pine/zed", "1446d31a2eec6bee627883d523ec63ef5c78ec9b"),
     "LICENSE", ["themes/rose-pine.json", "themes/rose-pine-moon.json", "themes/rose-pine-dawn.json"]),
    ("everforest", ("albertsko/zed-everforest", "7d313cfe719a7b39e7cd273d5d92dd7f4f1cbb97"),
     "LICENSE", ["themes/everforest-regular.json"]),
    ("kanagawa", ("ethangilmore/zed-kanagawa", "e844633f3e64d208459d65f246190491ad0a61df"),
     "LICENSE", ["themes/Kanagawa.json"]),
    ("vercel", ("NathanBrodin/zed-vercel-theme", "19425d4031e7226a8522204941917df1dc1b741e"),
     "LICENSE", ["themes/vercel-theme.json"]),
]

KEYS = {
    "background.appearance", "background", "title_bar.background", "panel.background",
    "elevated_surface.background", "border", "border.variant",
    "element.hover", "element.active", "element.selected",
    "text", "text.muted", "text.accent", "icon.muted", "warning", "error", "success",
}


def fetch(source, path):
    repository, commit = source
    url = f"https://raw.githubusercontent.com/{repository}/{commit}/{path}"
    with urllib.request.urlopen(url) as response:
        return response.read().decode()


def color(value):
    """A few themes forget the `#` of a color."""
    return f"#{value}" if re.fullmatch(r"[0-9a-fA-F]{6}([0-9a-fA-F]{2})?", value) else value


def trim(theme):
    style = {
        key: color(value)
        for key, value in theme["style"].items()
        if value is not None and (key in KEYS or key.startswith("terminal."))
    }
    style["players"] = [
        {key: color(player[key]) for key in ("cursor", "selection") if player.get(key)}
        for player in theme["style"].get("players", [])[:1]
    ]
    return {"name": theme["name"], "appearance": theme["appearance"], "style": style}


out = pathlib.Path("assets/themes/zed")
out.mkdir(parents=True, exist_ok=True)
for name, source, license_path, paths in SOURCES:
    families = [json.loads(fetch(source, path)) for path in paths]
    themes = []
    for theme in (trim(theme) for family in families for theme in family["themes"]):
        # Variants that only differ by their syntax colors are the same here.
        if all(theme["style"] != other["style"] for other in themes):
            themes.append(theme)
    family = {
        "name": families[0]["name"],
        "author": families[0]["author"],
        "source": f"https://github.com/{source[0]}",
        "themes": themes,
    }
    (out / f"{name}.json").write_text(json.dumps(family, indent=2, ensure_ascii=False) + "\n")
    (out / f"{name}.LICENSE").write_text(fetch(source, license_path))
    print(name, [theme["name"] for theme in family["themes"]])
