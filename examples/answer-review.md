# Check a draft against conversation memory

This optional Python client uses a local Memento MCP server to find supporting turns, then lets a reader check the draft against the dated transcript. It works on one conversation per run. The Rust CLI and MCP server retain their normal behavior.

## Try a two-turn example

Run from a Memento checkout with Python 3.12. Use a fresh, private output directory. The input, transcript, questions, drafts, rankings and reviews stay on disk there.

```sh
cargo build --release --locked
D=$(mktemp -d)
cat >"$D/input.json" <<'JSON'
{
  "turns": [
    {"id":"t1","at":"2024-03-01T11:30","speaker":"Lou","text":"Was the release on Tuesday?"},
    {"id":"t2","at":"2024-03-01T11:30","speaker":"Dev","text":"No. The release went out yesterday after the maintenance window."}
  ],
  "pairs":[["When did the release go out?","March 1, 2024."]]
}
JSON
python3 examples/answer_review.py "$D/input.json" "$D/out"
cat "$D/out/answers.tsv"
```

Each turn has a unique compact ID, an ISO timestamp, a speaker and text. An optional `caption` describes an image. Supply turns in chronological order, using one timezone. Each pair contains one question and one draft. Use single-line strings without tabs for both.

The first pass preserves the draft. In this example the cited statement says “yesterday,” which reveals the date error. A reader can correct the answer to February 29. The tool checks the turn IDs and inserts the exact words of the speaker with whitespace normalized. The reader is responsible for the inference.

```sh
printf '1\tt2\tFebruary 29, 2024, after the maintenance window.\n' >"$D/review.tsv"
python3 examples/answer_review.py "$D/input.json" "$D/out" --review "$D/review.tsv"
cat "$D/out/reviewed.tsv"
```

## Use a reader

Give the reader [the review instructions](review-prompt.txt), `timeline.txt` and `questions.tsv` from the output directory. Each question row gives a number, question, original draft and ranked source IDs. The review is a TSV with one line per question in that order. Each line gives the number, one to four comma-separated source IDs, and a revised direct answer of at most 700 characters. Use `=` in the answer column to keep the original draft.

A review produces `check.tsv`. It includes likely enumerations, revisions and answers backed by three or more sources. For a second check, give the reader [the completeness instructions](completeness-prompt.txt), the same timeline and this file. Each row has the original number, question, draft, proposal, proposed sources and ranked sources. Return the same three review fields for just the requested numbers, in order. The example above requests one row, so a second reader who agrees can submit the same file.

```sh
python3 examples/answer_review.py "$D/input.json" "$D/out" \
  --review "$D/review.tsv" --check "$D/review.tsv"
cat "$D/out/final.tsv"
```

The client never calls a hosted reader or judge. Use only a reader authorized to see the whole conversation. Start a new output directory to change the input or a submitted review.

## Inspect the evidence separately

Compare the same direct draft with two sets of evidence. The client writes these additional files automatically.

- `focused.tsv` uses the initial ranking, favors a speaker named in the question and looks for a date and nearby supporting turns. `focused.json` lists the source IDs in question order.
- `supported.tsv` uses the reader's final source IDs after `--check`. It preserves the original draft even when the reader corrected it. Use `final.tsv` for the reader's corrected answer. In the example, `supported.tsv` still says March 1 and the accompanying quote points to February 29.

For date questions the client appends calendar notes outside the original quotations. It uses the date of the message, the previous Monday–Sunday for “last week,” the previous Saturday–Sunday for “last weekend,” and the most recent preceding occurrence of a named weekday for “last Friday” and similar phrases. A conversation can use these phrases more loosely. Check the [LoCoMo evidence experiment](../eval/locomo-answer-quality.md#exploratory-evidence-experiment) for the measured effect and limitations.

## Retrieval and limits

A temporary local store indexes the speaker, text and available caption of each turn. Two searches use the question alone and the question with the draft. Each retrieves up to ten hits with a 1,800-token budget. Add `--model PATH` on the first call to use the local Potion Code v2 model from the [evaluation setup](../eval/README.md#reproduce-the-comparison). Without that directory the example uses the installed binary's local defaults.

The selector combines search order, distinct wording from the draft, speaker names, calendar anchors and adjacent utterances. It scores the full timeline for each question and prefers passages that add coverage. For list questions it keeps up to two additional distinct sources from the original rank fusion. The review can select any turn from the same timeline. Study the [paired LoCoMo evaluation](../eval/locomo-answer-quality.md) before relying on these choices. The workflow requires full conversation access and can take substantially more reader time than a single lookup.
