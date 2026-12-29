"""Black-box tests for fresh checkouts. Never touch the user's actual home."""

import json
import os
import subprocess
import tempfile
import time
import tomllib
import unittest
from pathlib import Path

from client import BIN, session
from integration import repo


class Product(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.env = {
            "PATH": os.environ["PATH"],
            "HOME": str(self.home),
            "GIT_CONFIG_NOSYSTEM": "1",
            "AWS_EC2_METADATA_DISABLED": "true",
        }
        self.identity = repo(
            self.home / "identity",
            {
                "session.ts": "export function verifySession(token: string) {\n  return checkAudience(token) && !isExpired(token);\n}"
            },
        )
        self.checkout = repo(
            self.home / "checkout",
            {
                "gateway.ts": "import { verifySession } from '@acme/identity';\nexport function authenticate(request: Request) {\n  return verifySession(request.cookies.session);\n}"
            },
        )

    def run_cli(self, cwd, *args, fail=False):
        p = subprocess.run(
            [BIN, *args],
            check=False,
            cwd=cwd,
            env=self.env,
            capture_output=True,
            text=True,
            timeout=60,
        )
        if fail:
            self.assertNotEqual(p.returncode, 0)
            return p.stderr
        self.assertEqual(p.returncode, 0, p.stderr)
        if "ask" in args:
            return p.stdout.rstrip()
        return json.loads(p.stdout)

    def test_fresh_repository_and_git_identity(self):
        new = repo(self.home / "new", {})
        subprocess.run(
            ["git", "remote", "add", "origin", "git@github.com:acme/nimbus.git"],
            cwd=new,
            check=True,
        )
        self.assertEqual(self.run_cli(new, "setup")["project"], "nimbus")
        status = self.run_cli(new, "status")
        self.assertEqual(status["org"], "acme")
        self.assertEqual(status["projects"][0]["nodes"], 0)
        uid = self.run_cli(new, "remember", "Support lunar settlements.")["ids"][0]
        self.assertIn("lunar", self.run_cli(new, "ask", "settlements"))
        self.run_cli(new, "forget", uid)
        created = self.run_cli(
            new, "remember", "Support lunar settlements.", "--batch", "next"
        )
        self.assertFalse(created["replay"])
        (new / "lib.rs").write_text("fn lunar_settlement() {}")
        subprocess.run(["git", "add", "lib.rs"], cwd=new, check=True)
        self.assertIn("lib.rs", self.run_cli(new, "ask", "lunar_settlement"))

    def test_shared_store_keeps_long_sessions_current(self):
        store = self.home / "team-store"
        self.run_cli(self.checkout, "setup", "--store", store, "--allow-write")
        self.env["MEMENTO_SYNC_SECONDS"] = "1"
        with session(cwd=self.checkout, env=self.env) as c:
            self.assertEqual(c.call("search", query="refundOrder"), "No matches")
            (self.checkout / "refund.ts").write_text(
                "export function refundOrder() { return 1; }"
            )
            subprocess.run(["git", "add", "-A"], cwd=self.checkout, check=True)
            time.sleep(1.1)
            self.assertIn("refund.ts", c.call("search", query="refundOrder"))
            self.assertIn("synced", json.loads(c.call("status")))
        # A private store has nothing to check.
        self.run_cli(self.identity, "setup")
        self.assertNotIn("synced", self.run_cli(self.identity, "status"))

    def test_setup_preserves_settings(self):
        for path in [".codex", ".claude", ".cursor", ".copilot", ".gemini"]:
            (self.home / path).mkdir()
        codex = self.home / ".codex/config.toml"
        codex.write_text('model = "preserved"\n')
        cursor = self.home / ".cursor/mcp.json"
        cursor.write_text('{"mcpServers":{"other":{"command":"kept"}}}')
        args = ("--home", self.home / "data", "setup")
        first = self.run_cli(self.checkout, *args)
        self.assertEqual(
            set(first["harnesses"]), {"codex", "claude", "copilot", "gemini", "cursor"}
        )
        self.assertEqual(set(first["harnesses"].values()), {"installed"})
        settings = tomllib.loads(codex.read_text())
        self.assertEqual(settings["model"], "preserved")
        self.assertEqual(
            settings["mcp_servers"]["memento"]["args"],
            ["--home", str(self.home / "data"), "mcp"],
        )
        self.assertEqual(
            json.loads(cursor.read_text())["mcpServers"]["other"]["command"], "kept"
        )
        original = cursor.read_text()
        self.assertEqual(
            set(self.run_cli(self.checkout, *args)["harnesses"].values()), {"ready"}
        )
        self.assertTrue(self.run_cli(self.checkout, *args[:-1], "doctor")["ok"])
        self.assertEqual(cursor.read_text(), original)
        self.assertEqual(len(list((self.home / "data/backups").iterdir())), 2)
        cursor.write_text('{"mcpServers":{"memento":{"command":"foreign"}}}')
        codex.write_text("not valid TOML")
        result = self.run_cli(self.checkout, *args)
        for key in ["codex", "cursor"]:
            self.assertIn("left unchanged", result["harnesses"][key])
        self.assertIn("foreign", cursor.read_text())
        self.assertEqual(codex.read_text(), "not valid TOML")

    def test_ask_shared_code_and_memory(self):
        self.assertIn("enrolled", self.run_cli(self.checkout, "mcp", fail=True))
        self.run_cli(self.identity, "setup", "--team", "foundation")
        self.run_cli(
            self.identity,
            "remember",
            "Checkout must reject expired sessions before checking account access.",
            "--key",
            "auth.policy",
            "--source",
            "ADR-17",
        )
        self.run_cli(self.checkout, "setup", "--team", "orders")
        info = self.run_cli(self.checkout, "status")
        self.assertEqual(info["projects"][0]["related"][0]["reason"], "import")
        self.assertEqual(
            info["projects"][1]["related"][0]["reason"], "memory names project"
        )
        q = "How does authentication work?"
        answer = self.run_cli(self.checkout, "ask", q)
        for needle in ["ADR-17", "gateway.ts:2", "session.ts:1", "verifySession"]:
            self.assertIn(needle, answer)
        with session(cwd=self.checkout, env=self.env) as c:
            self.assertEqual(c.call("ask", question=q), answer)
            (self.checkout / "gateway.ts").write_text(
                "export function newPayments() {return true;}"
            )
            c.call("sync", project="checkout")
            self.assertIn("newPayments", c.call("ask", question="newPayments"))
            self.assertEqual(json.loads(c.call("status"))["projects"][0]["related"], [])

    def test_long_issue_file_hints_and_budget(self):
        service = repo(
            self.home / "freight",
            {
                "shipping.py": "def courierRates(): return 7",
                "settings/rates.yaml": "courierRates: 7",
                "settings/example.toml": "default = 7",
                "other/example.toml": "default = 5",
            },
        )
        self.run_cli(service, "setup")
        question = (
            "Bug report: courierRates ignores shipping settings when booking freight. "
            "The operator must be able to choose the price list that applies at "
            "checkout even when several warehouses are open at the same time.\n"
            "- Apply `courierRates` to the shipping calculation for each order."
        )
        text = self.run_cli(service, "ask", question)
        self.assertIn("shipping.py", text)
        names = self.run_cli(service, "ask", question + " Expose `courier()`.")
        self.assertIn("Request mentions courier()", names)
        self.assertIn("is courierRates()", names)
        exact = self.run_cli(service, "ask", question + " Use `courierRates()`.")
        self.assertNotIn("Similar definition", exact)
        self.assertIn("settings/example.toml", text)
        self.assertNotIn("other/example.toml", text)
        self.assertEqual(
            sum(
                line.lstrip("~") == "freight settings/example.toml"
                for line in text.splitlines()
            ),
            1,
        )
        with session(cwd=service, env=self.env) as c:
            self.assertEqual(c.call("ask", question=question), text)
            short = c.call("ask", question=question, tokens=64)
            self.assertLess(len(short), len(text))
            self.assertEqual(
                short, self.run_cli(service, "ask", question, "--tokens", "64")
            )

    def test_artifact_follows_checkout_files(self):
        jobs = repo(self.home / "jobs", {"daily.sql": "SELECT 1", "main.py": "x = 1"})
        self.run_cli(jobs, "setup")
        (jobs / "out.csv").write_text("day,total\n1,2\n")
        self.run_cli(
            jobs,
            "artifact",
            "save",
            "daily",
            "out.csv",
            "-d",
            "Daily totals",
            "--recipe-file",
            "daily.sql",
            "--depends-on",
            "daily.sql",
        )
        get = lambda *a: self.run_cli(jobs, "artifact", "get", "daily", *a)
        result = get()
        self.assertEqual((result["status"], result["recipe"]), ("current", "SELECT 1"))
        self.assertIn("day,total", Path(result["path"]).read_text())
        (jobs / "daily.sql").write_text("SELECT 2")
        self.assertEqual(get()["changed"], ["daily.sql"])
        self.assertIn("path", get("--allow-stale"))
        (jobs / "daily.sql").unlink()
        self.assertEqual(get()["status"], "stale")

    def test_memory_only_and_retirement(self):
        other = repo(self.home / "dashboard", {"main.py": "def display(): pass\n"})
        self.run_cli(other, "setup")
        self.run_cli(self.identity, "setup")
        self.run_cli(
            other, "remember", "Reservoir credentials support nocturnal dispatch."
        )
        data = self.run_cli(
            self.identity,
            "remember",
            "Nocturnal reservoir dispatch uses the backup key.",
        )
        rel = lambda: self.run_cli(self.identity, "status")["projects"][0]["related"]
        self.assertEqual(rel()[0]["project"], "dashboard")
        self.run_cli(self.identity, "forget", data["ids"][0])
        self.assertEqual(rel(), [])
        self.run_cli(self.checkout, "setup", "--org", "elsewhere")
        self.assertEqual(self.run_cli(self.checkout, "status")["total"], 1)
        self.assertNotIn(
            "reservoir", self.run_cli(self.checkout, "ask", "reservoir").lower()
        )

    def discovery(self, store):
        self.run_cli(self.identity, "ci", "--store", store, "--team", "foundation")
        self.run_cli(self.identity, "setup", "--store", store, "--allow-write")
        self.run_cli(
            self.identity,
            "remember",
            "Session verification requires a matching audience.",
            "--source",
            "ADR-21",
        )
        self.env["MEMENTO_HOME"] = str(self.home / "reader")
        self.run_cli(self.checkout, "setup", "--store", store)
        status = self.run_cli(self.checkout, "status")
        self.assertFalse(status["write"])
        self.assertEqual(status["total"], 2)
        self.assertEqual(status["projects"][0]["related"][0]["project"], "identity")
        with session(cwd=self.checkout, env=self.env) as c:
            names = {item["name"] for item in c.send("tools/list", {})["tools"]}
            self.assertNotIn("remember", names)
            answer = c.call("ask", question="How does authentication work?")
            self.assertIn("ADR-21", answer)
            self.assertIn("verifySession", answer)
            self.assertNotIn("checkAudience", answer)
        self.run_cli(self.checkout, "remember", "hello", fail=True)
        third = repo(self.home / "billing", {"cost.py": "def fee(): return 1\n"})
        self.run_cli(third, "ci", "--store", store, "--team", "finance")
        self.run_cli(self.checkout, "sync")
        self.assertEqual(self.run_cli(self.checkout, "status")["total"], 3)

    def test_local_catalog(self):
        self.discovery(str(self.home / "share"))

    @unittest.skipUnless(os.getenv("TEST_MOTO"), "set TEST_MOTO=1 with moto[server]")
    def test_s3_catalog(self):
        import boto3
        from moto.server import ThreadedMotoServer

        server = ThreadedMotoServer(ip_address="127.0.0.1", port=0, verbose=False)
        server.start()
        self.addCleanup(server.stop)
        url = "http://127.0.0.1:" + str(server.get_host_and_port()[1])
        self.env.update(
            AWS_ACCESS_KEY_ID="test",
            AWS_SECRET_ACCESS_KEY="test",
            MEMENTO_ENDPOINT_URL=url,
            AWS_REGION="us-east-1",
        )
        boto3.client(
            "s3",
            endpoint_url=url,
            region_name="us-east-1",
            aws_access_key_id="test",
            aws_secret_access_key="test",
        ).create_bucket(Bucket="memento-test")
        self.discovery("s3://memento-test/engineering")


if __name__ == "__main__":
    unittest.main()
