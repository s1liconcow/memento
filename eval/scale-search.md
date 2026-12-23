# Search latency across 100,000 memories

Median search latency fell from **24.45 ms to 0.76 ms** on Memento’s `topic_10pct` workload. Each query matches 10,000 records. The workload cycles through four topics, so it favors reuse. For the first request for each topic in a session, latency fell from 26.48 to 14.30 ms.

[Measurements and build identifiers](scale-paired.json) · [Paired adapter](scale_pair.py) · [Original scale probe](scale.py) · [Offline audit](test_scale_pair.py)

## Results

We set a target of at least 25% lower median latency in each round. Each comparison used 12 pairs of fresh MCP processes, with six pairs in each order. The table reports geometric means of the per-process medians. The baseline for each row was measured again in the same experiment as its candidate.

| Comparison | Before | After | Latency reduction | 95% paired interval | Faster pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original to round 1 | 20.499 ms | 12.850 ms | **37.3%** | 27.7% to 44.4% | 11/12 |
| Round 1 to round 2 | 12.252 ms | 0.878 ms | **92.8%** | 90.5% to 94.4% | 12/12 |
| Original to final | 24.449 ms | 0.758 ms | **96.9%** | 96.1% to 97.5% | 12/12 |

The direct original-to-final measurement used a fresh set of pairs. Both rounds cleared the target at the lower end of their intervals.

### How much depends on repetition?

Each 40-call sequence has four first requests and 36 follow-ups. We chose the full sequence as the primary metric before testing and split it by request order to explain the result.

| Requests within each process | Original | Final | Latency reduction | 95% paired interval |
| --- | ---: | ---: | ---: | ---: |
| First search for each topic | 26.479 ms | 14.300 ms | **46.0%** | 34.6% to 57.9% |
| Repeated topic searches | 24.323 ms | 0.704 ms | **97.1%** | 96.4% to 97.7% |

Round two helped most on repeated searches. Compared with round one, their median fell 93.7%. For the first four calls, the estimated reduction was 10.6% with an interval from −26.5% to 34.4%. These measurements do not establish a new speedup for first-time searches in round two.

The same 40 replies, including their order and formatting, had the same SHA-256 digest in all 72 timed sessions. Each comparison also checked 35 distinct searches outside the four timed topics, 48 unique identifiers and 48 exact key reads. All 393 additional request pairs returned identical text. These checks cover eligibility, empty results, project and team scopes, exclusions, and different output budgets. This experiment measures search latency. It provides no estimate of downstream model accuracy or production cache hit rates.

## What changed

1. [Round one](https://github.com/s1liconcow/memento/commit/6fe9e7261cc5b77c74ed1858ea708769109d508d) removes a document lookup for every full-text match when all rows in the authorized view are eligible. For a typical topic, SQLite used to fetch 10,000 document rows before retaining 72 candidates. The new path uses the existing expiry index and the FTS table. The BM25 column weights, row-ID tie break and candidate limit stay the same.
2. [Round two](https://github.com/s1liconcow/memento/commit/80a51360377308386e76c2699182e75dde49a2c6) reuses the ordered candidate IDs across follow-ups. Exact symbol matches, scoring, graph traversal, exclusions, the requested number of results and token clipping still run on every call.

Five agents, including the coordinator, used [Ensemble](https://github.com/s1liconcow/Ensemble) and a private Memento store to exchange evidence. The trace review found repeated terms across agents. Separate CLI processes cannot share a process-local cache. In same-session MCP probes, changing the result count and token budget changed the response bytes while keeping the same full-text lookup. On round one, the first four calls had a pooled median of 10.69 ms and the next 36 had a pooled median of 11.45 ms. This motivated caching the intermediate candidate IDs. A cache of whole answers would have missed these follow-ups.

The cache holds up to 32 search expressions of at most 4 KiB each and up to 72 IDs per entry. It skips zero- and one-hit queries. It belongs to one engine in one authorized view and never writes search terms to disk. A filter that narrows the project set or kind still runs the filtered SQL before applying the result limit. The cache cannot supply entries during a write transaction.

Within the read snapshot, Memento checks the connection's change count, SQLite's data version and the last expiry deadline reached. A write from the same or another connection invalidates previous candidates. At a fixed database version, the latest elapsed deadline identifies exactly which rows have expired. Clock reversal therefore also invalidates the window when eligibility changes. If any record has expired, a miss runs the filtered query to fill all eligible slots.

## Follow-up checks

- **Changed request options.** We issued 30 distinct requests across six additional topics. Each topic had five combinations of result count, detail, token budget and exclusions. The six sessions returned identical ordered output. The per-session medians for the 24 follow-ups were 9.36–12.64 ms on round one and 0.40–0.85 ms on the final build.
- **Expired evidence.** An early version turned off reuse if any row had expired. We expired one unrelated record in an isolated copy of the projection and ran the same 40 searches. The two medians were 21.24–23.47 ms on round one and 0.58–0.76 ms on the final build, with identical output. This motivated the last-deadline check. Unit and MCP tests also cover actual top matches expiring, a writer committing during a pinned read, rollback and eviction.
- **Tail latency.** A single mixed-query check on the earlier cache version showed a higher p95. A follow-up with 12 balanced pairs gave 205.5 ms for round one and 180.6 ms for that version, with a wide interval for the reduction (−38.4% to +42.4%). There is no clear p95 change in that check. The single 35-search check on the revised build had a p95 of 305.9 ms versus 188.0 ms for round one. In the separate original-to-final check, p95 went from 155.7 to 85.3 ms. These small samples on a shared host cannot establish a tail-latency trend.
- **Restore and exact reads.** The one-shot original and final runs restored in 15.52 s and 13.99 s. Median key reads took 0.265 and 0.109 ms. Rare searches took 0.606 and 0.188 ms. All standalone runs used the same 69,066,752-byte SQLite projection. A four-pair restore check on the earlier cache version measured 14.73 s versus 15.75 s, with a latency reduction interval of −22.3% to +6.5%. Host variability makes the secondary timings inconclusive.

The development measurements in the JSON preserve the superseded candidate and the reason for its revision. The published comparisons use the final expiry-aware binary. The original unmodified scale probe also ran once per build. It includes startup, restore and concurrent lookup checks. Its individual timings are descriptive.

## Reproduce

The host was Linux x86-64 with nine visible CPUs, Rust 1.100.0 and Python 3.12.16. The [Ensemble runner](https://github.com/s1liconcow/Ensemble/tree/64516df3f653dc63382d6a35b67284998f4efae5) balances execution order and resamples the 12 paired log ratios 10,000 times. Intervals are approximate and describe variation on this host. The workload is a single synthetic fixture of 2,000 projects across 100 teams. The fixture generator creates 50 decisions per project, ten equally common topics and a unique runbook ID per decision.

Each run opens the same pre-synced database in a fresh read-only MCP session. A status call and one rare lookup warm the engine. We time only the 40 stdio search calls with the stock `topic_10pct` terms, `k=4` and `tokens=220`. The paired adapter omits the standalone script's preceding batches of 200 gets and 150 rare lookups. Timing includes the client request, server work and response validation. The seed randomizes run order within a balanced schedule. All pairs use the same queries and corpus, so they measure process and host variability.

Run from a full checkout of this repository with Cargo, Git and Python installed. Use a fresh scratch directory for each run. The three builds share compiled dependencies.

```bash
set -euo pipefail
D="$(mktemp -d)"
git clone -q https://github.com/s1liconcow/Ensemble.git "$D/Ensemble"
git -C "$D/Ensemble" show 64516df3f653dc63382d6a35b67284998f4efae5:scripts/paired.py > "$D/paired.py"

build_memento() {
  mkdir "$D/src-$1"
  git archive "$2" | tar -x -C "$D/src-$1"
  touch "$D/src-$1/src/main.rs"
  CARGO_TARGET_DIR="$D/target" cargo build --release --locked --manifest-path "$D/src-$1/Cargo.toml"
  cp "$D/target/release/memento" "$D/$1"
}
build_memento base 332870b3718df1087cbed41850852ab584fd3550
build_memento r1 6fe9e7261cc5b77c74ed1858ea708769109d508d
build_memento final 80a51360377308386e76c2699182e75dde49a2c6
python3 eval/scale_pair.py --prepare "$D/view" --baseline "$D/base"

compare_memento() {
  python3 "$D/paired.py" --base "$D/$1" --candidate "$D/$2" \
    --pairs 12 --direction lower --margin-pct 33.33333333333334 \
    --seed "$3" --out "$D/$4.jsonl" -- python3 eval/scale_pair.py \
    --fixture "$D/view/config.json" --raw-dir "$D/$4-arms"
  export ENSEMBLE_TMP="$D" ENSEMBLE_SEED="$5"
  ENSEMBLE_TARGET="$D/$1" python3 eval/scale_pair.py \
    --guardrails "$D/view/config.json" --raw-dir "$D/$4-checks"
  ENSEMBLE_TARGET="$D/$2" python3 eval/scale_pair.py \
    --guardrails "$D/view/config.json" --raw-dir "$D/$4-checks" \
    --reference "$D/$4-checks/$5-$1-"*.json
}
compare_memento base r1 671923 first 33481
compare_memento r1 final 5361901 confirmed 390513
compare_memento base final 4211093 verified 392831
python3 eval/test_scale_pair.py
```

The runner reports speedup. For a reported gain of `g` percent, the latency reduction in percent is `100 * g / (100 + g)`. The command uses a 33⅓% speedup threshold to enforce a 25% latency reduction. The offline test recalculates the published table and intervals from individual timings recorded to the nearest nanosecond. The archived evidence contains timings and digests only for the synthetic workloads. Team memory contents and private traces stay outside the repository.
