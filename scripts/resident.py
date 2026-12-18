"""Read-optimized mirror of the current SQLite snapshot, invalidated on change."""
from collections import Counter, defaultdict
from math import log
import re
from latent import terms


def stem(t):
    # A conservative English inflection map. Preserve identifiers and numbers.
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


class Ranker:
    def __init__(self, rows, model):
        import numpy as np
        self.np = np
        self.model = model
        self.keys = np.empty(0, np.int64)
        self.until = np.empty(0, np.int64)
        self.types = np.empty(0, np.int8)
        self.edges = None
        self.matrix = None
        self.kinds = {}
        self.languages = Counter()
        self.dominant = None
        self.post = {}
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
        sizes = []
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
            tokens = Counter(map(stem, terms(text)))
            label = key or ''
            if name:
                label += ' '+name.group(1)
            if label:
                for t in set(map(stem, terms(label))):
                    tokens[t] += 3
            sizes.append(sum(tokens.values()))
            for t, tf in tokens.items():
                raw[t].append((i, tf))
            # Only smooth between adjacent observations of the same conversation.
            convo = session if session and kind == 'episode' and not name else None
            if (i+start) and convo and convo == prior:
                edges[start+i-1] = 1
            prior = convo
            if model:
                vectors.append(np.frombuffer(buf, dtype='<f4') if buf else model.encode(text))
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
            self.matrix = matrix if self.matrix is None else np.concatenate((self.matrix, matrix))
        # Fixed length pivot keeps old scores stable as new documents arrive.
        norm = [1.25*(.45+.55*size/32) for size in sizes]
        for t, items in raw.items():
            ids = np.array([i+start for i, _ in items], np.int32)
            weights = np.array([tf*2.25/(tf+norm[i]) for i, tf in items], np.float32)
            if t in self.post:
                old_id, old_w = self.post[t]
                ids = np.concatenate((old_id, ids))
                weights = np.concatenate((old_w, weights))
            self.post[t] = (ids, weights)

    def rank(self, query, k, now, kind):
        np = self.np
        if not len(self.keys) or (kind and kind not in self.kinds):
            return []
        scores = np.zeros(len(self.keys), np.float32)
        unique = dict.fromkeys(stem(t) for t in terms(query)[:40])
        if self.dominant and len(unique) > 1:
            unique.pop(self.dominant, None)
        for token in unique:
            pair = self.post.get(token)
            if pair:
                ix, weights = pair
                scores[ix] += weights*log((len(scores)+1)/(len(ix)+.5))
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
            sim = np.einsum('ij,j->i', self.matrix, q, optimize=False)
            if q[-1]:
                sim.fill(0)
            if mask is not None:
                sim[mask] = 0
            # Preserve very rare exact hits. Suppress weak incidental cosine matches.
            peak = float(scores.max())
            np.maximum(sim-.12, 0, out=sim)
            scores += sim*(max(peak, 1)*(.45 if self.dominant else .30))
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
