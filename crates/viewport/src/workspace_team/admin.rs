//! Content-free workspace administration, separate from creator-owned chat access.
use super::*;
impl TeamCard {
    pub(super) fn admin_request(
        &mut self,
        method: &'static str,
        mut body: Value,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        if body.get("idempotencyKey").is_some() {
            let mut intent = body.clone();
            intent.as_object_mut().unwrap().remove("idempotencyKey");
            let key = match self.admin_intents.get(method) {
                Some((previous, key)) if previous == &intent => key.clone(),
                _ => uuid::Uuid::new_v4().to_string(),
            };
            self.admin_intents.insert(method, (intent, key.clone()));
            body["idempotencyKey"] = json!(key);
        }
        self.send(Kind::Admin(method), method, body, cx);
    }
}
