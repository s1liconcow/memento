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
    "SKILL.md": "b32c93868efcd3c82b02ed21268865faa6bc2de4560c6cc01704351f693a3ca6",
    "agents/openai.yaml": "b4359a47cae4c1a3476eec0a958c4ca058275bb499fee3081973ef43a49646f8",
    "assets/icon.svg": "e9301497fa98ef56aaca7ede0857b9a18dc06c34040f0679c609a6bf49b1d38b",
    "references/operations.md": "da829d33b604c7d4055cd1743c00993e4538893632bfa818763e653f4f09c7e7",
    "scripts/install.py": "749e9194b451fc86c9e81261dbf39ca626c567a188dd366a78c776972390ce26",
    "scripts/latent.py": "c18b353fb0ddb97298762b7db114b82cfd3617b77dbca070c58db44fb557395d",
    "scripts/lifecycle.py": "beb12805012518499ebb5b9126ace229ee17ae54129aaa18b5d6b62c580ace46",
    "scripts/memory.py": "fcc91eee7956975ce2b5aa752395e58d6a83f29b1c804c45c0e02558364ff930",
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
