//! Dedicated Mac provisioning. SCW_SECRET_KEY, SCW_DEFAULT_PROJECT_ID and
//! SCW_DEFAULT_ZONE configure the client. Create records its intent before the
//! paid request and cannot be repeated with the same receipt.
use anyhow::{Context, Result, bail, ensure};
use std::{fs::OpenOptions, io::Write, path::Path};
use zuse_cloud::providers::scaleway::Scaleway;

#[tokio::main]
async fn main() -> Result<()> {
    let client = Scaleway::new(
        std::env::var("SCW_SECRET_KEY").context("SCW_SECRET_KEY required")?,
        std::env::var("SCW_DEFAULT_PROJECT_ID").context("SCW_DEFAULT_PROJECT_ID required")?,
        std::env::var("SCW_DEFAULT_ZONE").unwrap_or_else(|_| "fr-par-1".into()),
    )
    .map_err(|e| anyhow::anyhow!("Invalid Scaleway configuration: {e:?}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let output = match args.first().map(String::as_str) {
        Some("types") if args.len() == 1 => client.server_types().await,
        Some("inspect") if args.len() == 2 => {
            client.inspect(&args[1]).await.map(|s| serde_json::to_value(s).unwrap())
        }
        Some("find") if args.len() == 2 => {
            client.find(&args[1]).await.map(|s| serde_json::to_value(s).unwrap())
        }
        Some("schedule-delete") if args.len() == 2 => {
            client.schedule_delete(&args[1]).await.map(|s| serde_json::to_value(s).unwrap())
        }
        Some("create") if args.len() == 5 && args[4] == "--accept-24h-minimum" => {
            let name = &args[1];
            let server_type = &args[2];
            let receipt = Path::new(&args[3]);
            ensure!(!receipt.exists(), "Receipt already exists. Use find to reconcile this intent.");
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(receipt)?;
            let intent = serde_json::json!({
                "name": name, "type": server_type, "state": "create-intent",
                "project": std::env::var("SCW_DEFAULT_PROJECT_ID")?,
                "zone": std::env::var("SCW_DEFAULT_ZONE").unwrap_or_else(|_| "fr-par-1".into())
            });
            writeln!(file, "{}", serde_json::to_string(&intent)?)?;
            file.sync_all()?;
            if let Some(parent) = receipt.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::File::open(parent)?.sync_all()?;
            }
            let server = client.create(name, server_type, None).await
                .map_err(|e| anyhow::anyhow!(
                    "Create returned {e:?}. Keep the receipt and reconcile with find {name}; do not retry create."
                ))?;
            writeln!(file, "{}", serde_json::to_string(&server)?)?;
            file.sync_all()?;
            Ok(serde_json::to_value(server)?)
        }
        _ => bail!(
            "Usage: scaleway_mac types | inspect ID | find NAME | schedule-delete ID | create zuse-NAME TYPE RECEIPT --accept-24h-minimum"
        ),
    }.map_err(|e| anyhow::anyhow!("Scaleway request failed: {e:?}"))?;
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
