"""Write crates/cli/src/classes.json: the settings of Marker's classes, as its
command line lists them. Run with the reference environment."""

import json
import sys
from typing import Optional

from marker.config.crawler import crawler

KINDS = {str: "text", int: "int", float: "float", bool: "bool"}
KINDS |= {Optional[int]: "int", Optional[float]: "float", Optional[str]: "text"}

groups = []
for group, classes in crawler.class_config_map.items():
    out = []
    for name, info in classes.items():
        settings = []
        for attr, (kind, formatted, default, metadata) in info["config"].items():
            assert "site-packages" not in " ".join(metadata), (name, attr)
            settings.append({
                "name": attr,
                "type": formatted,
                # what the command line can set, and whether it takes a value
                "kind": KINDS.get(kind),
                "flag": kind in (bool, Optional[bool]) and default is False,
                "help": list(metadata),
            })
        out.append({"name": name, "doc": info["class_type"].__doc__ or "", "settings": settings})
    groups.append({"name": group, "classes": out})
json.dump(groups, open(sys.argv[1], "w"), indent=0, ensure_ascii=False)
