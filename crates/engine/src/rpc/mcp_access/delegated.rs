//! Calls for the account's other computers. The entry point checks the app's
//! grant and forwards over the account route; the destination derives a local
//! grant from it and runs the call through the same checks. Nothing chains.
use super::*;

const DELEGATED: &str = "delegated:";

impl EngineRpc {
    /// This computer, or another of the account's computers that enforces delegated grants.
    pub(super) fn reaches(&self, device: &str) -> bool {
        device == self.doc_host.device_id()
            || (self.links.is_some()
                && self.workspace.read_devices().is_ok_and(|devices| {
                    devices.iter().any(|row| {
                        row.id == device
                            && row.supports(zuse_protocol::capabilities::MCP_DELEGATION_V1)
                    })
                }))
    }
    /// Granted projects on another computer this one can reach.
    pub(super) fn granted_on(&self, grant: &Grant, device: &str) -> BTreeSet<String> {
        if device == self.doc_host.device_id() || !self.reaches(device) {
            return BTreeSet::new();
        }
        grant
            .projects
            .iter()
            .filter(|id| {
                self.workspace
                    .space(id)
                    .ok()
                    .flatten()
                    .is_some_and(|space| space.device_id == device)
            })
            .cloned()
            .collect()
    }
    /// Every other computer that may hold a copy, reachable right now or not.
    pub(super) fn remote_computers(&self, grant: &Grant) -> BTreeSet<String> {
        grant
            .projects
            .iter()
            .filter_map(|id| self.workspace.space(id).ok().flatten())
            .map(|space| space.device_id)
            .filter(|device| device != self.doc_host.device_id())
            .collect()
    }
    /// A computer that does not answer keeps its revocations until it is back.
    pub(super) async fn deliver_revocations(&self, computers: &BTreeSet<String>) {
        let (Some(access), Some(links)) = (&self.mcp_access, &self.links) else {
            return;
        };
        futures::stream::iter(computers)
            .for_each_concurrent(4, |computer| async move {
                let _ = tokio::time::timeout(
                    Duration::from_secs(5),
                    access.deliver_pending(links, computer),
                )
                .await;
            })
            .await;
    }

    pub(crate) async fn delegated_mcp(&self, params: Value) -> Result<RpcReply, RpcError> {
        let access = self.mcp_access.as_ref().ok_or_else(denied)?;
        let valid = |id: &&str| !id.is_empty() && id.len() <= 100 && !id.starts_with(DELEGATED);
        if params["action"] == "revoke" {
            let id = params["grantId"]
                .as_str()
                .filter(valid)
                .ok_or_else(denied)?;
            // The tombstone stops a call already in flight from recreating the grant.
            access
                .db
                .lock()
                .map_err(|_| denied())?
                .execute(
                    "INSERT OR IGNORE INTO revoked_delegations VALUES (?1)",
                    [id],
                )
                .map_err(failure)?;
            access
                .revoke(&format!("{DELEGATED}{id}"), &BTreeSet::new())
                .map_err(failure)?;
            return RpcReply::value(&json!({"revoked":true}));
        }
        let projection = &params["grant"];
        let id = projection["id"].as_str().filter(valid).ok_or_else(denied)?;
        let projects: BTreeSet<String> =
            serde_json::from_value::<BTreeSet<String>>(projection["projects"].clone())
                .map_err(|_| denied())?
                .into_iter()
                .filter(|id| {
                    self.workspace
                        .space(id)
                        .ok()
                        .flatten()
                        .is_some_and(|space| space.device_id == self.doc_host.device_id())
                })
                .collect();
        let expires_at = projection["expiresAt"]
            .as_i64()
            .ok_or_else(denied)?
            .min(now() + MAX_AGE);
        if projects.is_empty() || projects.len() > 200 || expires_at <= now() {
            return Err(denied());
        }
        let grant = Grant {
            id: format!("{DELEGATED}{id}"),
            name: projection["name"]
                .as_str()
                .filter(|name| !name.trim().is_empty() && name.len() <= 100)
                .ok_or_else(denied)?
                .into(),
            projects,
            execute: projection["execute"] == true,
            expires_at,
            resource: None,
        };
        {
            let db = access.db.lock().map_err(|_| denied())?;
            let revoked: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM revoked_delegations WHERE grant_id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(failure)?;
            if revoked {
                return Err(denied());
            }
            // Stored so chats it starts here stay bound to it, like a local grant.
            db.execute(
                "INSERT INTO grants VALUES (?1,?1,?2) ON CONFLICT(id) DO UPDATE SET value=excluded.value",
                params![grant.id, serde_json::to_string(&grant).map_err(failure)?],
            )
            .map_err(failure)?;
        }
        let method = params["method"].as_str().ok_or_else(denied)?;
        Scoped {
            engine: self.clone(),
            access: access.without_tools(),
            token: String::new(),
            grant,
        }
        .handle(method, params["params"].clone())
        .await
    }
}

impl Access {
    pub(crate) fn has_pending(&self, computer: &str) -> bool {
        self.db.lock().is_ok_and(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_revocations WHERE computer=?1)",
                [computer],
                |r| r.get(0),
            )
            .unwrap_or(false)
        })
    }
    pub(crate) async fn deliver_pending(
        &self,
        links: &Arc<zuse_rpc::LinkCache>,
        computer: &str,
    ) -> Result<(), RpcError> {
        if !self.has_pending(computer) {
            return Ok(());
        }
        let client = links.client(computer).await?;
        let grants = {
            let db = self.db.lock().map_err(|_| denied())?;
            let mut statement = db
                .prepare("SELECT grant_id FROM pending_revocations WHERE computer=?1")
                .map_err(failure)?;
            statement
                .query_map([computer], |r| r.get::<_, String>(0))
                .map_err(failure)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(failure)?
        };
        for id in grants {
            client
                .call(
                    methods::DELEGATED_MCP_REQUEST,
                    json!({"targetDeviceId":computer,"action":"revoke","grantId":id}),
                )
                .await?;
            self.db
                .lock()
                .map_err(|_| denied())?
                .execute(
                    "DELETE FROM pending_revocations WHERE computer=?1 AND grant_id=?2",
                    params![computer, id],
                )
                .map_err(failure)?;
        }
        Ok(())
    }
}

impl Scoped {
    /// Which computer serves the call: an explicit target, the chat's host, or this one.
    pub(super) fn target(&self, method: &str, params: &Value) -> Result<String, RpcError> {
        let here = self.engine.doc_host.device_id();
        if let Some(target) = params.get("targetDeviceId") {
            return target.as_str().map(str::to_owned).ok_or_else(denied);
        }
        let chat = match (method, params["op"].as_str()) {
            (methods::MUTATE, Some("createChat")) => {
                return Ok(params["deviceId"].as_str().unwrap_or(here).to_owned());
            }
            (methods::MUTATE, Some("renameChat"))
            | (methods::WATCH_DOC_MESSAGES | methods::QUEUE_MESSAGE | methods::QUEUE_COMMAND, _) => {
                params["chatId"].as_str()
            }
            _ => None,
        };
        let Some(chat) = chat else {
            return Ok(here.to_owned());
        };
        if let Some(chat) = self.engine.workspace.chat(chat).map_err(failure)? {
            return Ok(chat.device_id);
        }
        Ok(self
            .access
            .remote_chats
            .lock()
            .map_err(|_| denied())?
            .get(chat)
            .cloned()
            .unwrap_or_else(|| here.to_owned()))
    }
    pub(super) async fn delegate(
        &self,
        target: &str,
        method: &str,
        mut params: Value,
    ) -> Result<RpcReply, RpcError> {
        let projects = self.engine.granted_on(&self.grant, target);
        if self.grant.id.starts_with(DELEGATED) || projects.is_empty() {
            return Err(denied());
        }
        let links = self.engine.links.as_ref().ok_or_else(denied)?;
        self.access.deliver_pending(links, target).await?;
        let created = (method == methods::MUTATE && params["op"] == "createChat")
            .then(|| params["chatId"].as_str().map(str::to_owned))
            .flatten();
        if let Some(object) = params.as_object_mut() {
            object.remove("targetDeviceId");
        }
        let reply = self
            .engine
            .forward(
                target,
                methods::DELEGATED_MCP_REQUEST,
                json!({
                    "targetDeviceId": target,
                    "grant": {
                        "id": self.grant.id,
                        "name": self.grant.name,
                        "projects": projects,
                        "execute": self.grant.execute,
                        "expiresAt": self.grant.expires_at,
                    },
                    "method": method,
                    "params": params,
                }),
            )
            .await?;
        if let Some(chat) = created {
            {
                let mut chats = self.access.remote_chats.lock().map_err(|_| denied())?;
                if chats.len() >= 1024 {
                    chats.clear();
                }
                chats.insert(chat.clone(), target.to_owned());
            }
            // Follow-up tools find chats in the synced list, so give its row a moment to arrive.
            let mut rows = self.engine.workspace.watch_chats();
            let _ = tokio::time::timeout(
                Duration::from_secs(5),
                rows.wait_for(|rows| rows.iter().any(|row| row.id == chat)),
            )
            .await;
        }
        Ok(reply)
    }
}
