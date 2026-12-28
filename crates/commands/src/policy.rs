//! `zuse policy`: the rules an administrator put on this computer, where they
//! were read from and what is wrong with them.
use std::fmt::Write as _;
use zuse_i18n::{Localizer, messages::policy as m};
use zuse_policy::{Place, load};
use zuse_protocol::managed_policy::{Capability, ManagedPolicy, PolicyState};
use zuse_protocol::presentation::access_details;

/// Reads the policy itself, so it answers without a running engine. Exits
/// nonzero when the policy needs an administrator's attention, so a rollout
/// can check for that.
pub fn run(l10n: &Localizer) -> anyhow::Result<()> {
    let policy = load(&Place::of_this_computer());
    print!("{}", crate::remote::plain(describe(&policy, l10n)));
    if !policy.problems.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

fn describe(policy: &ManagedPolicy, l10n: &Localizer) -> String {
    let source = policy.source.as_str();
    let (heading, place) = match (policy.state, &policy.organization) {
        (PolicyState::None, _) => (m::none(l10n), m::looked_in(l10n, source)),
        (PolicyState::Refused, _) => (m::refused(l10n), m::read_from(l10n, source)),
        (PolicyState::Applied, Some(name)) => {
            (m::applied(l10n, name.as_str()), m::read_from(l10n, source))
        }
        (PolicyState::Applied, None) => (m::applied_unnamed(l10n), m::read_from(l10n, source)),
    };
    let mut text = format!("{heading}\n{place}\n");
    if policy.state == PolicyState::Applied {
        text.push('\n');
        for (name, value) in rows(policy, l10n) {
            let _ = writeln!(text, "{name}: {value}");
        }
    }
    if !policy.problems.is_empty() {
        let _ = writeln!(text, "\n{}:", m::problems(l10n));
        for problem in &policy.problems {
            let rule = problem.rule.as_ref().map(|rule| format!("{rule}: "));
            let _ = writeln!(text, "- {}{}", rule.unwrap_or_default(), problem.message);
        }
    }
    text
}

fn rows(policy: &ManagedPolicy, l10n: &Localizer) -> Vec<(String, String)> {
    let rules = &policy.rules;
    let list = |allowed: &Option<Vec<String>>| match allowed.as_deref() {
        None => m::any(l10n),
        Some([]) => m::no_items(l10n),
        Some(ids) => ids.join(", "),
    };
    let mut rows = vec![
        (m::agents(l10n), list(&rules.allowed_agents)),
        (m::models(l10n), list(&rules.allowed_models)),
        (
            m::access(l10n),
            match rules.max_access {
                Some(level) => access_details(level).label.to_owned(),
                None => m::any(l10n),
            },
        ),
    ];
    rows.extend(Capability::ALL.map(|capability| {
        let name = match capability {
            Capability::RemoteAccess => m::remote_access(l10n),
            Capability::CloudComputers => m::cloud_computers(l10n),
            Capability::Sharing => m::sharing(l10n),
            Capability::PluginsAndMcp => m::plugins_and_mcp(l10n),
            Capability::AutomaticUpdates => m::automatic_updates(l10n),
            Capability::UsageData | Capability::Unknown => m::usage_data(l10n),
        };
        let value = if rules.allows(capability) {
            m::allowed(l10n)
        } else {
            m::not_allowed(l10n)
        };
        (name, value)
    }));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_i18n::Locale;
    use zuse_protocol::managed_policy::{Problem, Rules};

    fn printed(policy: &ManagedPolicy) -> String {
        crate::remote::plain(describe(policy, &Localizer::new(Locale::En)))
    }

    #[test]
    fn a_policy_prints_its_rules_its_place_and_its_mistakes() {
        let text = printed(&ManagedPolicy {
            state: PolicyState::Applied,
            source: "/etc/zuse/policy.json".into(),
            organization: Some("Example Ltd".into()),
            rules: Rules {
                allowed_agents: Some(vec!["codex".into(), "zuse".into()]),
                allowed_models: Some(Vec::new()),
                max_access: Some(zuse_protocol::SandboxLevel::Auto),
                blocked: vec![Capability::Sharing],
            },
            problems: vec![Problem {
                rule: Some("sharing".into()),
                message: "Use true or false.".into(),
            }],
        });
        assert_eq!(
            text,
            "Example Ltd sets what Zuse may do on this computer.\n\
             Read from /etc/zuse/policy.json\n\n\
             Agents: codex, zuse\n\
             Models: None\n\
             Highest access level: Approve for me\n\
             Remote access: Allowed\n\
             Cloud computers: Allowed\n\
             Sharing: Not allowed\n\
             Plugins and MCP servers: Allowed\n\
             Automatic updates: Allowed\n\
             Usage data: Allowed\n\n\
             Problems:\n\
             - sharing: Use true or false.\n"
        );
    }

    #[test]
    fn no_policy_says_where_one_would_go_and_a_refused_one_says_why() {
        let none = printed(&ManagedPolicy {
            source: "/etc/zuse/policy.json".into(),
            ..Default::default()
        });
        assert_eq!(
            none,
            "This computer has no policy.\nZuse looks for one in /etc/zuse/policy.json\n"
        );
        let refused = printed(&ManagedPolicy {
            state: PolicyState::Refused,
            source: "/etc/zuse/policy.json".into(),
            problems: vec![Problem {
                rule: None,
                message: "Everyone can change it.".into(),
            }],
            ..Default::default()
        });
        assert!(refused.contains("none of it applies"), "{refused}");
        assert!(refused.contains("- Everyone can change it."), "{refused}");
        assert!(!refused.contains("Agents:"), "{refused}");
    }
}
