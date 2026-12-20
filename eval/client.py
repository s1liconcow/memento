"""Minimal stdio test driver. Run with a release build."""

import json
import os
import subprocess
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("MEMENTO_BIN", ROOT / "target/release/memento")).resolve()


def cli(cfg, *arguments, write=False, payload=None):
    cmd = (
        [str(BIN), "-c", str(cfg)]
        + (["--enable-write"] if write else [])
        + [str(v) for v in arguments]
    )
    return subprocess.run(
        cmd, text=True, input=payload, capture_output=True, check=True
    ).stdout.strip()


class Session:
    def __init__(self, cfg, write, **popen):
        cmd = (
            [str(BIN)]
            + (["-c", str(cfg)] if cfg else [])
            + (["--enable-write"] if write else [])
            + ["mcp"]
        )
        self.p = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            bufsize=1,
            **popen,
        )
        self.n = 0
        self.send(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "clientInfo": {"name": "graph-eval", "version": "1"},
                "capabilities": {},
            },
        )
        self.send("notifications/initialized", {}, True)

    def send(self, method, params, notification=False):
        self.n += 1
        req = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notification:
            req["id"] = self.n
        self.p.stdin.write(json.dumps(req) + "\n")
        if not notification:
            r = json.loads(self.p.stdout.readline())
            assert r["id"] == self.n and "error" not in r, r
            return r["result"]

    def call(self, tool, **args):
        result = self.send("tools/call", {"name": tool, "arguments": args})
        text = result["content"][0]["text"]
        if result.get("isError"):
            raise ValueError(text)
        return text


@contextmanager
def session(cfg=None, write=False, **popen):
    c = Session(cfg, write, **popen)
    try:
        yield c
    finally:
        c.p.stdin.close()
        c.p.stdout.close()
        assert c.p.wait(timeout=30) == 0


def fixture_view(cfg):
    cfg.parent.mkdir(parents=True, exist_ok=True)
    cfg.write_text(
        json.dumps(
            {
                "organization": "local",
                "principal": "test",
                "active": "test",
                "cache": str(cfg.parent / "cache"),
                "objects": str(cfg.parent / "objects"),
                "projects": [{"id": "test", "team": "local"}],
            }
        )
    )
