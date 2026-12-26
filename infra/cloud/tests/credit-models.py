"""Offline checks for the credit model list; no network, no key."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("credit_models", Path(__file__).parents[1] / "credit_models.py")
credit_models = importlib.util.module_from_spec(spec)
spec.loader.exec_module(credit_models)


def rate(id, *supports, **changes):
    return {"id": id, "name": id, "serving": True, "supports": ["text", "tool-use", *supports], "contextTokens": 1000,
            "inputPerMillionTokens": 0.1, "outputPerMillionTokens": 0.2, **changes}


def listed(*rates):
    served = {"data": [{"id": r["id"]} for r in rates]}
    return {m["id"]: m for m in credit_models.catalog({"data": rates}, served, "v1")}


class CreditModels(unittest.TestCase):
    def test_a_model_that_sees_pictures_is_marked(self):
        models = listed(rate("maker/sees", "image input", "vision"), rate("maker/reads"))
        self.assertIs(models["sees"]["images"], True)
        self.assertIs(models["reads"]["images"], False)

    def test_only_models_the_key_may_use_are_listed(self):
        self.assertEqual(list(listed(rate("maker/open"), rate("maker/asks", access="apply"),
                                     rate("maker/off", serving=False))), ["open"])


if __name__ == "__main__":
    unittest.main()
