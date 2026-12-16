//! Flows 4 and 5: Settings → Slack, and Settings → Agent accounts.
use super::*;
use crate::settings::cloud_billing::CloudBillingPage;

/// Open a Cloud settings section and wait for its page, as clicking it in
/// the Settings sidebar does.
fn open_cloud_settings(
    gate: &mut Gate,
    section: SettingsSection,
) -> Result<Entity<CloudBillingPage>, String> {
    let shell = gate.shell.clone();
    shell.update(gate.cx, |shell, cx| shell.open_settings(section, cx));
    gate.wait(
        &format!("Settings opens {section:?}"),
        Duration::from_secs(20),
        |gate| {
            gate.cx.update(|_, cx| {
                let shell = shell.read(cx);
                match (&shell.route, shell.cloud_billing_page.clone()) {
                    (Route::Settings(open), Some(page)) if *open == section => Ok(page),
                    (route, page) => Err(format!(
                        "route {route:?}, Cloud page {}",
                        if page.is_some() { "built" } else { "not built" }
                    )),
                }
            })
        },
    )
}

pub(super) fn slack_panel(gate: &mut Gate) -> Result<(), String> {
    let page = open_cloud_settings(gate, SettingsSection::Cloud)?;
    let panel = gate.cx.update(|_, cx| page.read(cx).slack_panel().clone());
    let summary = gate.wait("the Slack panel loads", Duration::from_secs(60), |gate| {
        let summary = gate.cx.update(|_, cx| panel.read(cx).summary());
        if summary.loaded {
            Ok(summary)
        } else {
            Err(format!("{summary:?}"))
        }
    })?;
    gate.note(format!(
        "Slack: repositories {:?}; agents {:?}; choice {:?}; {} connected",
        summary.repositories, summary.agents, summary.choice, summary.connections
    ));
    // Staging without Slack answers 404, which the panel shows as this.
    if summary.error.as_deref() == Some("Slack is not enabled on this cloud service.") {
        return Err(gate.skipped(
            "Slack is not enabled on this cloud service (/v1/cloud/slack is 404); the Slack panel was not checked",
        ));
    }
    let seen = format!("{summary:?}");
    gate.expect(
        "the Slack panel shows no error",
        summary.error.is_none(),
        seen.clone(),
    )?;
    gate.expect(
        "the Slack panel lists repositories",
        !summary.repositories.is_empty(),
        seen.clone(),
    )?;
    gate.expect(
        "the Slack panel lists agents",
        !summary.agents.is_empty(),
        seen.clone(),
    )?;
    gate.expect(
        "the Slack panel has an agent chosen",
        summary.choice.is_some(),
        seen.clone(),
    )?;
    if summary.connect_shown {
        // The gate stops here: Connect opens Slack's own sign-in.
        gate.expect("Connect Slack is enabled", summary.connect_enabled, seen)?;
    } else {
        gate.note("a Slack workspace is already connected; Connect is not shown");
    }
    Ok(())
}

/// The harness an agent account runs as in the launch offers.
fn harness_of(agent: &str) -> String {
    match agent {
        "claude" => "claude-code".into(),
        other => other.into(),
    }
}

/// What Agent accounts shows, with account names (often email addresses)
/// counted rather than printed.
fn counted(listed: &zuse_viewport::cloud_repositories::ListedAgentAccounts) -> String {
    let agents: Vec<String> = listed
        .agents
        .iter()
        .map(|row| format!("{} ({} accounts)", row.agent, row.accounts.len()))
        .collect();
    format!(
        "loaded {}, error {:?}, {agents:?}",
        listed.loaded, listed.error
    )
}

pub(super) fn agent_accounts(gate: &mut Gate) -> Result<(), String> {
    use zuse_protocol::cloud_connections::{AgentConnection, ConnectionOwner, ConnectionState};
    let page = open_cloud_settings(gate, SettingsSection::CloudAgents)?;
    let panel = gate
        .cx
        .update(|_, cx| page.read(cx).repository_panel().clone());
    let listed = gate.wait("Agent accounts loads", Duration::from_secs(60), |gate| {
        let listed = gate
            .cx
            .update(|_, cx| panel.read(cx).listed_agent_accounts());
        if listed.loaded {
            Ok(listed)
        } else {
            Err(counted(&listed))
        }
    })?;
    gate.expect(
        "Agent accounts shows no error",
        listed.error.is_none(),
        counted(&listed),
    )?;

    // What is connected, asked separately through the engine.
    let scope = gate.scope();
    let truth = gate
        .engine_call(zuse_protocol::methods::CLOUD_AGENT_CONNECTIONS, scope)
        .map_err(|error| gate.failure("the connected agent accounts can be read", &error))?;
    let connections: Vec<AgentConnection> =
        serde_json::from_value(truth["data"]["connections"].clone()).map_err(|error| {
            gate.failure("the connected agent accounts parse", &error.to_string())
        })?;
    let mine = |agent: &str| -> Vec<&AgentConnection> {
        connections
            .iter()
            .filter(|c| {
                c.agent.as_str() == agent
                    && c.state != ConnectionState::Revoked
                    && c.owner != Some(ConnectionOwner::Shared)
            })
            .collect()
    };
    let mut mismatches = vec![];
    for row in &listed.agents {
        let expected = mine(row.agent).len();
        if row.accounts.len() != expected {
            mismatches.push(format!(
                "{}: shows {} accounts, {} connected",
                row.agent,
                row.accounts.len(),
                expected
            ));
        }
    }
    let shown: Vec<String> = listed
        .agents
        .iter()
        // Account names can be email addresses: the log only counts them.
        .map(|row| format!("{} ({} accounts)", row.agent, row.accounts.len()))
        .collect();
    gate.note(format!("Agent accounts shows {shown:?}"));
    gate.expect(
        "Agent accounts lists exactly the connected accounts",
        mismatches.is_empty(),
        mismatches.join("; "),
    )?;
    let connected: Vec<&str> = listed
        .agents
        .iter()
        .filter(|row| {
            mine(row.agent)
                .iter()
                .any(|c| c.state == ConnectionState::Connected)
        })
        .map(|row| row.agent)
        .collect();
    gate.expect(
        "the staging account has a connected agent",
        !connected.is_empty(),
        format!("{shown:?}"),
    )?;

    // Every connected account can launch: nothing asks to connect it again
    // (today's "Connect Claude" while Claude was connected).
    let pickers = gate.pickers();
    pickers.update(gate.cx, |pickers, cx| pickers.gate_load_cloud(cx));
    let picker = gate.wait("the launch offers load", Duration::from_secs(60), |gate| {
        let picker = gate.cloud_picker();
        if picker.loaded && !picker.usable.is_empty() {
            Ok(picker)
        } else {
            Err(picker.brief())
        }
    })?;
    let unusable: Vec<&str> = connected
        .iter()
        .copied()
        .filter(|agent| {
            let harness = harness_of(agent);
            !picker
                .usable
                .iter()
                .any(|(offered, payer)| *offered == harness && payer.starts_with("connection"))
        })
        .collect();
    gate.expect(
        "every connected agent account can launch on Cloud",
        unusable.is_empty(),
        format!(
            "connected {connected:?} but not launchable {unusable:?}; usable offers {:?}; connect required {:?}",
            picker.usable, picker.connect_required
        ),
    )
}
