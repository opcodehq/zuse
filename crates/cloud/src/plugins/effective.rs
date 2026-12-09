//! Workspace entries, their active member sign-ins and personal overrides.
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
        self.workspace_rows().find(|row| {
            !row.workspace()
                && !row.sharer_departed
                && row.parent_id.as_deref() == Some(entry.id.as_str())
        })
    }

    pub(super) fn personal_override(&self, label: &str) -> bool {
        let key = plugin_name_key(label);
        self.personal_rows()
            .any(|row| Self::usable_row(row) && plugin_name_key(&row.label) == key)
    }

    fn usable_row(row: &ConnectionRow) -> bool {
        row.enabled && row.state == "connected"
    }

    pub(super) fn usable(&self) -> Vec<(ConnectionRow, Definition)> {
        let workspace = self
            .workspace_rows()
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
            .collect();
        let personal = self
            .personal
            .as_ref()
            .map(|view| {
                self.personal_rows()
                    .filter(|row| Self::usable_row(row))
                    .filter_map(|row| {
                        PluginControl::view_definition(view, &row.plugin_id)
                            .map(|definition| (row.clone(), definition))
                    })
                    .collect()
            })
            .unwrap_or_default();
        personal_first(personal, workspace, |(row, _)| &row.label)
    }
}
