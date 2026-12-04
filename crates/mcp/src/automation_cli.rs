//! Terminal automation commands use the same project scope and mutation rules as MCP.
use clap::{Args, Subcommand};
use serde_json::{Value, json};

#[derive(Debug, Args)]
pub struct AutomationArgs {
    /// Project ID or unambiguous name; defaults to the originating agent project.
    #[arg(long, global = true)]
    pub project: Option<String>,
    #[command(subcommand)]
    pub command: AutomationCommand,
}

#[derive(Debug, Subcommand)]
pub enum AutomationCommand {
    /// List definitions, capabilities, templates and a configuration example.
    Catalog,
    /// Save an AutomationConfig JSON file. Use - to read stdin.
    Save {
        /// AutomationConfig JSON file, or - to read standard input.
        file: std::path::PathBuf,
        /// Existing automation ID to update; omit to create a new automation.
        #[arg(long, requires = "expected_revision")]
        id: Option<String>,
        /// Revision returned by the catalog, required when updating.
        #[arg(long, requires = "id")]
        expected_revision: Option<u64>,
    },
    /// Start a run. Reuse --request-id when retrying an uncertain submission.
    Run {
        /// Automation ID to run.
        id: String,
        /// Stable request ID; reuse it when retrying the same run request.
        #[arg(long)]
        request_id: String,
    },
    /// Show recent runs and their output.
    Runs {
        /// Automation ID whose run history to show.
        id: String,
    },
    /// Cancel a run belonging to this automation.
    Cancel {
        /// Automation ID that owns the run.
        id: String,
        /// Queued or active run ID to cancel.
        run_id: String,
    },
    /// Delete an automation after cancelling active runs.
    Delete {
        /// Automation ID to delete.
        id: String,
    },
}

pub async fn run(config: crate::McpConfig, args: AutomationArgs) -> anyhow::Result<()> {
    let (name, mut params) = match args.command {
        AutomationCommand::Catalog => ("automation_catalog", json!({})),
        AutomationCommand::Save {
            file,
            id,
            expected_revision,
        } => {
            let text = if file == std::path::Path::new("-") {
                use std::io::Read;
                let mut text = String::new();
                std::io::stdin().take(1_048_577).read_to_string(&mut text)?;
                text
            } else {
                anyhow::ensure!(
                    std::fs::metadata(&file)?.len() <= 1_048_576,
                    "Configuration exceeds 1 MiB"
                );
                std::fs::read_to_string(file)?
            };
            anyhow::ensure!(text.len() <= 1_048_576, "Configuration exceeds 1 MiB");
            // Parse before connecting so malformed input cannot cause any mutation.
            let _: zuse_protocol::automation::AutomationConfig = serde_json::from_str(&text)?;
            (
                "automation_save",
                json!({"id":id,"expectedRevision":expected_revision,"configJson":text}),
            )
        }
        AutomationCommand::Run { id, request_id } => {
            ("automation_run", json!({"id":id,"requestId":request_id}))
        }
        AutomationCommand::Runs { id } => ("automation_runs", json!({"id":id})),
        AutomationCommand::Cancel { id, run_id } => {
            ("automation_cancel", json!({"id":id,"runId":run_id}))
        }
        AutomationCommand::Delete { id } => ("automation_delete", json!({"id":id})),
    };
    params["project"] = args.project.map(Value::String).unwrap_or(Value::Null);
    let client = crate::Zuse::new(format!("ws://127.0.0.1:{}", config.ipc_port), config.origin);
    let result = crate::Tools::new(std::sync::Arc::new(client))
        .call(name, params)
        .await
        .map_err(anyhow::Error::msg)?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: AutomationArgs,
    }
    #[test]
    fn automation_cli_requires_retry_identity_and_revision_pairs() {
        assert!(TestCli::try_parse_from(["automations", "run", "id"]).is_err());
        let run = TestCli::try_parse_from([
            "automations",
            "--project",
            "project",
            "run",
            "id",
            "--request-id",
            "stable",
        ])
        .unwrap();
        assert_eq!(run.args.project.as_deref(), Some("project"));
        assert!(
            matches!(run.args.command,AutomationCommand::Run {request_id,..} if request_id=="stable")
        );
        assert!(TestCli::try_parse_from(["automations", "save", "-", "--id", "id"]).is_err());
        assert!(
            TestCli::try_parse_from(["automations", "save", "-", "--expected-revision", "2"])
                .is_err()
        );
        assert!(
            TestCli::try_parse_from([
                "automations",
                "save",
                "-",
                "--id",
                "id",
                "--expected-revision",
                "2"
            ])
            .is_ok()
        );
    }
}
