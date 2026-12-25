#!/usr/bin/env python3
"""Which files of the trusted core has a person reviewed, and have they changed since?

The files are those of the table in docs/HUMAN_REVIEW.md, the reviews are in docs/reviewed.txt.

    scripts/reviewed.py                       the state of each file
    scripts/reviewed.py --sign FILE "NAME"    NAME has reviewed FILE as it is now

Only a person signs, and with their own name. An AI agent must not.
"""

import argparse
import datetime
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GUIDE = ROOT / "docs/HUMAN_REVIEW.md"
REVIEWS = ROOT / "docs/reviewed.txt"


def core() -> list:
    return re.findall(r"^\| \d+ \| \[`[^`]+`\]\(\.\./([^)]+)\)", GUIDE.read_text(), re.M)


def content(file: str) -> str:
    """Git's name for the content of the file."""
    return subprocess.run(["git", "hash-object", file], cwd=ROOT, check=True, capture_output=True,
                          text=True).stdout.strip()


def reviews() -> dict:
    lines = [line.split(maxsplit=3) for line in REVIEWS.read_text().splitlines() if line and line[0] != "#"]
    return {file: (seen, day, name) for file, seen, day, name in lines}


def sign(file: str, name: str) -> None:
    if file not in core():
        sys.exit(f"{file} is not in the table of docs/HUMAN_REVIEW.md")
    with REVIEWS.open("a") as out:
        out.write(f"{file} {content(file)} {datetime.date.today()} {name}\n")


def state(file: str, review) -> str:
    if review is None:
        return "not reviewed"
    seen, day, name = review
    if seen == content(file):
        return f"reviewed by {name} on {day}"
    return f"changed since {name} reviewed it on {day}: git diff {seen[:12]} HEAD:{file}"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--sign", nargs=2, metavar=("FILE", "NAME"))
    args = parser.parse_args()
    if args.sign:
        sign(*args.sign)
    done = reviews()
    for file in core():
        print(f"{file}: {state(file, done.get(file))}")


if __name__ == "__main__":
    main()
