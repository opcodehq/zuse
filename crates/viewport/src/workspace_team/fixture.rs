//! Review fixtures: puts the card into a state a screenshot needs without
//! clicking through it. Never used by the app.
use super::*;

impl TeamCard {
    /// Opens `what` ("switcher", "create", "remove:<membership>", "leave",
    /// "delete", "role-menu:<membership>"). For fixtures.
    #[doc(hidden)]
    pub fn fixture_show(&mut self, what: &str, cx: &mut Context<Self>) {
        match what.split_once(':').unwrap_or((what, "")) {
            ("switcher", _) => {
                if !self.switcher_open {
                    self.toggle_switcher(cx)
                }
            }
            ("create", _) => self.open_create(cx),
            ("remove", id) => self.preview_member(
                "Remove this member? Their running work stops and they lose access.".into(),
                json!({"membershipId": id, "role": null}),
                cx,
            ),
            ("leave", _) => {
                let id = self.data["membershipId"].clone();
                self.preview_member(
                    "Leave this workspace? Your running work stops and you lose access.".into(),
                    json!({"membershipId": id, "role": null}),
                    cx,
                )
            }
            ("delete", _) => self.admin_request(
                methods::CLOUD_WORKSPACE_DELETION_REQUEST,
                json!({"previewOnly":true,"idempotencyKey":"fixture-delete","reason":"Review deletion from workspace settings"}),
                cx,
            ),
            ("role-menu", id) => self.menu = Some(format!("role:{id}")),
            _ => {}
        }
        cx.notify();
    }
}
