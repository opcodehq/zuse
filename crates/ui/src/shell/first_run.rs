//! The shell's side of onboarding: lends it the workspace card and cloud
//! panels, and does what it asks (add a folder, connect Linear, open the
//! first chat, Remote access after it closes).
use super::*;
use crate::onboarding::Request;

impl Shell {
    pub(super) fn attach_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let team = self.workspace_card.clone();
        let panels = zuse_viewport::cloud_gate::enabled().then(|| {
            let page = self.ensure_cloud_page(window, cx);
            page.update(cx, |page, cx| page.onboarding_panels(cx))
        });
        self.onboarding.update(cx, |onboarding, cx| {
            onboarding.attach(team, panels, window, cx)
        });
    }

    pub(super) fn on_onboarding_request(&mut self, request: &Request, cx: &mut Context<Self>) {
        match request {
            Request::AddFolder => self.add_folder_from_onboarding(cx),
            Request::ConnectLinear => {
                let plugins = settings::plugins::PluginsCard::shared(self.state.clone(), cx);
                plugins.update(cx, |plugins, cx| {
                    plugins.connect_from_chat("linear", cx);
                });
            }
            Request::StartChat(start) => {
                self.start_first_cloud_chat(start, cx);
                if let Some(prompt) = start.prompt.clone() {
                    self.chat(cx)
                        .composer()
                        .clone()
                        .update(cx, |composer, cx| composer.seed_draft(prompt, cx));
                }
            }
            Request::Finished { pair_phone } => {
                self.pull_settings(cx);
                let pickers = self.chat(cx).composer().read(cx).pickers().clone();
                pickers.update(cx, |pickers, cx| {
                    pickers.reload_defaults();
                    cx.notify();
                });
                if *pair_phone {
                    self.open_settings(SettingsSection::Devices, cx);
                }
                cx.notify();
            }
        }
    }
}
