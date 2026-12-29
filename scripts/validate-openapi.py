#!/usr/bin/env python3
"""Validate every OpenAPI contract in docs/.

Each docs/openapi-*.yaml file must:
1. be valid YAML with unique keys in every mapping (PyYAML silently keeps the
   last duplicate, so a strict loader is required);
2. be a structurally valid OpenAPI document (openapi-spec-validator);
3. only carry examples that validate against their own schema.

The contracts of Part 2 (WITH_EXAMPLES) must also have an example on every
application/json request body and success response, and every public store
operation must document 429. Against the source code, every route needs an
operation and every operation a route (health probes excepted).

Usage: python3 scripts/validate-openapi.py [FILE ...]
Without arguments, validates docs/openapi-*.yaml against src/ relative to the
repository; with files, validates only those files, without the route check.
"""

import re
import sys
from pathlib import Path

import yaml
from openapi_schema_validator import OAS31Validator, oas31_format_checker
from openapi_spec_validator import validate
from yaml.constructor import ConstructorError

METHODS = ("get", "put", "post", "delete", "options", "head", "patch", "trace")
# Probes used by the infrastructure; they are not part of the product API.
UNDOCUMENTED_ROUTES = {
    "GET /api/v1/health/live",
    "GET /api/v1/health/ready",
}
WITH_EXAMPLES = {
    "openapi-public-storefront.yaml",
    "openapi-admin-storefront.yaml",
    "openapi-admin-orders.yaml",
    "openapi-admin-shipping.yaml",
    "openapi-admin-promotions.yaml",
    "openapi-admin-notifications.yaml",
}
PUBLIC_STORE_PREFIX = "/api/v1/public/stores/"
ROUTE_CALL = re.compile(r"\.route\(")
HANDLER = re.compile(r"(?<![\w])(get|put|post|delete|patch)\(")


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


def declared_routes(source: Path) -> tuple[set[str], list[str]]:
    """`METHOD path` of every `.route("path", ...)` under the source directory."""
    routes: set[str] = set()
    failures: list[str] = []
    for file in sorted(source.rglob("*.rs")):
        text = file.read_text(encoding="utf-8")
        for match in ROUTE_CALL.finditer(text):
            depth, end = 1, match.end()
            while depth and end < len(text):
                depth += {"(": 1, ")": -1}.get(text[end], 0)
                end += 1
            call = text[match.end() : end - 1].lstrip()
            literal = re.match(r'"([^"]*)"', call)
            methods = HANDLER.findall(call[literal.end() :]) if literal else []
            if not methods:
                failures.append(f"{file}: route not understood: {call[:60]!r}")
                continue
            routes.update(f"{method.upper()} {literal[1]}" for method in methods)
    return routes, failures


def resolve(document: dict, node):
    """Follows local `$ref`s."""
    while isinstance(node, dict) and str(node.get("$ref", "")).startswith("#/"):
        target = document
        for part in node["$ref"][2:].split("/"):
            target = target[part.replace("~1", "/").replace("~0", "~")]
        node = target
    return node


def operations(document: dict):
    """(label, path, operation) of every operation of the document."""
    for path, item in (document.get("paths") or {}).items():
        item = resolve(document, item)
        for method in METHODS:
            if method in item:
                yield f"{method.upper()} {path}", path, item[method]


def examples_of(node: dict):
    """Examples of a media type, parameter or header object."""
    if "example" in node:
        yield node["example"]
    for example in (node.get("examples") or {}).values():
        yield example


def invalid_example(document: dict, schema: dict, value) -> str | None:
    # `#/components/...` references resolve inside the schema being validated.
    rooted = {**schema, "components": document.get("components", {})}
    checker = OAS31Validator(rooted, format_checker=oas31_format_checker)
    error = next(iter(checker.iter_errors(value)), None)
    if error is None:
        return None
    location = "/".join(str(part) for part in error.absolute_path) or "."
    return f"at {location}: {error.message}"


def check_examples(document: dict) -> list[str]:
    failures: list[str] = []

    def check(where: str, schema: dict, value) -> None:
        if problem := invalid_example(document, schema, value):
            failures.append(f"invalid example in {where} {problem}")

    def walk(where: str, node) -> None:
        if isinstance(node, list):
            for item in node:
                walk(where, item)
        if not isinstance(node, dict):
            return
        schema = node.get("schema")
        if isinstance(schema, dict):
            for example in examples_of(node):
                example = resolve(document, example)
                if "examples" in node and isinstance(example, dict):
                    if "value" not in example:
                        continue
                    example = example["value"]
                check(where, schema, example)
        for key, child in node.items():
            if key in ("example", "examples", "$ref"):
                continue
            walk(f"{where} {key}", child)

    def walk_schema(where: str, schema) -> None:
        if not isinstance(schema, dict):
            return
        if "example" in schema:
            check(where, schema, schema["example"])
        if isinstance(schema.get("examples"), list):
            for example in schema["examples"]:
                check(where, schema, example)
        for name, child in (schema.get("properties") or {}).items():
            walk_schema(f"{where}.{name}", child)
        for key in ("items", "additionalProperties", "not"):
            walk_schema(f"{where}.{key}", schema.get(key))
        for key in ("allOf", "anyOf", "oneOf"):
            for child in schema.get(key) or []:
                walk_schema(f"{where}.{key}", child)

    def schemas(where: str, node) -> None:
        """Finds every schema of the document: components and inline ones."""
        if isinstance(node, list):
            for item in node:
                schemas(where, item)
        if not isinstance(node, dict):
            return
        for key, child in node.items():
            if key == "schema":
                walk_schema(f"{where} schema", child)
            elif key == "schemas" and where == " components":
                for name, schema in child.items():
                    walk_schema(f"schema {name}", schema)
            elif key not in ("example", "examples"):
                schemas(f"{where} {key}", child)

    for label, _, operation in operations(document):
        walk(label, operation)
    for name, section in (document.get("components") or {}).items():
        if name != "schemas":
            walk(f"components {name}", section)
    schemas("", document)
    return failures


def json_without_example(document: dict, holder) -> bool:
    holder = resolve(document, holder or {})
    media = (holder.get("content") or {}).get("application/json")
    if media is None or "example" in media or media.get("examples"):
        return False
    schema = resolve(document, media.get("schema") or {})
    return "example" not in schema and not schema.get("examples")


def check_completeness(path: Path, document: dict) -> list[str]:
    failures: list[str] = []
    for label, route, operation in operations(document):
        responses = operation.get("responses") or {}
        if route.startswith(PUBLIC_STORE_PREFIX) and "429" not in {
            str(status) for status in responses
        }:
            failures.append(f"public store operation without 429: {label}")
        if path.name not in WITH_EXAMPLES:
            continue
        if json_without_example(document, operation.get("requestBody")):
            failures.append(f"request body without example: {label}")
        for status, response in responses.items():
            if str(status).startswith("2") and json_without_example(document, response):
                failures.append(f"response {status} without example: {label}")
    return failures


def load_contract(path: Path) -> dict:
    with path.open(encoding="utf-8") as handle:
        document = yaml.load(handle, Loader=UniqueKeySafeLoader)
    validate(document)
    return document


def check_contracts(paths: list[Path], source: Path | None) -> list[str]:
    """Every failure of the contracts; with `source`, also compares the routes."""
    failures: list[str] = []
    documented: dict[str, Path] = {}
    for path in paths:
        try:
            document = load_contract(path)
            problems = check_examples(document) + check_completeness(path, document)
        except Exception as error:  # report every failure kind uniformly
            failures.append(f"{path}: {error}")
            continue
        failures.extend(f"{path}: {problem}" for problem in problems)
        documented.update((label, path) for label, _, _ in operations(document))
    if source is not None:
        routes, problems = declared_routes(source)
        failures.extend(problems)
        for route in sorted(routes - documented.keys() - UNDOCUMENTED_ROUTES):
            failures.append(f"route without operation: {route}")
        for label in sorted(documented.keys() - routes):
            failures.append(f"{documented[label]}: operation without route: {label}")
    return failures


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
    failures = check_contracts(paths, None if arguments else repository / "src")
    for failure in failures:
        print(f"INVALID {failure}", file=sys.stderr)
    for path in paths:
        if all(not failure.startswith(f"{path}:") for failure in failures):
            print(f"OK {path}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
