"""Local semantic index. Fit on documents, never questions. No network or pickles."""
import io
import json
import re
import math

WORD = re.compile(r"[^\W_]+", re.UNICODE)
CAMEL = re.compile(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])")
STOP = frozenset("""a about am an and are as at be been being but by can could did do does
for from had has have having he her here hers him his how i if in into is it its just me my of
on or our she so some than that the their them then there these they this those to us was we
were what when where which who whom why will with would you your s t m ve ll re d""".split())


def terms(text):
    tokens = WORD.findall(CAMEL.sub(' ', text).casefold())
    return [t for t in tokens if t not in STOP and len(t) <= 96] or tokens[:8]


class Latent:
    """Low-rank latent semantic analysis with a cheap in-memory query transform."""

    def __init__(self, vocab, basis):
        self.vocab, self.basis = vocab, basis
        self.dim = basis.shape[1] + 1
        self.model_name = self.identity = f"local-lsa-v1-{self.dim}"

    @classmethod
    def fit(cls, texts, dims=128):
        import numpy as np
        # Small scopes have no useful rank to truncate. Use term/document
        # incidence directly until there are enough observations for SVD.
        if not any(terms(text) for text in texts):
            return cls({}, np.zeros((0, 1), dtype='<f4'))
        if len(texts) < 3:
            vocab = {}
            columns = [set(terms(text)) for text in texts]
            for column in columns:
                for term in sorted(column):
                    vocab.setdefault(term, len(vocab))
            basis = np.zeros((len(vocab), len(columns)), dtype='<f4')
            for i, column in enumerate(columns):
                for term in column:
                    basis[vocab[term], i] = 1
            return cls(vocab, basis)
        from sklearn.feature_extraction.text import TfidfVectorizer
        from sklearn.decomposition import TruncatedSVD
        v = TfidfVectorizer(analyzer=terms, dtype=np.float32, sublinear_tf=True,
                            max_features=16000)
        x = v.fit_transform(texts)
        vocab = {k: int(i) for k, i in v.vocabulary_.items()}
        if x.shape[1] < 3:
            return cls(vocab, np.diag(v.idf_).astype('<f4'))
        model = TruncatedSVD(min(dims-1, min(x.shape)-1), random_state=19, n_iter=5)
        model.fit(x)
        return cls(vocab, np.ascontiguousarray(model.components_.T * v.idf_[:, None], dtype='<f4'))

    def encode(self, text):
        import numpy as np
        from collections import Counter
        ids = Counter(self.vocab.get(s) for s in terms(text))
        ids.pop(None, None)
        out = np.zeros(self.dim, np.float32)
        if ids:
            ii = list(ids)
            if len(ii) == sum(ids.values()):
                out[:-1] = self.basis[ii].sum(axis=0)
            else:
                out[:-1] = np.array([1+math.log(c) for c in ids.values()],
                                    np.float32) @ self.basis[ii]
        norm = float(np.linalg.norm(out))
        if norm > 1e-8:
            out /= norm
        else:
            out[-1] = 1
        return out

    def embed(self, texts, timeout_s=None):
        import numpy as np
        return np.array([self.encode(text) for text in texts], dtype=np.float32)

    encode_documents = encode_queries = embed

    def dump(self):
        stream = io.BytesIO()
        import numpy as np
        np.savez_compressed(stream, basis=self.basis,
                            vocab=np.frombuffer(json.dumps(self.vocab).encode(), dtype='u1'))
        return stream.getvalue()

    @classmethod
    def load(cls, payload):
        import numpy as np
        with np.load(io.BytesIO(payload), allow_pickle=False) as data:
            if "code_tokenizer" in data:
                from code_model import CodeModel
                return CodeModel.load(data)
            return cls(json.loads(data["vocab"].tobytes()), data["basis"])
