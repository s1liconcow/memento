"""Select compact, dated dialogue evidence from two independent retrieval lists."""

import itertools
import re
from collections import Counter
from datetime import date, timedelta
from math import log1p

_WORD = re.compile(r"[^\W_]+(?:['’][^\W_]+)*", re.UNICODE)
_STOP = frozenset(
    """
a about after again all am an and any are as at be been before being both but by
can could did do does doing during each for from get got had has have having he
her here hers him his how i if in into is it its just like may me might mine more
most my of on one or other our out over really said say says see she should so
some such tell than that the their them then there these they thing things this
those through time to too up us very was we were what when where whether which
who will with would you your also according happen happened mentioned mention
""".split()  # noqa: SIM905
)
_MON = (
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
)
_MONTH = {name: i for i, full in enumerate(_MON, 1) for name in (full, full[:3])}
_MONTH_WORD = r"\b(" + "|".join(sorted(_MONTH, key=len, reverse=True)) + r")\b"
_DAY = r"(\d{1,2})(?:st|nd|rd|th)?"
_YEAR = r"(?:[, ]+((?:19|20)\d{2}))?"
_MONTH_FIRST = re.compile(_MONTH_WORD + r"\s+" + _DAY + r"\b" + _YEAR)
_DAY_FIRST = re.compile(r"\b" + _DAY + r"\s+" + _MONTH_WORD + _YEAR)
_ISO = re.compile(r"\b((?:19|20)\d{2})-(\d{1,2})-(\d{1,2})\b")
_RELATIVE = re.compile(
    r"\b(yesterday|today|tomorrow|last (?:night|week|month|year|"
    r"monday|tuesday|wednesday|thursday|friday|saturday|sunday)|"
    r"this (?:morning|afternoon|evening|week|month)|"
    r"(?:\d+|one|two|three|four|five|six|seven|a|few|couple(?: of)?) "
    r"(?:day|week|month|year)s? ago)\b",
)


def _words(value):
    words = []
    for raw in _WORD.findall(value.casefold()):
        word = raw.replace("’", "'").removesuffix("'s")
        if word in _STOP or len(word) < 2 or "'" in word:
            continue
        if len(word) > 4 and word.endswith("ies"):
            word = word[:-3] + "y"
        elif (
            len(word) > 4
            and word.endswith("s")
            and not word.endswith(("ss", "us", "is"))
        ):
            word = word[:-1]
        if len(word) > 6 and word.endswith("ing"):
            word = word[:-3]
            if word[-1] == word[-2] and word[-1] not in "ls":
                word = word[:-1]
        elif len(word) > 5 and word.endswith("ed"):
            word = word[:-2]
        words.append(word)
    return words


def _days(text):
    text = str(text).casefold()
    result = set()
    for month, day, year in _MONTH_FIRST.findall(text):
        result.add((int(year or 0), _MONTH[month], int(day)))
    for day, month, year in _DAY_FIRST.findall(text):
        result.add((int(year or 0), _MONTH[month], int(day)))
    result.update(tuple(map(int, parts)) for parts in _ISO.findall(text))
    return result


def _same_day(left, right):
    return any(
        (lm, ld) == (rm, rd) and (ly == ry or not ly or not ry)
        for ly, lm, ld in left
        for ry, rm, rd in right
    )


def _event_days(session_days, relative):
    offsets = {"yesterday": -1, "today": 0, "tomorrow": 1}
    result = set()
    for year, month, day in session_days:
        if not year:
            continue
        try:
            start = date(year, month, day)
        except ValueError:
            continue
        for term in relative:
            if term in offsets:
                event = start + timedelta(days=offsets[term])
                result.add((event.year, event.month, event.day))
    return result


def _hit_weights(hits, messages):
    result = {}
    for rank, uid in enumerate(hits):
        if uid in messages:
            result.setdefault(uid, 1.0 / (1.0 + rank / 4))
    return result


def select(question, answer, messages, question_hits, answer_hits, limit=4):
    """Return selected dialogue UIDs, strongest evidence first.

    Each message is a (date, dict) pair and insertion order is dialogue order.
    A hit that no longer identifies a message contributes no ranking signal.
    """
    if not messages or limit <= 0:
        return []

    speakers = {(msg.get("speaker") or "").casefold() for _, msg in messages.values()}
    speaker_words = {word for speaker in speakers for word in _words(speaker)}
    named = []
    for speaker in speakers - {""}:
        match = re.search(
            r"(?<!\w)" + re.escape(speaker) + r"(?!\w)", question.casefold()
        )
        if match:
            named.append((match.start(), match.end(), speaker))
    named.sort()
    targets = set()
    if named:
        targets.add(named[0][2])
        for (_, end, _), (start, _, speaker) in itertools.pairwise(named):
            if re.fullmatch(r"[\s,]*(?:and|or|&)\s*", question.casefold()[end:start]):
                targets.add(speaker)

    q_words = set(_words(question)) - speaker_words
    a_ordered = [word for word in _words(answer) if word not in speaker_words]
    a_words = set(a_ordered) - q_words
    if not a_words:
        a_words = set(a_ordered)
    a_phrases = {
        pair for pair in itertools.pairwise(a_ordered) if a_words.intersection(pair)
    }
    q_days, a_days = _days(question), _days(answer)
    temporal = bool(q_days or a_days or re.match(r"\W*when\b", question, re.IGNORECASE))
    q_hits = _hit_weights(question_hits, messages)
    a_hits = _hit_weights(answer_hits, messages)

    rows, frequency = [], Counter()
    for uid, (stamp, msg) in messages.items():
        text = msg.get("text") or ""
        caption = msg.get("blip_caption") or ""
        spoken = _words(text)
        captioned = _words(caption)
        words = set(spoken) | set(captioned)
        words -= speaker_words
        frequency.update(words & (q_words | a_words))
        phrases = set(itertools.pairwise(spoken)) | set(itertools.pairwise(captioned))
        rows.append(
            (uid, stamp, (msg.get("speaker") or "").casefold(), text, words, phrases)
        )

    weights = {
        word: min(3.8, log1p((len(rows) + 0.5) / (frequency[word] + 0.5)))
        for word in q_words | a_words
    }
    q_total = sum(weights[word] for word in sorted(q_words)) or 1
    a_total = sum(weights[word] for word in sorted(a_words)) or 1

    def mass(tokens):
        return sum(weights[word] for word in sorted(tokens))

    overlaps = [(words & q_words, words & a_words) for _, _, _, _, words, _ in rows]
    candidates = []
    for i, (uid, stamp, speaker, body, words, phrases) in enumerate(rows):
        q_match, a_match = overlaps[i]
        q_cov, a_cov = mass(q_match) / q_total, mass(a_match) / a_total
        q_rank, a_rank = q_hits.get(uid, 0), a_hits.get(uid, 0)
        if not (q_match or a_match or q_rank or a_rank):
            continue

        context = 0.0
        for j in (i - 1, i + 1):
            if 0 <= j < len(rows) and rows[j][1] == stamp:
                neighbor_q, neighbor_a = overlaps[j]
                if a_match and not q_match:
                    context = max(context, 0.30 * mass(neighbor_q) / q_total)
                if q_match and not a_match:
                    context = max(context, 0.12 * mass(neighbor_a) / a_total)

        score = (
            1.25 * q_cov
            + 1.65 * a_cov
            + 0.60 * min(q_cov, a_cov)
            + 0.34 * bool(phrases & a_phrases)
            + 0.39 * q_rank
            + 0.43 * a_rank
            + context
        )
        if targets and (q_match or a_match) and speaker:
            score += 0.27 if speaker in targets else -0.18
        if temporal and (q_match or a_match):
            session_days = _days(stamp)
            explicit = _days(body)
            relative = _RELATIVE.findall(body.casefold())
            event_days = _event_days(session_days, relative)
            score += 0.23 * _same_day(session_days | explicit, q_days)
            score += 0.32 * _same_day(session_days | explicit | event_days, a_days)
            if re.match(r"\W*when\b", question, re.IGNORECASE):
                score += 0.15 * bool(relative or explicit)
        if body.rstrip().endswith("?") and not re.search(r"[.!].+\?$", body.rstrip()):
            score *= 0.72
        candidates.append((score, i, uid, stamp, speaker, words, q_match, a_match))

    if not candidates:
        return []
    candidates.sort(key=lambda item: (-item[0], item[1]))
    best = candidates[0][0]
    chosen, covered_q, covered_a = [], set(), set()
    seen_speakers = set()
    while candidates and len(chosen) < limit:
        eligible = [item for item in candidates if item[0] >= max(0.27, 0.32 * best)]
        if not eligible:
            break

        def marginal(item):
            score, _, _, stamp, speaker, words, q_match, a_match = item
            novelty = 0.34 * mass(q_match - covered_q) / q_total
            novelty += 0.80 * mass(a_match - covered_a) / a_total
            speaker_bonus = 0.20 * (
                speaker in targets - seen_speakers and len(targets) > 1
            )
            redundancies = [
                len(words & old_words) / max(1, len(words | old_words))
                + 0.13 * (stamp == old_stamp)
                for _, _, _, old_stamp, _, old_words, _, _ in chosen
            ]
            return (
                score + novelty + speaker_bonus - 0.60 * max(redundancies, default=0.0)
            )

        pick = eligible[0] if not chosen else max(eligible, key=marginal)
        score, _, _, _, speaker, _, q_match, a_match = pick
        if chosen and marginal(pick) < max(0.20, 0.30 * best):
            break
        chosen.append(pick)
        candidates.remove(pick)
        covered_q.update(q_match)
        covered_a.update(a_match)
        seen_speakers.add(speaker)
    return [
        uid for _, _, uid, *_ in sorted(chosen, key=lambda item: (-item[0], item[1]))
    ]


def excerpt(stamp, message):
    """Render the stored words, distinguishing the image caption from speech."""
    text = " ".join(message["text"].split())
    caption = " ".join((message.get("blip_caption") or "").split())
    quoted = f"On {stamp}, {message['speaker']} said “{text}”"
    return quoted + (f" [Image caption: {caption}]" if caption else "")


def render(draft, ids, messages):
    """Materialize citations locally. Never ask a reader to transcribe a quote."""
    if (
        len(ids) > 4
        or len(set(ids)) != len(ids)
        or any(uid not in messages for uid in ids)
    ):
        raise ValueError("invalid turn selection for this conversation")
    return " ".join([draft, *(excerpt(*messages[uid]) for uid in ids)])


def parse_reviews(text, pairs, messages):
    """Check a complete review against its input in the original order."""
    rows = text.splitlines()
    if len(rows) != len(pairs):
        raise ValueError("expected one reviewed answer per question")
    parsed = []
    for i, ((_, draft), line) in enumerate(zip(pairs, rows, strict=True), 1):
        parts = line.split("\t")
        if len(parts) != 3 or parts[0] != str(i):
            raise ValueError(f"malformed review at row {i}")
        _, sources, revision = parts
        if not revision.strip() or len(revision) > 700:
            raise ValueError(f"missing or oversized answer at row {i}")
        answer = draft if revision == "=" else revision
        ids = sources.split(",")
        parsed.append((render(answer, ids, messages), ids))
    return parsed


_ENUMERATION = re.compile(
    r"\b(?:what|which)\s+[a-z]{3,}s\b|"
    r"\b(?:ways|types|kinds|examples|in common|how many|both|different|list|all)\b",
    re.IGNORECASE,
)


def multiple(question, draft):
    """Recognize enumerations from the wording, without access to category labels."""
    return bool(
        draft.count(",") >= 2
        or (
            len(draft.split()) >= 7
            and re.search(
                r"\b(?:and|both|also|as well as|along with|including)\b",
                draft,
                re.IGNORECASE,
            )
        )
        or _ENUMERATION.search(question)
    )


def retain(question, draft, selected, original):
    """Keep complementary starting references when a draft covers multiple facts."""
    if not multiple(question, draft):
        return selected
    return list(dict.fromkeys([*selected, *original]))[:4]


def needs_check(question, draft, proposed, ids):
    return proposed != draft or len(ids) >= 3 or multiple(question, draft)


def starting_sources(question, messages, hits, combined):
    """Fuse two Memento searches by reciprocal rank before diversity selection."""
    ranks = Counter()
    for ranking in (hits, combined):
        for i, uid in enumerate(dict.fromkeys(ranking)):
            if uid in messages:
                ranks[uid] += 1 / (4 + i)
    for uid in ranks:
        _, msg = messages[uid]
        if re.search(rf"\b{re.escape(msg['speaker'])}\b", question, re.IGNORECASE):
            ranks[uid] *= 1.4
        if msg["text"].rstrip().endswith("?"):
            ranks[uid] *= 0.7
    best = ranks.most_common(2)
    return [uid for uid, score in best if score >= best[0][1] * 0.65]


def checklist(pairs, ranked_ids, first_review, messages):
    """Return numbered review requests only for the previously defined risk cases."""
    rows = parse_reviews(first_review, pairs, messages)
    chosen = {}
    for n, ((q, draft), extra, (_, ids), line) in enumerate(
        zip(pairs, ranked_ids, rows, first_review.splitlines(), strict=True), 1
    ):
        proposal = line.split("\t")[2]
        if needs_check(q, draft, draft if proposal == "=" else proposal, ids):
            chosen[n] = (
                f"{n}\t{q}\t{draft}\t{proposal}\t{','.join(ids)}\t{','.join(extra)}\n"
            )
    return chosen


def merge_reviews(pairs, ranked_ids, first_review, check, messages):
    """Reject missing, duplicate, or unrequested follow-up decisions."""
    expected = checklist(pairs, ranked_ids, first_review, messages)
    merged = first_review.splitlines()
    for n, line in zip(expected, check.splitlines(), strict=True):
        if line.partition("\t")[0] != str(n):
            raise ValueError(f"expected review row {n}")
        merged[n - 1] = line
    text = "\n".join(merged) + "\n"
    parse_reviews(text, pairs, messages)
    return text
