"""Export unsubmitted GPT-4o-mini grading requests or read a completed Batch file.

Takes the two prompt templates as data from Honcho's pinned LoCoMo grader.
No imports from the downloaded code, no network or credentials.
"""

import argparse
import json
import re
import statistics
from pathlib import Path

from locomo import DATA, digest, pinned, questions, read_answers, render, turns

COMMON = "3a5769e9d44c362b71e40a11d33295b0d58f01bfe9c497a052782facddae6408"


def templates(path):
    raw = path.read_bytes()
    if digest(raw) != COMMON:
        raise ValueError("expected Honcho's locomo_common.py at a1d689b")
    text = (
        raw.decode()
        .split("def _build_judge_system_prompt(")[1]
        .split("async def judge_response(")[0]
    )
    system, user = re.findall('return f"""(.*?)"""', text, re.DOTALL)
    return system.replace(
        '{context if context else "No evidence provided."}', "{context}"
    ), user


def key(sid, i, answer):
    # A result from a different set of predictions must never count here.
    return f"{sid}-{i}-{digest(answer.encode())[:16]}"


def batch(data, work, common):
    system, user = templates(common)
    for sample in data:
        text = {
            msg["dia_id"]: render(msg)
            for _, messages in turns(sample["conversation"])
            for msg in messages
        }
        answers = read_answers(sample, work)
        for i, q in enumerate(questions(sample)):
            evidence = "\n".join(f"[{e}] {text[e]}" for e in q["evidence"] if e in text)
            messages = [
                {
                    "role": "system",
                    "content": system.format(
                        context=evidence or "No evidence provided."
                    ),
                },
                {
                    "role": "user",
                    "content": user.format(
                        question=q["question"],
                        answer=str(q["answer"]),
                        response=answers[i],
                    ),
                },
            ]
            yield {
                "custom_id": key(sample["sample_id"], i, answers[i]),
                "method": "POST",
                "url": "/v1/chat/completions",
                "body": {
                    "model": "gpt-4o-mini",
                    "temperature": 0,
                    "max_tokens": 1024,
                    "n": 1,
                    "messages": messages,
                },
            }


def verdict(row):
    result = row["response"]
    if row.get("error") or not result or result["status_code"] != 200:
        raise ValueError(f"unsuccessful request: {row['custom_id']}")
    body = result["body"]
    if not re.fullmatch(r"gpt-4o-mini(?:-\d{4}-\d{2}-\d{2})?", body["model"]):
        raise ValueError("unexpected grader")
    (choice,) = body["choices"]
    if choice["finish_reason"] != "stop":
        raise ValueError("incomplete judgment")
    raw = choice["message"]["content"].strip()
    if raw.startswith("```") and raw.endswith("```"):
        raw = raw[3:-3].removeprefix("json").strip()
    sufficient = json.loads(raw)["is_sufficient"]
    if type(sufficient) != bool:
        raise ValueError("expected a boolean judgment")
    return sufficient


def summarize(data, work, lines):
    expected = {}
    counts = {}
    for sample in data:
        sid = sample["sample_id"]
        answers = read_answers(sample, work)
        counts[sid] = [0, len(answers)]
        for i, answer in answers.items():
            expected[key(sid, i, answer)] = sid
    for line in lines:
        row = json.loads(line)
        k = row["custom_id"]
        if k not in expected:
            raise ValueError(f"unknown or duplicate result: {k}")
        counts[expected.pop(k)][0] += verdict(row)
    if expected:
        raise ValueError(f"missing judgments: {len(expected)}")
    return {
        "counts": counts,
        "passes": sum(n for n, _ in counts.values()),
        "macro": statistics.mean(n / d for n, d in counts.values()),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("work", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--templates", type=Path, help="Honcho locomo_common.py at a1d689b"
    )
    mode.add_argument("--results", type=Path, help="completed OpenAI Batch output")
    args = parser.parse_args()
    data = pinned(args.data, DATA)
    if args.results:
        with args.results.open() as lines:
            print(json.dumps(summarize(data, args.work, lines), indent=2))
    else:
        for request in batch(data, args.work, args.templates):
            print(json.dumps(request, ensure_ascii=False))
