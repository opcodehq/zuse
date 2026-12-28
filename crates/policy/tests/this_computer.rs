//! The policy in this computer's own place, as an administrator leaves it
//! there. Writing to it takes an administrator, so these run only on CI, one
//! after the other: `.github/workflows/managed-policy.yml`.
use zuse_policy::{Place, load};
use zuse_protocol::managed_policy::{Capability, PolicyState, Rules};

#[test]
#[ignore = "needs the sample from the docs in this computer's own place"]
fn an_administrators_policy_applies() {
    let policy = load(&Place::of_this_computer());
    println!("{policy:#?}");
    assert_eq!(policy.state, PolicyState::Applied);
    assert_eq!(policy.problems, []);
    assert_eq!(policy.organization.as_deref(), Some("Example Corp"));
    let rules = policy.rules;
    assert_eq!(rules.allowed_agents.unwrap(), ["claude-code", "codex"]);
    assert_eq!(rules.allowed_models.unwrap(), ["claude-*", "gpt-*"]);
    assert_eq!(rules.max_access, Some(zuse_protocol::SandboxLevel::Auto));
    assert_eq!(rules.blocked, Capability::ALL);
}

#[test]
#[ignore = "needs a policy in this computer's own place that everyone can change"]
fn one_that_everyone_can_change_is_refused() {
    let policy = load(&Place::of_this_computer());
    println!("{policy:#?}");
    assert_eq!(policy.state, PolicyState::Refused);
    assert_eq!(policy.rules, Rules::default());
    assert!(policy.problems[0].message.contains(&policy.source));
}

#[test]
#[ignore = "needs a computer without a policy"]
fn without_one_everything_is_allowed() {
    let policy = load(&Place::of_this_computer());
    assert_eq!(policy.state, PolicyState::None, "{policy:#?}");
    assert_eq!(policy.rules, Rules::default());
}
