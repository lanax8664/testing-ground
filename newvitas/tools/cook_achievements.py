"""Read Fallout: New Vegas achievement metadata from Steam's local schema cache."""

import argparse
import json
from pathlib import Path


def read_schema(data):
    offset = 0

    def string():
        nonlocal offset
        end = data.index(0, offset)
        value = data[offset:end].decode("utf-8")
        offset = end + 1
        return value

    def section(root=False):
        nonlocal offset
        result = {}
        while offset < len(data):
            kind = data[offset]
            offset += 1
            if kind == 8:
                return result
            key = string()
            if kind == 0:
                value = section()
            elif kind == 1:
                value = string()
            elif kind == 2:
                if offset + 4 > len(data):
                    raise ValueError("truncated integer")
                value = int.from_bytes(data[offset:offset + 4], "little", signed=True)
                offset += 4
            else:
                raise ValueError(f"unexpected Steam KeyValues type {kind} at {offset - 1}")
            result[key] = value
        if not root:
            raise ValueError("truncated section")
        return result

    return section(root=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("schema", type=Path, help="Steam/appcache/stats/UserGameStatsSchema_22380.bin")
    parser.add_argument("cooked", type=Path, help="New Vitas cooked directory")
    args = parser.parse_args()
    achievements = {}
    for stat in read_schema(args.schema.read_bytes())["22380"]["stats"].values():
        if stat.get("type") != "ACHIEVEMENTS":
            continue
        for bit in stat["bits"].values():
            key = bit.get("name", "")
            if len(key) != 3 or key[0] != "A" or not key[1:].isdigit():
                continue
            number = int(key[1:])
            if number in achievements:
                raise ValueError(f"duplicate achievement {key}")
            display = bit["display"]
            names = {lang: title for lang, title in display["name"].items() if lang != "token"}
            descriptions = {lang: desc for lang, desc in display["desc"].items() if lang != "token"}
            achievements[number] = dict(key=key, names=names, descriptions=descriptions,
                                        hidden=bool(display.get("hidden", 0)))
    if set(achievements) != set(range(1, 76)):
        raise ValueError(f"expected A01 through A75, found {len(achievements)} entries")
    output = args.cooked / "achievements.json"
    output.parent.mkdir(parents=True, exist_ok=True)
    temporary = output.with_suffix(".tmp")
    temporary.write_text(json.dumps(achievements, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    temporary.replace(output)
    print(f"{len(achievements)} achievements -> {output}")


if __name__ == "__main__":
    main()
