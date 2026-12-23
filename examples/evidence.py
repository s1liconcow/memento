"""Choose dated evidence without changing an author's draft or quoted words."""

import itertools
import re
from datetime import datetime, timedelta
from functools import lru_cache

from grounding import _days, _words, excerpt, render

WEEKDAYS = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
]
RELATIVE = re.compile(
    r"\b(?:today|yesterday|tomorrow|last night|last month|last year|last week|"
    r"(?:last|this past) weekend|last (?:" + "|".join(WEEKDAYS) + r"))\b",
    re.IGNORECASE,
)
TEMPORAL = re.compile(
    r"\b(?:when|what (?:day|date|month|year|time)|how (?:long|many days|many weeks))\b",
    re.IGNORECASE,
)


def stamp(day):
    return f"{day.day} {day:%B %Y}"


def resolve(day, term):
    """Label the calendar convention used for ambiguous words like 'last week'."""
    offset = {"today": 0, "tomorrow": 1, "yesterday": -1, "last night": -1}
    if term in offset:
        return stamp(day + timedelta(days=offset[term]))
    if term == "last year":
        return str((day.replace(month=1, day=1) - timedelta(days=1)).year)
    if term == "last month":
        return (day.replace(day=1) - timedelta(days=1)).strftime("%B %Y")
    if term.endswith("weekend") or term == "last week":
        sunday = day - timedelta(days=day.weekday() + 1)
        start = sunday - timedelta(days=1 if term.endswith("weekend") else 6)
        return f"{stamp(start)} to {stamp(sunday)}"
    weekday = WEEKDAYS.index(term.split()[-1].title())
    return stamp(day - timedelta(days=(day.weekday() - weekday) % 7 or 7))


@lru_cache(maxsize=128)
def as_date(value):
    return datetime.strptime(value, "%d %B %Y").date()


def anchors(when, text):
    terms = dict.fromkeys(t.lower() for t in RELATIVE.findall(text))
    result = {}
    for term in terms:
        try:
            value = resolve(as_date(when), term)
        except (ValueError, OverflowError):
            # Omit notes if a date falls outside the supported calendar.
            continue
        result[term] = value
    return result


def calendar_answer(question, draft, ids, messages):
    """Keep relative dates separate from the transcript and the direct answer."""
    plain = render(draft, ids, messages)
    if not TEMPORAL.search(question) and not _days(question):
        return plain
    parts = [draft]
    for uid in ids:
        when, message = messages[uid]
        parts.append(excerpt(when, message))
        times = anchors(when, message["text"])
        if times:
            notes = [f"“{term}” = {value}" for term, value in times.items()]
            parts.append("[Calendar reading of this message, " + ", ".join(notes) + "]")
    return " ".join(parts)


def terms(message):
    words = _words(message["text"] + " " + (message.get("blip_caption") or ""))
    # Also match compound words that the question joins and the speaker separates.
    return set(words) | {a + b for a, b in itertools.pairwise(words)}


def focus(question, draft, ids, messages):
    """Prefer the named speaker. Anchor event dates to the same exchange."""
    if not ids:
        return []
    people = {msg["speaker"] for _, msg in messages.values()}
    named = {
        p for p in people if re.search(rf"\b{re.escape(p)}\b", question, re.IGNORECASE)
    }
    topic = set(_words(question)) - set(_words(" ".join(sorted(people))))
    specific = set(_words(draft)) | topic
    candidates = list(ids)
    if len(named) == 1:
        own = [key for key in ids if messages[key][1]["speaker"] in named]
        if own:
            # Retain a different voice when it adds distinct answer details.
            covered = set().union(*(terms(messages[k][1]) for k in own))
            for key in ids:
                msg = messages[key][1]
                if key not in own and specific.intersection(terms(msg)) - covered:
                    own.append(key)
            candidates = own
    if not TEMPORAL.search(question) or not topic or len(named) > 1:
        return candidates

    days = _days(draft)
    if not days and not re.search(r"\b(?:19|20)\d\d\b", draft):
        return candidates
    keys = list(messages)
    matches = []
    for i, key in enumerate(keys):
        when, item = messages[key]
        if named and item["speaker"] not in named:
            continue
        relative = anchors(when, item["text"])
        if not relative:
            continue
        values = relative.values()
        if not any(
            days.intersection(_days(value))
            or re.search(rf"\b{re.escape(value)}\b", draft, re.IGNORECASE)
            for value in values
        ):
            continue
        # A nearby reply may supply the event, e.g. "Did you hike?" / "Yes, yesterday."
        local = []
        for j in range(max(0, i - 2), min(len(keys), i + 3)):
            other, msg = messages[keys[j]]
            if other != when:
                continue
            words = terms(msg)
            local.append((len(words & topic), -abs(j - i), j))
        overlap, _, best = max(local)
        if overlap:
            direct = next(n for n, _, j in local if j == i)
            score = 2 * direct + overlap + (key in ids)
            if best == i and re.search(
                r"\b(?:it|that|this|these|they)\b", item["text"], re.IGNORECASE
            ):
                for j in range(i - 1, max(-1, i - 3), -1):
                    other, msg = messages[keys[j]]
                    if other == when and msg.get("blip_caption"):
                        best = j
                        break
            matches.append((score, -i, key, keys[best]))
    if not matches:
        return candidates
    score, _, anchor, context = max(matches)
    chosen = [context, anchor]
    # Retain alternative evidence for multi-event questions or a weak date match.
    if len(days) > 1 or " and " in question.lower() or anchor not in ids or score < 4:
        chosen.extend(candidates)
    return list(dict.fromkeys(chosen))[:4]


def ground_drafts(pairs, selections, messages, *, reviewed=False):
    """Keep the exact reader draft. Reviewed source choices override ranking."""
    rows = []
    for (question, draft), ids in zip(pairs, selections, strict=True):
        selected = ids if reviewed else focus(question, draft, ids, messages)
        rows.append((calendar_answer(question, draft, selected, messages), selected))
    return rows
