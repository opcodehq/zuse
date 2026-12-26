#!/usr/bin/env python3
"""Write ZUSE_INFERENCE_MODELS from what the credits provider serves.

    credit_models.py rates.json models.json > catalog.json

rates.json   https://inference.boundless.network/api/catalog (public)
models.json  $BOUNDLESS_API_URL/v1/models, read with BOUNDLESS_INFERENCE_KEY

A model is listed when the key can use it (models.json), it takes tools, it
has a price and needs no application. Ids keep the name after the maker, which
is how the Unlimited allow-list and saved chats name them.
"""
import json
import sys
from datetime import date

EFFORTS = ("minimal", "low", "medium", "high", "xhigh", "max")
MAX_OUTPUT = 128_000


def catalog(rates, models, version):
    usable = {model["id"]: model for model in models["data"]}
    out = []
    for rate in rates["data"]:
        served = usable.get(rate["id"])
        if (
            served is None
            or rate.get("access") == "apply"
            or not rate.get("serving")
            or "tool-use" not in rate["supports"]
            or rate["inputPerMillionTokens"] is None
            or rate["outputPerMillionTokens"] is None
            # Made for one other agent.
            or rate["id"].startswith("harness-hub/")
        ):
            continue
        # The key's own rate, when it says one, is what we are charged.
        price = served.get("pricing") or {}
        context = rate["contextTokens"]
        out.append({
            "id": rate["id"].rsplit("/", 1)[-1],
            "upstream": rate["id"],
            "label": rate["name"],
            "contextWindowTokens": context,
            "maxOutputTokens": min(MAX_OUTPUT, context),
            "inputMicrosPerMillion": round(price.get("input", rate["inputPerMillionTokens"]) * 1_000_000),
            "outputMicrosPerMillion": round(price.get("output", rate["outputPerMillionTokens"]) * 1_000_000),
            "priceVersion": version,
            "reasoning": [e for e in EFFORTS if e in (served.get("reasoning") or {}).get("values", [])],
            # Without it the server sends this model no picture, only a note.
            "images": "vision" in rate["supports"],
        })
    return out


if __name__ == "__main__":
    with open(sys.argv[1]) as rates, open(sys.argv[2]) as models:
        found = catalog(json.load(rates), json.load(models), f"boundless-{date.today()}")
    if not found:
        sys.exit("No usable model: is the key valid?")
    print(json.dumps(found, separators=(",", ":")))
