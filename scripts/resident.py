"""Read-optimized mirror of the current SQLite snapshot, invalidated on change."""
from collections import Counter, defaultdict
from math import log
import re
import json
import unicodedata
from latent import terms
from code_model import CodeModel


def stem(t):
    # A conservative English inflection map. Preserve identifiers and numbers.
    if not t.isascii():
        t = ''.join(c for c in unicodedata.normalize('NFD', t) if not unicodedata.combining(c))
    if len(t) < 4 or not t.isascii() or not t.isalpha():
        return t
    if t.endswith('ies') and len(t) > 4:
        return t[:-3]+'y'
    if t.endswith(('sses', 'shes', 'ches', 'xes', 'zes')):
        return t[:-2]
    if t.endswith('s') and not t.endswith(('ss', 'us', 'is', 'ous')):
        t = t[:-1]
    if len(t) > 5 and t.endswith(('ing', 'ed')):
        t = t[:-3] if t.endswith('ing') else t[:-2]
        if len(t) > 2 and t[-1] == t[-2] and t[-1] not in 'slz':
            t = t[:-1]
    if len(t) > 3 and t.endswith('e'):
        t = t[:-1]
    return t


DEFINITION = re.compile(r"\s*(?:async )?(?:def|class|func|function|fn)\s+([\w.]+)")

LANGUAGE = re.compile(r"\s*(?:async )?(def|func|function|fn)\s")
LANGUAGE_NAMES = {"def": "python", "func": "go", "function": "javascript", "fn": "rust"}
DOCSTRING = re.compile(r""":\s*[ru]?("{3}|'{3})(.*?)\1""", re.S | re.I)

# Index related spellings once, without branching out to new queries at search time.
ALIASES = defaultdict(set)
for group in (
    "int integer", "str string text", "num number", "char character", "dict dictionary mapping",
    "bool boolean", "obj object", "arr array", "list sequence", "item element", "idx index",
    "var variable", "func function method callable", "arg argument parameter param", "val value",
    "len length size", "img image", "dir directory folder", "file filename", "path filepath",
    "numpy np ndarray", "dataframe pandas df", "datetime timestamp", "db database", "url uri",
    "msg message", "cfg config configuration", "regexp regex", "err error exception",
    "doc document", "env environment", "lib library", "pkg package", "attr attribute",
    "max maximum largest greatest highest", "min minimum smallest lowest", "avg average mean",
    "cmp compare", "diff difference", "iter iterator iterable", "convert transform cast",
    "read load", "write save", "remove delete drop", "create make build generate", "add append insert",
    "unique distinct", "repeat duplicate", "find search", "match compare equal",
    "check test validate detect determine whether", "join concatenate concat combine merge",
    "iterate loop traverse", "replace substitute", "split separate", "reverse invert",
    "first head", "last tail", "count number", "compute calculate", "rand random",
    "parse read", "print display show", "run execute", "filter select",
    "fetch get", "sort order",
):
    variants = set(map(stem, group.split()))
    for word in variants:
        ALIASES[word].update(variants - {word})


def code_weights(text, name, key):
    tokens = Counter(map(stem, terms(text)))
    length = sum(tokens.values())
    # Treat the name and leading Python docstring as a short description. Works
    # with both source files and snippets where newlines have been flattened.
    for field in (name, key):
        if field:
            for t in map(stem, terms(field)):
                tokens[t] += 2
    doc = DOCSTRING.search(text) if name else None
    if doc:
        for t in map(stem, terms(doc[2])):
            tokens[t] += 2
    # Do not recursively expand aliases or charge their length to the document.
    for t, tf in list(tokens.items()):
        for other in ALIASES.get(t, ()):
            tokens[other] += .25 * tf
    norm = .70 + .30 * length / 32
    return ((t, (3 * tf / (tf + 2)) / norm) for t, tf in tokens.items())


def pack_code_vector(vector, text, kind, key):
    # Store the weights with their document vector so the existing retirement
    # trigger removes both. Decode only for the matching code model format.
    data = vector.astype('<f4', copy=False).tobytes()
    name = DEFINITION.match(text)
    if name or kind == 'code':
        weights = dict(code_weights(text, name[1] if name else None, key))
        data += json.dumps(weights, separators=(',', ':')).encode('utf-8')
    return data


class Ranker:
    def __init__(self, rows, model):
        import numpy as np
        self.np = np
        self.model = model
        self.code_model = isinstance(model, CodeModel)
        self.keys = np.empty(0, np.int64)
        self.until = np.empty(0, np.int64)
        self.types = np.empty(0, np.int8)
        self.edges = None
        self.matrix = None
        self.kinds = {}
        self.languages = Counter()
        self.dominant = None
        self.post = {}
        self.frequent = {}
        self.prev = None
        self.expiring = False
        self.extend(rows)

    def extend(self, rows):
        # Append new postings without reparsing previously indexed text.
        np = self.np
        start = len(self.keys)
        n = len(rows)
        if not n:
            return
        keys = np.empty(n, dtype=np.int64)
        until = np.empty(n, dtype=np.int64)
        types = np.empty(n, dtype=np.int8)
        edges = np.zeros(start+n-1, np.float32)
        if self.edges is not None:
            edges[:len(self.edges)] = self.edges
        model = self.model
        raw = defaultdict(list)
        prior = self.prev
        vectors = []
        for i, (rid, text, key, session, expires, kind, buf) in enumerate(rows):
            keys[i] = rid
            until[i] = expires or 2**62
            types[i] = self.kinds.setdefault(kind, len(self.kinds))
            name = DEFINITION.match(text)
            if name:
                lang = LANGUAGE.match(text)
                if lang:
                    self.languages[LANGUAGE_NAMES[lang[1]]] += 1
            if name or kind == 'code':
                if self.code_model and buf and len(buf) > 4 * model.dim:
                    weights = json.loads(buf[4 * model.dim:]).items()
                else:
                    weights = code_weights(text, name[1] if name else None, key)
                for t, weight in weights:
                    raw[t].append((i, weight))
            else:
                tokens = Counter(map(stem, terms(text)))
                if key:
                    for t in set(map(stem, terms(key))):
                        tokens[t] += 3
                norm = 1.25*(.45+.55*sum(tokens.values())/32)
                for t, tf in tokens.items():
                    raw[t].append((i, tf*2.25/(tf+norm)))
            # Only smooth between adjacent observations of the same conversation.
            convo = session if session and kind == 'episode' and not name else None
            if (i+start) and convo and convo == prior:
                edges[start+i-1] = 1
            prior = convo
            if model:
                vectors.append(np.frombuffer(buf, dtype='<f4', count=model.dim) if buf else model.encode(text))
        self.prev = prior
        self.keys = np.concatenate((self.keys, keys))
        # In homogeneous code collections a language qualifier names the entire
        # collection. Do not reward incidental mentions in one comment.
        self.dominant = next((k for k, v in self.languages.items() if v > .90*len(self.keys)), None)
        self.types = np.concatenate((self.types, types))
        self.until = np.concatenate((self.until, until))
        self.expiring = self.expiring or bool((until < 2**62).any())
        self.edges = edges if edges.any() else None
        if vectors:
            matrix = np.ascontiguousarray(vectors, dtype=np.float32)
            if not np.isfinite(matrix).all():
                raise ValueError("Non-finite document vectors")
            self.matrix = matrix if self.matrix is None else np.concatenate((self.matrix, matrix))
        for t, items in raw.items():
            # Native indices avoid converting each posting list at query time.
            ids = np.array([i+start for i, _ in items], np.intp)
            weights = np.array([w for _, w in items], np.float32)
            if t in self.post:
                old_id, old_w = self.post[t]
                ids = np.concatenate((old_id, ids))
                weights = np.concatenate((old_w, weights))
            self.post[t] = (ids, weights)
        # Common words in a code index touch hundreds of functions. Prepare
        # contiguous scores for those words, rather than scattering every time.
        # Unchanged sparse postings cannot cross the frequency cutoff on append.
        previous = self.frequent.keys()
        self.frequent = {}
        total = len(self.keys)
        if self.dominant and total >= 1024:
            # Bound this optional copy to 32 MiB even for long, repetitive code.
            limit = (32 * 1024**2) // (4 * total)
            candidates = [t for t in previous | raw.keys() if len(self.post[t][0]) * 32 >= total]
            candidates.sort(key=lambda t: (-len(self.post[t][0]), t))
            for t in candidates[:limit]:
                ids, weights = self.post[t]
                column = np.zeros(total, np.float32)
                column[ids] = weights * log((total+1)/(len(ids)+.5))**.75
                self.frequent[t] = column

    def rank(self, query, k, now, kind):
        np = self.np
        if not len(self.keys) or (kind and kind not in self.kinds):
            return []
        scores = np.zeros(len(self.keys), np.float32)
        unique = dict.fromkeys(stem(t) for t in terms(query)[:40])
        if self.dominant and len(unique) > 1:
            unique.pop(self.dominant, None)
        for token in unique:
            column = self.frequent.get(token)
            if column is not None:
                scores += column
                continue
            pair = self.post.get(token)
            if pair:
                ix, weights = pair
                idf = log((len(scores)+1)/(len(ix)+.5))
                scores[ix] += weights*(idf**.75 if self.dominant else idf)
        mask = None
        if self.expiring:
            mask = self.until <= now
        if kind:
            bad = self.types != self.kinds[kind]
            mask = bad if mask is None else mask | bad
        if mask is not None:
            scores[mask] = 0
        if self.matrix is not None:
            q = self.model.encode(query)
            if not np.isfinite(q).all():
                raise ValueError("Non-finite query vector")
            if self.code_model:
                sim = self.matrix @ q
                boost = 3.5
            else:
                sim = (self.matrix @ q if self.dominant else
                       np.einsum('ij,j->i', self.matrix, q, optimize=False))
                if q[-1]:
                    sim.fill(0)
                boost = .45 if self.dominant else .30
            if mask is not None:
                sim[mask] = 0
            # Preserve very rare exact hits. Suppress weak incidental cosine matches.
            peak = float(scores.max())
            np.maximum(sim-.12, 0, out=sim)
            scores += sim*(max(peak, 1)*boost)
        if self.edges is not None:
            adj = scores[1:]*self.edges
            scores[1:] += scores[:-1]*self.edges*.50
            scores[:-1] += adj*.35
        if mask is not None:
            scores[mask] = 0
        k = min(k, len(scores))
        top = np.argpartition(-scores, k-1)[:k]
        top = top[np.lexsort((top, -scores[top]))]
        return [(int(self.keys[i]), float(scores[i])) for i in top if scores[i] > 0]
