#!/usr/bin/env python3
"""Checks that a written checklist can't skip: each fails the pull request when something is missing.
    python3 .github/scripts/repo_checks.py [<base-commit> | --all-links]
Without a base commit only the files as they are get checked; with one, also what changed since it
(the README animation with the home page video, both themes together, new links to other sites).
--all-links asks every link to another site instead (nightly.yml, weekly).
Internal links of the website, and links to it from the repository, are in site/test/site.test.mjs."""
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

errors = []


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def size(path):
    """(width, height) of a PNG, WebP or MP4, read from its header."""
    data = Path(path).read_bytes()
    le = lambda a, b: int.from_bytes(data[a:b], "little")
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        kind = data[12:16]
        if kind == b"VP8X":
            return le(24, 27) + 1, le(27, 30) + 1
        if kind == b"VP8 ":
            return le(26, 28) & 0x3FFF, le(28, 30) & 0x3FFF
        if kind == b"VP8L":
            bits = le(21, 25)
            return (bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1
    if data[4:8] == b"ftyp":
        # A track header ends in the picture's width and height (16.16); sound tracks have 0.
        for m in re.finditer(b"tkhd", data):
            end = m.start() - 4 + int.from_bytes(data[m.start() - 4:m.start()], "big")
            w, h = (int.from_bytes(data[a:a + 2], "big") for a in (end - 8, end - 4))
            if w and h:
                return w, h
    raise ValueError("not a PNG, WebP or MP4 this check can read")


# The smallest size of each kind of picture, first match wins. A new folder or name that no line
# matches falls to the last one, so it can't slip through.
MINIMUM = [
    (r"site/public/img/(logo|favicon)\.png", (64, 64)),
    (r"site/public/img/features/.*-phone\.webp", (1000, 300)),
    (r"site/public/img/features/.*", (3840, 2400)),
    (r"site/public/img/ask/.*-phone\.webp", (900, 900)),
    (r"site/public/img/ask/.*", (1520, 1300)),  # the chat panel alone, at 4 pixels a point
    (r"docs/screenshots/demo-.*", (1920, 1200)),
    (r"(docs/screenshots|site/public/img|site/public/media)/.*", (1440, 900)),
]
PICTURE = re.compile(r"(docs/screenshots|site/public/(img|media))/.*\.(png|jpe?g|webp|gif|mp4)")


def pictures(files):
    for f in files:
        if not PICTURE.fullmatch(f):
            continue
        least = next(s for pattern, s in MINIMUM if re.fullmatch(pattern, f))
        try:
            w, h = size(f)
        except ValueError as e:
            errors.append(f"{f}: {e}")
            continue
        if w < least[0] or h < least[1]:
            errors.append(f"{f}: {w}x{h} is below the {least[0]}x{least[1]} its kind needs")


def other_theme(f):
    """The same picture or video in the other theme."""
    if f.startswith("site/public/media/hero"):
        return f.replace("/hero-light", "/hero") if "/hero-light" in f else f.replace("/hero", "/hero-light")
    return re.sub(r"-(dark|light)(?=[-.])", lambda m: "-light" if m[1] == "dark" else "-dark", f)


def pairs(files):
    """Every themed picture exists in both themes, feature pictures have a phone crop, and the
    screenshots the website shows are the ones in the README's folder."""
    for f in files:
        if not PICTURE.fullmatch(f):
            continue
        if other_theme(f) != f and other_theme(f) not in files:
            errors.append(f"{f}: {other_theme(f)} is missing (the other theme)")
        if re.fullmatch(r"site/public/img/features/.*(?<!-phone)\.webp", f) and f[:-5] + "-phone.webp" not in files:
            errors.append(f"{f}: {f[:-5]}-phone.webp is missing (the crop phones are shown)")
        m = re.fullmatch(r"docs/screenshots/((web|desktop)-(dark|light)\.png)", f)
        copy = m and f"site/public/img/{m[1]}"
        if copy in files and Path(f).read_bytes() != Path(copy).read_bytes():
            errors.append(f"{copy} and {f} differ: they are the same screenshot, update both")


def together(changed):
    for theme, suffix in (("dark", ""), ("light", "-light")):
        video = [f for f in (f"site/public/media/hero{suffix}.{x}" for x in ("mp4", "webm")) if f in changed]
        animation = f"docs/screenshots/demo-{theme}.webp"
        if video and animation not in changed:
            errors.append(f"{video[0]} changed but {animation} did not. Make it from the same take: "
                          f"python3 site/hero/compose.py <take-dir> docs/screenshots/demo-{theme} --readme")
    for f in sorted(changed):
        if PICTURE.fullmatch(f) and other_theme(f) != f and other_theme(f) not in changed and Path(f).exists():
            errors.append(f"{f} changed but {other_theme(f)} did not: retake both themes")


def anchors(path):
    """The anchors GitHub gives a Markdown file's headings, and the ids written in it."""
    text = re.sub(r"^(```|~~~).*?^\1", "", path.read_text(), flags=re.M | re.S)
    found, seen = set(re.findall(r'(?:id|name)="([^"]+)"', text)), {}
    for heading in re.findall(r"^#{1,6}\s+(.*?)\s*#*$", text, flags=re.M):
        plain = re.sub(r"!?\[([^\]]*)\]\([^)]*\)|<[^>]+>", r"\1", heading)
        slug = re.sub(r"[^\w\- ]", "", plain.lower()).replace(" ", "-")
        n = seen.get(slug, 0)
        seen[slug] = n + 1
        found.add(f"{slug}-{n}" if n else slug)
    return found


def markdown_links(files):
    """Links between the repository's own files, in Markdown."""
    for f in files:
        if not f.endswith(".md"):
            continue
        text = re.sub(r"^\s*(```|~~~).*?^\s*\1|`[^`\n]*`", "", Path(f).read_text(), flags=re.M | re.S)
        for target in re.findall(r'\]\(\s*<?([^)\s>]+)|(?:href|src|srcset)="([^"\s]+)', text):
            url = target[0] or target[1]
            if re.match(r"[a-z][a-z+.-]*:|//", url, re.I):
                continue
            name, _, anchor = url.partition("#")
            name = urllib.parse.unquote(name)
            path = Path(f) if not name else Path(name.lstrip("/")) if name.startswith("/") else Path(f).parent / name
            if not path.exists():
                errors.append(f"{f}: link to {url}: no such file")
            elif anchor and path.suffix == ".md" and anchor not in anchors(path):
                errors.append(f"{f}: link to {url}: no heading for #{anchor}")


LINKED = ("*.md", "site/src", ":!*CHANGELOG.md")


def new_links(base):
    """Links to other sites that this change adds."""
    diff = git("diff", "-U0", f"{base}...HEAD", "--", *LINKED)
    check_links(l for l in diff.splitlines() if l.startswith("+") and not l.startswith("+++"))


def all_links():
    check_links(git("grep", "-hI", "-E", "https?://", "--", *LINKED).splitlines())


def check_links(lines):
    """Only a definite "not there" fails, so another site being slow or refusing robots does not."""
    urls = set()
    for line in lines:
        urls.update(u.rstrip(".,:;") for u in re.findall(r"https?://[^\s\"'<>()`\[\]\\]+", line))
    for url in sorted(urls):
        host = urllib.parse.urlsplit(url).hostname or ""
        # The website is checked against what is built (a new page is not live yet).
        local = "." not in host or re.match(r"(127\.|10\.|192\.168\.)", host) or re.search(r"(^|\.)(example\.(com|org|net)|example|test|internal|local)$", host)
        # Addresses a reader replaces with their own, and one a page only connects to early.
        stand_in = re.search(r"(^|[./])(your-|mycompany\.)|(^|\.)acme\.com$", host) or url == "https://fonts.googleapis.com"
        if local or stand_in or host == "anilcharles.github.io" or re.search(r"[{}$*]|\.\.\.", url):
            continue
        try:
            urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "link-check"}), timeout=20).close()
        except urllib.error.HTTPError as e:
            if e.code in (404, 410):
                errors.append(f"link {url} answers {e.code}")
            else:
                print(f"not checked: {url} answers {e.code}")
        except Exception as e:  # DNS, TLS, timeout
            print(f"not checked: {url}: {e}")


def ci_job_names(files):
    """A document that names a CI job names one that exists."""
    jobs = set()
    for w in files:
        if re.fullmatch(r"\.github/workflows/[^/]+\.ya?ml", w):
            body = Path(w).read_text().partition("\njobs:\n")[2]
            jobs.update(re.findall(r"^  ([\w-]+):\s*$", body, flags=re.M))
            jobs.update(n.strip("\"'") for n in re.findall(r"^    name: (.+?)\s*$", body, flags=re.M))
    for f in files:
        if f.endswith(".md"):
            for name in re.findall(r"\bCI job `([^`]+)`", Path(f).read_text()):
                if name not in jobs:
                    errors.append(f"{f}: there is no CI job `{name}`")


def main():
    files = set(git("ls-files", "-z").split("\0")) - {""}
    files = {f for f in files if Path(f).exists()}
    ordered = sorted(files)
    pictures(ordered)
    pairs(files)
    markdown_links(ordered)
    ci_job_names(ordered)
    if sys.argv[1:] == ["--all-links"]:
        all_links()
    elif len(sys.argv) > 1 and sys.argv[1]:
        base = sys.argv[1]
        together(set(git("diff", "--name-only", "--no-renames", f"{base}...HEAD").splitlines()))
        new_links(base)
    for e in errors:
        print(f"::error::{e}")
    print(f"{len(errors)} problem(s)")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
