#!/usr/bin/env python3
"""Convert the coverage recorded in the e2e test machines to lcov.

Usage: e2e_coverage.py <profraw dir> <output> <binary>...

The binaries are built in the builder container, with the repo at /workspace. Paths are rewritten
to be relative to the repo, and everything else is dropped: Codecov matches paths it doesn't know
to our files by name, so a dependency's src/api.rs would count as ak-cli/src/api.rs.
"""

import json
import subprocess
import sys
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


def rewrite(lcov: str, sources: set[str]) -> str:
    out = []
    for record in lcov.split("end_of_record\n"):
        path, _, rest = record.removeprefix("SF:").partition("\n")
        for prefix in PREFIXES:
            path = path.removeprefix(prefix)
        if path in sources:
            out.append(f"SF:{path}\n{rest}end_of_record\n")
    return "".join(out)


def main() -> None:
    profiles, output, *binaries = map(Path, sys.argv[1:])
    raw = [p for p in sorted(profiles.rglob("*.profraw")) if p.stat().st_size > 0]
    if not raw:
        sys.exit(f"No coverage found in {profiles}")
    print(f"Merging {len(raw)} profiles")

    tools = Path(run("rustc", "--print", "target-libdir").strip()).parent / "bin"
    output.parent.mkdir(parents=True, exist_ok=True)
    profile_list = output.with_suffix(".txt")
    profile_list.write_text("".join(f"{p.resolve()}\n" for p in raw))
    merged = output.with_suffix(".profdata")
    run(
        tools / "llvm-profdata", "merge", "-sparse", "-failure-mode=all",
        "-f", profile_list.resolve(), "-o", merged.resolve(),
    )

    export = (tools / "llvm-cov", "export", f"-instr-profile={merged.resolve()}")
    for binary in binaries:
        summary = json.loads(run(*export, "-summary-only", binary.resolve()))
        lines = summary["data"][0]["totals"]["lines"]
        print(f"{binary.name}: {lines['covered']} lines covered")
        if not lines["covered"]:
            print(f"::warning::No e2e coverage recorded for {binary.name}")

    objects = [arg for binary in binaries for arg in ("-object", binary.resolve())]
    lcov = rewrite(run(*export, "-format=lcov", *objects), source_files())
    if not lcov:
        sys.exit("The coverage contains none of our source files")
    output.write_text(lcov)


if __name__ == "__main__":
    main()
