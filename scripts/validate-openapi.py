#!/usr/bin/env python3
"""Validate every OpenAPI contract in docs/.

Each docs/openapi-*.yaml file must:
1. be valid YAML with unique keys in every mapping (PyYAML silently keeps the
   last duplicate, so a strict loader is required);
2. be a structurally valid OpenAPI document (openapi-spec-validator).

Usage: python3 scripts/validate-openapi.py [FILE ...]
Without arguments, validates docs/openapi-*.yaml relative to the repository.
"""

import sys
from pathlib import Path

import yaml
from openapi_spec_validator import validate
from yaml.constructor import ConstructorError


class UniqueKeySafeLoader(yaml.SafeLoader):
    """SafeLoader that rejects duplicate keys in a mapping."""

    def construct_mapping(self, node, deep=False):
        seen = {}
        for key_node, _ in node.value:
            key = self.construct_object(key_node, deep=deep)
            if key in seen:
                raise ConstructorError(
                    "while constructing a mapping",
                    node.start_mark,
                    f"found duplicate key {key!r} (first defined at line "
                    f"{seen[key].line + 1})",
                    key_node.start_mark,
                )
            seen[key] = key_node.start_mark
        return super().construct_mapping(node, deep=deep)


def validate_contract(path: Path) -> str | None:
    try:
        with path.open(encoding="utf-8") as handle:
            document = yaml.load(handle, Loader=UniqueKeySafeLoader)
        validate(document)
    except Exception as error:  # report every failure kind uniformly
        return f"{path}: {error}"
    return None


def main(arguments: list[str]) -> int:
    repository = Path(__file__).resolve().parent.parent
    paths = (
        [Path(argument) for argument in arguments]
        if arguments
        else sorted((repository / "docs").glob("openapi-*.yaml"))
    )
    if not paths:
        print("no OpenAPI contracts found", file=sys.stderr)
        return 1
    failures = [failure for path in paths if (failure := validate_contract(path))]
    for failure in failures:
        print(f"INVALID {failure}", file=sys.stderr)
    for path in paths:
        if all(not failure.startswith(f"{path}:") for failure in failures):
            print(f"OK {path}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
