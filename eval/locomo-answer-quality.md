# LoCoMo answer review

A blinded local evaluator found **24 errors in the baseline, 14 after evidence selection and 6 after reader review** on 1,540 questions. The reductions were 41.7% and 57.1%. This was an exploratory follow-up after an initial run missed both targets. Both intervals extend below 25%. The strongest result is the combined change, with 20 previously missed questions fixed and two regressions.

[Try the optional MCP client](../examples/answer-review.md) · [First run](locomo_blind.json) · [Follow-up](locomo_complete.json) · [Scorer](locomo_blind.py) · [Grading instructions](locomo-blind-rubric.txt)

## What the numbers measure

We compared answers to every category 1–4 question in the ten [LoCoMo](https://snap-research.github.io/locomo/) conversations. This includes four questions without a usable evidence ID. Category 5 was excluded, as in the original test. An error is a rejected answer. We gave every question equal weight and computed each reduction as one minus the candidate error count divided by the preceding error count.

The [previous evaluation](README.md#locomo-answer-quality) used Clef Flash to judge the dated answers separately. Its 134 errors and 91.27% conversation average reproduced from the original files. All 1,252 archived request hashes matched. **The new evaluations used an independent Codex agent as the judge.** It saw the three anonymized responses together and applied the sufficiency rubric to each one. It accepted many more baseline answers than Clef did. There are no new Clef scores here. Only comparisons within a run use the same judge and presentation.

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

## Reliability

All follow-up decisions were made again, including the unchanged control. Within each question the three answers appeared in a newly randomized order. When candidates shared a draft or passage, the ballot displayed that text once and identified precisely which candidate included it. The scorer validates each full answer and each 15-question window against the private replay. Model knowledge, the presence of alternatives, repeated exposure to the corpus, and a permissive sufficiency threshold may all affect these judgments.

- The baseline changed grade on three identical answers across runs. Two flipped to failure and one to success. That changed the count from 23 to 24.
- A separate agent checked the first 15 shuffled questions in each history, covering 450 decisions per run. Agreement was 446/450 in the initial run and 444/450 in the follow-up. The primary judge rejected only two of the follow-up sample's 450 answers. The second judges rejected those two and six more. High agreement mostly reflects the high pass rate. All original decisions stand.
- Intervals resample ten paired histories with replacement 20,000 times using seed 531779. We pool errors within each draw and omit draws with zero baseline errors. Three draws were undefined for the second follow-up comparison. The intervals capture variation across conversations. They omit judge variance, model training overlap and selection after earlier experiments.
- The follow-up used aggregate results and development examples from the first run. There was no untouched confirmation set left. Its two point estimates exceeded the target, but these data cannot establish a 25% minimum for either stage. A new, separately graded evaluation would provide stronger evidence.

## Reproduce the results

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

For a separate Clef evaluation, `python3 eval/locomo_review.py export "$D/locomo10.json" "$T" "$D/honcho.json"` builds the original solo-format requests for both versions from the pinned Honcho archive. No requests are submitted. The [original protocol](README.md#replay-the-answer-evaluation) describes the inputs and grading service.

The [LoCoMo dataset](https://snap-research.github.io/locomo/) is by Maharana et al. (ACL 2024) and is licensed [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/). Respect the license and keep the private replay and source text out of public version control.
