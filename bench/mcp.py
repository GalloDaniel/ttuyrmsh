#!/usr/bin/env python3
"""The MCP server (`ttuyrmsh mcp`) on the same /proc meters as bench.py.

What an agent pays to read Teams through it:

1. **latency**: each read-only tool, `--runs` times, on your Notes;
2. **tokens**: how big each answer is; and read_chat's messages against
   the same messages as Teams' chat service sends them (the raw JSON the
   cache keeps): what an agent reading the API would wade through. That
   comparison reads the most recently active group chat (`--tokens-chat`:
   reading only, nothing marked read) for a sample of real size;
3. **resources**: CPU and memory of the server at rest and while it
   answers.

Only read-only tools are called (list_chats, read_chat on Notes,
search_messages, agenda, whoami): nothing is sent, nothing is marked read.
Prints numbers only. Tokens are estimated as bytes / 4 (no tokenizer
leaves the machine).

    cargo build --release -p ttuyrmsh-cli
    python3 -I bench/mcp.py [--runs 5] [--idle 30] [--limit 30] [--json out.json]
"""
import argparse, json, os, re, sqlite3, statistics, subprocess, sys, time, zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bench import Meter, NOTES  # noqa: E402

CACHE = os.path.expanduser("~/.local/share/ttuyrmsh/cache.db")


def tokens(n_bytes):
    return round(n_bytes / 4)


class Mcp:
    def __init__(self, binary):
        self.t0 = time.time()
        self.p = subprocess.Popen([binary, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, bufsize=1)
        self.n = 0
        self.call("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                 "clientInfo": {"name": "bench", "version": "1"}})
        self.ready_s = time.time() - self.t0
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")

    def call(self, method, params=None):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        return json.loads(line), len(line.encode())

    def tool(self, name, args):
        t = time.time()
        answer, _ = self.call("tools/call", {"name": name, "arguments": args})
        took = time.time() - t
        res = answer.get("result", {})
        text = "".join(c.get("text", "") for c in res.get("content", []))
        if answer.get("error") or res.get("isError"):
            raise RuntimeError(f"{name} failed")
        return took, len(text.encode())

    def quit(self):
        self.p.stdin.close()
        self.p.wait(timeout=10)


def dictionary():
    """The cache's preset deflate dictionary, read from cache.rs."""
    src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "ttuyrmsh-core", "src", "cache.rs")).read()
    body = src[src.index("const DICT: &[u8] = concat!("):]
    body = body[:body.index(").as_bytes()") if ").as_bytes()" in body else body.index(");")]
    return "".join(re.findall(r'r#"(.*?)"#', body, re.S)).encode()


def unpack(blob, zdict):
    d = zlib.decompressobj(wbits=-15, zdict=zdict)
    return d.decompress(blob) + d.flush()


def raw_of(conv, ids):
    """Bytes of these messages of `conv` as the chat service sent them (the
    cache keeps them raw), as one page would carry them."""
    db = sqlite3.connect(f"file:{CACHE}?mode=ro", uri=True)
    row = db.execute("SELECT n FROM convs WHERE id = ?", (conv,)).fetchone()
    if not row:
        return 0, 0
    zdict = dictionary()
    raws = []
    for i in ids:
        r = db.execute("SELECT raw FROM messages WHERE conv = ? AND id = ?", (row[0], int(i))).fetchone()
        if r:
            raws.append(json.loads(unpack(r[0], zdict)))
    return len(json.dumps({"messages": raws}, ensure_ascii=False).encode()), len(raws)


def tokens_compared(s, chat, limit):
    """read_chat's answer against the same messages as Teams sends them."""
    answer, _ = s.call("tools/call", {"name": "read_chat", "arguments": {"chat": chat, "limit": limit}})
    text = "".join(c.get("text", "") for c in answer["result"]["content"])
    ids = [m["id"] for m in json.loads(text)["messages"] if m.get("id")]
    raw, n = raw_of(chat, ids)
    mine = len(text.encode())
    return {"messages": n, "read_chat_bytes": mine, "read_chat_tokens": tokens(mine),
            "raw_bytes": raw, "raw_tokens": tokens(raw), "ratio": round(raw / max(mine, 1), 1)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--idle", type=int, default=30)
    ap.add_argument("--limit", type=int, default=30, help="messages read_chat reads")
    ap.add_argument("--tokens-chat", default="group", help="chat for the tokens comparison: 'group' (the most recently active group chat: reading only) or a chat id")
    ap.add_argument("--bin", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target", "release", "ttuyrmsh"))
    ap.add_argument("--json", help="write the raw numbers here")
    a = ap.parse_args()

    calls = [
        ("whoami", {}),
        ("list_chats", {"limit": 30}),
        ("read_chat", {"chat": NOTES, "limit": a.limit}),
        ("search_messages", {"query": "a", "chat": NOTES, "limit": 20}),
        ("search_messages", {"query": "a", "chat": NOTES, "limit": 20, "server": True}),
        ("agenda", {"days": 1}),
    ]
    starts, times, sizes = [], {}, {}
    m = None
    for run in range(a.runs):
        s = Mcp(a.bin)
        starts.append(s.ready_s)
        if run == 0:
            time.sleep(2)
            m = Meter(s.p.pid); m.start(); m.hold(a.idle)
            idle = m.stop()
            m = Meter(s.p.pid); m.start()
        for name, args in calls:
            key = name + (" (server)" if args.get("server") else "")
            took, n = s.tool(name, args)
            times.setdefault(key, []).append(took)
            sizes[key] = n
        if run == 0:
            busy = m.stop()
        s.quit()

    s = Mcp(a.bin)
    chat = a.tokens_chat
    if chat == "group":
        answer, _ = s.call("tools/call", {"name": "list_chats", "arguments": {"limit": 50}})
        chats = json.loads("".join(c.get("text", "") for c in answer["result"]["content"]))
        chat = next((c["chat"] for c in chats if c.get("kind") == "group"), NOTES)
    compared = tokens_compared(s, chat, a.limit)
    s.quit()
    res = {
        "start_s": [round(min(starts), 3), round(statistics.median(starts), 3)],
        "idle": idle,
        "busy": busy,
        "tools": {k: {"median_s": round(statistics.median(v), 3), "best_s": round(min(v), 3),
                      "bytes": sizes[k], "tokens": tokens(sizes[k])} for k, v in times.items()},
    }
    print(f"ready to answer        best {min(starts):.3f} s, median {statistics.median(starts):.3f} s")
    print(f"idle {a.idle} s            CPU {idle['cpu_pct']}%, PSS {idle['pss_mb']} MB, RSS {idle['rss_mb']} MB")
    print(f"answering              CPU {busy['cpu_pct']}% over {busy['wall_s']} s, PSS {busy['pss_mb']} MB (peak {busy['peak_pss_mb']})")
    for k, v in res["tools"].items():
        print(f"  {k:28} median {v['median_s'] * 1000:6.0f} ms   {v['bytes']:7} bytes  ≈{v['tokens']:6} tokens")
    res["tokens"] = compared
    c = compared
    print(f"read_chat, {c['messages']} messages: {c['read_chat_bytes']} bytes ≈{c['read_chat_tokens']} tokens; "
          f"as Teams sends them: {c['raw_bytes']} bytes ≈{c['raw_tokens']} tokens ({c['ratio']}×)")
    if a.json:
        json.dump(res, open(a.json, "w"), indent=1)


if __name__ == "__main__":
    main()
