"""Offline production CLI/MCP regression suite. Set TEST_MOTO=1 for a loopback S3 run."""

import asyncio
import concurrent.futures
import json
import os
import re
import socket
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from client import BIN, cli, session


class Gate:
    """Forwards loopback connections to a port. While closed, it accepts and never answers."""

    def __init__(self, port):
        self.port, self.open = port, True
        self.server = socket.create_server(("127.0.0.1", 0))
        self.url = f"http://127.0.0.1:{self.server.getsockname()[1]}"
        self.held = []
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            client, _ = self.server.accept()
            self.held.append(client)
            if self.open:
                upstream = socket.create_connection(("127.0.0.1", self.port))
                for pair in ((client, upstream), (upstream, client)):
                    threading.Thread(target=self.copy, args=pair, daemon=True).start()

    def copy(self, source, target):
        try:
            while data := source.recv(65536):
                target.sendall(data)
            target.shutdown(socket.SHUT_WR)
        except OSError:
            pass

    def drop(self):
        for client in self.held:
            try:
                client.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            client.close()
        self.held.clear()


def repo(root, files):
    root.mkdir()
    for name, body in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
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

    def test_file_local_shadowing_and_module_sites(self):
        root = repo(
            self.d / "modules",
            {
                "one.ts": "function lookup() { return 42; }\nlookup();\n",
                "two.ts": "function lookup() { return 7; }\nfunction query() { return lookup(); }\n",
            },
        )
        cli(self.cfg, "index", "shop", root)
        with session(self.cfg) as c:
            caller = int(re.match(r"#(\d+)", c.call("search", query="query", k=1))[1])
            trace = c.call("trace", id=caller, direction="callees")
            self.assertIn("lookup two.ts:1", trace)
            self.assertNotIn("one.ts", trace)
            results = c.call("search", query="lookup", kind="function", k=20)
            first = int(re.search(r"#(\d+) shop function lookup one\.ts", results)[1])
            self.assertIn(
                "inferred shop:one.ts:2:1",
                c.call("trace", id=first, direction="callers"),
            )

    def test_native_language_smoke(self):
        import sqlite3

        root = repo(
            self.d / "polyglot",
            {
                "r.rs": "pub fn rustEntry() {}\n",
                "c.c": "int cEntry(void) { return 0; }\n",
                "cc.cpp": "int cppEntry() { return 0; }\n",
                "p.py": "def pythonEntry(): pass\n",
                "j.js": "export const jsEntry = () => 1;\n",
                "s.ts": "export function tsEntry(): number { return 2; }\n",
                "ui.tsx": "const viewEntry = () => <div/>;\n",
                "J.java": "class J { void javaEntry() {} }\n",
                "g.go": "package api\nfunc goEntry() {}\n",
            },
        )
        cli(self.cfg, "index", "shop", root)
        with sqlite3.connect(next((self.d / "cache").glob("*/graph.sqlite"))) as c:
            self.assertEqual(
                {
                    r[0]
                    for r in c.execute("select name from docs where name like '%Entry'")
                },
                {
                    p + "Entry"
                    for p in (
                        "rust",
                        "c",
                        "cpp",
                        "python",
                        "js",
                        "ts",
                        "view",
                        "java",
                        "go",
                    )
                },
            )

    def test_incremental_units_and_dependent_rebinding(self):
        import sqlite3

        root = repo(
            self.d / "units",
            {
                "service.py": "def submit():\n    return estimate()\n",
                "tax.py": "def estimate(): return 2\n",
            },
        )

        def index():
            return json.loads(cli(self.cfg, "index", "shop", root))

        self.assertEqual(index()["parsed"], 2)
        self.assertTrue(index()["unchanged"])
        with session(self.cfg) as c:
            caller = int(re.match(r"#(\d+)", c.call("search", query="submit", k=1))[1])

            def links():
                return c.call("trace", id=caller, direction="callees")

            self.assertIn("[inferred shop:service.py:2:12]", links())
            (root / "extra.py").write_text("def estimate(): return 4\n")
            subprocess.run(["git", "add", "extra.py"], cwd=root, check=True)
            self.assertEqual(index()["parsed"], 1)
            self.assertEqual(links(), "No matches")
            (root / "extra.py").unlink()
            r = index()
            self.assertEqual((r["parsed"], r["reused"], r["removed"]), (0, 2, 1))
            self.assertIn("tax.py", links())
            with sqlite3.connect(next((self.d / "cache").glob("*/graph.sqlite"))) as db:

                def tax():
                    return db.execute(
                        "select uid,id from docs where name='estimate'"
                    ).fetchone()

                uid, old = tax()
                (root / "tax.py").write_text(
                    "def other(): pass\ndef estimate(): return 6\n"
                )
                self.assertEqual(index()["updated_nodes"], 2)
                self.assertEqual(uid, tax()[0])
                self.assertNotEqual(old, tax()[1])
                self.assertIn("tax.py:2", links())
                self.assertEqual(c.call("get", ids=[old]), "No matches")
                (root / "tax.py").unlink()
                index()
                self.assertEqual(links(), "No matches")
                self.assertIn("submit", c.call("get", ids=[caller]))
                self.assertFalse(db.execute("pragma foreign_key_check").fetchall())

    def test_remote_builder_and_differential_sync(self):
        projects = [{"id": "shop", "team": "sales", "repo": "sales/shop"}]

        def view(principal):
            return self.config(principal=principal, projects=projects)

        root = repo(
            self.d / "src",
            {"a.py": "def launch(): return load()\n", "b.py": "def load(): return 1\n"},
        )

        def publish(principal, *args):
            return json.loads(
                cli(
                    view(principal),
                    "ci",
                    "--project",
                    "shop",
                    "--root",
                    root,
                    *args,
                )
            )

        self.assertEqual(publish("first")["parsed"], 2)
        self.assertEqual(publish("same")["uploaded_bytes"], 0)
        with session(view("client")) as c:
            c.call("sync")
            i = int(re.match(r"#(\d+)", c.call("search", query="launch", k=1))[1])
            self.assertIn("load b.py", c.call("trace", id=i))
            (root / "b.py").write_text("def fetch(): return 512\n")
            update = publish("second")
            self.assertGreater(update["seed_bytes"], 0)
            self.assertEqual((update["parsed"], update["reused"]), (1, 1))
            self.assertEqual(json.loads(c.call("sync"))[0]["graph"]["updated_nodes"], 1)
            self.assertEqual(c.call("trace", id=i), "No matches")
            self.assertIn("launch", c.call("get", ids=[i]))
            self.assertNotIn("512", c.call("search", query="fetch"))
            richer = publish("third", "--include-source")
            self.assertEqual(richer["parsed"], 2)
            c.call("sync")
            self.assertIn("512", c.call("search", query="fetch"))
            publish("final")
            c.call("sync")
            self.assertNotIn("512", c.call("search", query="fetch"))

    def test_scip_exact_cross_project_and_rejection(self):
        # Minimal real protobuf wire encoding. No compiler or Python package required.
        def field(tag, value):
            value = value.encode() if isinstance(value, str) else value
            assert len(value) < 128
            return bytes([tag * 8 + 2, len(value)]) + value

        def scip(path, body, symbol, location, definition):
            occ = (
                field(1, bytes(location))
                + field(2, symbol)
                + bytes([24, int(definition)])
            )
            return field(2, field(1, path) + field(2, occ) + field(5, body))

        symbol = "scip-test npm pay 1.0 cost()."
        app = "def finish(): return quote()\n"
        pay = "def cost(): return 2\n"
        source = repo(
            self.d / "consumer",
            {"submit.py": app, "collision.py": "def quote(): return 999\n"},
        )
        billing = repo(self.d / "library", {"pay.py": pay})
        use = self.d / "use.scip"
        definition = self.d / "definition.scip"
        use.write_bytes(scip("submit.py", app, symbol, [0, 21, 26], False))
        definition.write_bytes(scip("pay.py", pay, symbol, [0, 4, 8], True))

        def index_app():
            return cli(self.cfg, "index", "shop", source, "--scip", use)

        index_app()
        with session(self.cfg) as c:
            item = int(re.match(r"#(\d+)", c.call("search", query="finish", k=1))[1])

            def links():
                return c.call("trace", id=item, direction="callees")

            self.assertEqual(links(), "No matches")
            cli(self.cfg, "index", "store", billing, "--scip", definition)
            self.assertIn("store function cost", links())
            cli(self.cfg, "index", "payments", billing, "--scip", definition)
            self.assertEqual(links(), "No matches")
            (billing / "pay.py").unlink()
            cli(self.cfg, "index", "store", billing)
            (billing / "pay.py").write_text(pay)
            self.assertIn("scip shop:submit.py:1:22", links())
            self.assertIn("payments function cost", links())
            self.assertNotIn("collision.py", links())
            for path, text in [("../pay.py", app), ("submit.py", "stale")]:
                use.write_bytes(scip(path, text, symbol, [0, 21, 26], False))
                with self.assertRaises(subprocess.CalledProcessError):
                    index_app()
                self.assertIn("payments function cost", links())
            (billing / "pay.py").unlink()
            cli(self.cfg, "index", "payments", billing)
            self.assertEqual(links(), "No matches")

    @unittest.skipUnless(
        os.getenv("TEST_SCIP_TYPESCRIPT"),
        "set TEST_SCIP_TYPESCRIPT to scip-typescript binary",
    )
    def test_typescript_alias(self):
        src = repo(
            self.d / "ts",
            {
                "billing.ts": "export function price() { return 5; }\n",
                "legacy.ts": "export function price() { return 3; }\n",
                "shop.ts": 'import {price as quote} from "./billing";\nexport function checkout() { return quote(); }\n',
                "tsconfig.json": '{"compilerOptions":{"target":"es2020","skipLibCheck":true}}',
                "package.json": '{"name":"x","version":"1.0.0"}',
            },
        )
        output = src / "index.scip"
        subprocess.run(
            [
                os.environ["TEST_SCIP_TYPESCRIPT"],
                "index",
                "--no-progress-bar",
                "--output",
                output,
            ],
            cwd=src,
            check=True,
        )
        projects = [{"id": "shop", "team": "sales", "repo": "sales/shop"}]
        pub = self.config(principal="scip-ci", projects=projects)
        stats = json.loads(cli(pub, "ci", "--project", "shop", "--root", src))
        self.assertEqual(stats["scip_documents"], 3)
        with session(self.config(principal="cons", projects=projects)) as c:
            c.call("sync")
            i = int(re.match(r"#(\d+)", c.call("search", query="checkout", k=1))[1])
            found = c.call("trace", id=i, direction="callees")
            self.assertIn("scip shop:shop.ts:2:37", found)
            self.assertIn("billing.ts", found)
            self.assertNotIn("legacy.ts", found)
            back = c.call(
                "trace", id=int(re.findall(r"#(\d+)", found)[1]), direction="callers"
            )
            self.assertIn("checkout", back)
            self.assertIn("scip shop:shop.ts:2:37", back)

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

    def test_memory_roundtrip_and_retirement(self):
        self.write(
            self.cfg,
            "before",
            [{"id": "d", "kind": "decision", "key": "ship", "text": "Use west."}],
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
            self.assertIn("Déployer", c.call("get", uid="p"))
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
            json.loads(cli(restored, "status"))["projects"][0]["memories"], 1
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
            json.loads(cli(self.cfg, "status"))["projects"][0]["revision"], 9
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
            # Warm the entire candidate window with expiring evidence. No write
            # occurs between searches, so a version counter alone can't refresh it.
            expires = int(time.time()) + 2
            c.call(
                "write",
                batch="ttl",
                rows=[
                    {"id": "v", "text": "obsolete", "expires": expires},
                    {"id": "child", "text": "recalled", "refs": ["v"]},
                    *[
                        {"id": f"old-{i}", "text": "deadline", "expires": expires}
                        for i in range(72)
                    ],
                    {"id": "survivor", "text": "deadline"},
                ],
            )
            self.assertIn("recalled", c.call("get", uid="child"))
            self.assertIn("uid=old-0 ", c.call("search", query="deadline", k=1))
            time.sleep(2.05)
            self.assertEqual("No matches", c.call("get", uid="child"))
            self.assertEqual("No matches", c.call("search", query="recalled"))
            self.assertIn("uid=survivor ", c.call("search", query="deadline", k=1))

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
        self.assertEqual(json.loads(cli(cfg, "status"))["projects"][0]["memories"], 20)
        blocks.with_name("held").rename(blocks)
        pack.write_bytes(b"AMP1\xff")
        fallback = self.config(principal="fallback")
        cli(fallback, "sync")
        self.assertEqual(
            json.loads(cli(fallback, "status"))["projects"][0]["revision"], 20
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
        a = json.loads(
            cli(ci, "ci", "--project", "shop", "--root", root, "--include-source")
        )
        cli(reader, "sync")
        (root / "unit3.py").write_text(
            sources["unit3.py"].replace("render3", "ranger3")
        )
        b = json.loads(
            cli(ci, "ci", "--project", "shop", "--root", root, "--include-source")
        )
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
        self.write(c, "connect", [{"text": "Invoice checks are handled by payments."}])
        weights = {
            row["project"]: row["weight"]
            for row in json.loads(cli(c, "status"))["projects"]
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
        cli(publisher, "ci", "--project", "shop", "--root", root)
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
            cli(
                publisher, "ci", "--project", "shop", "--root", root, "--include-source"
            )
            c.call("sync")
            self.assertIn("830231", c.call("search", query="calculate", k=1))

    def artifacts(self, objects):
        """One session saves an extract. A session on another computer reuses it."""
        saver = self.config(principal="saver", objects=objects)
        reader = self.config(principal="later", objects=objects)
        extract = self.d / "daily.parquet"
        extract.write_bytes(os.urandom(9 << 20))
        table = "bq:acme.logs.events"
        with session(saver, True) as c:
            c.call(
                "save_artifact",
                name="daily-events",
                description="Events per user per day, from the clickstream table.",
                file=str(extract),
                recipe="SELECT user, day, count(*) FROM acme.logs.events GROUP BY 1, 2",
                inputs={table: "1766000000"},
            )
        with session(reader) as c:
            opened = lambda **kw: json.loads(
                c.call("artifact", name="daily-events", **kw)
            )
            listed = json.loads(c.call("artifact"))
            self.assertEqual(listed["artifacts"][0]["name"], "daily-events")
            found = c.call("ask", question="clickstream events per user")
            self.assertIn("artifact/daily-events", found)
            result = opened(inputs={table: "1766000000"})
            self.assertEqual(result["status"], "current")
            path = Path(result["path"])
            self.assertEqual(path.name, "daily.parquet")
            self.assertEqual(path.read_bytes(), extract.read_bytes())
            self.assertEqual(opened()["unchecked"], [table])
            stale = opened(inputs={table: "1766009999"})
            self.assertEqual((stale["status"], stale["changed"]), ("stale", [table]))
            self.assertNotIn("path", stale)
            self.assertIn("GROUP BY", stale["recipe"])
            forced = opened(inputs={table: "1766009999"}, allow_stale=True)
            self.assertEqual(forced["path"], str(path))
            # An edited local copy is never handed out as the original.
            path.write_bytes(b"edited")
            self.assertEqual(Path(opened()["path"]).stat().st_size, 9 << 20)
            self.assertEqual(
                json.loads(c.call("artifact", name="other"))["status"], "missing"
            )
            with self.assertRaises(ValueError):
                c.call("save_artifact", name="x", description="x", uri="bq:x")
            # A rebuilt extract replaces the old one for everyone.
            extract.write_bytes(b"second")
            saved = json.loads(
                cli(
                    saver,
                    "artifact",
                    "save",
                    "daily-events",
                    extract,
                    "-d",
                    "Rebuilt",
                    write=True,
                )
            )
            self.assertTrue(saved["replaced"])
            self.assertEqual(Path(opened()["path"]).read_bytes(), b"second")
        self.assertEqual(
            json.loads(cli(saver, "artifact", "prune", write=True))["deleted"], 0
        )
        return saver, reader

    def test_artifacts(self):
        saver, reader = self.artifacts(self.data["objects"])
        stored = next((self.d / "objects").glob("*/artifacts"))
        before = time.time() - 2 * 86400
        for f in stored.iterdir():
            os.utime(f, (before, before))
        # The first version had two parts and a manifest.
        pruned = json.loads(cli(saver, "artifact", "prune", write=True))
        self.assertEqual(pruned["deleted"], 3)
        self.assertGreater(pruned["bytes"], 9 << 20)
        self.assertEqual(len(list(stored.iterdir())), 2)
        cold = self.config(principal="cold")
        get = ("artifact", "get", "daily-events")
        self.assertIn("path", json.loads(cli(cold, *get)))
        for f in stored.iterdir():
            f.write_bytes(b"damaged")
        with self.assertRaises(subprocess.CalledProcessError):
            cli(self.config(principal="damaged"), *get)

    def test_artifact_limits_and_memory_links(self):
        self.write(
            self.cfg,
            "rule",
            [{"id": "r1", "kind": "decision", "key": "window", "text": "28 days."}],
        )
        with session(self.cfg, True) as c:

            def save(name, **kw):
                return json.loads(
                    c.call("save_artifact", name=name, description="Rollup", **kw)
                )

            def status(name):
                return json.loads(c.call("artifact", name=name))["status"]

            for bad in [
                {},
                {"uri": "bq:a.b", "file": str(self.cfg)},
                {"file": str(self.d / "absent")},
                {"file": "/etc/hostname"},
                {"uri": "bq:a.b", "refs": ["absent"]},
                {"uri": "bq:a.b", "days": 0},
                {"uri": "bq:a.b", "files": ["a.py"]},
            ]:
                with self.assertRaises(ValueError):
                    save("bad", **bad)
            (self.d / "link").symlink_to("/etc/hostname")
            with self.assertRaises(ValueError):
                save("bad", file=str(self.d / "link"))
            with self.assertRaises(ValueError):
                save("../bad", uri="bq:a.b")
            self.assertEqual(status("bad"), "missing")
            view = save("rollup", uri="bq:acme.tmp.rollup", refs=["r1"])
            again = save("rollup", uri="bq:acme.tmp.rollup", refs=["r1"])
            self.assertEqual((again["uid"], again["unchanged"]), (view["uid"], True))
            self.assertEqual(
                json.loads(c.call("artifact", name="rollup"))["uri"],
                "bq:acme.tmp.rollup",
            )
            # Changing the decision retires the result that relied on it.
            c.call(
                "write",
                batch="longer",
                rows=[
                    {
                        "kind": "decision",
                        "key": "window",
                        "expect": "r1",
                        "text": "90 days.",
                    }
                ],
            )
            self.assertEqual(status("rollup"), "missing")
            self.assertIn(
                "expires",
                json.dumps(save("brief", uri="bq:a.b", days=1))
                + c.call("artifact", name="brief"),
            )
            c.call(
                "write",
                batch="own",
                rows=[{"kind": "fact", "key": "artifact/mine", "text": "note"}],
            )
            with self.assertRaises(ValueError):
                save("mine", uri="bq:a.b")

    def test_concurrent_artifact_saves(self):
        clients = [self.config(principal=f"job{i}") for i in range(6)]

        def worker(i):
            return cli(clients[i], "artifact", "save", "shared", "--uri", f"bq:t{i}", "-d", "Run", write=True)  # fmt: skip

        with concurrent.futures.ThreadPoolExecutor(6) as pool:
            self.assertEqual(len(list(pool.map(worker, range(6)))), 6)
        listed = json.loads(cli(self.cfg, "artifact", "list"))
        self.assertEqual(listed["total"], 1)

    def live(self, objects):
        projects = [
            {"id": "shop", "team": "sales", "writable": True},
            {"id": "ledger", "team": "sales", "repo": "sales/ledger"},
        ]
        writer = self.config(principal="writer", objects=objects, projects=projects)
        reader = self.config(principal="reader", objects=objects, projects=projects)
        root = repo(self.d / "ledger", {"a.py": "def settle(): return 1\n"})
        publish = lambda: cli(writer, "ci", "--project", "ledger", "--root", root)
        fast = {"env": {**os.environ, "MEMENTO_SYNC_SECONDS": "1"}}
        publish()
        self.write(writer, "one", [{"text": "zebra rollout is paused"}])
        with session(reader, **fast) as c, session(reader) as slow:
            # The first search of an empty cache already finds everything.
            self.assertIn("zebra", c.call("ask", question="zebra rollout"))
            self.assertIn("settle", c.call("search", query="settle"))
            self.assertIn("zebra", slow.call("search", query="zebra"))
            row = {"kind": "decision", "key": "rollout", "text": "walrus on Friday"}
            self.write(writer, "two", [row])
            (root / "a.py").write_text("def reconcile(): return 1\n")
            publish()
            # The two servers share a cache and its last check, which is recent.
            self.assertNotIn("walrus", slow.call("search", query="walrus"))
            time.sleep(1.1)
            self.assertIn("walrus", c.call("get", key="rollout"))
            self.assertIn("reconcile", c.call("search", query="reconcile"))
            self.assertEqual(c.call("search", query="settle"), "No matches")
            self.assertIn("walrus", slow.call("search", query="walrus"))
            status = json.loads(c.call("status"))
            self.assertAlmostEqual(status["synced"], time.time(), delta=30)
            self.assertNotIn("sync_error", status)
            # Code indexed here is newer than what was published, so it stays.
            (root / "a.py").write_text("def balance(): return 1\n")
            cli(reader, "index", "ledger", root)
            time.sleep(1.1)
            self.assertIn("balance", c.call("search", query="balance"))
            (root / "a.py").write_text("def audit(): return 1\n")
            publish()
            time.sleep(1.1)
            self.assertIn("audit", c.call("search", query="audit"))
        # A command checks too, and the setting turns checks off.
        self.write(writer, "three", [{"text": "ocelot budget is final"}])
        off = {**os.environ, "MEMENTO_SYNC_SECONDS": "0"}
        with patch.dict(os.environ, off):
            self.assertNotIn("ocelot", cli(reader, "ask", "ocelot budget"))
        with patch.dict(os.environ, fast["env"]):
            time.sleep(1.1)
            self.assertIn("ocelot", cli(reader, "ask", "ocelot budget"))

    def test_live(self):
        self.live(self.data["objects"])

    def test_live_reports_damage(self):
        fast = {"env": {**os.environ, "MEMENTO_SYNC_SECONDS": "1"}}
        writer = self.config(principal="writer")
        self.write(writer, "one", [{"text": "zebra rollout is paused"}])
        with session(self.cfg, **fast) as c:
            self.assertIn("zebra", c.call("search", query="zebra"))
            head = next((self.d / "objects").rglob("HEAD"))
            good = head.read_bytes()
            head.write_bytes(b"{}")
            time.sleep(1.1)
            self.assertIn("zebra", c.call("search", query="zebra"))
            status = json.loads(c.call("status"))
            self.assertEqual(
                status["sync_error"], "could not update notes of 1 projects"
            )
            head.write_bytes(good)
            time.sleep(1.1)
            c.call("search", query="zebra")
            self.assertNotIn("sync_error", json.loads(c.call("status")))

    def outage(self, objects, gate):
        fast = {"env": {**os.environ, "MEMENTO_SYNC_SECONDS": "1"}}
        writer = self.config(principal="writer", objects=objects)
        reader = self.config(principal="reader", objects=objects)
        self.write(writer, "one", [{"text": "zebra rollout is paused"}])

        def timed(run):
            start = time.monotonic()
            self.assertIn("zebra", run())
            return time.monotonic() - start

        with session(reader, **fast) as c:
            find = lambda: c.call("search", query="zebra")
            timed(find)
            self.write(writer, "two", [{"text": "walrus rollout is paused"}])
            gate.open = False
            time.sleep(1.1)
            self.assertLess(timed(find), 3)
            time.sleep(1.1)
            # One check is still waiting, so later searches don't wait for it.
            self.assertLess(timed(find), 0.5)
            with patch.dict(os.environ, fast["env"]):
                self.assertLess(timed(lambda: cli(reader, "ask", "zebra")), 4)
            gate.open = True
            gate.drop()
            end = time.monotonic() + 30
            while "walrus" not in c.call("search", query="walrus"):
                self.assertLess(time.monotonic(), end)
                time.sleep(0.2)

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
                "MEMENTO_ENDPOINT_URL": url,
                "AWS_REGION": "us-east-1",
                "AWS_SESSION_TOKEN": "test",
            },
        ):
            boto3.client("s3", endpoint_url=url, region_name="us-east-1").create_bucket(
                Bucket="memento-test"
            )
            self.publication("s3://memento-test/projects")
            self.artifacts("s3://memento-test/results")
            self.live("s3://memento-test/live")
            gate = Gate(srv.get_host_and_port()[1])
            with patch.dict(os.environ, {"MEMENTO_ENDPOINT_URL": gate.url}):
                self.outage("s3://memento-test/outage", gate)

    @unittest.skipUnless(
        os.getenv("TEST_SDK"), "set TEST_SDK=1 with the Python MCP SDK"
    )
    def test_sdk(self):
        from mcp import ClientSession, StdioServerParameters
        from mcp.client.stdio import stdio_client

        async def run():
            config = StdioServerParameters(
                command=str(BIN), args=["-c", str(self.cfg), "mcp"]
            )
            async with stdio_client(config) as (r, w), ClientSession(r, w) as c:
                self.assertEqual((await c.initialize()).serverInfo.name, "memento")
                self.assertIn(
                    "ask", {tool.name for tool in (await c.list_tools()).tools}
                )
                self.assertEqual(
                    (await c.call_tool("search", {"query": "absent"})).content[0].text,
                    "No matches",
                )

        asyncio.run(run())


if __name__ == "__main__":
    unittest.main(verbosity=2)
