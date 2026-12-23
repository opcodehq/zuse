use super::*;
use zuse_protocol::automation as a;
impl EngineRpc {
    pub(super) async fn automation_rpc(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        // Device routing is handled by EngineRpc before this local handler.
        if let Some(p) = params.as_object_mut() {
            p.remove("targetDeviceId");
        }
        let service = self
            .automations
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Automations are unavailable on this engine".into()))?;
        let fail = |s| RpcError::Failed(s);
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Id {
            id: String,
        }
        match method {
            a::LIST => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    project_id: Option<String>,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(&service.list(p.project_id.as_deref()))
            }
            a::GET => {
                let p: Id = parse_params(params)?;
                let mut value = serde_json::to_value(service.get(&p.id).map_err(fail)?)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                if let Some(hook) = service.hook(&p.id) {
                    value["webhook"] = serde_json::json!({"url":hook.url,"token":hook.token});
                }
                RpcReply::value(&value)
            }
            a::SAVE => {
                let p: a::AutomationSave = parse_params(params)?;
                RpcReply::value(&service.save(p).await.map_err(fail)?)
            }
            a::DELETE => {
                let p: Id = parse_params(params)?;
                service.delete(&p.id).await.map_err(fail)?;
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
            a::RUN => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    id: String,
                    request_id: String,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(
                    &service
                        .dispatch(a::AutomationDispatch {
                            automation_id: p.id,
                            event_id: p.request_id,
                            source: "manual".into(),
                            prompt: String::new(),
                            context: Default::default(),
                        })
                        .await
                        .map_err(fail)?,
                )
            }
            a::DISPATCH => {
                let p: a::AutomationDispatch = parse_params(params)?;
                RpcReply::value(&service.dispatch(p).await.map_err(fail)?)
            }
            a::RUNS => {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                    limit: Option<usize>,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(&service.runs(&p.id, p.limit.unwrap_or(50)))
            }
            a::CANCEL => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    run_id: String,
                    /// When given, the run must belong to this automation.
                    automation_id: Option<String>,
                }
                let p: P = parse_params(params)?;
                if let Some(owner) = &p.automation_id
                    && service.run_automation(&p.run_id).as_ref() != Some(owner)
                {
                    return Err(fail("Run does not belong to this automation".into()));
                }
                RpcReply::value(&service.cancel(&p.run_id).await.map_err(fail)?)
            }
            a::CAPABILITIES => RpcReply::value(&service.capabilities()),
            a::ISSUE => {
                #[derive(Deserialize)]
                struct P {
                    text: String,
                }
                let p: P = parse_params(params)?;
                RpcReply::value(&service.issue(&p.text).await.map_err(fail)?)
            }
            a::TEMPLATES => RpcReply::value(&zuse_automations::templates()),
            _ => Err(RpcError::BadParams("Unknown automation method".into())),
        }
    }
}
