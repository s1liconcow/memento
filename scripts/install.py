"""Per-user installation of the Memento skill, hooks and optional MCP server."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from urllib.request import urlopen

SOURCE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SOURCE / "scripts"))
from lifecycle import CONFIG, EVENTS
from memory import MCP_REQUIREMENT
from code_model import (CodeModel, MODEL_DIR, REVISION, TOKENIZER_SHA, WEIGHTS_SHA,
                        checked, runtime_directory)
from latent import Latent

FILES = ("SKILL.md", "agents/openai.yaml", "assets/icon.svg", "references/operations.md",
         "scripts/memory.py", "scripts/objects.py", "scripts/latent.py", "scripts/resident.py",
         "scripts/lifecycle.py", "scripts/mcp_server.py", "scripts/code_model.py")
HOME = Path.home()
STATE = CONFIG / "installed.json"
PROJECTS = CONFIG / "projects.json"
SEARCH_REQUIREMENTS = [
    "numpy==2.2.6" if sys.version_info < (3, 11) else "numpy==2.3.5",
    "scikit-learn==1.7.2" if sys.version_info < (3, 11) else "scikit-learn==1.8.0",
    "tokenizers==0.22.2", "safetensors==0.8.0",
]


def location(variable, default):
    directory = Path(os.environ.get(variable) or HOME / default).expanduser()
    if not directory.is_absolute():
        raise ValueError(f"{variable} must be an absolute directory")
    return directory


def targets():
    # A single shared skill avoids duplicate entries in clients that scan both roots.
    shared = HOME / ".agents/skills/memento"
    claude = location("CLAUDE_CONFIG_DIR", ".claude")
    codex = location("CODEX_HOME", ".codex")
    copilot = location("COPILOT_HOME", ".copilot")
    return {
        "codex": (shared, codex / "hooks.json", codex, ["codex"]),
        "claude": (claude / "skills/memento", claude / "settings.json", claude, ["claude"]),
        "gemini": (shared, HOME / ".gemini/settings.json", HOME / ".gemini", ["gemini"]),
        "cursor": (shared, HOME / ".cursor/hooks.json", HOME / ".cursor", ["cursor", "cursor-agent"]),
        "copilot": (shared, copilot / "hooks/memento.json", copilot, ["copilot"]),
    }


def handlers(harness, folder):
    entries = {}
    for event in EVENTS[harness]:
        command = shlex.join([sys.executable, "-I", "-B", str(folder / "scripts/lifecycle.py"),
                              harness, event])
        if harness == "cursor":
            entry = {"command": command, "timeout": 10}
        elif harness == "copilot":
            entry = {"type": "command", "bash": command, "timeoutSec": 10}
        else:
            handler = {"type": "command", "command": command,
                       "timeout": 10000 if harness == "gemini" else 10}
            if harness == "gemini":
                handler["name"] = "memento-" + event.lower()
            entry = {"hooks": [handler]}
        entries[event] = entry
    return entries


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    if path.is_symlink():
        raise ValueError(f"Refusing to replace symlink {path}")
    if path.exists():
        if not path.is_file():
            raise ValueError(f"Expected a regular file at {path}")
        return path.read_bytes()
    return None


def unique(items):
    result = dict(items)
    if len(result) != len(items):
        raise ValueError("duplicate JSON key")
    return result


def document(path, default):
    raw = read(path)
    if raw is None:
        return default
    try:
        data = json.loads(raw, object_pairs_hook=unique)
        if not isinstance(data, dict):
            raise ValueError("expected JSON object")
        return data
    except ValueError as exc:
        raise ValueError(f"Cannot safely merge {path} ({exc})") from exc


def encode(data):
    return (json.dumps(data, indent=2, ensure_ascii=False, allow_nan=False) + "\n").encode()


def replace(path, data):
    if data is None:
        path.unlink(missing_ok=True)
        return
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as out:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        os.replace(tmp, path)
    finally:
        Path(tmp).unlink(missing_ok=True)


class Plan:
    """Preflight every edit, then replace individual files atomically."""
    def __init__(self):
        self.changes = {}

    def set(self, path, new):
        old = read(path)
        if old != new:
            self.changes[path] = (old, new)

    def apply(self, dry_run):
        if not self.changes:
            print("Already up to date.")
            return
        applied = []
        try:
            for path, (old, new) in self.changes.items():
                if dry_run:
                    print("Would remove" if new is None else "Would write", path)
                    continue
                if read(path) != old:
                    raise ValueError(f"File changed during setup: {path}")
                replace(path, new)
                applied.append(path)
        except BaseException:
            for path in reversed(applied):
                old, new = self.changes[path]
                if read(path) == new:
                    replace(path, old)
            raise


def merge_hooks(plan, path, previous, entries, versioned):
    settings = document(path, {})
    old = previous.get("entries", {})
    ownership = previous or {"created": not path.exists(), "had_hooks": "hooks" in settings,
                             "had_version": "version" in settings, "existing": [], "versioned": versioned}
    hooks = settings.setdefault("hooks", {})
    if not isinstance(hooks, dict):
        raise ValueError(f"Expected a hooks object in {path}")
    if versioned and settings.setdefault("version", 1) != 1:
        raise ValueError(f"Unsupported hooks version in {path}")
    changed = False
    for event in sorted(set(old) | set(entries)):
        if not previous and event in hooks:
            ownership["existing"].append(event)
        group = hooks.setdefault(event, [])
        if not isinstance(group, list):
            raise ValueError(f"Expected an array for {event} in {path}")
        if event in old and group.count(old[event]) > 1:
            raise ValueError(f"Duplicate managed {event} in {path}. Keep a single copy.")
        if old.get(event) == entries.get(event) and group.count(old[event]) == 1:
            continue
        if event in old and old[event] in group:
            group.remove(old[event])
            changed = True
        if event in entries:
            if entries[event] in group:
                raise ValueError(f"Unmanaged duplicate {event} in {path}")
            group.append(entries[event])
            changed = True
        if not group and event not in ownership["existing"]:
            del hooks[event]
    if not hooks and not ownership["had_hooks"]:
        settings.pop("hooks")
    if not entries and versioned and not ownership["had_version"] and not hooks:
        settings.pop("version", None)
    if changed:
        plan.set(path, None if not settings and ownership["created"] else encode(settings))
    return {**ownership, "entries": entries}


def install_files(plan, root, old, remove=False):
    # A normal Python CLI run can leave a bytecode cache after uninstall.
    if root.is_symlink() or (not old and root.exists() and any(
            p.is_symlink() or p.name != "scripts" or not p.is_dir()
            or any(item.name != "__pycache__" for item in p.iterdir()) for p in root.iterdir())):
        raise ValueError(f"Refusing to replace an unmanaged skill at {root}")
    result = {}
    for rel in sorted(set(old) | set(FILES)):
        if Path(rel).is_absolute() or ".." in Path(rel).parts:
            raise ValueError("Invalid installed file name")
        dest = root / rel
        if dest.parent.is_symlink():
            raise ValueError(f"Refusing to replace symlinked directory {dest.parent}")
        before = read(dest)
        if before is not None and sha(before) != old.get(rel):
            raise ValueError(f"Locally modified file, leaving installation unchanged: {dest}")
        data = None if remove or rel not in FILES else (SOURCE / rel).read_bytes()
        plan.set(dest, data)
        if data is not None:
            result[rel] = sha(data)
    return result


def project_path(value):
    root = Path(value or ".").expanduser().resolve(strict=True)
    if not root.is_dir() or root == HOME.resolve() or root == root.parent:
        raise ValueError("Choose a project directory with --project DIR (not home or /)")
    return str(root)


def environment_path(state):
    path = runtime_directory(state)
    managed = state.get("runtime") == path.name or (path.name == "mcp-venv" and state.get("mcp"))
    if path.is_symlink() or (path.exists() and (not managed or not path.is_dir())):
        raise ValueError(f"Refusing to replace an unmanaged environment at {path}")
    return path


def verify_models(directory):
    """Run in the private Python environment. Use only synthetic probe texts."""
    import numpy as np
    code, vectors = CodeModel.fit(["def sum_items(xs): return sum(xs)",
                                   "def open_file(path): return open(path)"], directory)
    text = Latent.fit(["yellow sunflower", "violet garden", "yellow garden"])
    for model, query in [(text, "garden"), (code, "sum items")]:
        restored = Latent.load(model.dump())
        result = restored.encode(query)
        if (not np.isfinite(result).all() or not np.isclose(np.linalg.norm(result), 1)
                or not np.allclose(result, model.encode(query))):
            raise ValueError(f"Verification failed for {model.model_name}")
    if vectors.shape != (2, 128) or not np.isfinite(vectors).all():
        raise ValueError("Invalid code vectors")


def provision_models(runtime):
    destination = runtime / MODEL_DIR
    if destination.is_symlink():
        raise ValueError(f"Refusing to replace symlink {destination}")
    files = {"tokenizer.json": TOKENIZER_SHA, "model.safetensors": WEIGHTS_SHA}
    cached = {name: read(destination / name) for name in files}
    if all(cached[name] is not None and sha(cached[name]) == digest for name, digest in files.items()):
        del cached
        verify_models(destination)
        return
    # Bad downloads and failed smoke tests must never replace existing files.
    with tempfile.TemporaryDirectory(dir=runtime) as tmp:
        stage = Path(tmp)
        changes = Plan()
        for name, digest in files.items():
            path = destination / name
            data = cached[name]
            if data is None or sha(data) != digest:
                source = os.environ.get("MEMENTO_CODE_MODEL")
                if source:
                    data = (Path(source).expanduser() / name).read_bytes()
                else:
                    url = f"https://huggingface.co/minishlab/{MODEL_DIR}/resolve/{REVISION}/{name}"
                    with urlopen(url, timeout=120) as stream:
                        if not stream.url.startswith("https://"):
                            raise ValueError("Expected HTTPS model download")
                        data = stream.read(34 * 1024 * 1024)
                changes.set(path, checked(data, digest, name))
            (stage / name).write_bytes(data)
        verify_models(stage)
        changes.apply(False)


def install_runtime(directory, mcp):
    python = str(directory / "bin/python")
    if not (directory / "pyvenv.cfg").is_file() or not Path(python).is_file():
        base_python = str(Path(sys.executable).resolve())
        subprocess.run([base_python, "-I", "-m", "venv", "--without-pip", str(directory)],
                       check=True, stdin=subprocess.DEVNULL)
    requirements = SEARCH_REQUIREMENTS + ([MCP_REQUIREMENT] if mcp else [])
    uv = shutil.which("uv")
    if uv:
        command = [uv, "--no-config", "pip", "install", "--python", python, *requirements]
    else:
        probe = subprocess.run([python, "-I", "-c", "import pip"], stderr=subprocess.DEVNULL,
                               stdin=subprocess.DEVNULL)
        if probe.returncode:
            try:
                subprocess.run([python, "-I", "-m", "ensurepip", "--upgrade"], check=True,
                               stdin=subprocess.DEVNULL)
            except subprocess.CalledProcessError as exc:
                raise ValueError("Installation needs uv or Python with ensurepip "
                                 "(provided by python3-venv on Debian and Ubuntu).") from exc
        command = [python, "-I", "-m", "pip", "--require-virtualenv", "--disable-pip-version-check",
                   "install", *requirements]
    subprocess.run(command, check=True, cwd=directory, stdin=subprocess.DEVNULL)
    print("Checking local LSA and Potion Code v2. Missing model files will be installed.", flush=True)
    probe = ("import sys; from pathlib import Path; sys.path.insert(0, sys.argv[1]); "
             "from install import provision_models; provision_models(Path(sys.prefix))")
    subprocess.run([python, "-I", "-B", "-c", probe, str(SOURCE / "scripts")],
                   check=True, stdin=subprocess.DEVNULL,
                   env=dict(os.environ, OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1", OMP_NUM_THREADS="1"))
    print("Verified local LSA and Potion Code v2.")


def configure(args):
    plan = Plan()
    state = document(STATE, {"skills": {}, "hooks": {}})
    registry = document(PROJECTS, {"projects": {}})
    projects = registry["projects"]
    if args.disable_project:
        root = project_path(args.disable_project)
        if root not in projects:
            raise ValueError(f"Project is not registered: {root}")
        projects[root]["harnesses"] = []
        plan.set(PROJECTS, encode(registry))
        plan.apply(args.dry_run)
        if not args.dry_run:
            print("Disabled project hooks. Scope and memories retained.")
        return
    if args.uninstall:
        for path, info in state["hooks"].items():
            merge_hooks(plan, Path(path), info, {}, info["versioned"])
        for path, files in state["skills"].items():
            install_files(plan, Path(path), files, remove=True)
        if STATE.exists():
            plan.set(STATE, None)
        for p in projects.values():
            p["harnesses"] = []
        if PROJECTS.exists():
            plan.set(PROJECTS, encode(registry))
        if state.get("runtime") or state.get("mcp"):
            environment = environment_path(state)
            if environment.exists():
                if args.dry_run:
                    print("Would remove private environment and models", environment)
                else:
                    shutil.rmtree(environment)
        plan.apply(args.dry_run)
        if not args.dry_run:
            for path in state["skills"]:
                for child in ("agents", "assets", "references", "scripts", "."):
                    with contextlib.suppress(OSError):
                        (Path(path) / child).rmdir()
            print("Removed managed registrations. Project scopes and memories retained.")
        return

    with sqlite3.connect(":memory:") as db:
        db.execute("CREATE VIRTUAL TABLE probe USING fts5(content)")
    available = targets()
    if args.harness == "auto":
        selected = [name for name, (_, _, folder, bins) in available.items()
                    if folder.is_dir() or any(shutil.which(b) for b in bins)]
    elif args.harness == "all":
        selected = list(available)
    else:
        selected = list(dict.fromkeys(args.harness.split(",")))
    if not selected or set(selected) - set(available):
        raise ValueError("Select --harness " + ",".join(available) + " or --all")
    print("Harnesses:", ", ".join(selected))
    installed = set()
    for name in selected:
        root, path, _, _ = available[name]
        if root not in installed:
            state["skills"][str(root)] = install_files(plan, root, state["skills"].get(str(root), {}))
            installed.add(root)
        if not args.skill_only:
            state["hooks"][str(path)] = merge_hooks(
                plan, path, state["hooks"].get(str(path), {}), handlers(name, root),
                name in ("cursor", "copilot"))
    if not args.skill_only:
        root = project_path(args.project)
        project = projects.setdefault(root, {"scope": args.scope or "project/" + secrets.token_hex(12),
                                             "harnesses": [], "capture": "summary"})
        if args.scope and project["scope"] != args.scope:
            raise ValueError(f"Project already uses scope {project['scope']}. Review {PROJECTS} first.")
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/-]{0,255}", project["scope"]):
            raise ValueError("Use a scope like alice/payments")
        project["harnesses"] = sorted(set(project["harnesses"]) | set(selected))
        if args.capture:
            project["capture"] = args.capture
        plan.set(PROJECTS, encode(registry))
        print("Project:", root, " Scope:", project["scope"], " Capture:", project["capture"])
    environment = environment_path(state)
    state["runtime"] = environment.name
    if args.mcp:
        state["mcp"] = True
    plan.set(STATE, encode(state))
    with contextlib.ExitStack() as rollback:
        if args.dry_run:
            print("Would install and verify local LSA and Potion Code v2 in", environment)
            if state.get("mcp"):
                print("Would install MCP SDK in", environment)
        else:
            if not environment.exists():
                environment.mkdir(mode=0o700, parents=True)
                rollback.callback(shutil.rmtree, environment)
            install_runtime(environment, state.get("mcp"))
        plan.apply(args.dry_run)
        rollback.pop_all()
    if not args.dry_run:
        print("Memento installed. Start a new session in the project.")
        if not args.skill_only and project["capture"] == "summary":
            print("Hooks can retain up to 400 characters from final answers. "
                  "Use --capture explicit to require a staged note.")
        if not args.skill_only and "codex" in selected:
            print("In Codex, review and trust Memento's two commands in /hooks.")
        if args.mcp:
            scope = "principal/project" if args.skill_only else project["scope"]
            script = available[selected[0]][0] / "scripts/memory.py"
            print("MCP launch command:", shlex.join(
                [str(environment / "bin/python"), str(script), "--scope", scope, "mcp"]))


def main():
    parser = argparse.ArgumentParser(description="Install or update the Memento skill, hooks and MCP server.")
    choice = parser.add_mutually_exclusive_group()
    choice.add_argument("--harness", default="auto", help="auto, all, or comma-separated " + ", ".join(EVENTS))
    choice.add_argument("--all", action="store_const", const="all", dest="harness", help="all five harnesses")
    parser.add_argument("--project", metavar="DIR", help="enable hooks here (default: current directory)")
    parser.add_argument("--scope", help="stable principal/project ID (default: random, reused on reinstall)")
    parser.add_argument("--capture", choices=["summary", "explicit"], help="short final excerpt or staged notes only")
    parser.add_argument("--mcp", action="store_true", help="install the optional MCP SDK in a private environment")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--skill-only", "--no-hooks", action="store_true", help="install the skill without adding hooks")
    mode.add_argument("--disable-project", metavar="DIR", help="stop hooks in one project, retain data")
    mode.add_argument("--uninstall", action="store_true", help="remove all managed installs and hooks, retain data")
    parser.add_argument("--dry-run", action="store_true", help="preview without modifying user files")
    args = parser.parse_args()
    if (args.skill_only or args.uninstall or args.disable_project) and (args.project or args.scope or args.capture):
        parser.error("project options apply only when installing hooks")
    if args.uninstall and args.harness not in ("auto", "all"):
        parser.error("--uninstall removes all managed installs, omit --harness")
    if args.mcp and (args.uninstall or args.disable_project):
        parser.error("--mcp applies only when installing or updating Memento")
    os.umask(0o077)
    configure(args)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, sqlite3.Error, subprocess.CalledProcessError, KeyError, TypeError) as exc:
        sys.exit(f"Memento setup failed: {exc}")
