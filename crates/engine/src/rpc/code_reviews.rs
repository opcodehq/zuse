use super::*;
use zuse_protocol::code_review::*;
impl EngineRpc {
    fn auto_reviews(&self) -> Result<&crate::pr_watch::PrWatches, RpcError> {
        self.pr_watches
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Automatic review is unavailable here.".into()))
    }

    pub(super) async fn code_review(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(object) = params.as_object_mut() {
            object.remove("targetDeviceId");
        }
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        match method {
            methods::GET_CODE_REVIEW_SETUP => RpcReply::value(&self.code_reviews.setup().await),
            methods::LIST_CODE_REVIEWS => RpcReply::value(&self.code_reviews.list()),
            methods::START_CODE_REVIEW => {
                let mut request: StartReview = parse_params(params)?;
                request.url = crate::code_reviews::canonical_pr(&request.url).map_err(failed)?;
                if let Some(run) = self.code_reviews.existing(&request).map_err(failed)? {
                    return RpcReply::value(&run);
                }
                if self.code_reviews.setup().await["installed"] != true {
                    return Err(RpcError::Failed("Install Zuse Review 0.3.0 or newer on this device before starting a review.".into()));
                }
                let harness = match request.backend {
                    ReviewBackend::Codex => HarnessId::Codex,
                    ReviewBackend::Claude => HarnessId::ClaudeCode,
                };
                let home=self.agent_accounts.review_home(harness,request.account_id.as_deref()).await.map_err(|_|RpcError::Failed("The selected subscription account is unavailable. Reconnect it in Settings → Accounts.".into()))?;
                let publish =
                    crate::code_reviews::publish::through_cloud(self.auth.clone().map(|auth| {
                        crate::cloud::identity::CloudIdentity::workspace(auth)
                            .with_account(self.account.clone())
                    }));
                RpcReply::value(
                    &self
                        .code_reviews
                        .start(request, home, publish)
                        .map_err(failed)?,
                )
            }
            methods::GET_CODE_REVIEW | methods::CANCEL_CODE_REVIEW => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Request {
                    run_id: String,
                }
                let p: Request = parse_params(params)?;
                if method == methods::CANCEL_CODE_REVIEW {
                    self.code_reviews.cancel(&p.run_id).map_err(failed)?;
                }
                RpcReply::value(&self.code_reviews.get(&p.run_id).map_err(failed)?)
            }
            methods::GET_AUTO_REVIEW => {
                #[derive(Deserialize)]
                struct Request {
                    url: String,
                }
                let p: Request = parse_params(params)?;
                let url = crate::code_reviews::canonical_pr(&p.url).map_err(failed)?;
                RpcReply::value(&self.auto_reviews()?.auto_review_status(&url))
            }
            methods::GET_REVIEW_SETTINGS => {
                RpcReply::value(&self.auto_reviews()?.review_settings())
            }
            methods::SET_REVIEW_SETTINGS => {
                let change = parse_params(params)?;
                RpcReply::value(
                    &self
                        .auto_reviews()?
                        .change_review_settings(change)
                        .map_err(|e| RpcError::Failed(e.to_string()))?,
                )
            }
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}
