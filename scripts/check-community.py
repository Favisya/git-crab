"""Check contributor entry points and local Markdown links without network access."""

import re
import sys
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
DOCUMENTS = (
    "README.md",
    "CONTRIBUTING.md",
    "CODE_OF_CONDUCT.md",
    "SECURITY.md",
    "SUPPORT.md",
    "ACCESSIBILITY.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
)
FORMS = ("bug", "compatibility", "feature", "config")
LINK = re.compile(r"\]\(([^\s)]+)")


def check_document(name):
    source = ROOT / name
    if source.is_symlink() or not source.is_file():
        yield f"{name}:1: missing regular file"
        return
    fence = None
    for line_no, line in enumerate(source.read_text(encoding="utf-8").splitlines(), 1):
        prefix = line.lstrip()[:3]
        if prefix == fence:
            fence = None
        elif fence:
            continue
        elif prefix in ("```", "~~~"):
            fence = prefix
        else:
            for url in LINK.findall(line):
                path = url.split("#")[0].split("?")[0]
                if not path or re.match(r"[a-zA-Z][\w+.-]*:|//", path):
                    continue
                target = (source.parent / unquote(path)).resolve()
                if not target.is_relative_to(ROOT) or not target.exists():
                    yield f"{name}:{line_no}: broken or out-of-tree link {url}"


def problems():
    for name in DOCUMENTS:
        yield from check_document(name)
    for name in FORMS:
        path = Path(f".github/ISSUE_TEMPLATE/{name}.yml")
        if (ROOT / path).is_symlink() or not (ROOT / path).is_file():
            yield f"{path}:1: missing issue template"


if __name__ == "__main__":
    errors = list(problems())
    if errors:
        sys.exit("\n".join(errors))
    print("Verified contributor documents, local links and issue templates.")
