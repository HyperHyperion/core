#!/usr/bin/env python3
# SPDX-License-Identifier: QPL-1.0
"""Builds the programs for users and puts them in one archive.

Usage: package.py TARGET DIRECTORY

The archive contains each program, the license, the licenses of the third-party
libraries and a notice about the source code. The script makes no archive if there are no programs for users.
"""

import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from changed_crates import run, workspace_packages
from third_party import notices

ROOT = Path(__file__).resolve().parent.parent

# The Q Public License, section 4, makes this notice necessary.
NOTICE = """\
HyperHyperion, development build
Commit: {commit}
Target: {target}

This build is not a stable release.

HyperHyperion is under the Q Public License, version 1.0. See the LICENSE file.
You can get the complete source code of this build without charge:
{repository}/tree/{commit}
"""


def ships(package):
    """Returns whether the programs of a package are for users.

    package -- one package from `cargo metadata`.
    """
    return (package["metadata"] or {}).get("release", {}).get("ship", True)


def programs(packages):
    """Returns the sorted names of the programs for users.

    packages -- the packages from `cargo metadata`.
    """
    targets = (target for package in packages if ships(package) for target in package["targets"])
    return sorted(target["name"] for target in targets if "bin" in target["kind"])


def build(target, names):
    """Builds the programs with the release profile and returns their paths.

    target -- the Rust target triple.
    names -- the names of the programs.
    """
    selection = [argument for name in names for argument in ("--bin", name)]
    command = ["cargo", "build", "--release", "--locked", "--target", target, *selection]
    # The output goes to the log, which shows the cause of a failure.
    subprocess.run(command, check=True, cwd=ROOT)
    suffix = ".exe" if "windows" in target else ""
    return [ROOT / "target" / target / "release" / f"{name}{suffix}" for name in names]


def write_archive(target, files, texts, directory):
    """Writes the archive and returns its path.

    target -- the Rust target triple, which is part of the archive name.
    files -- the paths of the files to include.
    texts -- the name and the contents of each text file to make.
    directory -- the directory for the archive.
    """
    # The name has no version, so that the download address stays the same.
    name = f"hyperhyperion-{target}"
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{name}.tar.gz"
    with tempfile.TemporaryDirectory() as work, tarfile.open(path, "w:gz") as archive:
        for text_name, text in texts.items():
            (Path(work) / text_name).write_text(text, encoding="utf-8")
        for file in [*files, ROOT / "LICENSE", *(Path(work) / text_name for text_name in texts)]:
            archive.add(file, f"{name}/{file.name}")
    return path


def main():
    """Builds the programs for TARGET and writes the archive to DIRECTORY."""
    target, directory = sys.argv[1], Path(sys.argv[2])
    packages = workspace_packages()
    names = programs(packages)
    if not names:
        print("There are no programs for users. There is nothing to package.")
        return
    commit = run("git", "rev-parse", "HEAD").strip()
    repository = packages[0]["repository"]
    notice = NOTICE.format(commit=commit, target=target, repository=repository)
    shipped = [package["name"] for package in packages if programs([package])]
    texts = {"SOURCE.txt": notice, "THIRD-PARTY.txt": notices(target, shipped)}
    print(write_archive(target, build(target, names), texts, directory))


if __name__ == "__main__":
    main()
