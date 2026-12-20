"""Offline production CLI/MCP regression suite. Set TEST_MOTO=1 for a loopback S3 run."""

import asyncio
import concurrent.futures
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from client import BIN, ROOT, cli, session


def repo(root, files):
    root.mkdir()
    for name, body in files.items():
        (root / name).write_text(body)
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
    subprocess.run(["git", "add", "-A"], cwd=root, check=True)
    return root


class Graph(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.d = Path(self.tmp.name)
        self.data = {
            "organization": "acme",
            "principal": "reader",
            "active": "shop",
            "projects": [
                {
                    "id": "shop",
                    "team": "sales",
                    "depends_on": ["payments"],
                    "writable": True,
                },
                {"id": "payments", "team": "platform"},
                {"id": "store", "team": "sales"},
            ],
            "cache": str(self.d / "cache"),
            "objects": str(self.d / "objects"),
        }
        self.cfg = self.config()

    def config(self, **kw):
        d = {**self.data, **kw}
        f = self.d / (d["principal"] + ".json")
        f.write_text(json.dumps(d))
        return f

    def write(self, cfg, batch, rows):
        return json.loads(
            cli(
                cfg,
                "call",
                "write",
                write=True,
                payload=json.dumps({"batch": batch, "rows": rows}),
            )
        )

    def test_scope_and_cross_project_trace(self):
        pay = repo(self.d / "pay", {"p.rs": "fn calculateInvoice() -> u32 { 42 }\n"})
        app = repo(
            self.d / "app",
            {
                "a.py": "def checkout():\n    return calculateInvoice()\n",
                "service.yml": "invoice_mode: do_not_index_this_value\n",
            },
        )
        (app / "secret.py").write_text("def shouldNeverAppear(): pass")
        os.symlink(app / "secret.py", app / "link.py")
        subprocess.run(["git", "add", "link.py"], cwd=app, check=True)
        cli(self.cfg, "index", "payments", pay)
        cli(self.cfg, "index", "shop", app)
        with session(self.cfg, True) as c:
            c.call(
                "write",
                batch="one",
                rows=[
                    {
                        "id": "c1",
                        "text": "Rounding belongs to calculateInvoice in the ledger.",
                    }
                ],
            )
            line = c.call("search", query="calculateInvoice", k=1)
            self.assertIn("payments function calculateInvoice", line)
            handle = int(re.match(r"#(\d+)", line)[1])
            links = c.call("trace", id=handle)
            self.assertIn("checkout", links)
            self.assertIn("c1", links)
            self.assertNotIn(
                "payments function",
                c.call("search", query="calculateInvoice", scope="team"),
            )
            self.assertIn("42", c.call("get", ids=[handle]))
            self.assertIn("service.yml", c.call("files", query="invoice_mode"))
            self.assertEqual("No matches", c.call("search", query="shouldNeverAppear"))
            self.assertNotIn(
                "do_not_index_this_value", c.call("search", query="invoice_mode")
            )
            with self.assertRaises(ValueError):
                c.call("search", query="anything", project="private")
            (pay / "p.rs").write_text("fn alternate() {}\n")
            cli(self.cfg, "index", "payments", pay)
            self.assertEqual(c.call("get", ids=[handle]), "No matches")
            self.assertNotIn("p.rs", c.call("files", query="calculateInvoice"))
        small = self.config(
            principal="narrow", projects=[{"id": "shop", "team": "sales"}]
        )
        with session(small) as c:
            self.assertEqual(c.call("get", ids=[handle]), "No matches")
            self.assertNotIn(
                "write", [t["name"] for t in c.send("tools/list", {})["tools"]]
            )
            with self.assertRaises(ValueError):
                c.call("write", batch="bad", rows=[{"text": "bad"}])

    def test_python_rust_roundtrip_and_retirement(self):
        env = {**os.environ, "MEMORY_OBJECTS": self.data["objects"]}

        def python(*args, payload=None):
            cmd = [
                sys.executable,
                ROOT / "scripts/memory.py",
                "--scope",
                "acme/sales/shop",
                "--root",
                self.d / "legacy",
                *args,
            ]
            return json.loads(
                subprocess.run(
                    cmd,
                    text=True,
                    env=env,
                    input=json.dumps(payload),
                    capture_output=True,
                    check=True,
                ).stdout
            )

        python(
            "write",
            "--batch",
            "before",
            payload={"id": "d", "kind": "decision", "key": "ship", "text": "Use west."},
        )
        with session(self.cfg, True) as c:
            c.call("sync")
            self.assertIn("west", c.call("get", key="ship"))
            rows = [
                {"kind": "check", "text": "CI succeeded", "id": "ci"},
                {
                    "key": "ship.steps",
                    "kind": "procedure",
                    "verification": "CI 7",
                    "refs": ["ci", "d"],
                    "text": "Déployer à l’ouest 🐝",
                    "id": "p",
                },
                {"text": "Dependent", "refs": ["p"], "id": "e"},
            ]
            receipt = json.loads(c.call("write", batch="verified", rows=rows))
            self.assertEqual("p", python("get", "--id", "p")["id"])
            self.assertTrue(
                python("write", "--batch", "verified", payload=rows)["replay"]
            )
            self.assertEqual(
                receipt | {"replay": True},
                json.loads(c.call("write", batch="verified", rows=rows)),
            )
            with self.assertRaises(ValueError):
                c.call("write", batch="verified", rows=[{"text": "different"}])
            with self.assertRaises(ValueError):
                c.call(
                    "write",
                    batch="rollback",
                    rows=[{"id": "b", "text": "bad"}, {"key": "ship", "text": "east"}],
                )
            self.assertEqual("No matches", c.call("get", uid="b"))
            c.call(
                "write",
                batch="move",
                rows=[
                    {
                        "kind": "decision",
                        "key": "ship",
                        "expect": "d",
                        "id": "d2",
                        "text": "east",
                    }
                ],
            )
            for item in ["d", "p", "e"]:
                self.assertEqual("No matches", c.call("get", uid=item))
            c.call("forget", id="d2", batch="retired")
            self.assertEqual("No matches", c.call("get", key="ship"))
            self.assertEqual("No matches", c.call("search", query="Dependent"))
        restored = self.config(principal="new")
        cli(restored, "sync")
        self.assertEqual(
            json.loads(cli(restored, "stats"))["projects"][0]["memories"], 1
        )

    def test_independent_writers_and_rollback_detection(self):
        clients = [self.config(principal=f"user{i}") for i in range(8)]

        def worker(i):
            return self.write(clients[i], f"b{i}", [{"text": f"event{i}"}])["revision"]

        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            self.assertEqual(sorted(pool.map(worker, range(8))), list(range(1, 9)))
        cli(self.cfg, "sync")
        head = next((self.d / "objects").glob("*/HEAD"))
        old = head.read_bytes()
        self.write(self.cfg, "last", [{"text": "accepted"}])
        new = head.read_bytes()
        head.write_bytes(old)
        with self.assertRaises(subprocess.CalledProcessError):
            cli(self.cfg, "sync")
        head.write_bytes(new)
        (head.parent / "blocks" / json.loads(new)["block"]).write_bytes(b"bad")
        with self.assertRaises(subprocess.CalledProcessError):
            cli(self.config(principal="fresh"), "sync")
        self.assertEqual(
            json.loads(cli(self.cfg, "stats"))["projects"][0]["revision"], 9
        )

    def test_expiry_propagates_and_invalid_rows_rejected(self):
        with session(self.cfg, True) as c:
            for bad in [
                {"text": "bad", "expires": 1},
                {"text": "bad", "kind": "procedure", "key": "foo"},
                {"text": "bad", "refs": ["nope"]},
                {"text": "bad", "extra": "field"},
            ]:
                with self.assertRaises(ValueError):
                    c.call("write", batch="bad", rows=[bad])
            c.call(
                "write",
                batch="ttl",
                rows=[
                    {"id": "v", "text": "obsolete", "expires": int(time.time()) + 2},
                    {"id": "child", "text": "recalled", "refs": ["v"]},
                ],
            )
            self.assertIn("recalled", c.call("get", uid="child"))
            time.sleep(2.05)
            self.assertEqual("No matches", c.call("get", uid="child"))
            self.assertEqual("No matches", c.call("search", query="recalled"))

    def test_packs_replay_and_corrupt_hint(self):
        with session(self.cfg, True) as c:
            for i in range(20):
                c.call("write", batch=str(i), rows=[{"id": f"e{i}", "text": "event"}])
        self.assertEqual(
            json.loads(cli(self.cfg, "checkpoint", write=True))["created"], 1
        )
        pack = next((self.d / "objects").glob("*/packs/*"))
        self.assertEqual(pack.read_bytes()[:4], b"AMP1")
        blocks = pack.parent.parent / "blocks"
        blocks.rename(blocks.with_name("held"))
        cfg = self.config(principal="cold")
        cli(cfg, "sync")
        self.assertEqual(json.loads(cli(cfg, "stats"))["projects"][0]["memories"], 20)
        blocks.with_name("held").rename(blocks)
        pack.write_bytes(b"AMP1\xff")
        fallback = self.config(principal="fallback")
        cli(fallback, "sync")
        self.assertEqual(
            json.loads(cli(fallback, "stats"))["projects"][0]["revision"], 20
        )

    def test_delta_cold_warm_and_corruption(self):
        import random

        gen = random.Random(11)
        sources = {
            f"unit{i}.py": f"def render{i}():\n    return '{gen.randbytes(500).hex()}'\n"
            for i in range(240)
        }
        root = repo(self.d / "sample", sources)
        projects = [{"id": "shop", "team": "sales", "repo": "sales/shop"}]
        ci = self.config(principal="publish", projects=projects)
        reader = self.config(principal="user", projects=projects)
        a = json.loads(cli(ci, "index", "shop", root, "--publish", "--include-source"))
        cli(reader, "sync")
        (root / "unit3.py").write_text(
            sources["unit3.py"].replace("render3", "ranger3")
        )
        b = json.loads(cli(ci, "index", "shop", root, "--publish", "--include-source"))
        self.assertLess(b["uploaded_bytes"], a["uploaded_bytes"] // 2)
        patch_file = next((self.d / "objects").rglob("*.delta.gz"))
        real = patch_file.read_bytes()
        patch_file.write_bytes(real[:-1] + bytes([real[-1] ^ 1]))
        with self.assertRaises(subprocess.CalledProcessError):
            cli(reader, "sync")
        with session(reader) as c:
            self.assertIn("render3 ", c.call("search", query="render3", k=1))
            patch_file.write_bytes(real)
            summary = json.loads(c.call("sync"))[0]
            self.assertEqual(summary["graph"]["downloaded_bytes"], b["uploaded_bytes"])
            self.assertIn("ranger3 ", c.call("search", query="ranger3", k=1))
        cold = self.config(principal="cold", projects=projects)
        self.assertEqual(
            json.loads(cli(cold, "sync"))[0]["graph"]["digest"], b["digest"]
        )

    def test_graph_priority_and_no_cross_org(self):
        projects = [*self.data["projects"], {"id": "unrelated", "team": "elsewhere"}]
        c = self.config(principal="graph", projects=projects)
        weights = {
            row["project"]: row["weight"]
            for row in json.loads(cli(c, "stats"))["projects"]
        }
        self.assertGreater(weights["payments"], weights["store"])
        self.assertGreater(weights["store"], weights["unrelated"])
        self.write(c, "one", [{"id": "private", "text": "internal data"}])
        other = self.config(
            principal="other", organization="elsewhere", projects=projects
        )
        cli(other, "sync")
        self.assertEqual(cli(other, "call", "get", '{"uid":"private"}'), "No matches")

    @unittest.skipUnless(
        os.getenv("TEST_SQLITECG"), "set TEST_SQLITECG to a pinned SQLiteCG checkout"
    )
    def test_sqlitecg_published_base_and_three_deltas(self):
        feed = Path(os.environ["TEST_SQLITECG"]).resolve() / ".sqlitecg"
        cfg = self.config(
            projects=[
                {
                    "id": "shop",
                    "team": "sales",
                    "repo": "s1liconcow/sqlitecg",
                    "graph_store": str(feed),
                }
            ]
        )
        r = json.loads(cli(cfg, "sync"))[0]["graph"]
        self.assertEqual(r["nodes"], 11461)
        self.assertEqual(
            r["digest"],
            "1bfc19f235d9c92de3cc510cfd0c88bc7facc8259f1bd68a37a13291ff15bee0",
        )
        self.assertEqual(
            json.loads(cli(cfg, "sync"))[0]["graph"]["downloaded_bytes"], 1131
        )
        with session(cfg) as c:
            top = c.call("search", query="deltaBudget", k=1)
            self.assertIn("src/sqlite/manifest.ts", top)
            self.assertIn(
                "encodeSnapshot",
                c.call("trace", id=int(top.split()[0][1:]), direction="callers"),
            )

    def publication(self, objects):
        projects = [
            {"id": "shop", "team": "sales", "writable": True, "repo": "sales/shop"}
        ]
        publisher = self.config(principal="ci", objects=objects, projects=projects)
        reader = self.config(principal="read", objects=objects, projects=projects)
        root = repo(
            self.d / "sample", {"src.py": "def calculate():\n    return 830231\n"}
        )
        cli(publisher, "index", "shop", root, "--publish")
        self.write(publisher, "add", [{"id": "a", "text": "release", "key": "stage"}])
        self.write(
            publisher,
            "update",
            [{"id": "b", "text": "ready", "key": "stage", "expect": "a"}],
        )
        cli(reader, "sync")
        with session(reader) as c:
            self.assertIn("ready", c.call("get", key="stage"))
            text = c.call("search", query="calculate", k=1)
            self.assertNotIn("830231", text)
            self.assertIn(
                "metadata only", c.call("get", ids=[int(text.split()[0][1:])])
            )
            cli(publisher, "index", "shop", root, "--publish", "--include-source")
            c.call("sync")
            self.assertIn("830231", c.call("search", query="calculate", k=1))

    def test_publication(self):
        self.publication(self.data["objects"])

    @unittest.skipUnless(os.getenv("TEST_MOTO"), "set TEST_MOTO=1 with moto[server]")
    def test_s3(self):
        import boto3
        from moto.server import ThreadedMotoServer

        srv = ThreadedMotoServer(ip_address="127.0.0.1", port=0, verbose=False)
        srv.start()
        self.addCleanup(srv.stop)
        url = "http://127.0.0.1:" + str(srv.get_host_and_port()[1])
        with patch.dict(
            os.environ,
            {
                "AWS_ACCESS_KEY_ID": "test",
                "AWS_SECRET_ACCESS_KEY": "test",
                "MEMORY_ENDPOINT_URL": url,
                "AWS_REGION": "us-east-1",
                "AWS_SESSION_TOKEN": "test",
            },
        ):
            boto3.client("s3", endpoint_url=url, region_name="us-east-1").create_bucket(
                Bucket="memento-test"
            )
            self.publication("s3://memento-test/projects")

    @unittest.skipUnless(
        os.getenv("TEST_SDK"), "set TEST_SDK=1 with the Python MCP SDK"
    )
    def test_sdk(self):
        from mcp import ClientSession, StdioServerParameters
        from mcp.client.stdio import stdio_client

        async def run():
            config = StdioServerParameters(
                command=str(BIN), args=["-c", str(self.cfg), "serve"]
            )
            async with stdio_client(config) as (r, w), ClientSession(r, w) as c:
                self.assertEqual(
                    (await c.initialize()).serverInfo.name, "memento-graph"
                )
                self.assertEqual(len((await c.list_tools()).tools), 7)
                self.assertEqual(
                    (await c.call_tool("search", {"query": "absent"})).content[0].text,
                    "No matches",
                )

        asyncio.run(run())


if __name__ == "__main__":
    unittest.main(verbosity=2)
