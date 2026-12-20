#!/bin/sh
# From a checkout run ./setup.sh. Standalone and piped copies fetch verified files.
set -eu
umask 077
command -v python3 >/dev/null 2>&1 || { echo "Memento requires Python 3.10+ with SQLite FTS5." >&2; exit 1; }
python3 -I -c 'import sys; sys.exit(0 if sys.version_info >= (3, 10) else "Memento requires Python 3.10+")'
case "$0" in
    */setup.sh|setup.sh)
        here=$(CDPATH= cd -P "$(dirname "$0")" && pwd)
        if [ -f "$here/scripts/install.py" ] && [ -f "$here/SKILL.md" ]; then
            exec python3 -I -B "$here/scripts/install.py" "$@"
        fi
        ;;
esac

# Do not execute files from $PWD when this script is piped to sh.
exec python3 -I -B - "$@" <<'PY'
from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

# Regenerate this manifest with python3 tests/pin_setup.py after runtime changes.
FILES = {
    "SKILL.md": "dd05400dc370957eee451c7b39d62310eee29ede7ee7c360b8d0d24a9faf4ab1",
    "agents/openai.yaml": "b4359a47cae4c1a3476eec0a958c4ca058275bb499fee3081973ef43a49646f8",
    "assets/icon.svg": "e9301497fa98ef56aaca7ede0857b9a18dc06c34040f0679c609a6bf49b1d38b",
    "references/operations.md": "16637eca931a69b6329e09c390176d3cb28c2e4e274dad233fa71bd5a55d9563",
    "scripts/code_model.py": "4b6291d417845134d0c77add2e9f25a2f50e9ac3a144ab601fa7774f044b88c7",
    "scripts/install.py": "62e45d16003533d7611eeab24bb69b931ef14756e93dc43300ef817c0db8f752",
    "scripts/latent.py": "1dd20b47bded37809b0161de835b2bb13fb25779b7ffd121f5e8f046eddaa9ef",
    "scripts/lifecycle.py": "beb12805012518499ebb5b9126ace229ee17ae54129aaa18b5d6b62c580ace46",
    "scripts/mcp_server.py": "0a9edc527b430810e1a23fac87f5396f9bc54472564027c5fce519b50976e442",
    "scripts/memory.py": "8aea4f06d913d726c0d858046becb3574d1f97b9c232daac9e99c8923a7d705a",
    "scripts/objects.py": "c07a14f5f4ff5f02e4e33530f672c4e0fd730f751c78094bed5e001beda985c0",
    "scripts/resident.py": "232f047a8a1ce2ca6ddde7b708e042f80f3cf03f671c30b42f4e411d170c5af5",
}
REF = os.environ.get("MEMENTO_REF", "main")
if REF != "main" and not re.fullmatch("[a-fA-F0-9]{40}", REF):
    sys.exit("MEMENTO_REF must be main or a full commit ID.")


def download(item):
    rel, expected = item
    path = directory / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    url = "https://raw.githubusercontent.com/s1liconcow/memento/" + REF + "/" + rel
    subprocess.run(["curl", "-q", "--proto", "=https", "-fsS", "--max-time", "30",
                    "--max-filesize", "1048576", "--retry", "2", "-o", str(path), url],
                   check=True, stdin=subprocess.DEVNULL)
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise ValueError("SHA-256 mismatch for " + rel + ". Fetch a matching setup.sh and revision.")


try:
    with tempfile.TemporaryDirectory(prefix="memento-setup-") as tmp:
        directory = Path(tmp).resolve()
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(download, FILES.items()))
        status = subprocess.call([sys.executable, "-I", "-B", str(directory / "scripts/install.py"),
                                  *sys.argv[1:]], stdin=subprocess.DEVNULL)
        sys.exit(status)
except (OSError, ValueError, subprocess.CalledProcessError) as exc:
    sys.exit(f"Memento download failed: {exc}")
PY
