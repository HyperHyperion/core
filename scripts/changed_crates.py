#!/usr/bin/env python3
# SPDX-License-Identifier: QPL-1.0
"""Prints the cargo package arguments for the crates that a change affects.

Usage: changed_crates.py BASE

The result contains each changed crate and each crate that depends on it. It is
`--workspace` if a shared build file changed, and empty if no crate changed.
"""

import json
import subprocess
import sys
from pathlib import PurePosixPath

# A change to one of these files can affect all crates.
SHARED_FILES = {"Cargo.toml", "scripts/changed_crates.py", ".github/workflows/ci.yml"}


def run(*command):
    """Runs a command and returns its output.

    command -- the program and its arguments.
    """
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def workspace_packages():
    """Returns the packages of the workspace, from `cargo metadata`."""
    return json.loads(run("cargo", "metadata", "--no-deps", "--format-version", "1"))["packages"]


def dependents(packages):
    """Returns the direct dependents of each workspace crate, by name.

    packages -- the packages from `cargo metadata`.
    """
    names = {package["name"] for package in packages}
    result = {name: set() for name in names}
    for package in packages:
        for dependency in package["dependencies"]:
            if dependency["name"] in names:
                result[dependency["name"]].add(package["name"])
    return result


def select(files, packages):
    """Returns the cargo arguments for a set of changed files.

    files -- the changed paths, relative to the repository root.
    packages -- the packages from `cargo metadata`.
    """
    manifest_changed = any(PurePosixPath(f).name == "Cargo.toml" for f in files)
    # A lock file that changed alone means that external versions changed.
    if SHARED_FILES & set(files) or ("Cargo.lock" in files and not manifest_changed):
        return ["--workspace"]
    names = {package["name"] for package in packages}
    parts = (PurePosixPath(f).parts for f in files)
    pending = [p[1] for p in parts if len(p) > 2 and p[0] == "crates" and p[1] in names]
    users, affected = dependents(packages), set()
    while pending:
        name = pending.pop()
        if name not in affected:
            affected.add(name)
            pending.extend(users[name])
    return [argument for name in sorted(affected) for argument in ("-p", name)]


def main():
    """Compares the work tree with BASE and prints the arguments on one line."""
    files = run("git", "diff", "--name-only", f"{sys.argv[1]}...HEAD").splitlines()
    print(" ".join(select(files, workspace_packages())))


if __name__ == "__main__":
    main()
