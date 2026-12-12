//! The Remote access page and its computer removal events.
use super::*;
use settings::devices::RemoveAccountComputer;

impl Shell {
    pub(super) fn create_devices_page(&mut self, cx: &mut Context<Self>) -> Entity<DevicesPage> {
        let state = self.state.clone();
        let page = cx.new(|cx| DevicesPage::new(state, cx));
        cx.subscribe(
            &page,
            |this, _, event: &settings::devices::ComputerRemoved, cx| {
                this.account_computer_removed(&event.environment, &event.subject, cx);
            },
        )
        .detach();
        cx.subscribe(&page, |this, page, RemoveAccountComputer(computer), cx| {
            this.request_remove_account_computer(page, computer.clone(), cx)
        })
        .detach();
        page
    }
}
