#!/usr/bin/env python3
# SPDX-License-Identifier: QPL-1.0
"""Writes the licenses of the third-party libraries that the programs contain.

Usage: third_party.py TARGET PROGRAM...

Each PROGRAM is the name of a package. The script stops with an error if a
library has no license text.
"""

import json
import sys
from pathlib import Path

from changed_crates import run

# The start of the names of the files that can contain a license, in lowercase letters.
LICENSE_FILES = ("license", "licence", "copying", "copyright", "notice", "unlicense")

# The first part of the result. The Rust standard library is not in `cargo metadata`.
INTRODUCTION = """\
HyperHyperion contains the Rust standard library, which is under the Apache License,
version 2.0, or the MIT license. It also contains the libraries below."""


def libraries(target, programs):
    """Returns the third-party packages that are a part of the programs, in sequence of name.

    target -- the Rust target triple.
    programs -- the names of the packages that contain the programs.
    """
    command = ["cargo", "metadata", "--locked", "--format-version", "1"]
    metadata = json.loads(run(*command, "--filter-platform", target))
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    pending = [key for key, package in packages.items() if package["name"] in programs]
    found = set(pending)
    while pending:
        for dependency in nodes[pending.pop()]["deps"]:
            # Libraries for tests and for the build are not a part of the programs.
            is_normal = any(kind["kind"] is None for kind in dependency["dep_kinds"])
            if is_normal and dependency["pkg"] not in found:
                found.add(dependency["pkg"])
                pending.append(dependency["pkg"])
    external = (packages[key] for key in found if packages[key]["source"])
    return sorted(external, key=lambda package: (package["name"], package["version"]))


def license_texts(package):
    """Returns the license texts of a package.

    package -- one package from `cargo metadata`.
    """
    def has_license_name(file):
        return file.is_file() and file.name.lower().startswith(LICENSE_FILES)

    directory = Path(package["manifest_path"]).parent
    files = sorted(filter(has_license_name, directory.iterdir()))
    # Some packages have a directory with one file for each license.
    for name in ("LICENSES", "licenses"):
        files += sorted(file for file in directory.glob(f"{name}/*") if file.is_file())
    return [file.read_text(encoding="utf-8", errors="replace").strip() for file in files]


def notices(target, programs):
    """Returns the text with all licenses. An equal text is there only one time.

    target -- the Rust target triple.
    programs -- the names of the packages that contain the programs.
    """
    users, missing = {}, []
    for package in libraries(target, programs):
        name = f"{package['name']} {package['version']} ({package['license']})"
        texts = license_texts(package)
        if not texts:
            missing.append(name)
        for text in texts:
            users.setdefault(text, []).append(name)
    if missing:
        sys.exit(f"These libraries have no license text: {', '.join(missing)}")
    sections = [INTRODUCTION]
    sections += ["\n".join(names) + "\n\n" + text for text, names in users.items()]
    return f"\n\n{'=' * 80}\n\n".join(sections) + "\n"


if __name__ == "__main__":
    print(notices(sys.argv[1], sys.argv[2:]), end="")
