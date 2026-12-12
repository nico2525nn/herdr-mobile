#!/usr/bin/env python3
"""Wire checks for tools/rex-smoke.sh: one Rex-only daemon, one private Rex
server with a single bash block. Each check prints PASS/FAIL; any failure
exits non-zero."""
import argparse
import asyncio
import base64
import io
import json
import sys
import urllib.request

from websockets.asyncio.client import connect

try:
    from compression import zstd

    def decoder():
        return zstd.ZstdDecompressor()
except ImportError:  # Python < 3.14
    import zstandard

    def decoder():
        return zstandard.ZstdDecompressor().decompressobj()

from PIL import Image

HEADERS = {"X-Herdr-Backend": "rex"}
FAILED = []


def check(name, ok, detail=""):
    print(f"{'PASS' if ok else 'FAIL'}  {name}{f' ({detail})' if detail else ''}")
    if not ok:
        FAILED.append(name)


def rest(port, path, method="GET"):
    request = urllib.request.Request(f"http://127.0.0.1:{port}{path}", method=method, headers=HEADERS)
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.loads(response.read())


class Pane:
    """One attach with compression and side images; frames decoded in order."""

    def __init__(self, ws):
        self.ws = ws
        self.zstd = decoder()
        self.compressed = False
        self.pending = None
        self.records = []
        self.snapshots = []
        self.images = []
        self.output = bytearray()

    async def pump(self, seconds):
        try:
            async with asyncio.timeout(seconds):
                async for message in self.ws:
                    self.take(message)
        except TimeoutError:
            pass

    def take(self, message):
        if isinstance(message, str):
            record = json.loads(message)
            self.records.append(record)
            if record.get("type") == "ready" and record.get("compression") == "zstd":
                self.compressed = True
            if record.get("type") in ("snapshot", "image"):
                self.pending = record
            return
        data = self.zstd.decompress(message) if self.compressed and len(message) > 1 else message
        pending, self.pending = self.pending, None
        if pending and pending["type"] == "snapshot":
            self.snapshots.append((pending, data, len(message)))
        elif pending and pending["type"] == "image":
            self.images.append((pending, data))
        else:
            self.output += data

    async def send_text(self, text):
        await self.ws.send(text.encode())


async def attach(port, pane_id):
    query = "cols=80&rows=24&history=150&prelude=snapshot&compress=zstd&images=webp"
    ws = await connect(f"ws://127.0.0.1:{port}/v1/terminal/{pane_id}?{query}", max_size=2**28, additional_headers=HEADERS)
    pane = Pane(ws)
    await pane.pump(2)
    return pane


def kitty_png(image_id):
    image = Image.new("RGBA", (96, 64))
    for x in range(96):
        for y in range(64):
            image.putpixel((x, y), (x * 2, y * 3, 120, 255))
    buffer = io.BytesIO()
    image.save(buffer, "PNG")
    data = base64.b64encode(buffer.getvalue()).decode()
    return f"\x1b_Ga=T,f=100,i={image_id},q=2;{data}\x1b\\"


async def main(port):
    snapshot = rest(port, "/v1/snapshot")
    panes = [pane for workspace in snapshot.get("workspaces", []) for tab in workspace.get("tabs", []) for pane in tab.get("panes", [])]
    check("snapshot lists the private block", len(panes) == 1, f"{len(panes)} panes")
    if not panes:
        return
    pane_id = panes[0]["id"]

    update = rest(port, "/v1/daemon/update")
    check("daemon reports its release", bool(update.get("currentVersion")), str(update.get("currentVersion")))

    pane = await attach(port, pane_id)
    check("ready confirms zstd", pane.compressed)
    check("first snapshot decodes to its declared size", bool(pane.snapshots) and len(pane.snapshots[0][1]) == pane.snapshots[0][0]["bytes"])

    await pane.send_text("printf 'smoke-%s\\n' ok\r")
    await pane.pump(2)
    check("typed command echoes and runs", b"smoke-ok" in pane.output)

    await pane.send_text("seq 1 3000\r")
    await pane.pump(2)
    await pane.ws.send(json.dumps({"type": "history", "rows": 1000}))
    await pane.pump(2)
    recut = pane.snapshots[-1][0] if len(pane.snapshots) > 1 else {}
    check("history re-cut keeps the rows asked for", recut.get("historyRows", 0) >= 1000, f"{recut.get('historyRows')} rows")
    if len(pane.snapshots) > 1:
        check("re-cut rides the stream dictionary", pane.snapshots[-1][2] < len(pane.snapshots[-1][1]) // 4,
              f"{pane.snapshots[-1][2]} B for {len(pane.snapshots[-1][1])} B")

    await pane.ws.send(json.dumps({"type": "resize", "cols": 70, "rows": 20}))
    await pane.pump(1.5)
    sizes = [record for record in pane.records if record.get("type") == "size"]
    check("resize reaches the block", any(record.get("cols") == 70 for record in sizes), str(sizes[-1:] if sizes else None))

    # A PNG image on screen: the next attach carries it beside the snapshot.
    await pane.send_text("clear; printf '%s\\n' \"$(cat /dev/stdin)\"\r")
    await pane.pump(0.5)
    await pane.ws.send(kitty_png(77).encode() + b"\n\x04")
    await pane.pump(1.5)
    await pane.ws.send(json.dumps({"type": "release"}))
    await pane.ws.close()

    pane = await attach(port, pane_id)
    offers = [record for record in pane.records if record.get("type") == "images"]
    items = offers[-1]["items"] if offers else []
    check("visible image is offered beside the snapshot", len(items) == 1, str(items))
    if items:
        await pane.ws.send(json.dumps({"type": "images_want", "hashes": [items[0]["hash"]]}))
        await pane.pump(2)
        decoded = None
        if pane.images:
            header, data = pane.images[-1]
            decoded = Image.open(io.BytesIO(data))
        check("requested image arrives and decodes", decoded is not None and decoded.size == (96, 64),
              f"{pane.images[-1][0].get('format')} {len(pane.images[-1][1])} B" if pane.images else "none")
    await pane.ws.send(json.dumps({"type": "release"}))
    await pane.ws.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    asyncio.run(main(parser.parse_args().port))
    sys.exit(1 if FAILED else 0)
