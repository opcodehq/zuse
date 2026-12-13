//! Review fixtures: puts the card into a state a screenshot needs without
//! clicking through it. Never used by the app.
use super::*;

impl TeamCard {
    /// Opens `what`: "switcher", "create", "invite", "draft:<text>",
    /// "send:<addresses>", "remove:<membership>", "leave", "delete",
    /// "role-menu:<membership>", "welcome-joined", "welcome-created" or
    /// "join:<invitation>". For fixtures.
    #[doc(hidden)]
    pub fn fixture_show(&mut self, what: &str, cx: &mut Context<Self>) {
        let (what, arg) = what.split_once(':').unwrap_or((what, ""));
        match what {
            "switcher" => {
                if !self.switcher_open {
                    self.toggle_switcher(cx)
                }
            }
            "create" => {
                self.open_create(cx);
                self.name
                    .update(cx, |input, cx| input.set_value("Northwind Labs".into(), cx));
            }
            "invite" => self.open_invite(cx),
            "draft" => {
                self.invite.absorb(arg, false);
                if !arg.ends_with(", ") {
                    self.invite.chips.push("mae".into());
                }
            }
            "send-quiet" => {
                self.invite.absorb(arg, true);
                self.send_invitations(cx);
            }
            "send" => {
                self.open_invite(cx);
                self.invite.absorb(arg, true);
                self.send_invitations(cx);
            }
            "remove" => self.ask_remove(arg.into(), cx),
            "leave" => self.ask_leave(cx),
            "delete" => self.ask_delete(cx),
            "role-menu" => self.menu = Some(format!("role:{arg}")),
            "welcome-joined" | "welcome-created" => {
                if let Some(org) = self.selected_org().map(str::to_owned) {
                    let joined = what == "welcome-joined";
                    self.welcome = Some(Welcome {
                        workspace: org,
                        name: self.current_name(),
                        joined,
                        role: if joined { "member" } else { "owner" }.into(),
                        inviter: joined.then(|| "Grace Hopper".into()),
                    });
                }
            }
            "join" => self.respond_to_invitation(arg, true, cx),
            _ => {}
        }
        cx.notify();
    }
}
