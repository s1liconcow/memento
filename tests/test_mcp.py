"""Run Memento as a subprocess with the official MCP stdio client."""
from contextlib import asynccontextmanager
from datetime import timedelta
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

try:
    from mcp import ClientSession, StdioServerParameters
    from mcp.client.stdio import stdio_client
except ModuleNotFoundError as exc:
    if exc.name != "mcp":
        raise
    ClientSession = None


CLI = Path(__file__).resolve().parents[1] / "scripts/memory.py"


@unittest.skipIf(ClientSession is None, "install the optional MCP Python SDK")
class MCPServer(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.env = {"MEMORY_OBJECTS": str(self.base / "objects"), "HOME": str(self.base)}

    def args(self, *args, scope="demo/payments", cache="local"):
        return [str(CLI), "--scope", scope, "--root", str(self.base / cache), *args]

    def cli(self, *args, row=None, **kw):
        proc = subprocess.run([sys.executable, *self.args(*args, **kw)],
                              input="" if row is None else json.dumps(row),
                              env={**os.environ, **self.env}, capture_output=True, text=True,
                              check=True, timeout=10)
        return json.loads(proc.stdout)

    @asynccontextmanager
    async def session(self, *flags):
        params = StdioServerParameters(command=sys.executable, args=self.args("mcp", *flags),
                                       env=self.env)
        async with stdio_client(params) as (reader, writer):
            async with ClientSession(reader, writer, timedelta(seconds=10)) as session:
                self.assertEqual((await session.initialize()).serverInfo.name, "Memento")
                yield session

    async def call(self, session, name, **args):
        result = await session.call_tool(name, args)
        self.assertFalse(result.isError, result.content)
        self.assertEqual(json.loads(result.content[0].text), result.structuredContent)
        return result.structuredContent

    async def test_round_trip(self):
        self.cli("write", "--batch", "seed", row={
            "id": "staging", "kind": "decision", "key": "deploy.target", "text": "Use staging."
        })
        self.cli("write", "--batch", "private", scope="another/project", row={
            "id": "private", "text": "Use another project's staging."
        })
        async with self.session() as session:
            self.assertEqual({tool.name for tool in (await session.list_tools()).tools},
                             {"search", "get", "recent", "stats", "sync", "write", "forget"})
            hits = await self.call(session, "search", query="staging", kind="decision")
            self.assertEqual([row["id"] for row in hits["records"]], ["staging"])
            stats = await self.call(session, "stats")
            self.assertEqual(stats["scope"], "demo/payments")
            self.assertTrue(stats["trained"])
            missing = await self.call(session, "get", id="private")
            self.assertIsNone(missing["record"])
            existing = await self.call(session, "get", key="deploy.target")
            self.assertEqual(existing["record"]["id"], "staging")

            rows = [{"id": "canary", "kind": "decision", "key": "deploy.target",
                     "expect": "staging", "text": "Use canary."}]
            self.assertTrue((await session.call_tool("get", {"key": "deploy.target",
                                                            "id": "staging"})).isError)
            self.assertTrue((await session.call_tool("write", {"rows": [
                {**rows[0], "expect": "stale"}], "batch": "stale"})).isError)
            receipt = await self.call(session, "write", rows=rows, batch="update")
            replay = await self.call(session, "write", rows=rows, batch="update")
            self.assertEqual(replay, {**receipt, "replay": True})
            self.assertEqual(self.cli("get", "--key", "deploy.target")["id"], "canary")

            self.cli("write", "--batch", "peer", cache="peer", row={"id": "peer", "text": "CI passed."})
            self.assertIsNone((await self.call(session, "get", id="peer"))["record"])
            self.assertEqual((await self.call(session, "sync"))["revision"], 3)
            latest = (await self.call(session, "recent", k=1))["records"][0]
            self.assertEqual(latest["id"], "peer")
            older = await self.call(session, "recent", before=latest["cursor"])
            self.assertEqual([row["id"] for row in older["records"]], ["canary"])

            await self.call(session, "forget", id="canary", batch="retire")
            self.assertIsNone(self.cli("get", "--key", "deploy.target"))
            self.assertEqual((await self.call(session, "stats"))["active"], 1)

    async def test_read_only(self):
        async with self.session("--read-only") as session:
            self.assertEqual({tool.name for tool in (await session.list_tools()).tools},
                             {"search", "get", "recent", "stats", "sync"})
            self.assertTrue((await session.call_tool("write", {"rows": [{"text": "test"}],
                                                              "batch": "bad"})).isError)
            self.assertEqual((await self.call(session, "stats"))["recorded"], 0)


if __name__ == "__main__":
    unittest.main()
