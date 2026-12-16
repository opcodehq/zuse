use super::*;
use crate::cloud_repositories::{PlanCheckout, RepositoryPanel, StartSetupChat};
use gpui::{AppContext as _, Entity, TestAppContext};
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
            Step::Plan,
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
            Step::Plan,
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
        ..Facts::default()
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
            Step::Plan,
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
        ..Facts::default()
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
    assert_eq!(flow.current(), Step::LinkGithub);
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

/// A signed-in owner with a workspace, two repositories and the plan as
/// `subscribed` says.
fn owner(subscribed: Option<bool>) -> Facts {
    Facts {
        desktop: true,
        signed_in: true,
        has_workspace: true,
        can_invite: Some(true),
        can_pay: Some(true),
        subscribed,
        repositories: 2,
        ..Facts::default()
    }
}

/// Walks `flow` to the step after Anywhere.
fn past_anywhere(flow: &mut Flow, facts: &Facts) {
    flow.sync(facts);
    while flow.current() <= Step::Anywhere && !flow.finished() {
        flow.advance(facts);
    }
}

#[::core::prelude::v1::test]
fn the_plan_comes_last_and_paying_builds_the_base_computer() {
    let mut facts = owner(Some(false));
    let mut flow = Flow::default();
    past_anywhere(&mut flow, &facts);
    assert_eq!(flow.current(), Step::Plan);
    let steps = flow.steps(&facts);
    assert_eq!(&steps[steps.len() - 2..], &[Step::Plan, Step::FirstTask]);
    // Checkout opens; the plan arriving shows here as active, not skipped.
    flow.checking_out();
    facts.subscribed = Some(true);
    assert!(!flow.sync(&facts));
    assert_eq!(flow.current(), Step::Plan);
    // Paid: the base computer and its setup chat replace the first task.
    let steps = flow.steps(&facts);
    assert_eq!(&steps[steps.len() - 2..], &[Step::Plan, Step::BaseComputer]);
    flow.advance(&facts);
    assert_eq!(flow.current(), Step::BaseComputer);
    flow.back(&facts);
    assert_eq!(flow.current(), Step::Plan);
    flow.advance(&facts);
    flow.advance(&facts);
    assert!(flow.finished());
    // Without repositories there is nothing to build: the first task stays.
    facts.repositories = 0;
    let steps = flow.steps(&facts);
    assert!(!steps.contains(&Step::BaseComputer) && steps.contains(&Step::FirstTask));
}

#[::core::prelude::v1::test]
fn an_active_plan_skips_the_plan_step() {
    let facts = owner(Some(true));
    let mut flow = Flow::default();
    assert!(!flow.steps(&facts).contains(&Step::Plan));
    past_anywhere(&mut flow, &facts);
    assert_eq!(flow.current(), Step::BaseComputer);
    // The plan is still being read when the step comes up: it waits, then
    // walks past once the plan turns out to be active.
    let mut facts = owner(None);
    let mut flow = Flow::default();
    past_anywhere(&mut flow, &facts);
    assert_eq!(flow.current(), Step::Plan);
    facts.subscribed = Some(true);
    assert!(flow.sync(&facts));
    assert_eq!(flow.current(), Step::BaseComputer);
}

#[::core::prelude::v1::test]
fn keeping_zuse_on_this_computer_finishes_without_cloud() {
    let mut facts = owner(Some(false));
    let mut flow = Flow::default();
    past_anywhere(&mut flow, &facts);
    assert_eq!(flow.current(), Step::Plan);
    flow.keep_local(&facts);
    assert!(flow.kept_local() && flow.was_skipped(Step::Plan));
    assert_eq!(flow.current(), Step::FirstTask);
    // A plan bought later elsewhere doesn't pull this flow back to cloud.
    facts.subscribed = Some(true);
    assert!(!flow.steps(&facts).contains(&Step::BaseComputer));
    flow.skip(&facts);
    assert!(flow.finished());
    // Skipping the plan is the same choice.
    let mut flow = Flow::default();
    let facts = owner(Some(false));
    past_anywhere(&mut flow, &facts);
    flow.skip(&facts);
    assert!(flow.kept_local());
}

#[::core::prelude::v1::test]
fn members_never_pay() {
    // A developer in an existing workspace on the account path.
    let facts = Facts {
        can_pay: Some(false),
        ..owner(Some(false))
    };
    assert!(!Flow::default().steps(&facts).contains(&Step::Plan));
    // Joined members go straight from their logins to the app.
    let mut flow = Flow::default();
    let mut facts = Facts {
        can_pay: Some(false),
        ..owner(Some(false))
    };
    facts.has_workspace = false;
    flow.sync(&facts);
    flow.joining();
    facts.has_workspace = true;
    flow.sync(&facts);
    assert_eq!(flow.path(), Path::Joined);
    assert!(!flow.steps(&facts).contains(&Step::Plan));
    // While the role loads, nothing is asked of a joined member either.
    facts.can_pay = None;
    assert!(!flow.steps(&facts).contains(&Step::Plan));
    // An owner or admin who joined a workspace without a plan chooses one,
    // but never builds: the workspace's own setup is someone else's.
    facts.can_pay = Some(true);
    let steps = flow.steps(&facts);
    assert_eq!(steps.last(), Some(&Step::Plan));
    facts.subscribed = Some(true);
    assert!(!flow.steps(&facts).contains(&Step::Plan));
    assert!(!flow.steps(&facts).contains(&Step::BaseComputer));
}

#[::core::prelude::v1::test]
fn local_mode_never_offers_a_plan() {
    let mut flow = Flow::default();
    let facts = Facts {
        subscribed: Some(false),
        ..desktop()
    };
    flow.use_locally(&facts);
    let steps = flow.steps(&facts);
    assert!(!steps.contains(&Step::Plan) && !steps.contains(&Step::BaseComputer));
}

#[::core::prelude::v1::test]
fn plan_links_land_on_the_plan_step() {
    assert_eq!(Step::from_slug("plan"), Some(Step::Plan));
    assert_eq!(Step::from_slug("base-computer"), Some(Step::BaseComputer));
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
            // Connect GitHub, agents, anywhere, the plan (kept on this
            // computer) and the first task.
            for _ in 0..5 {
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

/// A cloud panel for account `u1` whose scripted answers give one connected
/// repository, an editable machine never built, and the plan `subscribed`.
fn scripted_panel(
    cx: &mut TestAppContext,
    window: gpui::WindowHandle<Onboarding>,
    subscribed: bool,
) -> (
    Entity<RepositoryPanel>,
    std::rc::Rc<std::cell::RefCell<Vec<String>>>,
) {
    use crate::cloud_repositories::Request;
    let panel = window
        .update(cx, |_, window, cx| {
            cx.new(|cx| RepositoryPanel::new(window, cx))
        })
        .unwrap();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen = calls.clone();
    cx.update(|cx| {
        cx.subscribe(&panel, move |panel, request: &Request, cx| {
            let Request::Call { id, method, .. } = request else {
                return;
            };
            seen.borrow_mut().push((*method).to_owned());
            let data = match *method {
                zuse_protocol::methods::CLOUD_PROJECTS => json!({"projects": [{
                    "projectId": "p1", "repositoryIdentity": "github.com/acme/api",
                    "repositoryUrl": "https://github.com/acme/api", "displayName": "acme/api",
                    "defaultBranch": "main", "visibility": "private", "state": "ready",
                    "activeBuilds": {}, "latestBuilds": {}, "createdAt": 1, "updatedAt": 1
                }]}),
                zuse_protocol::methods::CLOUD_MACHINE => json!({
                    "revision": 2, "recipe": {}, "createdAt": 1, "imageState": "none", "canEdit": true
                }),
                zuse_protocol::methods::CLOUD_BILLING_ENTITLEMENTS => json!({
                    "entitlements": if subscribed {
                        json!([{"offerId": "cloud-starter-v1", "status": "active"}])
                    } else {
                        json!([])
                    }
                }),
                _ => return,
            };
            let id = *id;
            let reply = json!({"accountId": "u1", "organizationId": null, "data": data});
            panel.update(cx, |p, cx| p.receive(id, Ok(reply), cx));
        })
        .detach();
    });
    panel.update(cx, |p, cx| {
        p.bind_owner(Some(("u1".into(), None)), cx);
        p.refresh(cx);
    });
    (panel, calls)
}

#[gpui::test]
fn a_paid_workspace_builds_its_base_computer_and_opens_the_setup_chat(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(true, window, cx));
    let view = window.root(cx).unwrap();
    let (panel, calls) = scripted_panel(cx, window, true);
    let started = std::rc::Rc::new(std::cell::RefCell::new(Vec::<StartSetupChat>::new()));
    let seen = started.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, start: &StartSetupChat, _| {
            seen.borrow_mut().push(start.clone())
        })
        .detach();
    });
    window
        .update(cx, |view, _, cx| {
            view.set_account(&json!({"user": {"id": "u1"}}), cx);
            view.set_repositories(Some(panel.clone()), cx);
            view.open_at(Some("anywhere"), cx);
            // Already paid: Anywhere leads to the base computer, not a plan.
            view.run_primary_for_tests(cx);
            assert_eq!(view.step(), Step::BaseComputer);
        })
        .unwrap();
    // Entering the step asked for the image build with the repository.
    assert!(
        calls
            .borrow()
            .iter()
            .any(|m| m == zuse_protocol::methods::CLOUD_MACHINE_REBUILD),
        "{:?}",
        calls.borrow()
    );
    window
        .update(cx, |view, _, cx| {
            view.open_setup_chat(cx);
            assert!(view.finished());
        })
        .unwrap();
    let started = started.borrow();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].repository.display_name, "acme/api");
    assert!(
        started[0]
            .prompt
            .as_deref()
            .is_some_and(|p| p.contains("acme/api"))
    );
}

#[gpui::test]
fn without_a_plan_keeping_local_starts_a_local_first_task(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(true, window, cx));
    let view = window.root(cx).unwrap();
    let (panel, _) = scripted_panel(cx, window, false);
    let started = std::rc::Rc::new(std::cell::RefCell::new(Vec::<StartChatSeen>::new()));
    let seen = started.clone();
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
    });
    window
        .update(cx, |view, _, cx| {
            view.set_account(&json!({"user": {"id": "u1"}}), cx);
            view.set_repositories(Some(panel.clone()), cx);
            view.open_at(Some("plan"), cx);
            assert_eq!(view.step(), Step::Plan);
            view.keep_local(cx);
            assert_eq!(view.step(), Step::FirstTask);
            view.start_first_task(cx);
            assert!(view.finished());
        })
        .unwrap();
    // No plan: the first task is a chat here, not on a cloud repository.
    assert_eq!(started.borrow().len(), 1);
    assert!(!started.borrow()[0].repository);
}

#[gpui::test]
fn paying_on_the_plan_step_shows_it_active_then_builds(cx: &mut TestAppContext) {
    cx.update(crate::initialize);
    let window = cx.add_window(|window, cx| Onboarding::new(true, window, cx));
    let (panel, _) = scripted_panel(cx, window, false);
    window
        .update(cx, |view, _, cx| {
            view.set_account(&json!({"user": {"id": "u1"}}), cx);
            view.set_repositories(Some(panel.clone()), cx);
            view.open_at(Some("plan"), cx);
            assert_eq!(view.step(), Step::Plan);
            view.fixture_checkout(PlanCheckout::Active, cx);
            // The plan arriving keeps the step up, showing it active.
            assert_eq!(view.step(), Step::Plan);
            let facts = view.facts(cx);
            assert_eq!(facts.subscribed, Some(true));
            assert!(view.flow().steps(&facts).contains(&Step::BaseComputer));
            assert_eq!(view.primary(cx).0, "Set up your base computer");
            view.run_primary_for_tests(cx);
            assert_eq!(view.step(), Step::BaseComputer);
        })
        .unwrap();
}

#[::core::prelude::v1::test]
fn a_teammate_who_joined_links_their_own_github() {
    let joined = |github: GithubIdentity| {
        let mut flow = Flow::default();
        let mut facts = Facts {
            signed_in: true,
            can_pay: Some(false),
            github,
            ..desktop()
        };
        flow.sync(&facts);
        flow.joining();
        facts.has_workspace = true;
        flow.sync(&facts);
        (flow, facts)
    };
    let (flow, facts) = joined(GithubIdentity::Unlinked);
    assert_eq!(
        flow.steps(&facts),
        vec![
            Step::SignIn,
            Step::Workspace,
            Step::LocalAgents,
            Step::CloudAgents,
            Step::LinkGithub,
        ]
    );
    // Still being read: the step waits instead of walking past.
    let (flow, facts) = joined(GithubIdentity::Unknown);
    assert!(flow.steps(&facts).contains(&Step::LinkGithub));
    // No GitHub on this server: nothing to link.
    let (flow, facts) = joined(GithubIdentity::Unavailable);
    assert!(!flow.steps(&facts).contains(&Step::LinkGithub));
    // An unpaid workspace's admin links before choosing the plan.
    let (flow, mut facts) = joined(GithubIdentity::Unlinked);
    facts.can_pay = Some(true);
    facts.subscribed = Some(false);
    let steps = flow.steps(&facts);
    assert_eq!(&steps[steps.len() - 2..], &[Step::LinkGithub, Step::Plan]);
}

#[::core::prelude::v1::test]
fn linking_github_is_skippable_and_only_for_teammates() {
    let facts = Facts {
        github: GithubIdentity::Unlinked,
        ..desktop()
    };
    // Whoever set the workspace up connected GitHub on its own step.
    assert!(!Flow::default().steps(&facts).contains(&Step::LinkGithub));
    let mut local = Flow::default();
    local.use_locally(&facts);
    assert!(!local.steps(&facts).contains(&Step::LinkGithub));
    assert!(Step::LinkGithub.skippable());
    assert_eq!(Step::from_slug("link-github"), Some(Step::LinkGithub));
    let mut flow = Flow::default();
    flow.joining();
    flow.open_at(Step::LinkGithub);
    flow.skip(&facts);
    assert!(flow.was_skipped(Step::LinkGithub));
    assert!(flow.finished());
}

#[::core::prelude::v1::test]
fn an_already_linked_github_walks_past_the_step() {
    let mut facts = Facts {
        signed_in: true,
        has_workspace: true,
        can_pay: Some(false),
        github: GithubIdentity::Linked,
        ..browser()
    };
    let mut flow = Flow::default();
    flow.joining();
    flow.open_at(Step::CloudAgents);
    flow.advance(&facts);
    flow.sync(&facts);
    assert!(flow.finished());
    // Linked from the step itself: it stays to show what the link reaches.
    facts.github = GithubIdentity::Unlinked;
    let mut flow = Flow::default();
    flow.joining();
    flow.open_at(Step::LinkGithub);
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::LinkGithub);
    flow.linking_github();
    facts.github = GithubIdentity::Linked;
    flow.sync(&facts);
    assert_eq!(flow.current(), Step::LinkGithub);
    flow.advance(&facts);
    assert!(flow.finished());
}
