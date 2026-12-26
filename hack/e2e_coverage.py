#!/usr/bin/env python3
"""Convert the coverage recorded in the e2e test machines to lcov.

Usage: e2e_coverage.py <profraw dir> <output> <binary>...

The binaries are built in the builder container, with the repo at /workspace. Paths are rewritten
to be relative to the repo, and everything else is dropped: Codecov matches paths it doesn't know
to our files by name, so a dependency's src/api.rs would count as ak-cli/src/api.rs.
"""

import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PREFIXES = ("/workspace/", f"{ROOT}/")


def run(*cmd: str | Path, stdin: str | None = None) -> str:
    return subprocess.run(
        cmd, cwd=ROOT, input=stdin, stdout=subprocess.PIPE, text=True, check=True
    ).stdout


def source_files() -> set[str]:
    """Files in git, without the ones marked as generated in .gitattributes"""
    files = run("git", "ls-files", "-z", "*.rs")
    attrs = run("git", "check-attr", "-z", "--stdin", "linguist-generated", stdin=files)
    fields = attrs.split("\0")
    return {
        path
        for path, value in zip(fields[::3], fields[2::3])
        if value not in ("set", "true")
    }


def repo_path(path: str) -> str:
    for prefix in PREFIXES:
        path = path.removeprefix(prefix)
    return path


def group_by_build_id(tools: Path, profiles: list[Path]) -> dict[str, list[Path]]:
    """Group profiles by the binary that wrote them"""
    by_signature = defaultdict(list)
    for profile in profiles:
        # %m_%p, with %m being the same for all profiles of a binary
        by_signature[profile.name.rpartition("_")[0]].append(profile)
    groups = defaultdict(list)
    for group in by_signature.values():
        shown = run(tools / "llvm-profdata", "show", "--binary-ids", group[0].resolve())
        groups[shown.split()[-1]] += group
    return groups


def build_id(tools: Path, binary: Path) -> str:
    notes = run(tools / "llvm-readobj", "--notes", binary.resolve())
    match = re.search(r"Build ID: (\w+)", notes)
    if not match:
        sys.exit(f"{binary} has no build ID")
    return match[1]


def export(tools: Path, binary: Path, profiles: list[Path], merged: Path) -> str:
    # Merged for each binary on its own: they share code that is compiled differently, which
    # llvm-cov otherwise drops as mismatched.
    profile_list = merged.with_suffix(".txt")
    profile_list.write_text("".join(f"{p.resolve()}\n" for p in profiles))
    run(
        tools / "llvm-profdata", "merge", "-sparse", "-failure-mode=all",
        "-f", profile_list.resolve(), "-o", merged.resolve(),
    )
    return run(
        tools / "llvm-cov", "export", "-format=lcov",
        f"-instr-profile={merged.resolve()}", binary.resolve(),
    )


def main() -> None:
    profiles, output, *binaries = map(Path, sys.argv[1:])
    raw = [p for p in sorted(profiles.rglob("*.profraw")) if p.stat().st_size > 0]
    if not raw:
        sys.exit(f"No coverage found in {profiles}")

    tools = Path(run("rustc", "--print", "target-libdir").strip()).parent / "bin"
    output.parent.mkdir(parents=True, exist_ok=True)
    groups = group_by_build_id(tools, raw)
    sources = source_files()
    # Hits by line, by file
    hits: dict[str, Counter[int]] = defaultdict(Counter)
    for binary in binaries:
        found = groups.pop(build_id(tools, binary), [])
        if not found:
            print(f"::warning::No e2e coverage recorded for {binary.name}")
            continue
        covered = set()
        path = ""
        merged = output.with_name(f"{output.stem}-{binary.name}.profdata")
        for line in export(tools, binary, found, merged).splitlines():
            key, _, value = line.partition(":")
            if key == "SF":
                path = repo_path(value)
            elif key == "DA" and path in sources:
                number, count = map(int, value.split(",")[:2])
                hits[path][number] += count
                if count:
                    covered.add((path, number))
        print(f"{binary.name}: {len(covered)} lines covered, {len(found)} profiles")
    if groups:
        unknown = sum(map(len, groups.values()))
        print(f"::warning::{unknown} profiles are from none of the binaries")
    if not hits:
        sys.exit("The coverage contains none of our source files")

    with output.open("w") as lcov:
        for path, lines in sorted(hits.items()):
            lcov.write(f"SF:{path}\n")
            lcov.writelines(f"DA:{n},{count}\n" for n, count in sorted(lines.items()))
            lcov.write("end_of_record\n")


if __name__ == "__main__":
    main()
