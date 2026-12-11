#!/usr/bin/env bash
# Extracts signed-ready release notes from CHANGELOG.md (with git-log fallback) for a release.
#
#   scripts/release-notes.sh <version> <out_dir>
#
# Reads CHANGELOG.md (or $CHANGELOG_FILE when set) and writes:
#   <out_dir>/releases/<version>/notes.json   up to 10 releases <= <version>, reverse chronological
#   <out_dir>/notes-current.md                the single <version> section for GitHub Releases
#
# Hard caps (`plan/37` §2.1):
#   - Each release's `notes` string is capped at 16 KiB (16384 UTF-8 bytes) and 200 lines.
#   - The entire `notes.json` file is capped at 64 KiB (65536 bytes).
#   - Oversized notes truncate cleanly at a line boundary with a trailing `…` line.
set -euo pipefail

version="${1:?usage: scripts/release-notes.sh <version> <out_dir>}"
out_dir="${2:?usage: scripts/release-notes.sh <version> <out_dir>}"

if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "::error::version must be three numbers (X.Y.Z), not '$version'" >&2
  exit 1
fi

repo_root="$(git rev-parse --show-toplevel)"
changelog="${CHANGELOG_FILE:-$repo_root/CHANGELOG.md}"

mkdir -p "$out_dir/releases/$version"

python3 - "$version" "$out_dir" "$changelog" "$repo_root" <<'PY'
import datetime
import json
import os
import re
import subprocess
import sys

target_version, out_dir, changelog_path, repo_root = sys.argv[1:5]

MAX_ENTRY_BYTES = 16 * 1024
MAX_ENTRY_LINES = 200
MAX_FILE_BYTES = 64 * 1024
MAX_RELEASES = 10

def semver_tuple(v: str) -> tuple[int, int, int]:
    parts = v.split(".")
    return (int(parts[0]), int(parts[1]), int(parts[2]))

def cap_notes(text: str, max_bytes: int = MAX_ENTRY_BYTES, max_lines: int = MAX_ENTRY_LINES) -> str:
    lines = text.strip().splitlines()
    if not lines:
        return ""

    truncated = False
    if len(lines) > max_lines:
        lines = lines[: max_lines - 1]
        truncated = True

    def join_with_ellipsis(ls: list[str], add_ellipsis: bool) -> str:
        out = list(ls)
        if add_ellipsis:
            if not out or out[-1] != "…":
                out.append("…")
        return "\n".join(out)

    candidate = join_with_ellipsis(lines, truncated)
    while len(candidate.encode("utf-8")) > max_bytes:
        truncated = True
        if len(lines) > 1:
            lines.pop()
            candidate = join_with_ellipsis(lines, True)
        else:
            # Single line exceeded max_bytes; clip by UTF-8 character boundary.
            raw = candidate.encode("utf-8")[: max_bytes - 4].decode("utf-8", errors="ignore")
            candidate = (raw + "\n…").strip()
            break
    return candidate

def parse_changelog(path: str) -> list[dict]:
    if not os.path.isfile(path):
        return []
    with open(path, "r", encoding="utf-8") as f:
        content = f.read()

    heading_re = re.compile(
        r"^##\s+\[([^\]]+)\](?:\s*-\s*(\d{4}-\d{2}-\d{2}))?\s*$"
    )
    entries = []
    current = None
    buf = []

    def flush():
        nonlocal current, buf
        if current is None:
            return
        ver, date = current
        body = cap_notes("\n".join(buf))
        if body:
            entries.append({"version": ver, "date": date, "notes": body})
        current = None
        buf = []

    for line in content.splitlines():
        m = heading_re.match(line.strip())
        if m:
            flush()
            label = m.group(1).strip()
            date = m.group(2)
            if re.fullmatch(r"\d+\.\d+\.\d+", label):
                current = (label, date)
            else:
                current = None
            buf = []
        elif current is not None:
            buf.append(line)
    flush()
    return entries

def git_fallback_notes(ver: str) -> dict:
    print(
        f"::warning::CHANGELOG.md has no section for {ver}; falling back to git log",
        file=sys.stderr,
    )
    tags_out = subprocess.run(
        ["git", "-C", repo_root, "tag", "--list", "v*", "--sort=-v:refname"],
        capture_output=True,
        text=True,
        check=False,
    ).stdout.splitlines()

    target_tag = f"v{ver}"
    target_t = semver_tuple(ver)
    prev_tag = None
    for t in tags_out:
        v_str = t[1:]
        if re.fullmatch(r"\d+\.\d+\.\d+", v_str) and semver_tuple(v_str) < target_t:
            prev_tag = t
            break

    # Use target_tag if it exists on HEAD/repo, else HEAD.
    rev_end = target_tag if target_tag in tags_out else "HEAD"
    rev_range = f"{prev_tag}..{rev_end}" if prev_tag else rev_end
    cmd = ["git", "-C", repo_root, "log", "--no-merges", "--pretty=format:- %s"]
    if not prev_tag:
        cmd.extend(["-n", "20"])
    cmd.append(rev_range)
    log_out = subprocess.run(cmd, capture_output=True, text=True, check=False).stdout.strip()
    if not log_out:
        log_out = f"- Release {ver}."
    body = cap_notes(f"### Changed\n{log_out}")
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    return {"version": ver, "date": date, "notes": body}

target_t = semver_tuple(target_version)
all_entries = parse_changelog(changelog_path)

# Filter to <= target_version, deduplicate by version keeping first occurrence, sort newest first.
by_ver = {}
for e in all_entries:
    vt = semver_tuple(e["version"])
    if vt <= target_t and e["version"] not in by_ver:
        by_ver[e["version"]] = e

if target_version not in by_ver:
    by_ver[target_version] = git_fallback_notes(target_version)

sorted_entries = sorted(
    by_ver.values(),
    key=lambda e: semver_tuple(e["version"]),
    reverse=True,
)[:MAX_RELEASES]

# Ensure notes.json never exceeds MAX_FILE_BYTES (64 KiB).
def encode(entries: list[dict], pretty: bool) -> bytes:
    if pretty:
        text = json.dumps(entries, ensure_ascii=False, indent=2) + "\n"
    else:
        text = json.dumps(entries, ensure_ascii=False, separators=(",", ":")) + "\n"
    return text.encode("utf-8")

payload = encode(sorted_entries, pretty=True)
if len(payload) > MAX_FILE_BYTES:
    payload = encode(sorted_entries, pretty=False)
while len(payload) > MAX_FILE_BYTES and len(sorted_entries) > 1:
    sorted_entries.pop()
    payload = encode(sorted_entries, pretty=False)
if len(payload) > MAX_FILE_BYTES and sorted_entries:
    # Last resort: tighten the single entry's notes cap until JSON fits in 64 KiB.
    entry = sorted_entries[0]
    cap = MAX_ENTRY_BYTES
    while len(payload) > MAX_FILE_BYTES and cap > 256:
        cap = cap // 2
        entry["notes"] = cap_notes(entry["notes"], max_bytes=cap)
        payload = encode(sorted_entries, pretty=False)

notes_json_path = os.path.join(out_dir, "releases", target_version, "notes.json")
notes_current_path = os.path.join(out_dir, "notes-current.md")

with open(notes_json_path, "wb") as f:
    f.write(payload)

current_md = sorted_entries[0]["notes"].rstrip() + "\n"
with open(notes_current_path, "w", encoding="utf-8") as f:
    f.write(current_md)
PY
