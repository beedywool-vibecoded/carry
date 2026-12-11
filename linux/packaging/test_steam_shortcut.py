"""python3 -m unittest discover -s linux/packaging: the shortcuts.vdf writer, against a file laid out
the way Steam writes it (another game already in it)."""

import struct
import unittest

import steam_shortcut as s


def entry(index, name, exe, appid):
    def string(k, v):
        return b"\x01" + k + b"\0" + v + b"\0"

    def integer(k, v):
        return b"\x02" + k + b"\0" + struct.pack("<I", v)

    return (
        b"\x00" + index + b"\0"
        + integer(b"appid", appid)
        + string(b"AppName", name)
        + string(b"Exe", exe)
        + string(b"StartDir", b'"/home/deck/Games"')
        + string(b"icon", b"")
        + string(b"LaunchOptions", b"")
        + integer(b"IsHidden", 0)
        + b"\x00tags\x00" + string(b"0", b"favorite") + b"\x08"
        + b"\x08"
    )


SAMPLE = (
    b"\x00shortcuts\x00"
    + entry(b"0", "Ünïcode Game".encode(), b'"/home/deck/Games/game.sh"', 0x9ABCDEF0)
    + b"\x08\x08"
)


class ShortcutsVdf(unittest.TestCase):
    def test_round_trip_keeps_every_byte(self):
        self.assertEqual(s.write_vdf(s.read_vdf(SAMPLE)), SAMPLE)

    def test_add_update_remove(self):
        added = s.update(SAMPLE, "/home/deck/.local/bin/carry", "/home/deck/icon.png")
        items = s.read_vdf(added)
        shortcuts = s.get(items, "shortcuts")
        self.assertEqual([k for k, _ in shortcuts], ["0", "1"])
        self.assertEqual(s.get(shortcuts[0][1], "AppName"), "Ünïcode Game")
        carry = shortcuts[1][1]
        self.assertEqual(s.get(carry, "AppName"), "Carry")
        self.assertEqual(s.get(carry, "Exe"), '"/home/deck/.local/bin/carry"')
        self.assertEqual(s.get(carry, "LaunchOptions"), "--window")
        self.assertEqual(s.get(carry, "icon"), "/home/deck/icon.png")
        appid = s.get(carry, "appid")[1]
        self.assertTrue(appid & 0x80000000)
        self.assertEqual(appid, s.app_id('"/home/deck/.local/bin/carry"', "Carry"))
        # the bytes read back the same, and adding again changes nothing
        self.assertEqual(s.write_vdf(s.read_vdf(added)), added)
        self.assertEqual(s.update(added, "/home/deck/.local/bin/carry", "/home/deck/icon.png"), added)
        # removed: the file is as it was
        self.assertEqual(s.update(added), SAMPLE)

    def test_a_missing_file_gets_one_entry(self):
        new = s.update(b"", "/x/carry", "")
        shortcuts = s.get(s.read_vdf(new), "shortcuts")
        self.assertEqual(len(shortcuts), 1)
        self.assertTrue(new.endswith(b"\x08\x08\x08\x08"))


if __name__ == "__main__":
    unittest.main()
