use super::*;
use gpui::{AppContext as _, TestAppContext};
use serde_json::json;

fn desktop() -> Facts {
    Facts {
        desktop: true,
        ..Facts::default()
    }
}

fn browser() -> Facts {
    Facts::default()
}

#[::core::prelude::v1::test]
fn a_new_account_walks_every_step_in_order() {
    let flow = Flow::default();
    assert_eq!(
        flow.steps(&desktop()),
        vec![
            Step::SignIn,
            Step::Workspace,
            Step::LocalAgents,
            Step::Repositories,
            Step::CloudAgents,
            Step::Anywhere,
            Step::FirstTask,
        ]
    );
    // The browser has no agents on this computer to set up.
    assert_eq!(
        flow.steps(&browser()),
        vec![
            Step::SignIn,
            Step::Workspace,
            Step::Repositories,
            Step::CloudAgents,
            Step::Anywhere,
            Step::FirstTask,
        ]
    );
}

#[::core::prelude::v1::test]
fn signing_in_and_naming_a_workspace_move_the_flow_on() {
    let mut flow = Flow::default();
    let mut facts = desktop();
    assert_eq!(flow.current(), Step::SignIn);
    facts.signed_in = true;
    assert!(flow.sync(&facts));
    assert_eq!(flow.current(), Step::Workspace);
    // Naming is required: there is no way past it but a workspace.
    flow.skip(&facts);
    assert_eq!(flow.current(), Step::Workspace);
    facts.has_workspace = true;
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::LocalAgents);
    // Back never returns to steps already done.
    assert!(!flow.can_go_back(&facts));
}

#[::core::prelude::v1::test]
fn every_step_but_naming_the_workspace_can_be_skipped() {
    for step in Step::ALL {
        assert_eq!(step.skippable(), step != Step::Workspace, "{step:?}");
    }
    let facts = Facts {
        desktop: true,
        signed_in: true,
        has_workspace: true,
        can_invite: Some(true),
    };
    let mut flow = Flow::default();
    flow.sync(&facts);
    let mut seen = vec![flow.current()];
    while !flow.finished() {
        flow.skip(&facts);
        if !flow.finished() {
            seen.push(flow.current());
        }
    }
    assert_eq!(
        seen,
        vec![
            Step::LocalAgents,
            Step::Repositories,
            Step::CloudAgents,
            Step::Anywhere,
            Step::FirstTask,
        ]
    );
}

#[::core::prelude::v1::test]
fn naming_a_workspace_asks_to_invite_the_team_next() {
    let mut flow = Flow::default();
    let mut facts = desktop();
    facts.signed_in = true;
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::Workspace);
    flow.creating();
    // The workspace is selected before its role is known: the invite step
    // waits for it instead of walking past.
    facts.has_workspace = true;
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::Invite);
    facts.can_invite = Some(true);
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::Invite);
    assert!(Step::Invite.skippable());
    flow.skip(&facts);
    assert_eq!(flow.current(), Step::LocalAgents);
    // Back returns to inviting, never to naming.
    flow.back(&facts);
    assert_eq!(flow.current(), Step::Invite);
}

#[::core::prelude::v1::test]
fn an_account_that_already_has_a_workspace_is_not_asked_to_invite() {
    let mut flow = Flow::default();
    let facts = Facts {
        desktop: true,
        signed_in: true,
        has_workspace: true,
        can_invite: Some(true),
    };
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::LocalAgents);
    assert!(!flow.steps(&facts).contains(&Step::Invite));
}

#[::core::prelude::v1::test]
fn a_workspace_made_from_the_switcher_invites_then_connects_github() {
    let mut flow = Flow::default();
    let mut facts = desktop();
    facts.signed_in = true;
    facts.has_workspace = true;
    flow.sync(&facts);
    flow.open_at(Step::Invite);
    assert_eq!(flow.current(), Step::Invite);
    flow.advance(&facts);
    // This computer's agents were set up the first time round.
    assert_eq!(flow.current(), Step::Repositories);
    // Someone who can't invite walks straight past.
    let mut flow = Flow::default();
    facts.can_invite = Some(false);
    flow.open_at(Step::Invite);
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::Repositories);
}

#[::core::prelude::v1::test]
fn joining_an_invitation_skips_github_and_repositories() {
    let mut flow = Flow::default();
    let mut facts = desktop();
    facts.signed_in = true;
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::Workspace);
    flow.joining();
    facts.has_workspace = true;
    flow.sync(&facts);
    assert_eq!(flow.path(), Path::Joined);
    assert_eq!(flow.current(), Step::LocalAgents);
    let steps = flow.steps(&facts);
    assert!(!steps.contains(&Step::Repositories));
    assert!(!steps.contains(&Step::Anywhere));
    flow.advance(&facts);
    assert_eq!(flow.current(), Step::CloudAgents);
    flow.advance(&facts);
    assert!(flow.finished());
    // In the browser the join goes straight to the person's own logins.
    let mut flow = Flow::default();
    let mut facts = browser();
    facts.signed_in = true;
    flow.sync(&facts);
    flow.joining();
    facts.has_workspace = true;
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::CloudAgents);
}

#[::core::prelude::v1::test]
fn local_mode_skips_the_account_steps() {
    let mut flow = Flow::default();
    let facts = desktop();
    flow.use_locally(&facts);
    assert_eq!(flow.path(), Path::Local);
    assert_eq!(flow.current(), Step::LocalAgents);
    assert_eq!(
        flow.steps(&facts),
        vec![
            Step::SignIn,
            Step::LocalAgents,
            Step::Repositories,
            Step::FirstTask
        ]
    );
    // Back to sign-in offers the account again.
    flow.back(&facts);
    assert_eq!(flow.current(), Step::SignIn);
    assert_eq!(flow.path(), Path::Account);
    // The browser has nothing local to add, so only the first task is left.
    let mut flow = Flow::default();
    flow.use_locally(&browser());
    assert_eq!(flow.current(), Step::FirstTask);
}

#[::core::prelude::v1::test]
fn there_is_no_payment_step() {
    for step in Step::ALL {
        let slug = step.slug();
        assert!(
            !["plan", "billing", "checkout", "payment"].contains(&slug),
            "{slug}"
        );
    }
    assert_eq!(Step::from_slug("plan"), None);
    // Links from the earlier Cloud setup land on the matching steps.
    assert_eq!(Step::from_slug("setup"), Some(Step::Repositories));
    assert_eq!(Step::from_slug("agents"), Some(Step::CloudAgents));
    assert_eq!(Step::from_slug("start"), Some(Step::FirstTask));
}

#[::core::prelude::v1::test]
fn the_workspace_name_starts_as_the_persons_name() {
    let account = Account::from_status(&json!({
        "user": {"id": "u1", "email": "ada@example.test", "name": "Ada Lovelace"},
        "login": null,
    }));
    assert!(account.signed_in);
    assert_eq!(account.workspace_suggestion(), "Ada Lovelace");
    let account = Account::from_status(&json!({
        "user": {"id": "u1", "email": "ada@example.test"},
    }));
    assert_eq!(account.workspace_suggestion(), "ada");
    let waiting = Account::from_status(&json!({"user": null, "login": {"url": "x"}}));
    assert!(!waiting.signed_in && waiting.signing_in);
}

#[::core::prelude::v1::test]
fn only_secure_sign_in_links_open() {
    assert_eq!(
        sign_in_url(&json!({"url": "https://auth.example.test/x"})),
        Some("https://auth.example.test/x")
    );
    assert_eq!(
        sign_in_url(&json!({"url": "http://auth.example.test"})),
        None
    );
    assert_eq!(sign_in_url(&json!({})), None);
}

#[gpui::test]
fn the_first_task_starts_a_chat_and_finishes(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(true, window, cx));
    let view = window.root(cx).unwrap();
    let started = std::rc::Rc::new(std::cell::RefCell::new(Vec::<StartChatSeen>::new()));
    let finished = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = started.clone();
    let done = finished.clone();
    cx.update(|cx| {
        cx.subscribe(
            &view,
            move |_, event: &crate::cloud_repositories::StartChat, _| {
                seen.borrow_mut().push(StartChatSeen {
                    repository: event.repository.is_some(),
                    prompt: event.prompt.clone(),
                });
            },
        )
        .detach();
        cx.subscribe(&view, move |_, event: &Event, _| {
            if matches!(event, Event::Finished { .. }) {
                done.set(true);
            }
        })
        .detach();
    });
    window
        .update(cx, |view, _, cx| {
            view.set_account(
                &json!({"user": {"id": "u1", "email": "ada@example.test"}}),
                cx,
            );
            view.open_at(Some("first-task"), cx);
            assert_eq!(view.step(), Step::FirstTask);
            view.start_first_task(cx);
            assert!(view.finished());
        })
        .unwrap();
    let started = started.borrow();
    assert_eq!(started.len(), 1);
    // Without a connected repository it is a plain new chat.
    assert!(!started[0].repository);
    assert_eq!(started[0].prompt.as_deref(), Some(STARTER_TASKS[0].prompt));
    assert!(finished.get());
}

#[gpui::test]
fn skipping_the_rest_finishes_without_a_chat(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(false, window, cx));
    let view = window.root(cx).unwrap();
    let started = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = started.clone();
    cx.update(|cx| {
        cx.subscribe(
            &view,
            move |_, _: &crate::cloud_repositories::StartChat, _| seen.set(seen.get() + 1),
        )
        .detach();
    });
    window
        .update(cx, |view, _, cx| {
            // Signed in with a workspace: the flow opens at Connect GitHub.
            view.set_account(&json!({"user": {"id": "u1"}}), cx);
            assert_eq!(view.step(), Step::Repositories);
            for _ in 0..4 {
                view.skip(cx);
            }
            assert!(view.finished());
        })
        .unwrap();
    assert_eq!(started.get(), 0);
}

/// Opens onboarding for a signed-in account whose workspace list is
/// `workspaces` and no organization selected, and returns the step it lands on.
fn landing_step(cx: &mut TestAppContext, workspaces: serde_json::Value) -> Step {
    use crate::workspace_team::{Request, TeamCard};
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(false, window, cx));
    let team = window
        .update(cx, |_, window, cx| cx.new(|cx| TeamCard::new(window, cx)))
        .unwrap();
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(u64, &str)>::new()));
    let seen = requests.clone();
    cx.update(|cx| {
        cx.subscribe(&team, move |_, request: &Request, _| {
            seen.borrow_mut().push((request.id, request.method));
        })
        .detach();
    });
    team.update(cx, |card, cx| card.set_owner(Some(("u1".into(), None)), cx));
    let replies: Vec<(u64, &str)> = requests.borrow().clone();
    for (id, method) in replies {
        let data = match method {
            zuse_protocol::methods::CLOUD_WORKSPACE_LIST => {
                json!({"workspaces": workspaces.clone(), "available": true})
            }
            _ => json!({"invitations": []}),
        };
        team.update(cx, |card, cx| {
            card.receive(
                id,
                Ok(json!({"accountId": "u1", "organizationId": null, "data": data})),
                cx,
            )
        });
    }
    window
        .update(cx, |view, _, cx| {
            view.set_team(Some(team.clone()), cx);
            view.set_account(&json!({"user": {"id": "u1"}}), cx);
            view.step()
        })
        .unwrap()
}

#[gpui::test]
fn a_legacy_personal_space_counts_as_a_workspace(cx: &mut TestAppContext) {
    // The engine moves this space into its own workspace in the background,
    // so onboarding never asks for a new one.
    let step = landing_step(
        cx,
        json!([{"id": "personal", "name": "Personal", "legacy": true}]),
    );
    assert_eq!(step, Step::Repositories);
}

#[gpui::test]
fn an_account_without_any_workspace_names_one(cx: &mut TestAppContext) {
    assert_eq!(landing_step(cx, json!([])), Step::Workspace);
}

struct StartChatSeen {
    repository: bool,
    prompt: Option<String>,
}

#[gpui::test]
fn setup_opened_before_the_workspace_card_arrives_waits_at_invite(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(true, window, cx));
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.facts(cx).can_invite, None);
            view.open_at(Some(crate::workspace_team::SETUP_STEP), cx);
            assert_eq!(view.step(), Step::Invite);
        })
        .unwrap();
}
