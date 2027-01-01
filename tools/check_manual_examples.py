#!/usr/bin/env python3
# Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
"""Run every complete program from the Python SOPHIE manuals through the
Rust binary.

Reuses the Python repo's tools/check_all_examples.py (example extraction,
canned input, fixture files, expected-output markers) and swaps only the
runner, so both implementations are judged by exactly the same rules.

Usage:
    cargo build --release
    python3 tools/check_manual_examples.py --python-repo ../sophie_basic \
        [--binary target/release/sophie] [--verbose]

Exit status is non-zero if any example fails.
"""
import argparse
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--python-repo", required=True,
                    help="path to a checkout of telperion2025/sophie_basic")
    ap.add_argument("--binary",
                    default=os.path.join(HERE, "target", "release", "sophie"))
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()

    py_root = os.path.abspath(args.python_repo)
    binary = os.path.abspath(args.binary)
    sys.path.insert(0, os.path.join(py_root, "tools"))
    import check_all_examples as checker  # noqa: E402

    def run_case(source, inputs, directory, env, timeout=8):
        with tempfile.NamedTemporaryFile(
                "w", suffix=".bas", dir=directory, delete=False) as f:
            f.write(source)
            path = f.name
        try:
            try:
                proc = subprocess.run(
                    [binary, path], cwd=directory,
                    input="\n".join(inputs) + "\n",
                    text=True, capture_output=True, timeout=timeout)
            except subprocess.TimeoutExpired:
                return True, "TIMEOUT after %ss" % timeout
        finally:
            os.unlink(path)
        output = (proc.stdout or "") + (proc.stderr or "")
        failed = (
            proc.returncode != 0
            or "panicked" in output
            or "Mistake" in output
            or re.search(r"\bat line \d+", output)
        )
        return bool(failed), output

    checker.run_case = run_case
    sys.argv = [sys.argv[0]] + (["--verbose"] if args.verbose else [])
    return checker.main()


if __name__ == "__main__":
    raise SystemExit(main())
