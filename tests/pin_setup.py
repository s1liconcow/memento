"""Update or check the download manifest without touching an installed skill."""
import hashlib
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from install import FILES


def pinned():
    path = ROOT / "setup.sh"
    entries = ["FILES = {"]
    for name in sorted((*FILES, "scripts/install.py")):
        value = hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
        entries.append(f'    "{name}": "{value}",')
    entries.append("}")
    result, matches = re.subn(r"(?ms)^FILES = \{\n.*?^\}$", "\n".join(entries), path.read_text())
    assert matches == 1
    return result


if __name__ == "__main__":
    (ROOT / "setup.sh").write_text(pinned())
