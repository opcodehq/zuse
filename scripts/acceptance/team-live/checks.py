#!/usr/bin/env python3
"""Drive the local public API and record results without editing product tables."""
import argparse
import hashlib
import hmac
import json
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from launch import API, DIRECTORY, json_http
from services import PAYMENT_SECRET, PEOPLE, WORKSPACE

failures = []


def call(origin, path, *, method="GET", payload=None, headers=None):
    request = Request(origin + path, payload, {"Content-Type": "application/json", **(headers or {})},
                      method=method)
    try:
        response = urlopen(request, timeout=15)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read().decode()
        try:
            body = json.loads(raw)
        except ValueError:
            body = raw[:400]
        return response.status, body


def as_person(person, path, method="GET", body=None, scope=WORKSPACE):
    profile = json_http(f"{DIRECTORY}/fixture/sign-in/{person}")
    headers = {"Authorization": f"Bearer {profile['access_token']}"}
    if scope:
        headers["X-Zuse-Workspace"] = "organization:" + scope
    return call(API, path, method=method, headers=headers,
                payload=json.dumps(body).encode() if body is not None else None)


def verify(name, response, predicate):
    status, body = response
    passed = predicate(status, body)
    if not passed:
        failures.append(name)
    print(json.dumps({"check": name, "pass": passed, "status": status, "response": body}), flush=True)
    return body if passed else None


def invite():
    route = "/v1/workspace/invitations"
    data = verify("Alice invites Bruno", as_person("alice", route, "POST", {"email": "bruno@example.test"}),
                  lambda status, data: status in (200, 201, 202))
    if data is None:
        return
    invitations = as_person("alice", route)[1]["invitations"]
    row = next((i for i in invitations if i["email"] == "bruno@example.test" and i["state"] == "pending"), None)
    if row:
        verify("Bruno accepts in the directory", call(DIRECTORY, "/fixture/accept", method="POST",
               payload=json.dumps({"invitationId": row["id"], "userId": "user_bruno"}).encode()),
               lambda status, _: status == 200)


def membership():
    for person, role in PEOPLE.items():
        verify(f"{person.title()} sees {role} workspace role",
               as_person(person, "/v1/workspace/team"),
               lambda status, body: status == 200 and body["role"] == role)
    preflight = as_person("alice", "/v1/account", scope=None)
    verify("Alice receives account-deletion impact", preflight, lambda status, _: status == 200)
    verify("Alice cannot delete her account as sole owner with teammates",
           as_person("alice", "/v1/account", "DELETE", scope=None),
           lambda status, _: status == 409)
    verify("Chen cannot read the team chat catalog",
           as_person("chen", "/v1/cloud/workspaces"), lambda status, _: status == 403)
    verify("Chen can read billing",
           as_person("chen", "/v1/cloud/billing/summary"),
           lambda status, body: status == 200 or (
               status == 409 and body.get("error") == "cloud_billing_subscription_required"))
    roster = as_person("alice", "/v1/workspace/members")[1].get("members", [])
    bruno = next((member["id"] for member in roster if member["userId"] == "user_bruno"), None)
    if bruno:
        for role in ("developer", "admin", "billing", "member"):
            payload = {"membershipId": bruno, "role": role}
            preview = verify(f"Preview Bruno as {role}",
                             as_person("alice", "/v1/workspace/members/update", "POST",
                                       {**payload, "previewOnly": True}),
                             lambda status, body: status == 200 and "previewFingerprint" in body)
            if preview:
                verify(f"Change Bruno to {role}",
                       as_person("alice", "/v1/workspace/members/update", "POST",
                                 {**payload, "expectedPreview": preview["previewFingerprint"]}),
                       lambda status, _: status == 200)
                verify(f"Bruno refreshes as {role}", as_person("bruno", "/v1/workspace/team"),
                       lambda status, body: status == 200 and body["role"] == role)


def payment(status, owner=WORKSPACE, invoice=False):
    now = int(time.time())
    start = now - 60
    duration = 7 if status == "trialing" else 30
    owner_id = f"organization:{owner}" if owner.startswith("org_") else owner
    sub_id = "sub_team_live_" + owner
    canonical = {
        "id": sub_id, "status": status,
        "customer": {"id": f"cus_team_live_{owner}", "metadata": {"account_id": owner_id}},
        "metadata": {"account_id": owner_id, "offer_id": "cloud-starter-v1"},
        "default_payment_method": {"card": {"fingerprint": f"fp_team_live_{owner}"}},
        "items": {"data": [{"price": {"id": "price_team_live"}, "current_period_start": start,
                            "current_period_end": start + duration * 86400}]},
    }
    json_http(f"{DIRECTORY}/fixture/subscriptions", canonical)
    event = {"id": "evt_team_live_" + uuid4().hex,
             "type": "invoice.paid" if invoice else "customer.subscription.updated",
             "data": {"object": {"id": sub_id, "parent": {"subscription_details": {
                 "subscription": sub_id}}}}}
    return signed_event(event)


def signed_event(event):
    now = int(time.time())
    payload = json.dumps({"livemode": False, **event}).encode()
    signature = hmac.new(PAYMENT_SECRET.encode(), f"{now}.".encode() + payload, hashlib.sha256).hexdigest()
    return call(API, "/v1/billing/webhook/stripe", method="POST", payload=payload,
                headers={"Stripe-Signature": f"t={now},v1={signature}"})


def billing():
    verify("Chen starts checkout",
           as_person("chen", "/v1/billing/checkout", "POST", {"offerId": "cloud-starter-trial-v1"}),
           lambda status, body: status == 200 and body.get("checkoutUrl", "").startswith(DIRECTORY))
    for state, invoice in (("trialing", False), ("active", False), ("active", True)):
        verify(f"Signed {'invoice' if invoice else state} webhook",
               payment(state, invoice=invoice),
               lambda status, body: status == 200 and body.get("ok") is True and "deferred" not in body)
        verify(f"Chen sees billing after {state}", as_person("chen", "/v1/cloud/billing/summary"),
               lambda status, body: status == 200 and body.get("plan", {}).get("includedMachineMinutes")
               == (8400 if state == "trialing" else 33600))


def prepaid():
    prior = as_person("chen", "/v1/billing/prepaid")
    checkout = verify("Chen starts manual purchase",
                      as_person("chen", "/v1/billing/prepaid/checkout", "POST", {"amountCents": 1000}),
                      lambda status, body: status == 200 and body.get("checkoutUrl", "").startswith(DIRECTORY))
    if checkout is None:
        return
    session = checkout["checkoutUrl"].rsplit("/", 1)[1]
    json_http(f"{DIRECTORY}/fixture/checkout-complete/{session}", {})
    delivery = {"id": "evt_team_live_" + uuid4().hex, "type": "checkout.session.completed",
                "data": {"object": {"id": session}}}
    for attempt in ("initial", "replay"):
        verify(f"Signed manual purchase {attempt}", signed_event(delivery),
               lambda status, body: status == 200 and body.get("prepaid") is True)
    verify("Chen sees exactly one manual credit", as_person("chen", "/v1/billing/prepaid"),
           lambda status, body: status == 200 and prior[0] == 200
           and body["creditCents"] == prior[1]["creditCents"] + 1000)


def defaults():
    route = "/v1/workspace/defaults"
    initial = verify("Alice reads new chats default", as_person("alice", route),
                     lambda status, _: status == 200)
    if initial is None:
        return
    for selection in ("workspace-view", "private"):
        set_default = {"expectedRevision": initial["revision"], "newChatSharing": selection}
        change = verify(f"Alice sets new chats to {selection}",
                        as_person("alice", route, "PUT", set_default),
                        lambda status, body: status == 200 and body["newChatSharing"] == selection)
        if change:
            initial = change
            verify(f"Dana sees {selection} default", as_person("dana", route),
                   lambda status, body: status == 200 and body["newChatSharing"] == selection)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("check", choices=("invite", "membership", "billing", "prepaid", "defaults"))
    args = parser.parse_args()
    globals()[args.check]()
    raise SystemExit(bool(failures))
