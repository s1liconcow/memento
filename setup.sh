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
    "SKILL.md": "22a2df8ea0a08def6772fea7f5d82a88e15fc3df42d63389ffdc06d8d7b7dcc9",
    "agents/openai.yaml": "b4359a47cae4c1a3476eec0a958c4ca058275bb499fee3081973ef43a49646f8",
    "assets/icon.svg": "e9301497fa98ef56aaca7ede0857b9a18dc06c34040f0679c609a6bf49b1d38b",
    "references/operations.md": "f92fcbe2f0d5f8d1d37d1843b26758a2ceb46b61cf102a34d384d30f30dc39e3",
    "scripts/install.py": "439098ffd08e38faee8c3b8386bc57b3306fb0eb53abd245155e4b4b919c8f99",
    "scripts/latent.py": "c18b353fb0ddb97298762b7db114b82cfd3617b77dbca070c58db44fb557395d",
    "scripts/lifecycle.py": "beb12805012518499ebb5b9126ace229ee17ae54129aaa18b5d6b62c580ace46",
    "scripts/mcp_server.py": "0a9edc527b430810e1a23fac87f5396f9bc54472564027c5fce519b50976e442",
    "scripts/memory.py": "613ca9edd35ce83ccfd182bd3491720cbd7207df2e4a6b091eb8ecde31c24c27",
    "scripts/objects.py": "c07a14f5f4ff5f02e4e33530f672c4e0fd730f751c78094bed5e001beda985c0",
    "scripts/resident.py": "593bfaf16fab9b5055cf6f86136fe69d4ca69918b4bd163b23a9c0fb4b7e991f",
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
