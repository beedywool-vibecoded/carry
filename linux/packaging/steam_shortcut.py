#!/usr/bin/env python3
"""Adds Carry to Steam as a non-Steam game (docs/options.md §10), for every Steam user on this
machine: ~/.local/share/Steam/userdata/<user>/config/shortcuts.vdf, Steam's binary VDF.

    steam_shortcut.py add EXE ICON      add (or update) the "Carry" entry, launch option --window
    steam_shortcut.py remove            take it out again

Steam rewrites the file when it exits, so install.sh only calls this while Steam isn't running.
Only the standard library: SteamOS has Python 3, nothing else is needed.
"""

import binascii
import glob
import os
import struct
import sys

MAP, STRING, INT, END = 0x00, 0x01, 0x02, 0x08
NAME = "Carry"
OPTIONS = "--window"


def read_vdf(data):
    """Binary VDF -> nested lists of (key, value) pairs, in file order (nothing reordered)."""

    def cstring(i):
        j = data.index(b"\0", i)
        return data[i:j].decode("utf-8", "surrogateescape"), j + 1

    def read_map(i):
        items = []
        while True:
            kind = data[i]
            i += 1
            if kind == END:
                return items, i
            key, i = cstring(i)
            if kind == MAP:
                value, i = read_map(i)
            elif kind == STRING:
                value, i = cstring(i)
            elif kind == INT:
                value = struct.unpack_from("<I", data, i)[0]
                value = ("int", value)
                i += 4
            else:
                raise ValueError("unknown VDF type %d at %d" % (kind, i - 1))
            items.append((key, value))

    items, end = read_map(0)
    return items


def write_vdf(items):
    out = bytearray()

    def put(items):
        for key, value in items:
            k = key.encode("utf-8", "surrogateescape") + b"\0"
            if isinstance(value, list):
                out.extend(bytes([MAP]) + k)
                put(value)
                out.append(END)
            elif isinstance(value, tuple):
                out.extend(bytes([INT]) + k + struct.pack("<I", value[1]))
            else:
                out.extend(bytes([STRING]) + k + value.encode("utf-8", "surrogateescape") + b"\0")

    put(items)
    out.append(END)
    return bytes(out)


def app_id(exe, name):
    """Steam's id for a non-Steam game: CRC32 of exe + name with the top bit set."""
    return (binascii.crc32((exe + name).encode("utf-8")) & 0xFFFFFFFF) | 0x80000000


def get(entry, key, default=None):
    for k, v in entry:
        if k.lower() == key.lower():
            return v
    return default


def is_carry(entry):
    exe = get(entry, "Exe", "") or get(entry, "exe", "")
    return get(entry, "AppName", "") == NAME and "carry" in exe.lower()


def carry_entry(exe, icon):
    quoted = '"%s"' % exe
    return [
        ("appid", ("int", app_id(quoted, NAME))),
        ("AppName", NAME),
        ("Exe", quoted),
        ("StartDir", '"%s"' % os.path.dirname(exe)),
        ("icon", icon),
        ("ShortcutPath", ""),
        ("LaunchOptions", OPTIONS),
        ("IsHidden", ("int", 0)),
        ("AllowDesktopConfig", ("int", 1)),
        ("AllowOverlay", ("int", 1)),
        ("OpenVR", ("int", 0)),
        ("Devkit", ("int", 0)),
        ("DevkitGameID", ""),
        ("DevkitOverrideAppID", ("int", 0)),
        ("LastPlayTime", ("int", 0)),
        ("FlatpakAppID", ""),
        ("tags", []),
    ]


def update(data, exe=None, icon=None):
    """The file's new bytes: Carry's entry added or replaced (exe given), or removed (None)."""
    items = read_vdf(data) if data else [("shortcuts", [])]
    shortcuts = get(items, "shortcuts")
    if shortcuts is None:
        shortcuts = []
        items.append(("shortcuts", shortcuts))
    kept = [v for _, v in shortcuts if not is_carry(v)]
    if exe is not None:
        kept.append(carry_entry(exe, icon or ""))
    # entries are keyed "0", "1"… in order
    shortcuts[:] = [(str(i), v) for i, v in enumerate(kept)]
    return write_vdf(items)


def files():
    home = os.path.expanduser("~")
    roots = [
        os.path.join(home, ".local/share/Steam/userdata"),
        os.path.join(home, ".steam/steam/userdata"),
        os.path.join(home, ".var/app/com.valvesoftware.Steam/.local/share/Steam/userdata"),
    ]
    seen = set()
    for root in roots:
        for user in sorted(glob.glob(os.path.join(root, "*"))):
            config = os.path.join(user, "config")
            real = os.path.realpath(config)
            if os.path.basename(user).isdigit() and os.path.isdir(config) and real not in seen:
                seen.add(real)
                yield os.path.join(config, "shortcuts.vdf")


def main(argv):
    if len(argv) >= 2 and argv[1] == "add" and len(argv) == 4:
        exe, icon = argv[2], argv[3]
    elif len(argv) == 2 and argv[1] == "remove":
        exe, icon = None, None
    else:
        sys.stderr.write(__doc__)
        return 2
    done = 0
    for path in files():
        data = b""
        if os.path.exists(path):
            with open(path, "rb") as f:
                data = f.read()
        new = update(data, exe, icon)
        if new == data:
            continue
        tmp = path + ".carry-tmp"
        with open(tmp, "wb") as f:
            f.write(new)
        os.replace(tmp, path)
        done += 1
    print(done)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
