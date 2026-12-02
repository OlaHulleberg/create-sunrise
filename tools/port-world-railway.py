#!/usr/bin/env python3
"""Moves the railway from each Dimension to the world (portal-tracks, #294).

`w.dims[dim].railway` and `d.railway` (d a Dimension) become `w.railway`; in the engine's
world.rs the receiver is `self`. Only the uniform rewrite is done here: sites that need more
(ensure/idle with every level's curves, loops over dimensions, the field itself) are fixed by
hand in the commits after it.

Run from the repository root: tools/port-world-railway.py
"""

import pathlib
import re

root = pathlib.Path("create/src")
paths = list(root.joinpath("glue").rglob("*.rs")) + [root / "engine/src/world.rs"]

through_index = re.compile(r"\b(w|world|self)\s*\.dims\[[^\]]+\]\s*\.railway\b")
through_binding = re.compile(r"\bd\s*\.railway\b")

for path in paths:
    text = path.read_text()
    out = through_index.sub(lambda m: m.group(1) + ".railway", text)
    receiver = "self" if path.name == "world.rs" and "engine" in path.parts else "w"
    out = through_binding.sub(receiver + ".railway", out)
    if out != text:
        path.write_text(out)
