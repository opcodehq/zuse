//! The coding agents on this computer: each one's version and sign-in.
use super::*;
use crate::{AgentAccountsConfig, HarnessRegistry};
use futures::future::{Shared, join_all};
use zuse_protocol::HarnessId;
use zuse_providers::Harness;

/// A line for every installed agent, then one that names the others.
pub(super) async fn installed(
    data_dir: &Path,
    path: Shared<BoxFuture<'static, ()>>,
    l10n: &Localizer,
) -> Vec<Check> {
    let registry = crate::default_registry();
    let logins = AgentAccountsConfig::detect(data_dir);
    let off = HarnessRegistry::turned_off(data_dir);
    let agents: Vec<_> = registry
        .registered()
        .into_iter()
        .filter(|id| has_program(*id))
        .filter_map(|id| registry.resolve(id).ok())
        .collect();
    let lines = join_all(agents.iter().map(|agent| {
        let id = agent.id();
        line(
            format!("agent-{}", String::from(id)),
            agent.display_name().into(),
            l10n,
            examined(
                agent.clone(),
                &logins,
                off.contains(&id),
                path.clone(),
                l10n,
            ),
        )
    }))
    .await;
    with_absent(
        agents.iter().map(|agent| agent.display_name()).zip(lines),
        l10n,
    )
}

/// Agents with a program of their own that somebody installs.
fn has_program(id: HarnessId) -> bool {
    !matches!(
        id,
        HarnessId::Zuse | HarnessId::ClaudeProxy | HarnessId::Mock | HarnessId::CustomAcp(_)
    )
}

/// `None` when the agent isn't installed.
async fn examined(
    agent: Arc<dyn Harness>,
    logins: &AgentAccountsConfig,
    off: bool,
    path: Shared<BoxFuture<'static, ()>>,
    l10n: &Localizer,
) -> Option<Finding> {
    path.await;
    let id = agent.id();
    let program = blocking(move || agent.executable_path()).await.flatten()?;
    if off {
        return Some(fine(m::agent_off(l10n)));
    }
    let (version, signed_in) = tokio::join!(
        crate::harness_updates::reported_version(id, &program),
        logins.signed_in(id),
    );
    let Ok(version) = version else {
        return Some(problem(m::agent_broken(l10n), m::fix_agent_broken(l10n)));
    };
    Some(match signed_in {
        None => fine(version),
        Some(true) => fine(m::agent_ready(l10n, version)),
        Some(false) => warning(m::agent_signed_out(l10n, version), sign_in(id, l10n)),
    })
}

fn sign_in(id: HarnessId, l10n: &Localizer) -> String {
    match zuse_protocol::provider_setup::login_command(id) {
        // Zuse signs in to Cursor on its own, apart from Cursor's program.
        Some(command) if id != HarnessId::Cursor => m::fix_run(l10n, command),
        _ => m::fix_sign_in(l10n),
    }
}

fn with_absent<'a>(
    agents: impl Iterator<Item = (&'a str, Option<Check>)>,
    l10n: &Localizer,
) -> Vec<Check> {
    let mut checks = Vec::new();
    let mut absent = Vec::new();
    for (name, check) in agents {
        match check {
            Some(check) => checks.push(check),
            None => absent.push(name),
        }
    }
    let found = if checks.is_empty() {
        warning(m::agents_none(l10n), m::fix_agents(l10n))
    } else if absent.is_empty() {
        return checks;
    } else {
        fine(m::agents_absent(l10n, absent.join(", ")))
    };
    checks.push(Check {
        id: "agents".into(),
        status: found.status,
        title: m::title_agents(l10n),
        detail: found.detail,
        fix: found.fix,
    });
    checks
}
