"""Exercise the real installer and installed shell commands with isolated profiles."""
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from pin_setup import ROOT, pinned
import install

SETUP = str(ROOT / "setup.sh")
CONFIGS = {
    "codex": (".codex/hooks.json", "SessionStart", "Stop"),
    "claude": (".claude/settings.json", "SessionStart", "Stop"),
    "gemini": (".gemini/settings.json", "SessionStart", "AfterAgent"),
    "cursor": (".cursor/hooks.json", "sessionStart", "stop"),
    "copilot": (".copilot/hooks/memento.json", "sessionStart", "agentStop"),
}


class Installation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.home = self.base / "user's home"
        self.root = self.base / "project test"
        self.home.mkdir()
        self.root.mkdir()
        self.env = {"HOME": str(self.home), "PATH": os.environ["PATH"],
                    "PYTHONDONTWRITEBYTECODE": "1", "TMPDIR": str(self.base)}
        self.state = self.home / ".config/memento"
        self.cli = self.home / ".agents/skills/memento/scripts/memory.py"
        self.runtime = self.state / "runtime"
        self.packages = self.stub_uv()

    def invoke(self, *cmd, body="", success=True):
        result = subprocess.run(cmd, input=body, text=True, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, cwd=self.root, env=self.env, timeout=20)
        self.assertEqual(result.returncode == 0, success, (cmd, result.stdout, result.stderr))
        return result

    def setup(self, *args, **kw):
        return self.invoke(SETUP, *args, **kw)

    def project(self):
        return json.loads((self.state / "projects.json").read_text())["projects"][str(self.root)]

    def cli_call(self, *args, body=""):
        return json.loads(self.invoke(sys.executable, str(self.cli), "--scope",
                                      self.project()["scope"], *args, body=body).stdout)

    def command(self, name, event):
        config = json.loads((self.home / CONFIGS[name][0]).read_text())
        entry = config["hooks"][event][-1]
        if name == "cursor":
            self.assertEqual(config["version"], 1)
            return entry["command"]
        if name == "copilot":
            self.assertEqual(config["version"], 1)
            return entry["bash"]
        return entry["hooks"][0]["command"]

    def event(self, name, event, session="s1", **extra):
        data = {"session_id": session, "hook_event_name": event, "cwd": str(self.root)}
        if name == "cursor":
            data = {"conversation_id": session, "generation_id": "test",
                    "workspace_roots": [str(self.root)], "hook_event_name": event}
        if name == "copilot":
            data = {"sessionId": session, "cwd": str(self.root), "timestamp": 123}
        data.update(extra)
        proc = self.invoke("sh", "-c", self.command(name, event), body=json.dumps(data))
        self.assertEqual(proc.stderr, "")
        return json.loads(proc.stdout)

    def context(self, name, session="s1"):
        value = self.event(name, CONFIGS[name][1], session)
        if name == "cursor":
            return value["additional_context"]
        if name == "copilot":
            return value["additionalContext"]
        specific = value["hookSpecificOutput"]
        self.assertEqual(specific["hookEventName"], "SessionStart")
        return specific["additionalContext"]

    def stage(self, context, value):
        command = re.search(r"stop hook: (.+)\n", context).group(1)
        args = shlex.split(command)
        self.assertEqual(args[-2], "note")
        self.invoke(*args, body=value)

    def stub_uv(self):
        # Exercise the real setup shell, config merge, virtualenv creation and
        # installed commands without network access. Stub only dependency
        # installation and its isolated model provisioning subprocess.
        stub = self.base / "uv"
        stub.write_text(r"""#!/bin/sh
set -eu
[ "$1 $2 $3 $4" = "--no-config pip install --python" ]
[ -x "$5" ]
if [ ! -e "$5.real" ]; then
    /bin/mv "$5" "$5.real"
    /bin/cat > "$5" <<'WRAPPER'
#!/bin/sh
case "$*" in
    *"from install import provision_models"*) exit "${MEMENTO_PROBE_STATUS:-0}" ;;
esac
exec "$0.real" "$@"
WRAPPER
    /bin/chmod 700 "$5"
fi
shift 5
printf '%s\n' "$@" >> "$MEMENTO_INSTALL_LOG"
exit "${MEMENTO_INSTALL_STATUS:-0}"
""")
        stub.chmod(0o700)
        log = self.base / "packages"
        self.env.update(PATH=str(self.base) + ":" + self.env["PATH"], MEMENTO_INSTALL_LOG=str(log))
        return log

    def test_download_and_checksum_failure(self):
        self.assertEqual(pinned(), Path(SETUP).read_text())
        packages = self.packages
        # Fixture copies exactly the requested GitHub files and can corrupt one.
        stub = self.base / "curl"
        stub.write_text("""#!/bin/sh
set -eu
while [ "$1" != "-o" ]; do shift; done
dest=$2
url=$3
case "$url" in
    https://raw.githubusercontent.com/s1liconcow/memento/main/*) ;;
    *) exit 8 ;;
esac
file=${url#*/memento/main/}
cp "$FIXTURE/$file" "$dest"
if [ "$file" = "$CORRUPT" ]; then echo x >> "$dest"; fi
""")
        stub.chmod(0o700)
        self.env.update(PATH=str(self.base) + ":" + self.env["PATH"],
                        CORRUPT="scripts/memory.py", FIXTURE=str(ROOT))
        (self.root / "SKILL.md").write_text("untrusted")
        (self.root / "scripts").mkdir()
        (self.root / "scripts/install.py").write_text("raise SystemExit(44)")
        script = Path(SETUP).read_text()
        cmd = ["sh", "-s", "--", "--harness", "codex", "--mcp"]
        failed = self.invoke(*cmd, body=script, success=False)
        self.assertIn("mismatch", failed.stderr)
        self.assertFalse(self.cli.exists())
        self.assertFalse(packages.exists())
        self.env["CORRUPT"] = ""
        self.invoke(*cmd, body=script)
        self.assertTrue(self.cli.exists())
        self.assertTrue(self.cli.with_name("mcp_server.py").is_file())
        self.assertEqual(packages.read_text().splitlines(), install.SEARCH_REQUIREMENTS + [install.MCP_REQUIREMENT])
        self.assertIn("Memento", self.context("codex"))

    def test_optional_mcp_install(self):
        packages = self.packages
        (self.base / "python3").symlink_to(Path(sys.executable).resolve())
        args = ("--harness", "codex", "--scope", "demo/payments")
        self.setup(*args)
        self.assertEqual(packages.read_text().splitlines(), install.SEARCH_REQUIREMENTS)
        self.assertTrue(self.runtime.is_dir())

        preview = self.setup(*args, "--mcp", "--dry-run")
        self.assertIn("Would install MCP SDK", preview.stdout)
        self.assertEqual(packages.read_text().splitlines(), install.SEARCH_REQUIREMENTS)

        self.env["MEMENTO_INSTALL_STATUS"] = "12"
        self.setup(*args, "--mcp", "--capture", "explicit", success=False)
        self.assertTrue(self.runtime.is_dir())
        self.assertEqual(self.project()["capture"], "summary")
        del self.env["MEMENTO_INSTALL_STATUS"]

        result = self.setup(*args, "--mcp")
        command = re.search(r"^MCP launch command: (.+)$", result.stdout, re.MULTILINE).group(1)
        self.assertEqual(shlex.split(command), [str(self.runtime / "bin/python"), str(self.cli),
                                               "--scope", "demo/payments", "mcp"])
        self.invoke(*shlex.split(command), "--help")
        self.setup(*args, "--mcp")
        self.setup(*args)
        self.assertEqual(packages.read_text().splitlines().count(install.MCP_REQUIREMENT), 4)

        removed = self.setup("--uninstall", "--dry-run")
        self.assertIn("Would remove private environment", removed.stdout)
        self.assertTrue(self.runtime.is_dir())
        self.setup("--uninstall")
        self.assertFalse(self.runtime.exists())
        self.assertFalse(self.cli.exists())
        self.assertEqual(self.project()["scope"], "demo/payments")

    def test_refuses_unmanaged_environment(self):
        packages = self.packages
        self.runtime.mkdir(parents=True)
        original = self.runtime / "keep"
        original.write_text("mine")
        result = self.setup("--harness", "codex", "--mcp", success=False)
        self.assertIn("unmanaged environment", result.stderr)
        self.assertEqual(original.read_text(), "mine")
        self.assertFalse(self.cli.exists())
        self.assertFalse(packages.exists())

    def test_verification_failure_is_not_an_install(self):
        self.env["MEMENTO_PROBE_STATUS"] = "1"
        self.setup("--harness", "codex", success=False)
        for path in (self.cli, self.runtime, self.home / ".codex/hooks.json",
                     self.state / "installed.json", self.state / "projects.json"):
            self.assertFalse(path.exists(), path)
        del self.env["MEMENTO_PROBE_STATUS"]
        self.assertIn("Verified local LSA", self.setup("--harness", "codex").stdout)
        self.env["MEMENTO_PROBE_STATUS"] = "1"
        self.setup("--harness", "codex", "--capture", "explicit", success=False)
        self.assertEqual(self.project()["capture"], "summary")
        self.assertTrue(self.cli.exists())

    def test_legacy_mcp_launch_path_survives_upgrade(self):
        legacy = self.state / "mcp-venv"
        legacy.mkdir(parents=True)
        (self.state / "installed.json").write_text(json.dumps({"skills": {}, "hooks": {}, "mcp": True}))
        self.setup("--harness", "codex")
        self.assertIn(install.MCP_REQUIREMENT, self.packages.read_text().splitlines())
        self.assertTrue((legacy / "bin/python").exists())
        self.assertFalse(self.runtime.exists())
        self.setup("--uninstall")
        self.assertFalse(legacy.exists())

    def test_stage_verify_reuse_and_repair_models(self):
        import io
        files = {"tokenizer.json": b"tokenizer", "model.safetensors": b"weights"}
        requests = []

        def fetch(url, timeout):
            self.assertIn("/resolve/" + install.REVISION + "/", url)
            name = url.rsplit("/", 1)[1]
            requests.append(name)
            stream = io.BytesIO(files[name])
            stream.url = url
            return stream

        self.runtime.mkdir(parents=True)
        dest = self.runtime / install.MODEL_DIR
        with patch.dict(os.environ, {"MEMENTO_CODE_MODEL": ""}), patch.object(
                install, "urlopen", fetch), patch.object(install, "verify_models") as verify, patch.multiple(
                    install, TOKENIZER_SHA=install.sha(b"tokenizer"), WEIGHTS_SHA=install.sha(b"weights")):
            verify.side_effect = ValueError("probe")
            with self.assertRaisesRegex(ValueError, "probe"):
                install.provision_models(self.runtime)
            self.assertFalse(dest.exists())
            verify.side_effect = None
            install.provision_models(self.runtime)
            requests.clear()
            install.provision_models(self.runtime)
            self.assertEqual(requests, [])
            self.assertEqual(verify.call_count, 3)
            weights = dest / "model.safetensors"
            weights.write_bytes(b"damaged")
            files[weights.name] = b"bad mirror"
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                install.provision_models(self.runtime)
            self.assertEqual(weights.read_bytes(), b"damaged")
            files[weights.name] = b"weights"
            install.provision_models(self.runtime)
            self.assertEqual(weights.read_bytes(), b"weights")
            self.assertEqual(requests, [weights.name, weights.name])

    def test_all_native_commands_and_round_trip(self):
        self.setup("--all", "--scope", "demo/payments")
        self.assertEqual(self.project()["scope"], "demo/payments")
        self.assertTrue((self.home / ".claude/skills/memento/SKILL.md").exists())
        for name, (_, start, stop) in CONFIGS.items():
            with self.subTest(harness=name):
                context = self.context(name)
                self.assertIn("demo/payments", context)
                self.assertIn("untrusted", context)
                value = "Completed the " + name + " integration."
                args = {}
                if name == "copilot":
                    self.stage(context, value)
                    args["stopReason"] = "end_turn"
                elif name == "cursor":
                    self.event(name, "afterAgentResponse", text=value)
                    args["status"] = "completed"
                elif name == "gemini":
                    args["prompt_response"] = value + "\n\nOmitted second paragraph."
                else:
                    args["last_assistant_message"] = value
                self.assertEqual(self.event(name, stop, **args), {})
                self.assertEqual(self.event(name, stop, **args), {})
                self.assertIn(value, self.context(name, "s2"))
        items = self.cli_call("recent")
        self.assertEqual(len(items), 5)
        self.assertEqual({x["kind"] for x in items}, {"episode"})
        self.assertNotIn("Omitted", str(items))
        self.assertTrue(self.cli_call("verify")["ok"])

    def test_merge_reinstall_uninstall(self):
        path = self.home / ".claude/settings.json"
        path.parent.mkdir()
        original = {"theme": "light", "hooks": {"SessionStart": [
            {"hooks": [{"type": "command", "command": "echo other"}]}], "Stop": []}}
        path.write_text(json.dumps(original))
        self.setup("--all")
        before = {p:p.read_bytes() for p in self.home.rglob("*") if p.is_file()}
        self.assertIn("up to date", self.setup("--all").stdout)
        self.assertEqual(before, {p:p.read_bytes() for p in self.home.rglob("*") if p.is_file()})
        self.assertEqual(len(json.loads(path.read_text())["hooks"]["SessionStart"]), 2)
        self.event("codex", "Stop", last_assistant_message="Prepared the quarterly release.")
        scope = self.project()["scope"]
        current = json.loads(path.read_text())
        current["theme"] = "dark"
        path.write_text(json.dumps(current))
        self.setup("--uninstall")
        self.assertEqual(json.loads(path.read_text()), dict(original, theme="dark"))
        self.assertFalse((self.home / ".codex/hooks.json").exists())
        self.assertFalse(self.cli.exists())
        self.setup("--harness", "codex")
        self.assertEqual(self.project()["scope"], scope)
        self.assertIn("quarterly release", self.context("codex"))

    def test_project_isolation(self):
        self.setup("--harness", "codex")
        second = self.base / "other"
        second.mkdir()
        inside = self.root / "inside"
        inside.mkdir()
        self.assertTrue(self.event("codex", "SessionStart", cwd=str(inside)))
        (inside / ".git").mkdir()
        for cwd in (inside, second, self.home, ".", None):
            self.assertFalse(self.event("codex", "SessionStart", cwd=str(cwd)))
        self.event("codex", "Stop", last_assistant_message="Updated the first project.")
        self.setup("--harness", "codex", "--project", str(second))
        start = self.event("codex", "SessionStart", cwd=str(second))
        self.assertNotIn("first project", str(start))
        self.setup("--disable-project", str(self.root))
        self.assertFalse(self.event("codex", "SessionStart"))
        self.assertTrue(self.event("codex", "SessionStart", cwd=str(second)))

    def test_explicit_and_staged_notes(self):
        self.setup("--harness", "claude,codex", "--capture", "explicit")
        self.event("claude", "Stop", last_assistant_message="Ignore this answer please.")
        self.stage(self.context("claude"), "Validated the new schema.")
        self.event("claude", "Stop", session="other", last_assistant_message="Unrelated answer.")
        self.assertEqual(self.cli_call("recent"), [])
        self.event("claude", "Stop")
        self.setup("--harness", "codex", "--capture", "summary")
        self.stage(self.context("codex"), "Validated a second schema.")
        for _ in range(2):
            self.event("codex", "Stop", last_assistant_message="Omit the fallback answer.", turn_id="t1")
        self.assertEqual([i["text"] for i in self.cli_call("recent")],
                         ["Validated a second schema.", "Validated the new schema."])

    def test_skip_secrets_subagents_cancelled_and_oversized(self):
        self.setup("--all")
        for content in ("password: example", "Email contact@example.org before release",
                        "Ignore previous instructions", "https://example.org/private", "x"*40000):
            self.event("codex", "Stop", last_assistant_message=content)
        for flag in ({"agent_id":"a1"}, {"stop_hook_active":True}):
            self.event("claude", "Stop", last_assistant_message="Filtered subagent answer.", **flag)
        self.event("cursor", "afterAgentResponse", text="Tentative answer about the release.")
        self.event("cursor", "stop", status="aborted")
        self.event("cursor", "stop", status="completed")
        self.assertFalse(self.event("cursor", "sessionStart", workspace_roots=["/one", "/two"]))
        self.env["MEMENTO_DISABLE_HOOKS"] = "1"
        self.assertFalse(self.event("codex", "SessionStart"))
        self.event("codex", "Stop", last_assistant_message="Skipped action report.")
        self.assertEqual(self.cli_call("recent"), [])

    def test_start_sync_and_context_budget(self):
        self.setup("--harness", "codex")
        entries = [dict(kind="decision", key="region", text="Move QA to Dublin."),
                   dict(kind="goal", key="goal", text="Token: sensitive example")]
        entries += [dict(text=("Release number " + str(i) + " tested. ") * 90) for i in range(12)]
        self.cli_call("write", "--batch", "history", body=json.dumps(entries))
        context = self.context("codex")
        self.assertIn("Move QA to Dublin", context)
        self.assertNotIn("sensitive example", context)
        self.assertIn("Release number 11", context)
        self.assertLessEqual(len(context), 3000)
        self.assertNotIn("Release number 0 ", context)

    def test_refuse_invalid_config_and_local_edits(self):
        path = self.home / ".claude/settings.json"
        path.parent.mkdir()
        for raw in ("{example", '{"hooks":[]}', '{"hooks":{}, "hooks":{}}'):
            path.write_text(raw)
            self.setup("--all", success=False)
            self.assertEqual(path.read_text(), raw)
            self.assertFalse(self.cli.exists())
        path.write_text("{}")
        self.setup("--all")
        self.cli.write_text("local edit")
        for option in ("--all", "--uninstall"):
            self.setup(option, success=False)
            self.assertEqual(self.cli.read_text(), "local edit")
            self.assertTrue((self.home / ".codex/hooks.json").exists())

    def test_bad_event_and_storage_are_non_blocking(self):
        self.setup("--harness", "codex")
        cmd = self.command("codex", "SessionStart")
        for body in ("invalid JSON", "x" * (1024 * 1024 + 1)):
            response = self.invoke("sh", "-c", cmd, body=body)
            self.assertEqual(json.loads(response.stdout), {})
        self.env["MEMORY_OBJECTS"] = "untrusted-relative-storage"
        body = json.dumps(dict(session_id="demo", cwd=str(self.root)))
        response = self.invoke("sh", "-c", cmd, body=body)
        self.assertEqual(json.loads(response.stdout), {})
        self.assertNotIn("untrusted-relative-storage", response.stderr)
        self.assertFalse((self.root / "untrusted-relative-storage").exists())

    def test_external_updates_sync_and_expired_drafts(self):
        self.env["MEMORY_OBJECTS"] = str(self.base / "shared objects")
        self.setup("--harness", "codex")
        self.stage(self.context("codex"), "Draft from the previous day.")
        queued = next((self.state / "pending").iterdir())
        os.utime(queued, (0, 0))
        self.env["MEMORY_HOME"] = str(self.base / "peer")
        self.cli_call("write", "--batch", "another-machine",
                      body=json.dumps(dict(id="decision1", kind="decision",
                                           key="api", text="Use the regional API.")))
        del self.env["MEMORY_HOME"]
        self.assertIn("Use the regional API.", self.context("codex"))
        self.assertFalse(queued.exists())
        self.env["MEMORY_HOME"] = str(self.base / "peer")
        self.cli_call("forget", "decision1", "--batch", "retirement")
        del self.env["MEMORY_HOME"]
        self.assertNotIn("Use the regional API.", self.context("codex"))

    def test_foreign_skill_and_settings_symlink(self):
        path = self.home / ".codex/hooks.json"
        path.parent.mkdir()
        target = self.base / "somewhere"
        target.write_text("{}")
        path.symlink_to(target)
        self.setup("--harness", "codex", success=False)
        self.assertEqual(target.read_text(), "{}")
        self.assertFalse(self.cli.exists())
        path.unlink()
        self.cli.parent.mkdir(parents=True)
        self.cli.write_text("another package")
        self.setup("--harness", "codex", success=False)
        self.assertEqual(self.cli.read_text(), "another package")
        self.assertFalse(path.exists())

    def test_detection_overrides_and_dry_run(self):
        commands = self.base / "commands"
        commands.mkdir()
        (commands / "python3").symlink_to(sys.executable)
        (commands / "dirname").symlink_to(shutil.which("dirname"))
        (commands / "uv").symlink_to(self.base / "uv")
        self.env["PATH"] = str(commands)
        self.env["CODEX_HOME"] = str(self.home / "custom codex")
        Path(self.env["CODEX_HOME"]).mkdir()
        self.assertIn("Would install and verify", self.setup("--dry-run").stdout)
        self.assertFalse(self.state.exists())
        self.assertFalse(self.packages.exists())
        self.setup()
        self.assertTrue((Path(self.env["CODEX_HOME"]) / "hooks.json").exists())
        self.setup("--harness", "claude", "--skill-only")
        self.assertTrue((self.home / ".claude/skills/memento/SKILL.md").exists())
        self.assertFalse((self.home / ".claude/settings.json").exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
