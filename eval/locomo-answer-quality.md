# LoCoMo answer review

**Cloudflare Clef Flash rejected 134 of 1,540 baseline answers, 108 after ranking and 80 after reader review.** The two rounds reduced errors by 19.4% and 25.9%. Only the second cleared the 25% target. A subsequent experiment kept every direct answer fixed and changed the supporting evidence. It reached **75 errors**, down 44.0% overall. Its first round also fell short.

[Try the MCP client](../examples/answer-review.md) · [Cloudflare scores](locomo_clef.json) · [Replay and audit code](locomo_clef.py) · [Local evaluation](#local-evaluation) · [Reproduce](#reproduce-the-results)

## Cloudflare evaluation

We graded all 1,540 category 1–4 questions in the ten [LoCoMo](https://snap-research.github.io/locomo/) conversations, including four without usable evidence IDs. The [earlier benchmark](README.md#answering-questions-about-long-chats) excluded category 5, and we kept that choice. An error is a rejected answer. Each question has equal weight in the error counts. Reductions compare the new error count with the preceding one. The conversation mean gives each history equal weight.

### Frozen answers

We rebuilt all five saved answer sets from the Memento search traces, drafts and reader decisions. Their file hashes matched the earlier experiments. We graded the baseline again alongside the candidates using [Clef Flash](https://developers.cloudflare.com/workers-ai/models/clef-flash/) on December 23, 2026. Thirty-four of the 1,540 baseline probabilities changed from the archived results. Every pass or fail stayed the same.

| Version | Errors | Accuracy | Conversation mean | Fixed | Regressed | Error reduction | Paired 95% interval |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Dated baseline | 134 | 91.30% | 91.27% | | | | |
| Round 1, ranked quotes and list coverage | 108 | 92.99% | 92.99% | 42 | 16 | 19.4% | 10.8% to 27.1% |
| Round 2, reviewed text and quotes | 80 | 94.81% | 95.00% | 44 | 16 | 25.9% | 12.3% to 41.3% |
| Baseline to round 2 | 80 | 94.81% | 95.00% | 68 | 14 | 40.3% | 28.8% to 54.7% |

The earlier two-quote experiment scored 134 → 116 → 84 errors under the same judge, a 13.4% reduction followed by 27.6%. The same five agents ran both original experiments. The [workflow below](#how-the-follow-up-changed-the-workflow) describes the reader and retrieval budgets.

### What the reader contributed

The review changed both the answer and the supporting turns. After seeing preliminary totals we crossed the two choices, preserving the direct text and quoted passages verbatim. Each cell counts rejections on all 1,540 questions.

| Direct answer | Ranked quotes | Reader-selected quotes |
| --- | ---: | ---: |
| Original draft | 108 | 77 |
| Reader revision | 110 | 80 |

Changing the sources fixed 45 answers and lost 14 with the draft held constant. The 146 text edits alone had little effect. Two identical answers changed grade when a neighboring answer in their batch changed. The judge assesses the response including its quotes. A higher score can reflect better support even when the direct answer is still wrong.

### Exploratory evidence experiment

The [optional client](../examples/answer-review.md) now emits two extra outputs. Both preserve all direct drafts. We developed this comparison after seeing the aggregate results, inspecting examples from conversations 26, 30 and 41, and checking reference coverage across the dataset. We used the same questions for evaluation. These are exploratory results on familiar data.

1. **Focused evidence** prefers the named speaker and keeps replies that add relevant details. It looks for a date match and nearby context on the same day. It selected 3,463 turns, down from 3,595. At least one reference turn was present on 1,269 of 1,536 eligible questions, up from 1,262.
2. **Checked sources** substitutes the earlier readers' source choices, with 1,413 reference hits. Readers had access to the full transcript and the original hints. We reused their choices without another reader call. Both versions include calendar notes outside the quotations on relevant questions.

| Version | Errors | Accuracy | Conversation mean | Fixed | Regressed | Error reduction | Paired 95% interval |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Same dated baseline | 134 | 91.30% | 91.27% | | | | |
| Round 1, focused evidence | 106 | 93.12% | 93.07% | 45 | 17 | 20.9% | 9.3% to 33.9% |
| Round 2, checked sources | 75 | 95.13% | 95.36% | 42 | 11 | 29.2% | 20.3% to 42.1% |
| Baseline to round 2 | 75 | 95.13% | 95.36% | 68 | 9 | 44.0% | 33.3% to 57.7% |

Two successive 25% reductions would allow at most 100 and then 75 errors. The final count reaches that cumulative target. The first round missed by six. Calendar notes alone changed the reviewed-source result from 77 to 75 errors, with seven fixes and five regressions. That small difference is inconclusive.

| LoCoMo category | Questions | Baseline errors | Focused errors | Checked errors |
| --- | ---: | ---: | ---: | ---: |
| Multi-hop | 282 | 25 | 21 | 15 |
| Temporal | 321 | 43 | 33 | 19 |
| Open-domain | 96 | 21 | 22 | 16 |
| Single-hop | 841 | 45 | 30 | 25 |

### What the scores establish

We used the original [solo rubric](locomo.py) with up to five questions in the original groups. The judge saw a question, reference, evidence and one candidate per case. Scores of at least 0.5 passed. Identical whole requests shared a single result within this run. All nine versions together took 1,960 distinct requests, 9,674 individual decisions and 3,830,948 reported input tokens. No raw prompts, transcripts or reader text are in the public score file.

Clef rejected 22 of 742 final responses containing the entire reference as a case-insensitive substring. A match may occur inside a quotation. We kept every verdict. Judge choice and batch context matter. The intervals resample ten paired histories 20,000 times with seed 531779. Neither stage establishes a 25% minimum. These estimates cover the optional client plus a reader with full history access. They do not isolate Rust retrieval, establish performance on new conversations or measure the direct answer alone.

## Local evaluation

A blinded local evaluator found **24 errors in the baseline, 14 after evidence selection and 6 after reader review** on 1,540 questions. The reductions were 41.7% and 57.1%. This was an exploratory follow-up after an initial run missed both targets. Both intervals extend below 25%. The strongest result is the combined change, with 20 previously missed questions fixed and two regressions.

[Try the optional MCP client](../examples/answer-review.md) · [First run](locomo_blind.json) · [Follow-up](locomo_complete.json) · [Scorer](locomo_blind.py) · [Grading instructions](locomo-blind-rubric.txt)

The local judge was an independent Codex agent. It saw three anonymized responses together and applied the sufficiency rubric to each. It accepted substantially more answers than Clef. Compare numbers within the same judge and presentation.

### Follow-up results

| Answer version | Errors | Accuracy by question | Mean by conversation | Fixed | Regressed | Error reduction | Paired 95% interval |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Archived Codex answer with dated excerpts | 24 | 98.44% | 98.45% | | | | |
| Round 1, ranked sources with list coverage | 14 | 99.09% | 99.08% | 10 | 0 | 41.7% | 22.6% to 75.0% |
| Round 2, reviewed answer and sources | 6 | 99.61% | 99.58% | 11 | 3 | 57.1% | 0.0% to 80.0% |
| Round 2 compared directly with the archive | 6 | 99.61% | 99.58% | 20 | 2 | 75.0% | 59.1% to 92.9% |

The net gain is 18 of 1,540 questions, or 1.17 percentage points. The final result includes a second reader pass and a check for lost details. The experiment measures the combined workflow. It does not estimate a change to the default Rust search engine or the effect of the memory store in isolation.

### What we learned from the first run

The first candidate used at most two dated quotes. A reviewer then checked the transcript and proposed revisions. We used conversations 26, 30 and 41 to develop the selection method and froze the protocol before releasing the other seven to readers. These histories had already been used in the published study.

| First run | Questions | Archive errors | Ranked errors | Reviewed errors |
| --- | ---: | ---: | ---: | ---: |
| Development | 385 | 4 | 3 | 6 |
| Remaining seven histories | 1,155 | 19 | 15 | 11 |
| All histories | 1,540 | 23 | 18 | 17 |

The first round fixed eight and lost three, a 21.7% reduction. The second fixed ten and lost nine, a 5.6% reduction. Of the 1,540 drafts, 144 were edited. All nine second-round regressions were in that group. Several revisions condensed a correct list and dropped relevant details. For multi-hop questions, the first round increased errors from nine to twelve.

The team also tested a four-quote limit during development. On 347 questions naming a single speaker, the number with at least one quote from someone else rose from 45 to 117. Other speakers can provide useful evidence. This diagnostic motivated checking adjacent replies and retaining complementary evidence selectively.

### How the follow-up changed the workflow

1. **Select sources for each draft.** Memento indexes only the current conversation in a temporary local store. It searches for the question and again for the question with the draft, with ten hits and 1,800 tokens per search. The selector uses both rankings and the full transcript, including speaker attribution, rare terms, specific phrases, date anchors, captions and adjacent turns. It prefers sources covering different facts. For likely lists it preserves distinct original citations alongside the top two, up to four turns. This changed 478 first-round responses from the initial experiment. Direct drafts stayed fixed.
2. **Check the answer against the timeline.** Three readers split ten conversations. Each saw dated source text, questions, draft answers and turn hints, without references, scores or category labels for the assigned histories. They checked dates, attribution, plans, completed events and omissions. The follow-up revisited every changed draft, every answer with three or more proposed citations, and likely enumerations. These overlapping criteria selected 927 rows. The reader could restore a draft, retain a correction or supply a more complete answer. The final set changed 146 direct answers from the original. Quote text was reconstructed from one to four validated source IDs.

The same five agents, including the coordinator, used [Ensemble](https://github.com/s1liconcow/Ensemble/tree/64516df3f653dc63382d6a35b67284998f4efae5) and a private Memento project log. The analysis used the two search rankings, speaker and date coverage, selected sources and changes in the reader output. The roles shared a workspace. Blinding relied on the assigned inputs and instructions. Readers included GPT-6.2 Sol and GPT-6.3 Astra. The primary grader was a separate GPT-6.2 Sol agent. No reader graded their own conversation in the secondary checks.

| Cost and evidence | Original | Round 1 | Round 2 |
| --- | ---: | ---: | ---: |
| Cited turns | 2,682 | 3,595 | 3,171 |
| Mean words per answer with sources | 69.8 | 107.6 | 101.1 |
| At least one reference turn, out of 1,536 | 972 | 1,262 | 1,413 |
| Every usable reference turn, out of 1,536 | 766 | 1,017 | 1,212 |

The final answers were 45% longer on average. Both the extra context and the reader work can affect the grade. Reference coverage is a separate retrieval diagnostic. The reference IDs were used for evaluation only. Runtime and token savings were outside this test.

### Reliability of local grading

All follow-up decisions were made again, including the unchanged control. Within each question the three answers appeared in a newly randomized order. When candidates shared a draft or passage, the ballot displayed that text once and identified precisely which candidate included it. The scorer validates each full answer and each 15-question window against the private replay. Model knowledge, the presence of alternatives, repeated exposure to the corpus, and a permissive sufficiency threshold may all affect these judgments.

- The baseline changed grade on three identical answers across runs. Two flipped to failure and one to success. That changed the count from 23 to 24.
- A separate agent checked the first 15 shuffled questions in each history, covering 450 decisions per run. Agreement was 446/450 in the initial run and 444/450 in the follow-up. The primary judge rejected only two of the follow-up sample's 450 answers. The second judges rejected those two and six more. High agreement mostly reflects the high pass rate. All original decisions stand.
- Intervals resample ten paired histories with replacement 20,000 times using seed 531779. We pool errors within each draw and omit draws with zero baseline errors. Three draws were undefined for the second follow-up comparison. The intervals capture variation across conversations. They omit judge variance, model training overlap and selection after earlier experiments.
- The follow-up used aggregate results and development examples from the first run. There was no untouched confirmation set left. Its two point estimates exceeded the target, but these data cannot establish a 25% minimum for either stage. A new, separately graded evaluation would provide stronger evidence.

## Reproduce the results

### Replay the local grades

For the public audit, use Python 3.12 from the repository root. No network or credentials are needed. The JSON files contain verdicts, citation matches and answer digests. Each three-character verdict is in archive, ranked, reviewed order, with 1 for a pass. Rows use the original reader's shuffled order. A citation entry of `---` marks missing usable references. The public audit recomputes statistics. It cannot independently decide whether the judgments were right.

```sh
python3 eval/locomo_blind.py audit
python3 eval/locomo_blind.py audit eval/locomo_complete.json
python3 eval/test_grounding.py
```

For a full replay, build the release binary and obtain the [pinned LoCoMo data and Potion files](README.md#reproduce-the-comparison). Set `D` to the directory containing `locomo10.json` and `model/`. Set `ZIP` to the private `Memento-LoCoMo-answer-replay.zip`. It contains the draft answers, reviews, source selections and anonymous decisions. It omits the dialogues and weights. The following commands run locally.

```bash
set -euo pipefail
cargo build --release --locked
P=$(mktemp -d)
R="$P/input"
W="$P/work"
T="$W/complete"
unzip -q "$ZIP" -d "$R"
(cd "$R" && sha256sum --quiet -c MANIFEST.sha256)
python3 eval/locomo_sources.py prepare "$D/locomo10.json" "$R" "$D/model"
python3 eval/locomo_review.py prepare "$D/locomo10.json" "$W" "$R" "$D/model" --jobs 3
python3 eval/locomo_review.py review "$D/locomo10.json" "$W" "$R" "$R/reviews"
python3 eval/locomo_review.py complete "$D/locomo10.json" "$W" "$R" "$R/reviews" --checks "$R/checks"
python3 eval/locomo_blind.py score "$D/locomo10.json" "$R" "$W" "$R/reviews" "$R/first" > "$P/first.json"
python3 eval/locomo_blind.py score "$D/locomo10.json" "$R" "$T" "$T/reviews" "$R/second" --followup > "$P/second.json"
diff -q eval/locomo_blind.json "$P/first.json"
diff -q eval/locomo_complete.json "$P/second.json"
```

To run a new evaluation, use `pack` in place of `score` with a fresh votes directory, and give the judge only the generated `judge/` subdirectory. The local vote files use one JSON object per window with `first`, `last`, the input window's `sha256` and an array of three-bit `votes` in A/B/C order. Place them under `votes/conv-N/` with the same file stem. Use `replicate/conv-N/` for the independent first-window checks. Review decisions are model outputs, so new runs can differ.

### Replay the Cloudflare grades

The public audit recomputes errors, per-category counts, transitions, conversation means and paired intervals from the nine probabilities on each row in [locomo_clef.json](locomo_clef.json). Its `arms` field gives column order. The rows follow each history's original category 1–4 question order, before the reader shuffle.

```sh
python3 eval/locomo_clef.py audit
python3 eval/test_locomo.py
```

For a private replay, run the local preparation above through both `diff` checks. Add the [pinned Honcho archive](README.md#replay-the-answer-evaluation) at `$D/honcho.json` to verify question alignment. Set `CLEF_ZIP` to `Memento-LoCoMo-Clef-verdicts.zip`. It contains the numeric result objects keyed by the SHA-256 of the request. The full replay verifies the response manifest and token counts as well as every probability.

```bash
set -euo pipefail
J=$(mktemp -d)
python3 eval/locomo_clef.py export "$D" "$R" "$W" "$J"
unzip -q "$CLEF_ZIP" -d "$J"
python3 eval/locomo_clef.py score "$D" "$R" "$W" "$J" > "$P/clef.json"
diff -q eval/locomo_clef.json "$P/clef.json"
```

These commands run offline. For a new paid evaluation, use a fresh directory and replace the unzip step with the [Workers AI submission loop](README.md#replay-the-answer-evaluation), using just `"$J"` as the run directory. Only `blind/*.json` holds requests. Keep the matching result object in `verdicts/` with the same name. New scores can differ. Obtain permission to share any private data before submitting it.

The [LoCoMo dataset](https://snap-research.github.io/locomo/) is by Maharana et al. (ACL 2024) and is licensed [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/). Respect the license and keep the private replay and source text out of public version control.
