"""Local static code embeddings. Only setup fetches model files."""
import hashlib
import io
import json
import os
from pathlib import Path


REVISION = 'e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b'
TOKENIZER_SHA = '107bbdcbad4bff1d299b7a4c3a2fb17c52890688b7dd0e4c9deab79d3c4f3d45'
WEIGHTS_SHA = '75cf7a6c2171b230ad19b1e7d8e0b1aee86da5a02af8e7cacedd9921d227623c'
MODEL_DIR = 'potion-code-16M-v2'


def runtime_directory(state):
    # Preserve the launch command of existing MCP clients on upgrade.
    legacy = state.get('runtime', 'mcp-venv' if state.get('mcp') else None) == 'mcp-venv'
    return Path.home() / '.config/memento' / ('mcp-venv' if legacy else 'runtime')


def installed_runtime(*, require_mcp=False):
    try:
        state = json.loads((Path.home() / '.config/memento/installed.json').read_bytes())
        if isinstance(state, dict) and state.get('runtime') and (not require_mcp or state.get('mcp')):
            return runtime_directory(state)
    except (OSError, ValueError):
        pass


def model_directory():
    if os.environ.get('MEMENTO_CODE_MODEL'):
        return Path(os.environ['MEMENTO_CODE_MODEL']).expanduser()
    runtime = installed_runtime()
    if runtime:
        return runtime / MODEL_DIR
    return Path.home() / '.local/share/memento-models' / MODEL_DIR


def checked(data, digest, name):
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f'Unexpected SHA-256 for {name}. Use the pinned Potion Code v2 files.')
    return data


class CodeModel:
    model_name = 'potion-code-16M-v2-local-128'

    def __init__(self, tokenizer, basis):
        self.config = checked(tokenizer, TOKENIZER_SHA, 'tokenizer.json')
        try:
            from tokenizers import Tokenizer
        except ImportError:
            raise RuntimeError('Install tokenizers==0.22.2 to search this code index.') from None
        self.tokenizer = Tokenizer.from_str(self.config.decode('utf-8'))
        self.basis = basis
        self.dim = basis.shape[1]

    @classmethod
    def fit(cls, texts, directory):
        import numpy as np
        root = Path(directory).expanduser()
        tokenizer = (root/'tokenizer.json').read_bytes()
        weights = checked((root/'model.safetensors').read_bytes(), WEIGHTS_SHA, 'model.safetensors')
        try:
            from safetensors.numpy import load
        except ImportError:
            raise RuntimeError('Install safetensors to train the code index.') from None
        model = cls(tokenizer, load(weights)['embeddings'].astype(np.float32))
        # Learn a compact subspace from this store's documents alone. Applying
        # the projection to tokens once saves a matrix multiply on every query.
        # Keep only token IDs during fitting. Reuse them after projecting the
        # table so the indexed and incrementally added vectors agree.
        ids = [np.asarray(model.token_ids(text), dtype=np.int32) for text in texts]
        docs = np.stack([model.pool(row) for row in ids])
        axes = np.linalg.eigh(docs.T @ docs)[1][:, -128:]
        # Round before indexing so reloads and incremental writes agree.
        basis = (model.basis @ axes).astype('<f2').astype(np.float32)
        model.basis = basis
        model.dim = basis.shape[1]
        return model, np.stack([model.pool(row) for row in ids])

    def token_ids(self, text):
        return self.tokenizer.encode(text, add_special_tokens=False).ids

    def encode(self, text):
        return self.pool(self.token_ids(text))

    def pool(self, ids):
        import numpy as np
        out = self.basis[ids].sum(axis=0)
        length = np.linalg.norm(out)
        if length > 0:
            out /= length
        return out

    def dump(self):
        import numpy as np
        stream = io.BytesIO()
        np.savez(stream, code_tokenizer=np.frombuffer(self.config, dtype='u1'),
                 basis=self.basis.astype('<f2'))
        return stream.getvalue()

    @classmethod
    def load(cls, data):
        import numpy as np
        return cls(data['code_tokenizer'].tobytes(), data['basis'].astype(np.float32))
