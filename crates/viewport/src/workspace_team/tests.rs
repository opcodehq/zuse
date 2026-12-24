use super::*;
use std::prelude::v1::test;
#[gpui::test]
fn member_confirmation_requires_the_returned_billing_preview(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    window.update(cx, |card, _, cx| {
        card.owner = Some(("alice".into(), Some("team".into())));
        card.preview_member(confirmation(json!({"membershipId":"target","role":"admin"})), cx);
        assert!(card.confirmation.is_none());
        let request = card.pending.unwrap().0;
        card.receive(request, Ok(json!({"accountId":"alice","organizationId":"team","data":{
            "previewFingerprint":"reviewed-price-and-roster",
            "preview":{"seatBilling":true,"billableMembers":3,"amountDueCents":1234,"currency":"usd",
                "agreement":{"priceMicros":30000000,"seatPriceMicros":5000000,"interval":"month"}}
        }})), cx);
        let confirmation = card.confirmation.as_ref().unwrap();
        assert_eq!(confirmation.method, methods::CLOUD_WORKSPACE_MEMBER_UPDATE);
        let details = confirmation.details.join("\n");
        assert!(details.contains("$12.34 USD"));
        assert!(details.contains("$45.00/month"));
        assert_eq!(confirmation.body["expectedPreview"], "reviewed-price-and-roster");
        assert!(confirmation.body.get("previewOnly").is_none());
        card.set_owner(Some(("alice".into(), Some("different".into()))), cx);
        assert!(card.confirmation.is_none());
        assert!(card.member_preview.is_none());
    }).unwrap();
}
#[gpui::test]
fn empty_workspace_list_waits_for_the_person_to_create_or_join(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    window
        .update(cx, |card, _, cx| {
            card.set_owner(Some(("alice".into(), None)), cx);
            let request = card.pending.unwrap().0;
            card.receive(
                request,
                Ok(json!({"accountId":"alice","organizationId":null,
            "data":{"workspaces":[]}})),
                cx,
            );
            assert!(card.workspaces_loaded);
            assert!(card.pending.is_none());
            assert!(card.needs_team());
        })
        .unwrap();
}
#[gpui::test]
fn one_list_holds_every_workspace_and_personal_is_selected_by_id(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    let key = |name: &str| KeyDownEvent {
        keystroke: gpui::Keystroke::parse(name).unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    window
        .update(cx, |card, _, cx| {
            card.set_account_name(Some("Ada Lovelace".into()), cx);
            card.set_owner(Some(("alice".into(), Some("team-1".into()))), cx);
            let (list, _) = card.pending.unwrap();
            card.receive(
                list,
                Ok(json!({"accountId":"alice","organizationId":"team-1",
            "data":{"workspaces":[
                {"id":"personal","legacy":true,"role":"owner","name":null},
                {"id":"team-1","name":"One"},{"id":"team-2","name":"Two"}]}})),
                cx,
            );
            card.pending = None;
            assert_eq!(card.workspace_name(&card.workspaces[0]), "Ada Lovelace");

            // The selected team is row 1 of one list; personal is row 0.
            card.toggle_switcher(cx);
            assert_eq!(card.switcher_index, 1);
            card.switcher_key(&key("up"), cx);
            assert_eq!(card.switcher_index, 0);
            card.switcher_key(&key("up"), cx);
            assert_eq!(
                card.switcher_index, 2,
                "up from the first row wraps to the last"
            );
            card.switcher_key(&key("home"), cx);
            card.switcher_key(&key("enter"), cx);
            let (_, kind) = card.pending.unwrap();
            assert!(kind == Kind::Select);

            // Another choice while that request is in flight wins, and the
            // first one's late refusal is not shown.
            let (first, _) = card.pending.unwrap();
            assert!(card.select_workspace("team-2".into(), cx));
            card.receive(first, Err("Workspace changed.".into()), cx);
            assert!(matches!(card.pending, Some((id, Kind::Select)) if id != first));
            assert!(card.error.is_none());

            // The switch keeps the list, so nothing in the switcher blanks
            // and the next shortcut works at once.
            card.set_owner(Some(("alice".into(), Some("team-2".into()))), cx);
            assert_eq!(card.current_name(), "Two");
            assert_eq!(card.choices().len(), 3);
            card.step_workspace(true, cx);
            assert!(matches!(card.pending, Some((_, Kind::Select))));
            card.set_owner(Some(("alice".into(), None)), cx);
            card.select_slot(1, cx);
            assert!(matches!(card.pending, Some((_, Kind::Select))));

            // Another account starts with nothing of this one's.
            card.set_owner(Some(("bob".into(), None)), cx);
            assert!(card.choices().is_empty());
        })
        .unwrap();
}
#[gpui::test]
fn workspaces_turned_off_on_the_server_hide_creation_instead_of_erroring(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    window
        .update(cx, |card, _, cx| {
            card.set_owner(Some(("alice".into(), None)), cx);
            let list = card.pending.unwrap().0;
            card.receive(
                list,
                Ok(json!({"accountId":"alice","organizationId":null,
            "data":{"workspaces":[],"available":false}})),
                cx,
            );
            assert!(!card.available && card.needs_team() && card.error.is_none());

            card.available = true;
            card.create_open = true;
            card.send(Kind::Create, methods::CLOUD_WORKSPACE_CREATE, json!({}), cx);
            let create = card.pending.unwrap().0;
            card.receive(
                create,
                Err(zuse_protocol::workspace_account::WORKSPACES_UNAVAILABLE.into()),
                cx,
            );
            assert!(!card.available && !card.create_open && card.error.is_none());
        })
        .unwrap();
}
#[gpui::test]
fn verified_handoff_retries_failed_workspace_list_without_losing_drafts_or_accepting_old_replies(
    cx: &mut TestAppContext,
) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    let owner = Some(("alice".into(), Some("team".into())));
    let first = window
        .update(cx, |card, _, cx| {
            // Begin with an already-mounted owner, as after the first
            // verified identity receipt; no owner-change render is under test.
            card.owner = owner.clone();
            card.send(Kind::List, methods::CLOUD_WORKSPACE_LIST, json!({}), cx);
            card.pending.unwrap().0
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |card, _, cx| {
            card.name.update(cx, |input, cx| {
                input.set_value("Unsent workspace name".into(), cx)
            });
            card.email.update(cx, |input, cx| {
                input.set_value("teammate@example.test".into(), cx)
            });
        })
        .unwrap();
    cx.run_until_parked();
    window.update(cx,|card,_,cx|{
        assert_eq!(card.name.read(cx).value(cx),"Unsent workspace name");assert_eq!(card.email.read(cx).value(cx),"teammate@example.test");
        card.receive(first,Err("transport verification pending".into()),cx);
        assert!(card.pending.is_none());assert!(card.error.is_some());
        card.reconnect_owner(owner,cx);let current=card.pending.unwrap().0;assert_ne!(first,current);assert!(card.error.is_none());
        assert_eq!(card.name.read(cx).value(cx),"Unsent workspace name");assert_eq!(card.email.read(cx).value(cx),"teammate@example.test");
        card.receive(first,Ok(json!({"accountId":"alice","organizationId":"team","data":{"workspaces":[{"id":"team","name":"Old private name"}]}})),cx);
        assert_eq!(card.pending.unwrap().0,current);assert!(card.workspaces.is_empty());
        card.receive(first,Err("late old transport error".into()),cx);assert_eq!(card.pending.unwrap().0,current);assert!(card.error.is_none());
        card.receive(current,Ok(json!({"accountId":"alice","organizationId":"team","data":{"workspaces":[{"id":"team","name":"Current workspace"}]}})),cx);
        assert_eq!(card.current_name(),"Current workspace");assert!(card.pending.is_some_and(|(_,kind)|kind==Kind::Team));
    }).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn retired_workspace_replies_cannot_populate_or_clear_the_new_request(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    window.update(cx,|card,_,cx|{
        card.set_owner(Some(("alice".into(),Some("one".into()))),cx);
        let first=card.pending.unwrap().0;
        card.set_owner(Some(("alice".into(),Some("two".into()))),cx);
        let current=card.pending.unwrap().0;
        assert_ne!(first,current);
        card.receive(first,Ok(json!({"accountId":"alice","organizationId":"one","data":{"workspaces":[{"id":"one","name":"Old"}]}})),cx);
        assert_eq!(card.pending.unwrap().0,current);
        assert!(card.workspaces.is_empty());
        card.receive(current,Ok(json!({"accountId":"alice","organizationId":"two","data":{"workspaces":[{"id":"two","name":"Current"}]}})),cx);
        let team=card.pending.unwrap().0;
        card.receive(team,Ok(json!({"accountId":"alice","organizationId":"two","data":{"role":"billing","members":[],"invitations":[],"resources":[]}})),cx);
        assert_eq!(card.data["role"],"billing");
        assert!(card.pending.is_none());
        card.set_owner(Some(("bob".into(),Some("two".into()))),cx);
        assert!(card.data.is_null());
        assert!(card.workspaces.is_empty());
    }).unwrap();
}

/// A member change waiting for its billing preview.
fn confirmation(body: Value) -> Confirmation {
    Confirmation {
        title: "Change role?".into(),
        message: String::new(),
        details: vec![],
        action: "Change role".into(),
        destructive: false,
        type_to_confirm: None,
        success: "Role changed.".into(),
        method: methods::CLOUD_WORKSPACE_MEMBER_UPDATE,
        body,
        loading: false,
    }
}

fn bound(org: Option<&str>, data: Value) -> Result<Value, String> {
    Ok(json!({"accountId":"alice","organizationId":org,"data":data}))
}

type Seen = std::rc::Rc<std::cell::RefCell<Vec<(u64, &'static str, Value)>>>;

/// Runs `f` on the card, then delivers what it emitted.
fn act<R>(
    cx: &mut TestAppContext,
    window: &WindowHandle<TeamCard>,
    f: impl FnOnce(&mut TeamCard, &mut Context<TeamCard>) -> R,
) -> R {
    let result = window.update(cx, |card, _, cx| f(card, cx)).unwrap();
    cx.run_until_parked();
    result
}

/// The last request the card emitted with `method`.
fn last(seen: &Seen, method: &str) -> (u64, Value) {
    let seen = seen.borrow();
    let (id, _, params) = seen
        .iter()
        .rev()
        .find(|(_, m, _)| *m == method)
        .unwrap_or_else(|| panic!("no {method} request"));
    (*id, params.clone())
}

fn emitted(seen: &Seen, method: &str) -> bool {
    seen.borrow().iter().any(|(_, m, _)| *m == method)
}

/// A card for `alice` in `org`, with the list, invitation and team reads answered.
fn loaded_card(
    cx: &mut TestAppContext,
    org: Option<&str>,
    workspaces: Value,
    team: Value,
) -> (WindowHandle<TeamCard>, Seen) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    let card = window.root(cx).unwrap();
    let seen: Seen = Default::default();
    let record = seen.clone();
    cx.update(|cx| {
        cx.subscribe(&card, move |_, request: &Request, _| {
            record
                .borrow_mut()
                .push((request.id, request.method, request.params.clone()));
        })
        .detach();
    });
    act(cx, &window, |card, cx| {
        card.set_account_name(Some("Alice Example".into()), cx);
        card.set_owner(Some(("alice".into(), org.map(str::to_owned))), cx);
    });
    let (list, _) = last(&seen, methods::CLOUD_WORKSPACE_LIST);
    let (invitations, _) = last(&seen, methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED);
    act(cx, &window, |card, cx| {
        card.receive(list, bound(org, json!({"workspaces": workspaces})), cx);
        card.receive(
            invitations,
            bound(org, json!({"invitations":[
                {"id":"inv-1","workspaceId":"north","workspaceName":"Northwind","inviterName":"Grace","role":"member"}
            ]})),
            cx,
        );
    });
    if org.is_some() {
        let (team_read, _) = last(&seen, methods::CLOUD_WORKSPACE_TEAM);
        act(cx, &window, |card, cx| {
            card.receive(team_read, bound(org, team), cx)
        });
    }
    seen.borrow_mut().clear();
    (window, seen)
}

fn owner_team() -> Value {
    json!({"role":"owner","membershipId":"m-alice","members":[
        {"id":"m-alice","displayName":"Alice Example","email":"alice@example.test","role":"owner","status":"active"},
        {"id":"m-bob","displayName":"Bob","email":"bob@example.test","role":"member","status":"active"}
    ],"invitations":[],"resources":[]})
}

#[test]
fn typed_and_pasted_addresses_become_chips_once_finished() {
    let mut draft = invite::Draft::default();
    assert_eq!(
        draft.absorb("ada@example.test, grace@exam", false),
        "grace@exam"
    );
    assert_eq!(draft.chips, vec!["ada@example.test"]);
    // Pasting a list, with duplicates in any case, keeps one chip each.
    assert_eq!(
        draft.absorb(
            "Ada@Example.test;\"lin@example.test\"\nnot-an-email ",
            false
        ),
        ""
    );
    assert_eq!(
        draft.chips,
        vec!["ada@example.test", "lin@example.test", "not-an-email"]
    );
    draft.absorb("last@example.test", true);
    assert_eq!(draft.chips.len(), 4);
    assert!(invite::valid_email("ada@example.test"));
    for bad in [
        "not-an-email",
        "a@b",
        "@example.test",
        "a@.test",
        "a@test.",
        "a b@example.test",
    ] {
        assert!(!invite::valid_email(bad), "{bad}");
    }
}

#[gpui::test]
fn inviting_several_people_sends_one_invitation_each_and_reports_every_address(
    cx: &mut TestAppContext,
) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        assert_eq!(card.can_invite(), Some(true));
        card.invite.chips = vec![
            "new@example.test".into(),
            "BOB@example.test".into(),
            "again@example.test".into(),
            "broken@example.test".into(),
        ];
        card.send_invitations(cx);
        assert!(card.invite_status(cx).sending);
    });
    // Bob is already here, so only three go to the server, one at a time.
    let (first, params) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    assert_eq!(params["email"], "new@example.test");
    act(cx, &window, |card, cx| {
        card.receive(
            first,
            bound(Some("team"), json!({"invitation":{"id":"i1"}})),
            cx,
        )
    });
    let (second, params) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    assert_eq!(params["email"], "again@example.test");
    act(cx, &window, |card, cx| {
        card.receive(second, bound(Some("team"), json!({"duplicate":true})), cx)
    });
    let (third, params) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    assert_eq!(params["email"], "broken@example.test");
    act(cx, &window, |card, cx| {
        card.receive(third, Err("Workspace is reconnecting.".into()), cx)
    });
    // Every address answered: the roster refreshes and the results stay.
    assert!(emitted(&seen, methods::CLOUD_WORKSPACE_TEAM));
    act(cx, &window, |card, cx| {
        let status = card.invite_status(cx);
        assert!(status.finished && !status.sending);
        assert_eq!(status.sent, 1);
        let outcomes: Vec<_> = card.invite.results.iter().map(|(_, o)| o.clone()).collect();
        assert_eq!(outcomes[0], invite::Outcome::AlreadyMember);
        assert_eq!(outcomes[1], invite::Outcome::Sent);
        assert_eq!(outcomes[2], invite::Outcome::AlreadyInvited);
        assert!(matches!(&outcomes[3], invite::Outcome::Failed(e) if e.contains("connection")));
        assert!(card.invite.chips.is_empty());
    });
}

#[gpui::test]
fn an_address_that_isnt_an_email_holds_the_whole_send(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"admin"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["ok@example.test".into(), "nope".into()];
        card.send_invitations(cx);
        let status = card.invite_status(cx);
        assert_eq!((status.ready, status.invalid), (1, 1));
    });
    assert!(seen.borrow().is_empty());
}

#[gpui::test]
fn joining_from_the_switcher_selects_the_workspace_and_opens_its_welcome(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| {
        assert!(card.needs_team());
        card.respond_to_invitation("inv-1", true, cx)
    });
    let (accept, _) = last(&seen, methods::CLOUD_WORKSPACE_INVITATION_ACCEPT);
    act(cx, &window, |card, cx| {
        card.receive(
            accept,
            bound(None, json!({"invitationId":"inv-1","workspace":{"id":"north","name":"Northwind","role":"member"}})),
            cx,
        );
        assert!(card.invitations().is_empty());
    });
    assert!(emitted(&seen, methods::SELECT_ORG));
    assert!(emitted(&seen, OPEN_SETTINGS));
    act(cx, &window, |card, cx| {
        // The host moves the account into the workspace; the welcome follows.
        card.set_owner(Some(("alice".into(), Some("north".into()))), cx);
        assert_eq!(card.welcome(), Some(("Northwind".into(), true)));
        assert_eq!(
            card.welcome.as_ref().unwrap().inviter.as_deref(),
            Some("Grace")
        );
        assert_eq!(card.current_name(), "Northwind");
        // Switching elsewhere retires it.
        card.set_owner(Some(("alice".into(), Some("elsewhere".into()))), cx);
        assert!(card.welcome().is_none());
    });
}

#[gpui::test]
fn joining_from_onboarding_stays_in_onboarding(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| card.accept_invitation("inv-1", cx));
    let (accept, _) = last(&seen, methods::CLOUD_WORKSPACE_INVITATION_ACCEPT);
    act(cx, &window, |card, cx| {
        card.receive(
            accept,
            bound(None, json!({"invitationId":"inv-1","workspace":{"id":"north","name":"Northwind","role":"member"}})),
            cx,
        );
        assert_eq!(card.welcome(), Some(("Northwind".into(), true)));
    });
    assert!(!emitted(&seen, OPEN_SETTINGS));
}

#[gpui::test]
fn an_invitation_that_is_gone_says_so_and_leaves_the_list(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| card.accept_invitation("inv-1", cx));
    let (accept, _) = last(&seen, methods::CLOUD_WORKSPACE_INVITATION_ACCEPT);
    act(cx, &window, |card, cx| {
        card.receive(
            accept,
            Err("This invitation is no longer available. Refresh invitations.".into()),
            cx,
        );
        let error = card.error().unwrap();
        assert!(
            error.contains("Northwind") && error.contains("Grace"),
            "{error}"
        );
        assert!(card.invitations().is_empty());
        assert!(card.welcome().is_none());
        assert!(!card.busy());
    });
}

#[gpui::test]
fn creating_from_settings_opens_setup_at_invite_and_from_onboarding_does_not(
    cx: &mut TestAppContext,
) {
    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| card.create_named("Acme".into(), cx));
    let (create, _) = last(&seen, methods::CLOUD_WORKSPACE_CREATE);
    act(cx, &window, |card, cx| {
        card.receive(
            create,
            bound(
                None,
                json!({"workspace":{"id":"acme","name":"Acme","role":"owner"}}),
            ),
            cx,
        );
        assert_eq!(card.welcome(), Some(("Acme".into(), false)));
    });
    // Setup waits for the host to switch, so invitations never reach the
    // workspace the person was in before.
    assert!(emitted(&seen, methods::SELECT_ORG));
    assert!(!emitted(&seen, OPEN_SETUP));
    act(cx, &window, |card, cx| {
        card.set_owner(Some(("alice".into(), Some("acme".into()))), cx);
        assert_eq!(card.welcome(), Some(("Acme".into(), false)));
    });
    assert!(emitted(&seen, OPEN_SETUP));
    assert_eq!(SETUP_STEP, crate::onboarding::Step::Invite.slug());

    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| card.create_workspace("Quiet", cx));
    let (create, params) = last(&seen, methods::CLOUD_WORKSPACE_CREATE);
    assert_eq!(params["name"], "Quiet");
    act(cx, &window, |card, cx| {
        card.receive(
            create,
            bound(
                None,
                json!({"workspace":{"id":"quiet","name":"Quiet","role":"owner"}}),
            ),
            cx,
        )
    });
    assert!(!emitted(&seen, OPEN_SETUP));
}

#[gpui::test]
fn only_owners_and_admins_of_a_real_workspace_can_invite(cx: &mut TestAppContext) {
    let (window, _) = loaded_card(
        cx,
        None,
        json!([{"id":"personal","legacy":true,"role":"owner"}]),
        Value::Null,
    );
    act(cx, &window, |card, _| {
        assert_eq!(card.can_invite(), Some(false))
    });
    let (window, _) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"member"}]),
        json!({"role":"member","membershipId":"m-alice","members":[],"invitations":[],"resources":[]}),
    );
    act(cx, &window, |card, _| {
        assert_eq!(card.can_invite(), Some(false))
    });
}

#[gpui::test]
fn removing_a_member_confirms_in_a_dialog_and_says_it_worked(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| card.ask_remove("m-bob".into(), cx));
    let (preview, params) = last(&seen, methods::CLOUD_WORKSPACE_MEMBER_UPDATE);
    assert_eq!(params["previewOnly"], true);
    act(cx, &window, |card, cx| {
        card.receive(
            preview,
            bound(
                Some("team"),
                json!({"previewFingerprint":"f","preview":{"seatBilling":false}}),
            ),
            cx,
        );
        let confirmation = card.confirmation.clone().unwrap();
        assert_eq!(confirmation.title, "Remove Bob?");
        assert!(confirmation.destructive);
        card.confirm(cx);
    });
    let (update, params) = last(&seen, methods::CLOUD_WORKSPACE_MEMBER_UPDATE);
    assert_eq!(params["expectedPreview"], "f");
    assert!(params["role"].is_null());
    act(cx, &window, |card, cx| {
        card.receive(update, bound(Some("team"), json!({})), cx);
        assert!(card.confirmation.is_none());
        assert!(card.flash.as_ref().unwrap().1.contains("Bob was removed"));
    });
}

#[gpui::test]
fn deleting_the_workspace_waits_for_its_name_to_be_typed(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.ask_delete(cx);
        // Dialog opens immediately while preview loads.
        let confirmation = card.confirmation.clone().unwrap();
        assert_eq!(confirmation.type_to_confirm.as_deref(), Some("Acme"));
        assert!(confirmation.loading);
    });
    let (preview, _) = last(&seen, methods::CLOUD_WORKSPACE_DELETION_REQUEST);
    act(cx, &window, |card, cx| {
        card.receive(
            preview,
            bound(
                Some("team"),
                json!({"preview":{"retainedResources":2,"nativeChats":3,"teammates":1,"activeSubscription":true}}),
            ),
            cx,
        );
        let confirmation = card.confirmation.clone().unwrap();
        assert_eq!(confirmation.type_to_confirm.as_deref(), Some("Acme"));
        assert!(!confirmation.loading);
        assert!(
            confirmation.message.contains("2 cloud computers")
                && confirmation.message.contains("3 workspace chats")
        );
        assert!(confirmation.message.contains("removes 1 teammate"));
        card.confirm(cx);
    });
    assert_eq!(
        seen.borrow().len(),
        1,
        "nothing is sent until the name matches"
    );
    act(cx, &window, |card, cx| {
        card.confirm_input
            .update(cx, |input, cx| input.set_value("Acme".into(), cx))
    });
    act(cx, &window, |card, cx| {
        card.confirm(cx);
        // Once sent, the deletion can't be dismissed as if it were cancelled.
        card.cancel_confirmation(cx);
        assert!(card.confirmation.is_some());
    });
    let (confirm_id, params) = last(&seen, methods::CLOUD_WORKSPACE_DELETION_REQUEST);
    assert_eq!(params["confirmWorkspaceId"], "team");
    act(cx, &window, |card, cx| {
        card.receive(
            confirm_id,
            bound(Some("team"), json!({"accepted":true,"state":"requested"})),
            cx,
        );
        assert!(card.confirmation.is_none());
        assert!(card.workspaces.is_empty());
    });
    let (_, select_params) = last(&seen, methods::SELECT_ORG);
    assert_eq!(select_params["organizationId"], LEGACY_PERSONAL);
}

#[gpui::test]
fn a_new_workspace_whose_switch_fails_never_opens_setup(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| card.create_named("Acme".into(), cx));
    let (create, _) = last(&seen, methods::CLOUD_WORKSPACE_CREATE);
    act(cx, &window, |card, cx| {
        card.receive(
            create,
            bound(
                None,
                json!({"workspace":{"id":"acme","name":"Acme","role":"owner"}}),
            ),
            cx,
        )
    });
    let (select, _) = last(&seen, methods::SELECT_ORG);
    act(cx, &window, |card, cx| {
        card.receive(select, Err("Couldn't switch workspaces.".into()), cx);
        // A later, unrelated switch into it doesn't start setup either.
        card.set_owner(Some(("alice".into(), Some("acme".into()))), cx);
    });
    assert!(!emitted(&seen, OPEN_SETUP));
}

#[gpui::test]
fn a_retired_onboarding_create_does_not_silence_the_next_one(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(cx, None, json!([]), Value::Null);
    act(cx, &window, |card, cx| {
        card.create_workspace("Quiet", cx);
        assert!(card.quiet_request.is_some());
        card.reconnect_owner(Some(("alice".into(), None)), cx);
        assert!(card.quiet_request.is_none());
        card.pending = None;
        card.create_named("Loud".into(), cx);
    });
    let (create, _) = last(&seen, methods::CLOUD_WORKSPACE_CREATE);
    act(cx, &window, |card, cx| {
        card.receive(
            create,
            bound(
                None,
                json!({"workspace":{"id":"loud","name":"Loud","role":"owner"}}),
            ),
            cx,
        );
        card.set_owner(Some(("alice".into(), Some("loud".into()))), cx);
    });
    assert!(emitted(&seen, OPEN_SETUP));
}

#[gpui::test]
fn workspaces_turning_off_mid_send_keeps_answers_and_unsent_addresses(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["one@example.test".into(), "two@example.test".into()];
        card.send_invitations(cx);
    });
    let (first, _) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    act(cx, &window, |card, cx| {
        card.receive(
            first,
            Err(zuse_protocol::workspace_account::WORKSPACES_UNAVAILABLE.into()),
            cx,
        );
        assert!(matches!(
            &card.invite.results[..],
            [(email, invite::Outcome::Failed(_))] if email == "one@example.test"
        ));
        assert_eq!(card.invite.chips, vec!["two@example.test"]);
        assert!(!card.invite_status(cx).finished);
    });
}

#[gpui::test]
fn an_interrupted_send_is_not_finished_and_can_resume(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["one@example.test".into(), "two@example.test".into()];
        card.send_invitations(cx);
    });
    let (first, _) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    act(cx, &window, |card, cx| {
        card.receive(first, bound(Some("team"), json!({})), cx);
        card.reconnect_owner(Some(("alice".into(), Some("team".into()))), cx);
        let status = card.invite_status(cx);
        assert!(!status.finished && !status.sending);
        assert_eq!(status.ready, 1);
        assert_eq!(card.invite.chips, vec!["two@example.test"]);
        assert_eq!(card.invite.results.len(), 1);
    });
}

#[gpui::test]
fn a_typed_address_already_in_a_chip_counts_once(cx: &mut TestAppContext) {
    let (window, _) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["ada@example.test".into()];
        card.email.update(cx, |input, cx| {
            input.set_value("ADA@example.test".into(), cx)
        });
    });
    act(cx, &window, |card, cx| {
        assert_eq!(card.invite_status(cx).ready, 1)
    });
}

#[gpui::test]
fn a_removed_member_can_be_invited_back(cx: &mut TestAppContext) {
    let mut team = owner_team();
    team["members"].as_array_mut().unwrap().push(json!(
        {"id":"m-carol","displayName":"Carol","email":"carol@example.test","role":"member","status":"removed"}
    ));
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        team,
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["carol@example.test".into()];
        card.send_invitations(cx);
    });
    let (_, params) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    assert_eq!(params["email"], "carol@example.test");
}

#[gpui::test]
fn a_send_where_nothing_went_out_does_not_say_sent(cx: &mut TestAppContext) {
    let (window, _) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["bob@example.test".into()];
        card.send_invitations(cx);
    });
    act(cx, &window, |card, cx| {
        let status = card.invite_status(cx);
        assert!(status.finished);
        assert_eq!(status.sent, 0);
        assert_eq!(status.outcome_heading(), "No new invitations sent");
    });
}

#[gpui::test]
fn sending_waits_while_another_workspace_request_is_in_flight(cx: &mut TestAppContext) {
    let (window, _) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["new@example.test".into()];
        card.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
        let status = card.invite_status(cx);
        assert!(status.busy && !status.can_send());
        card.pending = None;
        assert!(card.invite_status(cx).can_send());
    });
}

#[gpui::test]
fn inviting_again_leaves_the_composer_alone_and_shows_the_result(cx: &mut TestAppContext) {
    let (window, seen) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.invite.chips = vec!["draft@example.test".into()];
        card.email
            .update(cx, |input, cx| input.set_value("typing@exa".into(), cx));
    });
    act(cx, &window, |card, cx| {
        card.invite_again("old@example.test".into(), cx)
    });
    let (again, params) = last(&seen, methods::CLOUD_WORKSPACE_INVITE);
    assert_eq!(params["email"], "old@example.test");
    act(cx, &window, |card, cx| {
        card.receive(again, bound(Some("team"), json!({})), cx);
        assert!(card.invite.open);
        assert_eq!(
            card.invite.results,
            vec![("old@example.test".into(), invite::Outcome::Sent)]
        );
        assert_eq!(card.invite.chips, vec!["draft@example.test"]);
        assert_eq!(card.email.read(cx).value(cx), "typing@exa");
    });
}

#[gpui::test]
fn a_row_action_that_wasnt_sent_leaves_no_success_behind(cx: &mut TestAppContext) {
    let (window, _) = loaded_card(
        cx,
        Some("team"),
        json!([{"id":"team","name":"Acme","role":"owner"}]),
        owner_team(),
    );
    act(cx, &window, |card, cx| {
        card.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
        card.mutate_saying(
            methods::CLOUD_WORKSPACE_INVITE_REVOKE,
            json!({"invitationId":"i1"}),
            "Cancelled.".into(),
            cx,
        );
        assert!(card.pending_success.is_none());
        card.pending = None;
        card.mutate_saying(
            methods::CLOUD_WORKSPACE_INVITE_REVOKE,
            json!({"invitationId":"i1"}),
            "Cancelled.".into(),
            cx,
        );
        assert_eq!(card.pending_success.as_deref(), Some("Cancelled."));
    });
}
#[gpui::test]
fn security_belongs_to_admins_and_a_required_sign_in_closes_the_page(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    let asked = std::rc::Rc::new(std::cell::RefCell::new(
        Vec::<(u64, &'static str, Value)>::new(),
    ));
    let log = asked.clone();
    let card = window.root(cx).unwrap();
    cx.update(|cx| {
        cx.subscribe(&card, move |_, request: &Request, _| {
            log.borrow_mut()
                .push((request.id, request.method, request.params.clone()))
        })
        .detach()
    });
    let reply = |data: Value| json!({"accountId":"ada","organizationId":"team","data":data});
    let last = || asked.borrow().last().cloned().unwrap();
    window
        .update(cx, |card, _, cx| {
            card.owner = Some(("ada".into(), Some("team".into())));
            card.workspaces_loaded = true;
            card.workspaces = vec![json!({"id":"team","name":"Acme","role":"member"})];
            card.data = json!({"role":"member"});
            assert!(card.security_section(cx).is_none(), "members never see it");
            card.load_security(true, cx);
            assert!(!card.security_returned(cx));
        })
        .unwrap();
    cx.run_until_parked();
    assert!(asked.borrow().is_empty(), "nor ask for it");

    window
        .update(cx, |card, _, cx| {
            card.data = json!({"role":"admin"});
            card.load_security(false, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let (id, method, _) = last();
    assert_eq!(method, methods::CLOUD_WORKSPACE_SECURITY);
    window
        .update(cx, |card, _, cx| {
            card.receive(
                id,
                Ok(reply(json!({"domains":[{"id":"d","domain":"acme.example","state":"verified"}],
                    "connection":{"id":"c","name":"Okta","type":"OktaSAML","state":"active"},
                    "required":false,"autoJoin":true,"defaultRole":"developer","revision":4}))),
                cx,
            );
            assert!(card.security_section(cx).is_some());
            card.ask_require(cx);
            let confirmation = card.confirmation.as_ref().unwrap();
            assert!(confirmation.details[0].contains("acme.example"));
            assert_eq!(
                confirmation.body,
                json!({"required":true,"autoJoin":true,"defaultRole":"developer","expectedRevision":4})
            );
            card.confirmation = None;

            // The same workspace, once its admins require single sign-on.
            card.workspaces = vec![json!({"id":"team","name":"Acme","role":"member","ssoRequired":true})];
            assert!(card.sso_blocked());
            card.workspaces = vec![json!({"id":"team","name":"Acme","role":"owner","ssoRequired":true})];
            assert!(!card.sso_blocked(), "an owner can still turn it off");
        })
        .unwrap();
}
#[gpui::test]
fn an_export_keeps_the_filters_it_started_with_and_a_failed_read_can_be_retried(
    cx: &mut TestAppContext,
) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
    let asked = std::rc::Rc::new(std::cell::RefCell::new(
        Vec::<(u64, &'static str, Value)>::new(),
    ));
    let log = asked.clone();
    let card = window.root(cx).unwrap();
    cx.update(|cx| {
        cx.subscribe(&card, move |_, request: &Request, _| {
            log.borrow_mut()
                .push((request.id, request.method, request.params.clone()))
        })
        .detach()
    });
    let reply = |data: Value| json!({"accountId":"ada","organizationId":"team","data":data});
    let last = || asked.borrow().last().cloned().unwrap();
    window
        .update(cx, |card, _, cx| {
            card.owner = Some(("ada".into(), Some("team".into())));
            card.workspaces_loaded = true;
            card.workspaces = vec![json!({"id":"team","name":"Acme","role":"owner"})];
            card.data = json!({"role":"owner"});
            assert!(
                card.security_section(cx).is_none(),
                "nothing before the first answer"
            );
            card.load_security(false, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let (id, ..) = last();
    window
        .update(cx, |card, _, cx| {
            card.receive(id, Err("offline".into()), cx);
            assert!(card.security_section(cx).is_some(), "the error shows");
            card.load_security(true, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let (id, ..) = last();
    window
        .update(cx, |card, _, cx| {
            card.receive(id, Ok(reply(json!({"domains":[]}))), cx);
            assert!(!card.security_failed(), "a later answer clears it");
            card.export_log_of("ada", cx);
        })
        .unwrap();
    cx.run_until_parked();
    let (id, method, first) = last();
    assert_eq!(method, methods::CLOUD_WORKSPACE_AUDIT_EXPORT);
    window
        .update(cx, |card, _, cx| {
            card.filter_log_by("grace");
            card.receive(
                id,
                Ok(reply(json!({"csv":"time,person\n","nextCursor":"5.2"}))),
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    let (_, method, mut second) = last();
    assert_eq!(method, methods::CLOUD_WORKSPACE_AUDIT_EXPORT);
    assert_eq!(second["before"], "5.2");
    second.as_object_mut().unwrap().remove("before");
    assert_eq!(second, first, "the same person and the same time range");
    assert_eq!(second["actor"], "ada");
}
