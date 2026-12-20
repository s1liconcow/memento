#!/usr/bin/env python3
"""Memento evaluation. Run from a checkout or with the installed skill on POSIX.

Run setup first. Use Python 3.12 with FTS5, NumPy 2.3.5, scikit-learn 1.8.0,
tokenizers 0.22.2, safetensors 0.8.0 and python-dotenv.
The default tests touch only isolated temporary folders and a loopback server.
If needed, set MEMENTO_SCRIPTS to the installed scripts directory.

  python memento-eval.py tests
  python memento-eval.py scale
  python memento-eval.py fetch
  python memento-eval.py bench
  python memento-eval.py bench --method hybrid --task text --split dev
  python memento-eval.py bench --method hybrid --task code

"fetch" downloads pinned, hash-verified public datasets and reference source to
a local folder. "bench" runs those references locally. Review their licenses and
use an isolated environment. LoCoMo carries CC BY-NC 4.0. No dataset, user
memory, benchmark implementation or installed skill is redistributed here.
The full run can take over 15 minutes. Start in an empty working directory.
"""
import argparse
import gc
import hashlib
import hmac
import json
import math
import os
from pathlib import Path
import random
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from unittest.mock import patch
from urllib.request import urlopen

if not __debug__:
    raise SystemExit('Do not use -O. Checks require asserts.')
if __name__ != '__main__':
    raise ImportError("Run this file as a standalone evaluation program.")
if os.environ.get('PYTHONHASHSEED') != '42':
    os.environ['PYTHONHASHSEED']='42'
    os.execv(sys.executable, [sys.executable, *sys.argv])
for key in ('OPENBLAS_NUM_THREADS','OMP_NUM_THREADS','MKL_NUM_THREADS'):
    os.environ[key]='1'
for key in ('MEMORY_HOME','MEMORY_OBJECTS','MEMORY_ENDPOINT_URL',
            'AWS_ACCESS_KEY_ID','AWS_SECRET_ACCESS_KEY','AWS_SESSION_TOKEN'):
    os.environ.pop(key,None)
sys.dont_write_bytecode=True
ORIGINAL=Path.cwd()
PINNED={
    "baselines/insight/LICENSE": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/LICENSE",
        "d2635ddedc813db0c6932d615f77092b25d0160b1c058d730a38337395720cc8"
    ],
    "baselines/insight/NOTICE.md": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/NOTICE.md",
        "8ac22d23671ccd8d771a8e1d12f5f70f835072cf4cd26ac685b5d6497823049e"
    ],
    "baselines/insight/src/insightmem/__init__.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/__init__.py",
        "dadda57464a4d7d64af36895ba344f1f21003b0ed6b68ad028b71d4464030f45"
    ],
    "baselines/insight/src/insightmem/api.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/api.py",
        "236be182b4b387cafaae10a895cb86e20da0de8a71b508a151f9416663087a7f"
    ],
    "baselines/insight/src/insightmem/coding/__init__.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/__init__.py",
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    ],
    "baselines/insight/src/insightmem/coding/config.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/config.py",
        "451fdea011306d2017fdd0b8a251e329d581be8148e5bcbc7149a13a135b979d"
    ],
    "baselines/insight/src/insightmem/coding/content.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/content.py",
        "e4b413382fd7d207da4b8fe2f9613cf0139cb3e5cfe0b698c9ce152889e6ee25"
    ],
    "baselines/insight/src/insightmem/coding/evidence.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/evidence.py",
        "754952cccd9db3794710d296443b7b693094493eacff1abaff48e02e24d26311"
    ],
    "baselines/insight/src/insightmem/coding/filter.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/filter.py",
        "9b1a2d654b6aa9ecc8454addbcaf111b41924b129c5d220d79327e8b72f60e29"
    ],
    "baselines/insight/src/insightmem/coding/lexical.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/lexical.py",
        "da6026a623f07020fa93c87dd7aa898eec0dd2d0b618aac9c08b14bf19b6e439"
    ],
    "baselines/insight/src/insightmem/coding/parse.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/parse.py",
        "275d62004029c650bad00f9c0526edcbdd3e943426f02c4539bd35f2c9eecb24"
    ],
    "baselines/insight/src/insightmem/coding/selection.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/selection.py",
        "446472a204ec173b7ceeaedb88effe38c5f1f3336768d16b963ec01c72284da4"
    ],
    "baselines/insight/src/insightmem/coding/service.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/coding/service.py",
        "fd213bdb2080b9c954d8573a33a8bdddadfb2c7286a9a226438cf58d91513123"
    ],
    "baselines/insight/src/insightmem/config.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/config.py",
        "c15daa6112bf0d01246590f7eb3a5228133b9b058edb54b40a1732ec9c11bb57"
    ],
    "baselines/insight/src/insightmem/embeddings.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/embeddings.py",
        "81f1a60beec2caad6cda2537ce467ff8dc8f94e66f814c508784f68a813f165b"
    ],
    "baselines/insight/src/insightmem/store.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/store.py",
        "0f65c219df6af1b7eca68da08a02b505791bd82cb8a760c31fc0d3d44d1218ca"
    ],
    "baselines/insight/src/insightmem/text.py": [
        "https://raw.githubusercontent.com/Kline-song/InsightMem/b34b7c00f1994ea042b83bee318d2a1b33f6cdec/src/insightmem/text.py",
        "016ad2937ea5273ba9dd50858068e3dfd96548e2b386b020ff5215deb7ef9fc1"
    ],
    "baselines/resurface/LICENSE": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/LICENSE",
        "9e174b662547747af0ecfade34233180f9f3d0f03e418d06450e66316edcd96d"
    ],
    "baselines/resurface/THIRD_PARTY_NOTICES.md": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/THIRD_PARTY_NOTICES.md",
        "9cf615a2258e6f7aff30f6e54cd294c1a49ff5dbf9f2de0781ad76f63d156b18"
    ],
    "baselines/resurface/core/__init__.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/__init__.py",
        "cb10e398dad8c7f5da9561891c0e0a02f07de5449b14130d19afc736d6abf267"
    ],
    "baselines/resurface/core/config.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/config.py",
        "b238628d5e22ba97000edc9708b82678b75f9026bb6622e0d15e468deef5e435"
    ],
    "baselines/resurface/core/db.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/db.py",
        "f0d03d5f3ce91ef02f9b49c93b2f6d331d97b181c4a336cdf94da42b1c8fd4dc"
    ],
    "baselines/resurface/core/dense_index.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/dense_index.py",
        "ff592564d6535a25e02bd0e35fe3829353241eb2e2b3927ae3017b16b7d64452"
    ],
    "baselines/resurface/core/embedder.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/embedder.py",
        "1a1ea6a3c0df63440561a3baa7d2b0735f16abe84258f48a246aeb1f356dbc8e"
    ],
    "baselines/resurface/core/engine.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/engine.py",
        "563563ba5b8308415479f027399e96c47dc9538945057aa04e642f0f573b8b78"
    ],
    "baselines/resurface/core/models.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/models.py",
        "203efa749a66cb2d792e4b5b7625ce79c52a062a4892c88c06332d3f688f60a6"
    ],
    "baselines/resurface/core/recall.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/recall.py",
        "c28b03b4582759dda8f09b6813e8a7a178e00b1b77e8ac385c4078417f8c340b"
    ],
    "baselines/resurface/core/rerank.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/rerank.py",
        "14dd36fca8733c2e5e91f32c979e55a25c53ed2479589defad664562377fa69d"
    ],
    "baselines/resurface/core/store.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/store.py",
        "9b5495370b47a58bed26723f2fee28f19373ad02acab1de383e312eb7c38890e"
    ],
    "baselines/resurface/core/testing.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/testing.py",
        "f2f262fa421340303c8b265092759a5cc2aeab507f92410bf3307d6d608484c0"
    ],
    "baselines/resurface/core/vector_cache.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/vector_cache.py",
        "9c0485b5e86f9d45736a1dd67746d27230549752c1e07e909dca48f9c8f74f7a"
    ],
    "baselines/resurface/core/vector_helper.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/vector_helper.py",
        "4dfec6ba52de2e7deb45b9ea5701d6d0f09d359b917c9e907cfff38f48bd676b"
    ],
    "baselines/resurface/core/vector_store.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/vector_store.py",
        "4bfcf9bfd72fa5bbd4a4e0e9854364c9ef46b3286107503503633857365ff635"
    ],
    "baselines/resurface/core/write_settings.py": [
        "https://raw.githubusercontent.com/lilysttail/Resurface/2e56bdbc9908b3798b08fde87f03a17ef9e4bc7a/core/write_settings.py",
        "15623a28a67c73453032dbc0fb27477dc20392379de49b1f10ede4e511ec79d3"
    ],
    "public/cosqa/LICENSE": [
        "https://raw.githubusercontent.com/Jun-jie-Huang/CoCLR/14ebcacf9e9bc3e7109102632bc63047876f27d2/LICENSE",
        "5f1ce9c03c594b38df127d923515ae50c5999076e376f01cb94d1b369c54d243"
    ],
    "public/cosqa/data/search/code_idx_map.txt": [
        "https://raw.githubusercontent.com/Jun-jie-Huang/CoCLR/14ebcacf9e9bc3e7109102632bc63047876f27d2/data/search/code_idx_map.txt",
        "be8a910ca03cb9f1b38a0eba6dc8109eeb8040a40aaba1a467a7b8426d261f3f"
    ],
    "public/cosqa/data/search/cosqa-retrieval-dev-500.json": [
        "https://raw.githubusercontent.com/Jun-jie-Huang/CoCLR/14ebcacf9e9bc3e7109102632bc63047876f27d2/data/search/cosqa-retrieval-dev-500.json",
        "ccdfffee7ae1f1cf1a0406566a61c984f4fbce678c8ea108eedd03d11bff9518"
    ],
    "public/cosqa/data/search/cosqa-retrieval-test-500.json": [
        "https://raw.githubusercontent.com/Jun-jie-Huang/CoCLR/14ebcacf9e9bc3e7109102632bc63047876f27d2/data/search/cosqa-retrieval-test-500.json",
        "27d3552b2e7dd86cf9f9a0b3c135e6777d4faafa9c29fb1b9b01ece945974ad6"
    ],
    "public/locomo/LICENSE.txt": [
        "https://raw.githubusercontent.com/snap-research/locomo/3eb6f2c585f5e1699204e3c3bdf7adc5c28cb376/LICENSE.txt",
        "41003d4a74749c0220e33dd415042164b5a1093ed401f36277234f772d22d3d0"
    ],
    "public/locomo/data/locomo10.json": [
        "https://raw.githubusercontent.com/snap-research/locomo/3eb6f2c585f5e1699204e3c3bdf7adc5c28cb376/data/locomo10.json",
        "79fa87e90f04081343b8c8debecb80a9a6842b76a7aa537dc9fdf651ea698ff4"
    ]
}
SKILL_FILES={
    "code_model.py": "4b6291d417845134d0c77add2e9f25a2f50e9ac3a144ab601fa7774f044b88c7",
    "latent.py": "1dd20b47bded37809b0161de835b2bb13fb25779b7ffd121f5e8f046eddaa9ef",
    "memory.py": "8aea4f06d913d726c0d858046becb3574d1f97b9c232daac9e99c8923a7d705a",
    "objects.py": "c07a14f5f4ff5f02e4e33530f672c4e0fd730f751c78094bed5e001beda985c0",
    "resident.py": "232f047a8a1ce2ca6ddde7b708e042f80f3cf03f671c30b42f4e411d170c5af5"
}


def check_inputs(allow_fetch=False):
    for name,(url,sha) in PINNED.items():
        p=Path(name)
        if not p.exists() and allow_fetch:
            print('Fetching',name,flush=True)
            with urlopen(url,timeout=45) as f:
                data=f.read(8*1024*1024)
            if hashlib.sha256(data).hexdigest()!=sha:
                raise ValueError("Unexpected digest for "+name)
            p.parent.mkdir(parents=True,exist_ok=True)
            with p.open("xb") as f:f.write(data)
        if not p.is_file() or hashlib.sha256(p.read_bytes()).hexdigest()!=sha:
            raise SystemExit("Missing or changed file "+name+". Use fetch in a fresh folder.")
    print("Verified",len(PINNED),"pinned inputs.")


def find_scripts():
    override = os.environ.get('MEMENTO_SCRIPTS') or os.environ.get('AGENT_MEMORY_SCRIPTS')
    if override:
        return Path(override).expanduser().resolve()
    local = Path(__file__).resolve().parent
    root = Path(os.environ.get('CODEX_HOME', Path.home()/'.codex'))/'skills'/'remote-skills'
    for file in [local/'SKILL.md', *root.glob('*/SKILL.md')]:
        if file.is_file() and 'name: memento' in file.read_text().splitlines():
            return file.parent/'scripts'
    raise SystemExit("Specify MEMENTO_SCRIPTS or install Memento first.")


cli=argparse.ArgumentParser(description=__doc__,formatter_class=argparse.RawDescriptionHelpFormatter)
cli.add_argument('action',choices=['tests','scale','fetch','bench'])
cli.add_argument('--work',type=Path,default=Path('memory-evaluation'))
cli.add_argument('--split',choices=['test','dev'],default='test')
cli.add_argument('--method',choices=['all','hybrid','resident','basic','fts','insight','resurface'],default='all')
cli.add_argument('--task',choices=['both','text','code'],default='both')
cli.add_argument('--limit',type=int,default=0,help='Smoke test, cap per corpus')
cli.add_argument('--rounds',type=int,default=0,help='Override pass count for every method')
cli.add_argument('--code-model',type=Path,metavar='DIR',help='local Potion Code v2 files for hybrid search')
args=cli.parse_args()
if args.code_model:
    args.code_model = args.code_model.expanduser().resolve()
    os.environ['MEMENTO_CODE_MODEL'] = str(args.code_model)
scripts=find_scripts() if args.action!='fetch' else None
args.work.mkdir(exist_ok=True,parents=True)
os.chdir(args.work)
if args.action in ('fetch','bench'):
    check_inputs(args.action=='fetch')
    if args.action=='fetch':raise SystemExit(0)
for name,digest in SKILL_FILES.items():
    if hashlib.sha256((scripts/name).read_bytes()).hexdigest()!=digest:
        print("Warning, script differs from the expected Memento version in",name,file=sys.stderr)
sys.path.insert(0,str(scripts))
import numpy as np
import memory
from memory import Memory,Obsolete,dispatch
from objects import S3,Local,Conflict,make_store
from latent import Latent
from code_model import model_directory
if args.action == 'tests' and not args.code_model and model_directory().is_dir():
    args.code_model = model_directory()
if args.action=='bench':
    sys.path[1:1]=[str(Path('baselines/resurface').resolve()),str(Path('baselines/insight/src').resolve())]

def get(path, sha):
    b = Path(path).read_bytes()
    assert hashlib.sha256(b).hexdigest() == sha
    return json.loads(b)


def workloads(split="dev"):
    data = get("public/locomo/data/locomo10.json",
               "79fa87e90f04081343b8c8debecb80a9a6842b76a7aa537dc9fdf651ea698ff4")
    for ix, g in enumerate(data):
        if (ix < 2) != (split == "dev"):
            continue
        sentences = []
        for k, vs in g['conversation'].items():
            if not isinstance(vs, list):
                continue
            for t in vs:
                sentences.append(dict(id=t['dia_id'], session=k, text=t['speaker'] + ': ' + t['text']))
        ids = {s['id'] for s in sentences}
        examples = []
        for i, q in enumerate(g['qa']):
            gold = q.get('evidence', [])
            if q['category'] in (1, 2, 3, 4) and gold and set(gold) <= ids:
                examples.append((str(i), q['question'], gold, str(q['category'])))
        yield g['sample_id'], sentences, examples
    root = "public/cosqa/data/search/"
    m = get(root + "code_idx_map.txt", "be8a910ca03cb9f1b38a0eba6dc8109eeb8040a40aaba1a467a7b8426d261f3f")
    docs = [dict(id=str(x), session='code', text=t) for t, x in m.items()]
    sha = "ccdfffee7ae1f1cf1a0406566a61c984f4fbce678c8ea108eedd03d11bff9518" if split == 'dev' else "27d3552b2e7dd86cf9f9a0b3c135e6777d4faafa9c29fb1b9b01ece945974ad6"
    qs = get(root + f"cosqa-retrieval-{split}-500.json", sha)
    assert all(m[q['code']] == q['retrieval_idx'] for q in qs)
    yield 'cosqa', docs, [(str(i), q["doc"], [str(q["retrieval_idx"])], "code") for i, q in enumerate(qs)]


def batches(rows):
    import itertools
    for key, group in itertools.groupby(rows, lambda r: r['session']):
        group = list(group)
        for i in range(0, len(group), 256):
            yield f"{key}-{i}", key, group[i:i + 256]
def ns():
    return time.perf_counter_ns()


def ms(start):
    return (ns() - start) / 1e6


def resurface(root, docs, encoder):
    import core
    db = core.build(core.CoreConfig(db_path=str(root / 'r.db'),
                    paths=('keyword', 'dense'), embedder=encoder, group_by_session=False))
    for bid, sid, chunk in batches(docs):
        db.write([core.Record(d['id'], sid, d['text']) for d in chunk], space_id='p', batch_id=bid)
    assert not db.missing_vector_records("p")

    def run(q):
        return db.search(q, space_id='p', top_k=10)

    def ids(hits):
        return [h.record_id for h in hits]
    return run, ids


def insight(root, docs, encoder):
    from insightmem.coding.service import CodingMemoryService
    from insightmem.store import MemoryMessage
    from insightmem.coding.evidence import body
    db = CodingMemoryService(root / 'i.db', encoder)
    labels = {d['text']: d['id'] for d in docs}
    mapping = {}
    code = docs[0]['session'] == 'code'
    for bid, sid, chunk in batches(docs):
        db.add(bid, 'p', sid, [MemoryMessage('tool' if code else 'user', d['text']) for d in chunk])
        if not code:
            from insightmem.coding.config import PROFILE_VERSION, stable_id
            for i, d in enumerate(chunk):
                mid = stable_id('message', 'p', bid, i)
                mapping[stable_id('chunk', mid, 0, len(d['text']), PROFILE_VERSION)] = d['id']
    assert db.stats()['memories'] >= len(docs)

    def ids(hits):
        out = []
        for hit in hits:
            if hit.id in mapping:
                out.append(mapping[hit.id])
                continue
            s = body(hit.content)
            if s not in labels:
                matches = [d['id'] for d in docs if s in d['text']]
                if len(matches) != 1:
                    raise ValueError('ambiguous source')
                labels[s] = matches[0]
            out.append(labels[s])
        return out
    return lambda q: db.search('p', q, 10), ids


def agent(root, docs, mode):
    from memory import Memory
    db = Memory('p', root=root)
    for bid, sid, chunk in batches(docs):
        db.write(chunk, bid)
    # Keep the lexical comparisons explicit. The production search path is
    # always hybrid and a failed fit must not be reported as a hybrid score.
    if mode == 'resident':
        db._load(int(time.time()), keywords=True)
    if mode == 'hybrid':
        if not db.warm()['hybrid']:
            raise RuntimeError("Hybrid index unavailable. Run setup before benchmarking.")
        print("Memento encoder", db._hot.model.model_name, flush=True)
    def run(q):
        if mode == 'fts':
            return db._fts(q, 10)
        hits = db.search(q, 10)
        if mode == 'hybrid' and db._retry_at is not None:
            raise RuntimeError("Keyword fallback during hybrid benchmark")
        return hits
    return run, lambda hits: [h["id"] for h in hits]


def basic(root, docs, encoder):
    db = sqlite3.connect(str(root / 'base.db'))
    db.execute("CREATE VIRTUAL TABLE ft USING fts5(text,id UNINDEXED,tokenize='porter unicode61')")
    db.executemany("INSERT INTO ft VALUES(?,?)", [(x['text'], x['id']) for x in docs])
    db.commit()
    from latent import terms

    def run(q):
        expr = ' OR '.join('"' + w + '"' for w in dict.fromkeys(terms(q)))
        return list(db.execute('SELECT id,text FROM ft WHERE ft MATCH ? ORDER BY rank LIMIT 10', (expr,))) if expr else []
    return run, lambda hits: [h[0] for h in hits]


def report(res):
    v = np.array([r['ms'] for r in res])
    return {"n": len(res), "p50": round(float(np.median(v)), 4), "p95": round(float(np.percentile(v, 95)), 4),
            "qps": round(1000 / float(v.mean()), 1), **{k: round(100 * statistics.mean(x[k] for x in res), 3) for k in ('hit', 'recall', 'rr', 'all')}}


def evaluate(split, method, which, n, rounds, prefix):
    dest = Path(prefix)
    dest.mkdir(exist_ok=True, parents=True)
    stats, results = [], []
    for name, docs, questions in workloads(split):
        code = name == 'cosqa'
        if (which == 'text' and code) or (which == 'code' and not code):
            continue
        if n:
            questions = questions[:n]
        start = ns()
        encoder = Latent.fit([x['text'] for x in docs]) if method in ('resurface', 'insight') else None
        fit = ms(start)
        with tempfile.TemporaryDirectory(dir=dest) as tmp:
            root = Path(tmp)
            start = ns()
            if method in ('resurface', 'insight', 'basic'):
                run, ids = globals()[method](root, docs, encoder)
            else:
                run, ids = agent(root, docs, method)
            build = ms(start)
            for q in ['cache refresh', 'keeping a journal', 'first test', 'how to read config', 'environment variables']:
                run(q)
            bsize = sum(p.stat().st_size for p in root.rglob('*')
                        if p.is_file() and not p.name.endswith('-shm'))
            stats.append(dict(name=name, documents=len(docs), questions=len(
                questions), fit_ms=fit, index_ms=build, bytes=bsize))
            for trial in range(rounds):
                gc.collect()
                order = questions[:]
                random.Random(383 + trial).shuffle(order)
                these = []
                for key, q, gold, category in order:
                    start = ns()
                    got = run(q)
                    elapsed = ms(start)
                    rank = ids(got)
                    assert len(rank) <= 10
                    reward = set(gold) & set(rank)
                    these.append(dict(name=name, key=key, trial=trial, ms=elapsed, rank=rank, category=category,
                                      hit=int(bool(reward)), recall=len(reward) / len(set(gold)),
                                      rr=next((1 / (i + 1) for i, k in enumerate(rank) if k in gold), 0),
                                      all=int(len(reward) == len(set(gold)))))
                print(name, method, trial, report(these), flush=True)
                results.extend(these)
            del run, ids
        with (dest / f'{split}-{which}-{method}.json').open('w') as f:
            json.dump(dict(method=method, stats=stats, results=results), f, separators=(',', ':'))
    for trial in range(rounds):
        print('total', method, trial, report([x for x in results if x['trial'] == trial]), flush=True)


def start(): return time.perf_counter_ns()
def ms(t): return (start() - t) / 1e6


def dist(times):
    return {p: round(float(np.percentile(times, q)), 5) for p, q in [('p50', 50), ('p95', 95)]}


def probe(outdir):
    from contextlib import ExitStack
    with tempfile.TemporaryDirectory(dir=outdir) as tmp, ExitStack() as stack:
        home = Path(tmp)
        folder = home / 'objects'
        home_a = home / 'primary'
        store = make_store(home, 'work', str(folder))
        m = stack.enter_context(Memory('work', home_a, store=store))
        n = 1024
        width = 64
        def incident(i): return 'q' + hashlib.sha256(str(i).encode()).hexdigest()[:14]

        def row(i):
            action = ['checkout', 'image', 'ledger', 'cart', 'mail', 'export', 'scheduler'][i % 7]
            failure = ['test failure', 'schema mismatch', 'delay', 'queue overflow', 'timeout'][i % 5]
            return dict(text=f'Case {incident(i)}. Team {i % 19} investigated {action} {failure}. The component recovered after change {i % 251}.',
                        id=str(i), source=f'build/{i}', session=f'run{i // 8}')
        summary = dict(batches=n, width=width, records=n * width)
        times = []
        for b in range(n):
            rows = [row(i) for i in range(width * b, width * (b + 1))]
            t = start()
            m.write(rows, f'batch{b}')
            times.append(ms(t))
        summary['commit_ms'] = dist(times)
        summary['ingest_ms'] = sum(times)
        m.db.execute('PRAGMA wal_checkpoint(TRUNCATE)')
        summary['sqlite_bytes'] = m.path.stat().st_size
        summary['raw_log_bytes'] = sum(f.stat().st_size for f in (store.path / 'blocks').iterdir())

        def restore(name):
            with patch.object(store, 'get', wraps=store.get) as fn:
                t = start()
                with Memory('work', home / name, store=store) as reader:
                    elapsed = ms(t)
                    assert reader.stats() == m.stats()
                    assert reader.get(uid='3312')['text'] == row(3312)['text']
                return {'gets': fn.call_count, 'ms': elapsed}
        summary['before'] = restore('empty')
        t = start()
        summary['checkpoint'] = m.checkpoint()
        summary['checkpoint']['ms'] = ms(t)
        summary['pack_bytes'] = sum(f.stat().st_size for f in (store.path / 'packs').iterdir())
        summary['after'] = restore('empty2')
        assert summary['after']['gets'] == 17
        q = random.Random(71).sample(range(n * width), 300)

        def search(lookup):
            timings = []
            with patch.object(store, 'get', wraps=store.get) as fn:
                for i in q:
                    query = incident(i)
                    t = start()
                    ans = lookup(query, k=10)
                    timings.append(ms(t))
                    assert ans and ans[0]['id'] == str(i), [i, ans]
                return dict(**dist(timings), object_reads=fn.call_count, queries=len(q))
        args = [sys.executable, str(Path(memory_path()).resolve()), '--scope',
                'work', '--root', str(home_a), 'search', incident(99)]
        cold = []
        for i in range(15):
            t = start()
            p = subprocess.run(args, env=dict(os.environ, MEMORY_OBJECTS=str(folder)),
                               capture_output=True, check=True)
            cold.append(ms(t))
            assert json.loads(p.stdout)[0]['id'] == '99'
        summary['isolated_cli_ms'] = dist(cold)
        summary['fts_lookup_ms'] = search(m._fts)
        t = start()
        assert m.warm()['hybrid']
        summary['warmup_ms'] = ms(t)
        summary['warm_lookup_ms'] = search(m.search)
        assert m._retry_at is None
        t = start()
        m.write([row(n * width)], 'append')
        summary['single_append_ms'] = ms(t)
        t = start()
        assert m.search(incident(n * width), k=1)[0]['id'] == str(n * width)
        summary['next_search_ms'] = ms(t)
        temps = []
        with Memory('changes', home / 'states', objects=str(folder)) as mm:
            owners = {}
            for step in range(20):
                updates = []
                for k in range(50):
                    key = f'component-{k}'
                    r = dict(key=key, kind='decision', id=f'{step}.{k}',
                             text=f'route {key} via {incident(step * 50 + k)}')
                    if key in owners:
                        r['expect'] = owners[key]
                    owners[key] = r['id']
                    updates.append(r)
                mm.write(updates, str(step))
            for k in list(owners) * 20:
                t = start()
                hit = mm.get(key=k)
                temps.append(ms(t))
                assert hit['id'] == owners[k]
            with Memory('changes', home / 'reloaded', objects=str(folder)) as other:
                assert other.stats()['active'] == 50
                assert other.stats()['recorded'] == 1000
                assert all(other.get(key=k)['id'] == v for k, v in owners.items())
            summary['state_ms'] = dist(temps)
        path = Path(outdir) / 'operations.json'
        path.write_text(json.dumps(summary, indent=2))
        print(path.read_text())


def memory_path():
    import memory
    return memory.__file__


class Case(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.root = Path(t.name)
        self.objects = self.root / 'objects'
        self.env = patch.dict(os.environ, {'MEMORY_HOME': str(self.root),
                                           'MEMORY_OBJECTS': str(self.objects), 'NO_PROXY': '127.0.0.1', 'no_proxy': '127.0.0.1'})
        self.env.start()
        self.addCleanup(self.env.stop)
        self.m = self.new()

    def new(self, s='scope', folder='a', **kw):
        m = Memory(s, self.root / folder, **kw)
        self.addCleanup(m.close)
        return m

    def add(self, *rows):
        return self.m.write(list(rows))

    def test_memento_home(self):
        with patch.dict(os.environ, {'HOME': str(self.root)}):
            os.environ.pop('MEMORY_HOME', None)
            os.environ.pop('MEMORY_OBJECTS', None)
            share = self.root / '.local' / 'share'
            current, legacy = share / 'memento', share / 'agent-memory'
            with Memory('demo', root=legacy) as old:
                old.write([dict(id='prior', text='release staging')])
            with Memory('demo') as reopened:
                self.assertEqual(reopened.get(uid='prior')['text'], 'release staging')
                self.assertFalse(current.exists())
            with patch.dict(os.environ, {'HOME': str(self.root / 'fresh')}):
                with Memory('demo') as fresh:
                    self.assertEqual(fresh.path.parents[1], self.root / 'fresh/.local/share/memento')
            with Memory('demo', root=current) as new:
                new.write([dict(id='new', text='release canary')])
            with Memory('demo') as default:
                self.assertEqual(default.get(uid='new')['text'], 'release canary')
            with patch.dict(os.environ, {'MEMORY_HOME': str(legacy)}):
                with Memory('demo') as explicit:
                    self.assertEqual(explicit.get(uid='prior')['text'], 'release staging')

    def test_scope(self):
        self.add(dict(id='same', text='only violet'))
        other = self.new('../scope', 'a')
        other.write([dict(id='same', text='only green')])
        self.assertFalse(other.search('violet'))
        self.assertEqual(self.m.get(uid='same')['text'], 'only violet')
        self.assertNotEqual(self.m.path, other.path)

    def test_replay(self):
        data = [dict(text='delta index')]
        a = self.m.write(data, "request-3")
        self.add(dict(text='second item'))
        b = self.new(folder='b').write(data, 'request-3')
        self.assertEqual({**a, 'replay': True}, b)
        with self.assertRaises(ValueError):
            self.m.write([dict(text='other')], 'request-3')
        self.assertEqual(self.m.stats()['recorded'], 2)

    def test_all_or_none(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.add(dict(id='x', text='valid'), dict(id='x', text='duplicate'))
        self.assertEqual(self.m.stats()['active'], 0)
        self.assertIsNone(self.m.store.get('HEAD')[0])
        self.assertEqual(self.new(folder='b').stats()['revision'], 0)

    def test_stale(self):
        d = dict(kind='fact', key='region', id='s1', text='Iowa')
        self.add(d)
        peer = self.new(folder='peer')
        self.add(dict(d, id='s2', expect='s1', text='Florida'))
        with self.assertRaises(Obsolete):
            peer.write([dict(d, id='s3', expect='s1', text='Nevada')])
        peer.sync()
        self.assertIsNone(peer.get(uid='s1'))
        self.assertFalse(peer.search('Iowa'))
        self.assertEqual(peer.get(key='region')['text'], 'Florida')
        self.assertEqual(peer.verify()['blocks'], 2)

    def test_verified_procedure(self):
        proc = dict(id='p', kind='procedure', key='ci',
                    text='rebuild schema', verification='green', refs=['c'])
        with self.assertRaises(Obsolete):
            self.add(proc)
        with self.assertRaises(ValueError):
            self.add(dict(id='c', text='unconfirmed'), proc)
        check = dict(id='c', kind='check', text='test 32 succeeded', source='log-32')
        self.add(check, proc, dict(id='step', text='onboarding', refs=['p']))
        self.assertEqual(dispatch(self.m, {'op': 'get', 'id': 'p'})['refs'], ['c'])
        self.assertEqual(self.m.search('schema', kind='procedure')[0]['id'], 'p')
        self.add({'forget': 'c'})
        self.assertFalse(self.m.recent())
        self.assertEqual(self.new(folder='empty').stats()['active'], 0)

    def test_expire(self):
        with patch('memory.time.time', return_value=1000):
            self.add(dict(id='t', text='bananas', expires=1005),
                     dict(id='b', text='milkshake', refs=['t']))
            self.assertEqual(self.m.get(uid='b')['expires'], 1005)
            self.m.warm()
        with patch('memory.time.time', return_value=1005):
            self.assertFalse(self.m.search('milkshake'))
            self.assertFalse(self.m.stats()['trained'])
            self.assertIsNone(self.m.db.execute('SELECT n FROM vectors').fetchone())
            self.assertFalse(self.m.get(uid='t'))
            self.assertFalse(self.new(folder='restored').recent())

    def test_index_syntax(self):
        self.add(dict(id='x', text='Café getCachePath x_y_z 🙂'))
        for q in ['cafe', 'cache path', '"cafe" AND + ! ! -', 'x_y_z']:
            self.assertEqual(self.m.search(q)[0]['id'], 'x')
        self.assertEqual(self.m.search('.."* !'), [])
        for k in (-3, 0, 999):
            with self.assertRaises(ValueError):
                self.m.search('a', k)

    def test_validations(self):
        for x in [{'kind': 'fact', 'text': 'bad'}, {'text': '\x00'}, {'text': 'x', 'expires': 0},
                  {'text': 'x', 'source': ''}, {'text': 'z', 'refs': 'no'}, {'text': 'z', 'bad': 1},
                  {'text': 'x' * 65537}, {'text': 'xx', 'expect': 'bogus'}]:
            with self.assertRaises(ValueError):
                self.add(x)
        self.assertEqual(self.m.stats()['revision'], 0)

    def test_automatic_hybrid_refresh(self):
        self.assertEqual(self.m.search('release'), [])
        self.assertFalse(self.m.stats()['trained'])
        self.add(*[dict(id=str(i), text=f'release milestone {i}') for i in range(10)])
        before = self.m.stats()
        with patch.object(Latent, 'fit', wraps=Latent.fit) as fit:
            self.assertEqual(self.m.search('milestone 3')[0]['id'], '3')
            self.assertTrue(self.m.warm()['hybrid'])
            self.assertEqual(fit.call_count, 1)
            self.assertEqual({**before, 'trained': 1}, self.m.stats())
            self.assertEqual(self.m.search('release'), self.new().search('release'))
            self.add(dict(id='a', text='azimuth'))
            self.assertEqual(self.m.search('azimuth')[0]['id'], 'a')
            self.assertEqual(fit.call_count, 1)
            self.assertNotIn('azimuth', self.m._hot.model.vocab)
            # Crossing the refresh threshold after a restart counts prior additions.
            self.add(dict(id='b', text='zygomatic'))
            peer = self.new()
            self.assertEqual(peer.search('zygomatic')[0]['id'], 'b')
            self.assertIn('azimuth', peer._hot.model.vocab)
            self.assertEqual(self.m.search('azimuth'), peer.search('azimuth'))
            self.assertEqual(fit.call_count, 2)
            self.add({'forget': 'a'}, {'forget': 'b'}, {'forget': '0'})
            self.assertFalse(self.m.search('azimuth'))
            self.assertNotIn('azimuth', self.m._hot.model.vocab)
            self.assertEqual(fit.call_count, 3)
        restored = self.new(folder='restored')
        self.assertFalse(restored.stats()['trained'])
        self.assertEqual(restored.search('release'), self.m.search('release'))
        self.assertTrue(restored.stats()['trained'])

    def test_automatic_expiry_and_sync(self):
        with patch('memory.time.time', return_value=1000):
            self.add(dict(id='a', text='amaranth', expires=1002), dict(id='b', text='bluebonnet'))
            self.assertEqual(self.m.search('amaranth')[0]['id'], 'a')
            self.assertTrue(self.m.warm()['hybrid'])
        with patch('memory.time.time', return_value=1002):
            self.assertFalse(self.m.search('amaranth'))
            self.assertNotIn('amaranth', self.m._hot.model.vocab)
            self.new(folder='remote').write([{'id': 'c', 'text': 'gardenia'}])
            self.m.sync()
            self.assertEqual(self.m.search('gardenia')[0]['id'], 'c')
            self.assertTrue(self.m.warm()['hybrid'])

    def test_automatic_fit_race(self):
        self.add(dict(id='1', text='early release'))
        other = self.new()
        original = Latent.fit
        def racing_fit(texts):
            if len(texts) == 1:
                other.write([dict(id='2', text='late arrival')])
            return original(texts)
        with patch.object(Latent, 'fit', side_effect=racing_fit) as fit:
            self.assertEqual(self.m.search('arrival')[0]['id'], '2')
            self.assertEqual(fit.call_count, 2)
        self.assertTrue(self.m.warm()['hybrid'])
        self.assertEqual(self.m.stats()['revision'], 2)

    def test_automatic_repair(self):
        self.add(dict(id='e', text='blue iris'))
        expected = self.m.search('iris')
        for table, field in [('model', 'payload'), ('vectors', 'vec')]:
            with self.subTest(table=table):
                self.m.db.execute(f"UPDATE {table} SET {field}=x'00'")
                peer = self.new()
                self.assertEqual(peer.search('iris'), expected)
                self.assertTrue(peer.warm()['hybrid'])
                self.assertEqual(peer.stats()['revision'], 1)
        # Simulate a cache created by a build without projection metadata.
        self.m.db.execute('DROP TABLE projection')
        with patch.object(Latent, 'fit', side_effect=AssertionError):
            peer = self.new()
            self.assertEqual(peer.search('iris'), expected)
            self.assertTrue(peer.warm()['hybrid'])

    def test_failure_backoff_and_recovery(self):
        self.add(dict(id='one', text='staging only'), dict(id='two', text='production only'))
        with patch('memory.time.monotonic', return_value=100), patch.object(
                Latent, 'fit', side_effect=ImportError('private text')) as fit, patch('sys.stderr') as stderr:
            self.assertEqual(self.m.search('staging')[0]['id'], 'one')
            self.assertFalse(self.m.warm()['hybrid'])
            self.assertFalse(self.m.search('staging', kind='fact'))
            self.assertEqual(fit.call_count, 1)
            self.assertNotIn('private text', str(stderr.write.call_args_list))
            self.assertIn('keyword', str(stderr.write.call_args_list))
        with patch('memory.time.monotonic', return_value=131):
            self.assertEqual(self.m.search('staging')[0]['id'], 'one')
            self.assertTrue(self.m.warm()['hybrid'])
        with patch.object(Latent, 'encode', side_effect=RuntimeError), patch('sys.stderr'):
            self.assertEqual(self.m.search('production')[0]['id'], 'two')
            self.assertFalse(self.m.warm()['hybrid'])
        self.add({'forget': 'two'})
        self.assertFalse(self.m.search('production'))
        self.assertTrue(self.m.warm()['hybrid'])
        with patch.object(self.m, '_fts', side_effect=AssertionError):
            self.assertEqual(self.m.search('unmatched'), [])
            with self.assertRaises(ValueError):
                self.m.search(' ', k=-1)

    def test_dependency_free_fallback(self):
        self.add(dict(id='one', text='blue water'))
        self.m.search('water')
        # -S removes packages. An isolated HOME also suppresses runtime discovery.
        args = [sys.executable, '-S', memory.__file__, '--scope', 'scope', '--root',
                str(self.root/'a'), 'search', 'water']
        proc = subprocess.run(args, check=True, capture_output=True, text=True,
                              env=dict(os.environ, HOME=str(self.root/'no-runtime')))
        self.assertEqual(json.loads(proc.stdout)[0]['id'], 'one')
        self.assertIn('keyword', proc.stderr)

    def test_code_search(self):
        self.add(dict(id='memo', text='Convert an integer to a dictionary'))
        self.m.warm()
        self.assertEqual(self.m.search('dict'), [])  # No expansion of ordinary prose.
        self.add(dict(id='fn', text='def decode(obj):\n    """Parse a dict."""\n    return obj',
                      kind='code'))
        self.assertEqual(self.m.search('dictionary', kind='code')[0]['id'], 'fn')
        self.assertEqual(self.m.search('object')[0]['id'], 'fn')
        self.assertEqual(self.new().warm()['documents'], 2)
        self.add({'forget': 'fn'})
        self.assertEqual(self.m.search('object'), [])

    def test_code_model_routing(self):
        self.add(dict(id='1', text='orchid garden', session='S'),
                 dict(id='2', text='violet trees', session='S'),
                 dict(id='3', text='racing lorry'))
        self.m.train()
        before = self.m.search('violet')
        # A code model option must not affect conversation-only stores.
        choice = dispatch(self.m, {'op': 'train', 'code_model': str(self.root)})
        self.assertTrue(choice['model'].startswith('local-lsa'))
        self.assertEqual(self.m.search('violet'), before)
        self.assertFalse(self.m.search('dict'))

    def test_untrusted_code_model(self):
        self.add(dict(id='fn', text='def area(x): return x*x', kind='code'))
        (self.root/'tokenizer.json').write_bytes(b'{}')
        (self.root/'model.safetensors').write_bytes(b'bad')
        with self.assertRaisesRegex(ValueError, 'SHA-256'):
            self.m.train(code_model=self.root)
        with patch.dict(os.environ, {'MEMENTO_CODE_MODEL': str(self.root)}):
            self.assertFalse(self.m.warm()['hybrid'])
            self.assertEqual(self.m.search('area')[0]['id'], 'fn')
            self.assertFalse(self.m.stats()['trained'])

    def test_code_append_and_filters(self):
        rows = [dict(id=str(i), kind='code', text=f'def read_value_{i}(): return {i}')
                for i in range(1024)]
        self.add(*rows)
        self.m.warm()
        self.add(dict(id='new', kind='code', text='def read_value(): return read_config()'))
        hits = self.m.search('read value config')
        self.assertEqual(hits[0]['id'], 'new')
        fresh = self.new()
        fresh.warm()
        self.assertEqual(hits, fresh.search('read value config'))
        self.assertEqual(self.m.search('read config', kind='fact'), [])
        self.add({'forget': 'new'})
        self.assertEqual(self.m.search('config'), [])

    if args.code_model:
        def test_automatic_code_routing_and_recovery(self):
            from code_model import CodeModel
            self.add(*[dict(id=str(i), text=f'def get_count_{i}(): return {i}') for i in range(9)])
            with patch.dict(os.environ, {'MEMENTO_CODE_MODEL': str(self.root / 'missing')}):
                with patch('sys.stderr'):
                    self.assertTrue(self.m.search('count'))
                    self.assertFalse(self.m.warm()['hybrid'])
            with patch('memory.time.monotonic', return_value=self.m._retry_at + 1):
                self.assertTrue(self.m.search('count'))
            self.assertIsInstance(self.m._hot.model, CodeModel)
            # Even one addition can change the route before a size-based refit.
            self.add(dict(id='memo', text='explore the garden'))
            self.assertEqual(self.m.search('garden')[0]['id'], 'memo')
            self.assertIsInstance(self.m._hot.model, Latent)
            self.add({'forget': 'memo'})
            self.assertTrue(self.m.search('count'))
            self.assertIsInstance(self.m._hot.model, CodeModel)

        def test_code_model_round_trip(self):
            from code_model import CodeModel
            self.add(dict(id='one', text='def parse_args(argv): return argv'),
                     dict(id='two', text='def sqrt(x): return x ** 0.5'),
                     dict(id='three', text='def send_email(msg): pass'))
            info = dispatch(self.m, {'op': 'train', 'code_model': str(args.code_model)})
            self.assertEqual(info, dict(documents=3, dimensions=128, model=CodeModel.model_name))
            self.assertTrue(self.m.warm()['hybrid'])
            cached = "SELECT length(vec) FROM vectors JOIN docs USING(n) WHERE uid='three'"
            self.assertGreater(self.m.db.execute(cached).fetchone()[0], 128 * 4)
            hits = self.m.search('square root of a number')
            self.assertEqual(hits[0]['id'], 'two')
            peer = self.new()
            self.assertEqual(peer.search('square root of a number'), hits)
            with self.assertRaises(OSError):
                self.m.train(code_model=self.root/'absent')
            self.assertEqual(self.m.search('square root of a number'), hits)
            self.add(dict(id='four', kind='code', text='def open_database(db): return connect(db)'))
            self.assertEqual(peer.search('open database', kind='code')[0]['id'], 'four')
            self.assertEqual(self.m.search('open database'), peer.search('open database'))
            self.add({'forget': 'four'})
            self.assertEqual(peer.search('open database', kind='code'), [])
            self.add({'forget': 'three'}, dict(id='five', text='def triangle(x): return x * 3'))
            self.assertIsNone(peer.db.execute(cached).fetchone())
            self.assertNotIn('three', [r['id'] for r in peer.search('send email')])
            self.m.train()
            self.assertEqual(self.m.search('sqrt'), peer.search('sqrt'))
            self.assertTrue(peer.verify()['ok'])

    def test_trained_updates(self):
        self.add(dict(id='1', text='orchid first', session='S'), dict(id='2', text='garden red', session='S'),
                 dict(id='3', text='racing lorry'), dict(id='4', text='pale blue'))
        self.m.train()
        self.m.warm()
        m2 = self.new()
        m2.write([dict(id='5', text='intergalactic mantis', session='A', refs=['2'])])
        r = self.m.search('intergalactic')
        self.assertEqual(r[0]['id'], '5')
        r[0]['refs'].append('fake')
        self.assertEqual(self.m.search('intergalactic')[0]['refs'], ['2'])
        self.assertEqual(m2.search('mantis'), self.m.search('mantis'))
        m2.write([{'forget': '2'}])
        self.assertFalse(self.m.search('intergalactic'))
        self.assertIsNone(self.m.get(uid='5'))
        self.assertTrue(self.m.verify()['ok'])

    def test_partial_crash_before_head(self):
        real = self.m.store.put

        def fail(k, b, t=None):
            if k == 'HEAD':
                raise OSError('failed before commit')
            return real(k, b, t)
        with patch.object(self.m.store, 'put', fail):
            with self.assertRaises(OSError):
                self.add(dict(text='ghost'))
        self.assertFalse(self.new(folder='new').recent())
        self.assertEqual(self.m.stats()['active'], 0)

    def test_unknown_commit_outcome(self):
        real = self.m.store.put

        def fail(k, b, t=None):
            r = real(k, b, t)
            if k == 'HEAD':
                raise OSError('acknowledgement lost')
            return r
        rows = [dict(id='win', text='successful upload')]
        with patch.object(self.m.store, 'put', fail):
            with self.assertRaises(OSError):
                self.m.write(rows, 'w1')
        self.assertTrue(self.m.write(rows, 'w1')['replay'])
        self.assertTrue(self.new(folder='cold').get(uid='win'))

    def test_corrupt_block(self):
        self.add({'text': 'alpha'})
        block = self.m.store.path / 'blocks' / self.m.stats()['head']
        block.write_bytes(b'wrong')
        with self.assertRaises(ValueError):
            self.new(folder='cold')
        with self.assertRaises(ValueError):
            self.m.verify()

    def test_missing_and_rollback(self):
        self.add(dict(text='first'))
        old = self.m.store.get('HEAD')[0]
        self.add(dict(text='second'))
        h = self.m.stats()['head']
        (self.m.store.path / 'blocks' / h).unlink()
        with self.assertRaises(ValueError):
            self.new(folder='cold')
        (self.m.store.path / 'HEAD').write_bytes(old)
        with self.assertRaises(ValueError):
            self.m.sync()

    def test_concurrency(self):
        barrier = threading.Barrier(4)

        def task(n):
            with Memory('scope', self.root / str(n)) as m:
                barrier.wait(10)
                for i in range(3):
                    m.write([dict(id=f'{n}-{i}', text='batch item')], f'{n}-{i}')
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(task, range(4)))
        self.m.sync()
        self.assertEqual(self.m.stats()['recorded'], 12)
        self.assertEqual(self.m.verify()['blocks'], 12)
        self.assertEqual(self.new(folder='fresh').stats(), self.m.stats())

    def test_object_read_count(self):
        for i in range(8):
            self.add(dict(id=str(i), text='cold start'))
        store = make_store(self.root, 'scope', self.objects)
        with patch.object(store, 'get', wraps=store.get) as get:
            fresh = self.new(folder='fresh', store=store)
            self.assertEqual(get.call_count, 9)
            for i in range(30):
                fresh.search('start')
            self.assertEqual(get.call_count, 9)
            self.add({'text': 'delta'})
            fresh.sync()
            self.assertEqual(get.call_count, 11)

    def test_checkpoint(self):
        for i in range(153):
            self.m.write([dict(id=str(i), text="ready to publish")], str(i))
        self.assertEqual(self.m.checkpoint()['created'], 3)
        self.assertEqual(self.m.checkpoint()['created'], 0)
        store = make_store(self.root, 'scope', self.objects)
        with patch.object(store, 'get', wraps=store.get) as get:
            fresh = self.new(folder='packed', store=store)
            self.assertEqual(get.call_count, 4)
            self.assertEqual(fresh.stats(), self.m.stats())
        for pack in (store.path / 'packs').iterdir():
            pack.write_bytes(b"AMP1broken")
        fresh = self.new(folder='badpack')
        self.assertEqual(fresh.stats(), self.m.stats())
        self.assertEqual(fresh.verify()['blocks'], 153)

    def test_checkpoint_increment(self):
        for i in range(24):
            self.add({'text': f'v{i}', 'id': str(i)})
        fresh = self.new(folder='peer')
        for i in range(24, 68):
            self.add({'text': f'v{i}', 'id': str(i)})
        self.m.checkpoint()
        fresh.sync()
        self.assertEqual(fresh.stats(), self.m.stats())
        self.assertEqual(fresh.get(uid='50')['text'], 'v50')

    def test_cli(self):
        args = [sys.executable, memory.__file__, '--scope', 'cli']
        proc = subprocess.run(args + ['write', '--batch', 'one'], input='{"text":"blue","id":"u"}\n{"text":"gold","id":"v"}\n',
                              text=True, capture_output=True, check=True)
        self.assertEqual(json.loads(proc.stdout)['ids'], ['u', 'v'])
        stream = '{"op":"bad"}\n{"op":"get","id":"v"}\n{"op":"search","query":"blue"}\n{"op":"stats"}\n'
        proc = subprocess.run(args + ['serve'], input=stream, text=True, capture_output=True, check=True)
        errors, got, hit, stats = map(json.loads, proc.stdout.splitlines())
        self.assertIn('error', errors)
        self.assertEqual(got['result']['text'], 'gold')
        self.assertEqual(hit['result'][0]['id'], 'u')
        self.assertTrue(stats['result']['trained'])

    def test_s3_validation(self):
        with patch.dict(os.environ, {'MEMORY_ENDPOINT_URL': 'http://example.com'}):
            with self.assertRaises(ValueError):
                S3('s3://bucket', 'test')
        with self.assertRaises(ValueError):
            S3('s3://bucket/../bad', 'test')
        with self.assertRaises(ValueError):
            self.m.store.get('../../elsewhere')

    def test_s3_protocol(self):
        # Local HTTP fixture validates signed headers, payload, AWS4 derivation and ETag writes.
        objects = {}

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args): pass

            def handle_one(self):
                b = self.rfile.read(int(self.headers.get('Content-Length', '0')))
                auth = self.headers.get('Authorization', '')
                signer, names, sig = auth.split(', ')
                access, *scope = signer.split('=')[1].split('/')
                valid = (access == 'bench' and scope[1:] == ['us-east-1', 's3', 'aws4_request']
                         and self.headers.get('x-amz-security-token') == 'test-session'
                         and scope[0] == self.headers['x-amz-date'][:8])
                names = names.split('=')[1]
                payload = hashlib.sha256(b).hexdigest()
                valid &= self.headers['x-amz-content-sha256'] == payload
                canonical = ''.join(f'{n}:{self.headers[n]}\n' for n in names.split(';'))
                string = f"{self.command}\n{self.path}\n\n{canonical}\n{names}\n{payload}"
                tosign = 'AWS4-HMAC-SHA256\n' + \
                    self.headers['x-amz-date'] + '\n' + \
                    '/'.join(scope) + '\n' + hashlib.sha256(string.encode()).hexdigest()
                key = b'AWS4test-secret'
                for part in scope:
                    key = hmac.new(key, part.encode(), hashlib.sha256).digest()
                valid &= hmac.compare_digest(
                    hmac.new(key, tosign.encode(), hashlib.sha256).hexdigest(), sig.split('=')[1])
                if not valid:
                    return self.send_error(403)
                obj = objects.get(self.path)
                if self.command == 'PUT':
                    if self.headers.get('If-None-Match') == '*':
                        if obj:
                            return self.send_error(412)
                    elif not obj or self.headers.get('If-Match') != obj[0]:
                        return self.send_error(412)
                    obj = objects[self.path] = ('"' + hashlib.sha256(b).hexdigest() + '"', b)
                elif obj is None:
                    return self.send_error(404)
                self.send_response(200)
                self.send_header('ETag', obj[0])
                self.end_headers()
                if self.command == 'GET':
                    self.wfile.write(obj[1])
            do_GET = handle_one
            do_PUT = handle_one
        srv = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        with patch.dict(os.environ, dict(MEMORY_OBJECTS='s3://private/demo', MEMORY_REGION='us-east-1',
                                         MEMORY_ENDPOINT_URL=f'http://127.0.0.1:{srv.server_port}', AWS_ACCESS_KEY_ID='bench',
                                         AWS_SECRET_ACCESS_KEY='test-secret', AWS_SESSION_TOKEN='test-session')):
            a = self.new(folder='s3a')
            a.write([{'text': 'first'}])
            old = a.store.get('HEAD')[1]
            a.write([{'text': 'second'}])
            with self.assertRaises(Conflict):
                a.store.put('HEAD', b'old', old)
            with self.assertRaises(Conflict):
                a.store.put('HEAD', b'old')
            b = self.new(folder='s3b')
            self.assertEqual(b.verify()['blocks'], 2)
            self.assertEqual(b.stats(), a.stats())
            with patch.dict(os.environ, {'AWS_SECRET_ACCESS_KEY': 'wrong'}):
                with self.assertRaises(OSError):
                    b.sync()



if args.action=='tests':
    suite=unittest.defaultTestLoader.loadTestsFromTestCase(Case)
    raise SystemExit(0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1)
out=Path(tempfile.mkdtemp(dir=".",prefix=args.action+"-"))
print("Results",out.resolve(),flush=True)
if args.action=='scale':
    probe(out)
else:
    methods=['basic','resident','hybrid','resurface','insight'] if args.method=='all' else [args.method]
    tasks=['text','code'] if args.task=='both' else [args.task]
    for task in tasks:
        for method in methods:
            evaluate(args.split,method,task,args.limit,args.rounds or (1 if method=='insight' else 3),out)
