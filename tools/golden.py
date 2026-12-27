"""Compare local, teacher-approved geometry exports. No API / DB access."""
from argparse import ArgumentParser
from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import re
import sys


def valid(value):
    if not value:
        raise ValueError("Invalid annotation format or unexpected fields")


def bounded(n, lo, hi):
    return type(n) is int and lo <= n <= hi


def digest(s):
    return isinstance(s, str) and re.fullmatch("[0-9a-f]{64}", s)


def read(path):
    valid(path.is_file() and path.stat().st_size <= 2_000_000)
    data = json.loads(path.read_text(encoding="utf-8"))
    valid(isinstance(data, dict) and set(data) == {"version", "questions"}
          and bounded(data["version"], 1, 1))
    qs = data["questions"]
    valid(isinstance(qs, list) and 1 <= len(qs) <= 200)
    for q in qs:
        valid(isinstance(q, dict) and set(q) == {"number", "stem", "pictures"})
        valid((q["number"] is None or digest(q["number"])) and digest(q["stem"]))
        valid(isinstance(q["pictures"], list) and len(q["pictures"]) <= 24)
        for p in q["pictures"]:
            valid(isinstance(p, dict) and set(p) == {"field", "page", "rect"})
            valid(bounded(p["field"], 0, 12) and bounded(p["page"], 1, 50))
            r = p["rect"]
            valid(isinstance(r, list) and len(r) == 4 and all(bounded(x, 0, 1000) for x in r))
            valid(r[0] < r[2] and r[1] < r[3])
    return qs


def overlap(a, b):
    area = lambda r: (r[2] - r[0]) * (r[3] - r[1])
    width = max(0, min(a[2], b[2]) - max(a[0], b[0]))
    height = max(0, min(a[3], b[3]) - max(a[1], b[1]))
    intersection = width * height
    return intersection / (area(a) + area(b) - intersection)


@dataclass
class Metrics:
    papers: int = 0
    figures: int = 0
    first: int = 0
    missed: int = 0
    clipped: int = 0
    extra: int = 0
    questions: int = 0
    numbered: int = 0
    stems: int = 0

    def compare(self, reference, result):
        self.papers += 1
        self.questions += len(reference)
        self.extra += sum(len(q["pictures"]) for q in result)
        counts = Counter(q["number"] for q in result)
        by_number = {q["number"]: q for q in result if q["number"] and counts[q["number"]] == 1}
        seen = set()
        for index, expected in enumerate(reference):
            number = expected["number"]
            if number is not None and number in seen:
                raise ValueError("Duplicate printed number in teacher reference")
            seen.add(number)
            match = by_number.get(number)
            # Blank reference numbers cannot prove completeness. Compare their
            # pictures by position only if neither side supplies a number.
            if number is None and index < len(result) and result[index]["number"] is None:
                match = result[index]
            if number and match:
                self.numbered += 1
            if match and match["stem"] == expected["stem"]:
                self.stems += 1
            self.pictures(expected["pictures"], match["pictures"] if match else [])

    def pictures(self, wanted, found):
        self.figures += len(wanted)
        # One-to-one matching in descending IoU order. A merged rectangle
        # cannot satisfy multiple references, nor can a different option.
        edges = sorted(((overlap(a["rect"], b["rect"]), i, j)
                        for i, a in enumerate(wanted) for j, b in enumerate(found)
                        if (a["page"], a["field"]) == (b["page"], b["field"])), reverse=True)
        matched, used = set(), set()
        for iou, i, j in edges:
            if iou < 0.1 or i in matched or j in used:
                continue
            matched.add(i)
            used.add(j)
            a, b = wanted[i]["rect"], found[j]["rect"]
            if any(b[k] > a[k] + 4 or b[k + 2] < a[k + 2] - 4 for k in (0, 1)):
                self.clipped += 1
            elif iou >= 0.8:
                self.first += 1
        self.missed += len(wanted) - len(matched)
        self.extra -= len(used)

    def report(self):
        def rate(n, total):
            return round(n / total, 5) if total else None
        return dict(papers=self.papers, figures=self.figures, questions=self.questions,
                    first_pass=rate(self.first, self.figures), miss_rate=rate(self.missed, self.figures),
                    clip_rate=rate(self.clipped, self.figures), additional_figures=self.extra,
                    number_coverage=rate(self.numbered, self.questions),
                    unchanged_stems=rate(self.stems, self.questions))

    def worse_than(self, old):
        return (self.first < old.first or self.missed > old.missed or self.clipped > old.clipped
                or self.extra > old.extra or self.numbered < old.numbered or self.stems < old.stems)


def measure(reference, candidate):
    names = {p.name for p in reference.glob("*.json")}
    if not names or names != {p.name for p in candidate.glob("*.json")}:
        raise ValueError("Use identical, nonempty sets of JSON filenames in every directory")
    result = Metrics()
    for name in sorted(names):
        result.compare(read(reference / name), read(candidate / name))
    return result


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--baseline", type=Path)
    args = parser.parse_args()
    current = measure(args.reference, args.candidate)
    report = {"candidate": current.report()}
    regression = False
    if args.baseline:
        old = measure(args.reference, args.baseline)
        report["baseline"] = old.report()
        regression = current.worse_than(old)
        report["regression"] = regression
    print(json.dumps(report, indent=2))
    if not 10 <= current.papers <= 20:
        print("Outside the 10-20 paper target for a representative set.", file=sys.stderr)
    return int(regression)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RecursionError):
        sys.exit("Invalid or incomplete comparison. Check matching JSON exports, labels and geometry.")
