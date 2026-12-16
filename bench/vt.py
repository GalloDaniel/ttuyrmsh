"""A tiny VT emulator: enough of xterm to read a ratatui screen as text."""
import re
import unicodedata


def width(ch):
    if unicodedata.combining(ch):
        return 0
    if unicodedata.east_asian_width(ch) in ("W", "F"):
        return 2
    return 1


class Screen:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.g = [[" "] * cols for _ in range(rows)]
        self.a = [[""] * cols for _ in range(rows)]
        self.x = self.y = 0
        self.attr = ""
        self.buf = ""

    def put(self, ch):
        w = width(ch)
        if w == 0:
            return
        if self.x >= self.cols:
            return
        row = self.g[self.y]
        # as a terminal does: writing over either half of a wide char
        # blanks the other half
        if row[self.x] == "" and self.x > 0:
            row[self.x - 1] = " "
        if w == 1 and self.x + 1 < self.cols and row[self.x + 1] == "":
            row[self.x + 1] = " "
        self.g[self.y][self.x] = ch
        self.a[self.y][self.x] = self.attr
        if w == 2 and self.x + 1 < self.cols:
            self.g[self.y][self.x + 1] = ""
        self.x += w

    def sgr(self, params):
        ps = [p for p in params.split(";")] if params else ["0"]
        i = 0
        attrs = set(self.attr.split(",")) - {""}
        while i < len(ps):
            p = ps[i] or "0"
            if p == "0":
                attrs = set()
            elif p == "1":
                attrs.add("b")
            elif p == "2":
                attrs.add("d")
            elif p == "7":
                attrs.add("r")
            elif p == "27":
                attrs.discard("r")
            elif p.isdigit() and (30 <= int(p) <= 37 or 90 <= int(p) <= 97 or 40 <= int(p) <= 47 or 100 <= int(p) <= 107):
                n = int(p)
                kind = "fg" if n < 40 or 90 <= n <= 97 else "bg"
                idx = n % 10 + (8 if n >= 90 else 0)
                attrs = {a for a in attrs if not a.startswith(kind)}
                attrs.add(f"{kind}{idx}")
            elif p == "3":
                attrs.add("i")
            elif p == "4":
                attrs.add("u")
            elif p == "9":
                attrs.add("s")
            elif p in ("22",):
                attrs.discard("b")
                attrs.discard("d")
            elif p == "23":
                attrs.discard("i")
            elif p == "24":
                attrs.discard("u")
            elif p == "29":
                attrs.discard("s")
            elif p in ("38", "48"):
                kind = "fg" if p == "38" else "bg"
                attrs = {a for a in attrs if not a.startswith(kind)}
                if ps[i + 1] == "2":
                    attrs.add(f"{kind}#{int(ps[i+2]):02x}{int(ps[i+3]):02x}{int(ps[i+4]):02x}")
                    i += 4
                else:
                    attrs.add(f"{kind}{ps[i+2]}")
                    i += 2
            elif p in ("39",):
                attrs = {a for a in attrs if not a.startswith("fg")}
            elif p in ("49",):
                attrs = {a for a in attrs if not a.startswith("bg")}
            i += 1
        self.attr = ",".join(sorted(attrs))

    def feed(self, data):
        self.buf += data
        s = self.buf
        i = 0
        n = len(s)
        while i < n:
            c = s[i]
            if c == "\x1b":
                if i + 1 >= n:
                    break
                d = s[i + 1]
                if d == "[":
                    m = re.match(r"\x1b\[([?>]?)([0-9;:]*)([ -/]*)([@-~])", s[i:])
                    if not m:
                        break
                    priv, params, _, final = m.groups()
                    if not priv:
                        self.csi(params, final)
                    i += m.end()
                    continue
                if d == "]":
                    j = s.find("\x07", i)
                    k = s.find("\x1b\\", i)
                    ends = [e for e in (j, k) if e != -1]
                    if not ends:
                        break
                    e = min(ends)
                    i = e + (1 if e == j else 2)
                    continue
                i += 2
                continue
            if c == "\r":
                self.x = 0
            elif c == "\n":
                self.y = min(self.y + 1, self.rows - 1)
            elif c == "\x08":
                self.x = max(0, self.x - 1)
            elif ord(c) >= 32:
                self.put(c)
            i += 1
        self.buf = s[i:]

    def csi(self, params, final):
        nums = [int(p) if p.isdigit() else 0 for p in params.split(";")] if params else []
        def n(k, d=1):
            return nums[k] if len(nums) > k and nums[k] else d
        if final == "H" or final == "f":
            self.y = min(n(0) - 1, self.rows - 1)
            self.x = min(n(1) - 1, self.cols - 1)
        elif final == "A":
            self.y = max(0, self.y - n(0))
        elif final == "B":
            self.y = min(self.rows - 1, self.y + n(0))
        elif final == "C":
            self.x = min(self.cols - 1, self.x + n(0))
        elif final == "D":
            self.x = max(0, self.x - n(0))
        elif final == "G":
            self.x = n(0) - 1
        elif final == "J":
            if n(0, 0) == 2:
                self.g = [[" "] * self.cols for _ in range(self.rows)]
                self.a = [[""] * self.cols for _ in range(self.rows)]
        elif final == "K":
            for xx in range(self.x, self.cols):
                self.g[self.y][xx] = " "
                self.a[self.y][xx] = ""
        elif final == "m":
            self.sgr(params)

    def text(self, top=0, bottom=None):
        return "\n".join("".join(r).rstrip() for r in self.g[top:bottom])
