//! Workspace member limits: read and replace the per-member monthly
//! machine-minute limits through the account-bound host authority.
use super::*;
use zuse_protocol::cloud_billing::{MemberLimit, MemberLimits, MemberLimitsUpdate};
use zuse_viewport::cloud_billing_view as view;

impl CloudBillingPage {
    /// Read the limits, or save `update` and read the result. Members without
    /// billing access cannot read them; the card then stays hidden.
    pub(super) fn load_limits(
        &mut self,
        update: Option<MemberLimitsUpdate>,
        cx: &mut Context<Self>,
    ) {
        if self.limits_task.is_some() {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)).filter(|(_, org)| org.is_some()) else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().map(|e| e.controller()) else {
            return;
        };
        let saving = update.is_some();
        let params = update
            .and_then(|u| serde_json::to_value(u).ok())
            .unwrap_or_else(|| json!({}));
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call(
                    if saving {
                        methods::CLOUD_BILLING_MEMBER_LIMITS_UPDATE
                    } else {
                        methods::CLOUD_BILLING_MEMBER_LIMITS
                    },
                    request_params(&expected, params),
                )
                .await
        });
        self.limits_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.limits_task = None;
                match result {
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        match serde_json::from_value::<MemberLimits>(value["data"].clone()) {
                            Ok(limits) => {
                                let text = limits
                                    .default_machine_minutes
                                    .map(|m| m.to_string())
                                    .unwrap_or_default();
                                this.limit_inputs[0]
                                    .update(cx, |input, cx| input.set_value(text, cx));
                                if saving {
                                    this.limit_member = None;
                                    this.notice = Some("Member limits saved.".into());
                                }
                                this.limits = Some(limits);
                            }
                            Err(_) => {
                                this.error =
                                    Some("Cloud billing returned invalid member limits.".into())
                            }
                        }
                    }
                    Ok(Err(error)) if saving => this.error = Some(error.to_string()),
                    // Reading needs billing access; other members never see the card.
                    _ if !saving => this.limits = None,
                    _ => this.error = Some("Member limits could not be saved.".into()),
                }
                cx.notify();
            });
        }));
    }
    /// Machine minutes typed in a limit field: blank is "no limit".
    fn limit_input(&self, index: usize, cx: &App) -> Result<Option<i64>, ()> {
        view::parse_minutes(&self.limit_inputs[index].read(cx).value(cx))
    }
    fn save_limits(
        &mut self,
        change: impl FnOnce(&mut Option<i64>, &mut Vec<MemberLimit>),
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.limits.as_ref() else {
            return;
        };
        let mut default = current.default_machine_minutes;
        let mut overrides = current.overrides.clone();
        change(&mut default, &mut overrides);
        let update = MemberLimitsUpdate {
            expected_revision: current.revision,
            default_machine_minutes: default,
            overrides,
        };
        self.error = None;
        self.notice = None;
        self.load_limits(Some(update), cx);
    }
    pub(super) fn limit_action(&mut self, action: view::Action, cx: &mut Context<Self>) {
        let invalid = "Enter a whole number of machine minutes, or leave it blank for no limit.";
        let row = |this: &Self, index: usize| {
            this.limits.as_ref().and_then(|limits| {
                view::limit_rows(limits, &this.members)
                    .into_iter()
                    .nth(index)
            })
        };
        if !matches!(action, view::Action::LimitMenu(_)) {
            self.limit_menu = None;
        }
        match action {
            view::Action::LimitMenu(index) => self.limit_menu = index,
            view::Action::SaveLimits => {
                let Ok(default) = self.limit_input(0, cx) else {
                    self.error = Some(invalid.into());
                    return;
                };
                let member = match self.limit_member.clone() {
                    Some(member) => match self.limit_input(1, cx) {
                        Ok(minutes) => Some((member, minutes)),
                        Err(()) => {
                            self.error = Some(invalid.into());
                            return;
                        }
                    },
                    None => None,
                };
                self.save_limits(
                    |saved, overrides| {
                        *saved = default;
                        if let Some((member, minutes)) = member {
                            overrides.retain(|o| o.membership_id != member);
                            overrides.push(MemberLimit {
                                membership_id: member,
                                machine_minutes: minutes,
                            });
                        }
                    },
                    cx,
                );
            }
            view::Action::ResetLimits => {
                let text = self
                    .limits
                    .as_ref()
                    .and_then(|limits| limits.default_machine_minutes)
                    .map(|m| m.to_string())
                    .unwrap_or_default();
                self.limit_inputs[0].update(cx, |input, cx| input.set_value(text, cx));
                self.limit_member = None;
                self.error = None;
            }
            view::Action::EditMemberLimit(index) => {
                let Some(row) = row(self, index) else {
                    return;
                };
                let text = row
                    .limit_machine_minutes
                    .map(|m| m.to_string())
                    .unwrap_or_default();
                self.limit_inputs[1].update(cx, |input, cx| {
                    input.set_value(text, cx);
                    input.focus(cx);
                });
                self.limit_member = Some(row.membership_id);
            }
            view::Action::MemberDefault(index) | view::Action::MemberNoLimit(index) => {
                let Some(row) = row(self, index) else {
                    return;
                };
                let no_limit = matches!(action, view::Action::MemberNoLimit(_));
                let member = row.membership_id;
                self.save_limits(
                    |_, overrides| {
                        overrides.retain(|o| o.membership_id != member);
                        if no_limit {
                            overrides.push(MemberLimit {
                                membership_id: member,
                                machine_minutes: None,
                            });
                        }
                    },
                    cx,
                );
            }
            _ => {}
        }
    }
}
