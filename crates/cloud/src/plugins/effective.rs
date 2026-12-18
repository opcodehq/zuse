//! Workspace entries and their active member sign-ins. Personal plugins are
//! listed in a workspace snapshot only so they can be shared; they never join
//! the workspace's tools.
use super::*;

pub(super) struct EffectivePlugins<'a> {
    identity: &'a PluginIdentity,
    pub(super) workspace: views::View,
    pub(super) personal: Option<views::View>,
}

impl PluginControl {
    pub(super) async fn effective_plugins<'a>(
        &self,
        identity: &'a PluginIdentity,
    ) -> Result<EffectivePlugins<'a>, ApiError> {
        let workspace = self.view(&identity.tenant).await?;
        let personal = match identity
            .personal
            .as_deref()
            .filter(|_| identity.organization())
        {
            Some(subject) => Some(self.view(&format!("personal:{subject}")).await?),
            None => None,
        };
        Ok(EffectivePlugins {
            identity,
            workspace,
            personal,
        })
    }
}

impl EffectivePlugins<'_> {
    pub(super) fn workspace_rows(&self) -> impl Iterator<Item = &ConnectionRow> {
        self.workspace.rows.iter().filter(|row| {
            row.workspace() || self.identity.member.as_deref() == Some(row.subject.as_str())
        })
    }

    /// The caller's personal plugins, listed so they can be shared.
    pub(super) fn personal_rows(&self) -> impl Iterator<Item = &ConnectionRow> {
        self.personal
            .iter()
            .flat_map(|view| view.rows.iter())
            .filter(|row| {
                row.parent_id.is_none()
                    && self.identity.personal.as_deref() == Some(row.subject.as_str())
            })
    }

    pub(super) fn member_sign_in(&self, entry: &ConnectionRow) -> Option<&ConnectionRow> {
        let mut matching = self.workspace_rows().filter(|row| {
            !row.workspace()
                && !row.sharer_departed
                && row.parent_id.as_deref() == Some(entry.id.as_str())
        });
        let first = matching.next()?;
        if first.state == "connected" {
            return Some(first);
        }
        matching
            .find(|row| row.state == "connected")
            .or(Some(first))
    }

    fn usable_row(row: &ConnectionRow) -> bool {
        row.enabled && row.state == "connected"
    }

    /// The tenant's own plugins a chat or tool call may use. In a workspace
    /// that is the workspace's plugins (with the member's own sign-in for
    /// "each member" plugins), never anyone's personal plugins.
    pub(super) fn usable(&self) -> Vec<(ConnectionRow, Definition)> {
        self.workspace_rows()
            .filter(|row| row.parent_id.is_none() && row.enabled)
            .filter_map(|row| {
                let connection = if row.template() {
                    self.member_sign_in(row)?
                } else {
                    row
                };
                if !Self::usable_row(connection) {
                    return None;
                }
                let definition =
                    PluginControl::view_definition(&self.workspace, &connection.plugin_id)?;
                Some((connection.clone(), definition))
            })
            .collect()
    }
}
