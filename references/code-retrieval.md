# Code retrieval benchmark

On the 500 CoSQA test questions, the [Potion Code v2](https://huggingface.co/minishlab/potion-code-16M-v2/tree/e9d2a44ca6a05ac6685f3b23709ea57eb7352d5b) index retrieved the correct function in 372 cases. Claude-Mem retrieved 342 and the [previous Memento hybrid](https://github.com/s1liconcow/memento/tree/d9c51eef271e8018a8d7de7cb4ae47db038a3897) retrieved 301. Each system searched the same 6,267 functions.

## Code search

| Method | Recall@1 | Recall@10 | MRR@10 | Median ms | p95 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Memento with Potion Code v2 | 37.2% | 74.4% | 0.482 | 0.183 | 0.254 |
| Claude-Mem with Granite | 31.4% | 68.4% | 0.433 | 19.631 | 25.066 |
| Memento warm keywords | 29.6% | 64.2% | 0.405 | 0.066 | 0.099 |
| Memento with local LSA | 29.4% | 64.0% | 0.401 | 0.147 | 0.188 |
| Previous hybrid | 27.4% | 60.2% | 0.372 | 0.239 | 0.317 |
| Previous warm keywords | 25.4% | 60.0% | 0.357 | 0.080 | 0.120 |

The code model found 68 functions missed by Claude-Mem and missed 38 found by Claude-Mem. The recall@10 difference was +6.0 percentage points (95% paired bootstrap interval +2.0 to +10.0). The improvement over the previous hybrid was +14.2 points (+10.4 to +17.8). These exploratory intervals resample questions 10,000 times. They measure variation in this test set under fixed systems.

The keyword-only rows are evaluation baselines. [Setup and search](../README.md#search-source-code) now install and select the code model automatically. On the separate 500 development questions the code model reached 77.8% recall@10. Development used those questions to compare field weights, aliases, encoders and projection sizes. Training the index uses only the stored documents. The pretrained models may have seen overlapping public code.

## Conversation checks

The same training command kept the existing latent semantic analysis (LSA) model for every conversation store. Before and after rankings matched exactly for the first ten records on all 1,716 questions, both for warm keyword and hybrid search.

| Benchmark | Questions | Hybrid recall@10 before and after | Median ms before | Median ms after |
| --- | ---: | ---: | ---: | ---: |
| [LoCoMo](https://github.com/snap-research/locomo) | 1,297 | 67.3% | 0.108 | 0.097 |
| [LongMemEval-S](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned) | 419 | 95.7% | 0.097 | 0.082 |

LoCoMo uses 5,094 turns from eight held-out conversations with resolvable evidence. LongMemEval-S uses 19,864 sessions across 419 independent histories, indexing the user turns. The latter excludes 30 abstentions and 51 questions without user-side evidence. Recall@10 averages the fraction of required evidence IDs retrieved for each question.

## Timing and costs

Each query ran on one CPU on a Linux AMD EPYC 9V45 host. Old and new searches alternated order for the same questions. The tables pool three shuffled passes over warm local indexes with independent corpora running concurrently. Timing includes encoding, ranking and result construction. Different machine load affects absolute timings. In a separate run with other benchmark workers stopped, 5,000 CoSQA calls per version reduced median hybrid latency from 0.168 to 0.124 ms and p95 from 0.256 to 0.199 ms.

In a fresh-store check, training and warming took 2.79 seconds versus 1.66 seconds before. The trained SQLite cache grew from 13.2 to 30.3 MB. Starting a fresh CLI for each of 12 development questions took 478 ms at the median versus 576 ms before. Use a persistent process for repeated queries.

The comparison used [Claude-Mem 17.15.0](https://github.com/thedotmack/claude-mem/tree/da35066b419c84d7519e4f3b8218e1d189e4806e) with its search orchestrator, keyword fusion and fresh Granite 97M multilingual R2 q8 query embeddings. The reference run used one text line per record across systems. The project evaluator also returned 74.4% on the original multiline functions. This is a retrieval evaluation. It excludes answer generation, agent decisions and network services.

## Automatic hybrid search

We replayed all 2,216 questions from 428 fresh scopes using `search` directly, with no explicit training or warm-up command. The ordered top ten matched the [manually trained hybrid](https://github.com/s1liconcow/memento/tree/430f5c970218d51c461ebfca66d7b60fefc768c4) on every question across three shuffled passes. Recall@10 held at 74.4% for CoSQA, 67.3% for LoCoMo and 95.7% for LongMemEval-S user evidence. This check reused the earlier reference rankings.

In a separate single-worker run, we alternated automatic and manually trained searches on the same questions. Warm latency includes query encoding, ranking and result construction.

| Benchmark | Calls per version | Manual median / p95 | Automatic median / p95 |
| --- | ---: | ---: | ---: |
| CoSQA | 5,000 | 0.124 / 0.156 ms | 0.119 / 0.150 ms |
| LoCoMo | 3,891 | 0.061 / 0.086 ms | 0.061 / 0.084 ms |

The first automatic CoSQA search took 1.91 seconds, including the fit and loading the index. The corresponding manual fit, warm-up and first search took 1.88 seconds. A persistent MCP or JSONL process reuses the loaded index. These measurements are from a single machine and small timing differences can vary between runs.

## Reproduce the Memento results

Follow the [test setup](../README.md#test-and-benchmark) instructions first. The project evaluator runs the Memento side of the comparison on [CoSQA](https://github.com/Jun-jie-Huang/CoCLR) and LoCoMo. The external Claude-Mem and LongMemEval-S comparisons use a separate harness.

```sh
python memento-eval.py fetch
python memento-eval.py tests
python memento-eval.py bench --method resident --task code
python memento-eval.py bench --method hybrid --task code
python memento-eval.py bench --method hybrid --task text
```
