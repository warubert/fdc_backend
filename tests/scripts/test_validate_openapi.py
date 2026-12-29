"""Testes das verificações de scripts/validate-openapi.py (Parte 2, Ciclo 9).

python -m unittest discover -s tests/scripts
"""

import importlib.util
import tempfile
import unittest
from pathlib import Path

import yaml

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "validate-openapi.py"
SPEC = importlib.util.spec_from_file_location("validate_openapi", SCRIPT)
validator = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(validator)

ROUTES = """
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/public/stores/{store_slug}/cart",
            get(get_cart).post(create_cart),
        )
        .route("/api/v1/health/live", get(liveness))
        .route("/api/v1/health/ready", get(readiness))
}
"""

CART = "/api/v1/public/stores/{store_slug}/cart"


def operation(status="200", body_example=True, too_many=True):
    media = {"schema": {"$ref": "#/components/schemas/Cart"}}
    if body_example:
        media["example"] = {"total": "10.00"}
    responses = {
        status: {
            "description": "ok",
            "content": {"application/json": media},
        }
    }
    if too_many:
        responses["429"] = {"description": "limited"}
    return {
        "parameters": [
            {
                "name": "store_slug",
                "in": "path",
                "required": True,
                "schema": {"type": "string"},
            }
        ],
        "responses": responses,
    }


def contract(paths, total_example="10.00"):
    return {
        "openapi": "3.1.0",
        "info": {"title": "t", "version": "1"},
        "paths": paths,
        "components": {
            "schemas": {
                "Cart": {
                    "type": "object",
                    "required": ["total"],
                    "properties": {
                        "total": {"type": "string", "example": total_example}
                    },
                }
            }
        },
    }


def cart_paths(**options):
    return {CART: {"get": operation(**options), "post": operation("201", **options)}}


class ContractChecks(unittest.TestCase):
    def check(self, document, routes=ROUTES, name="openapi-public-storefront.yaml"):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src"
            (source / "presentation").mkdir(parents=True)
            (source / "presentation" / "cart.rs").write_text(routes, encoding="utf-8")
            path = root / name
            path.write_text(yaml.safe_dump(document), encoding="utf-8")
            return validator.check_contracts([path], source)

    def assert_refused(self, failures, *fragments):
        self.assertTrue(failures, "the contract must be refused")
        text = "\n".join(failures)
        for fragment in fragments:
            self.assertIn(fragment, text)

    def test_a_complete_contract_is_accepted(self):
        self.assertEqual(self.check(contract(cart_paths())), [])

    def test_a_route_without_operation_is_refused(self):
        paths = {CART: {"get": operation()}}
        self.assert_refused(self.check(contract(paths)), "POST " + CART)

    def test_an_operation_without_route_is_refused(self):
        paths = cart_paths()
        paths[CART]["delete"] = operation()
        self.assert_refused(self.check(contract(paths)), "DELETE " + CART)

    def test_an_example_that_does_not_match_its_schema_is_refused(self):
        document = contract(cart_paths(), total_example=10)
        self.assert_refused(self.check(document), "example")

        document = contract(cart_paths())
        media = document["paths"][CART]["get"]["responses"]["200"]["content"]
        media["application/json"]["example"] = {"total": 10}
        self.assert_refused(self.check(document), "example", "GET " + CART)

    def test_a_part_two_body_without_example_is_refused(self):
        document = contract(cart_paths(body_example=False))
        del document["components"]["schemas"]["Cart"]["properties"]["total"]["example"]
        self.assert_refused(self.check(document), "without example", "GET " + CART)

    def test_other_contracts_need_no_example(self):
        document = contract(cart_paths(body_example=False))
        self.assertEqual(self.check(document, name="openapi-admin-catalog.yaml"), [])

    def test_a_public_store_operation_without_429_is_refused(self):
        document = contract(cart_paths(too_many=False))
        self.assert_refused(self.check(document), "429", "GET " + CART)


if __name__ == "__main__":
    unittest.main()
