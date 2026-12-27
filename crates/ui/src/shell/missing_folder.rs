//! "Choose folder" for a project that isn't on this computer: pick a folder,
//! then link the checkout already in it, clone into it when it's empty, or
//! clone into a new folder inside it. Linking and cloning reuse the project
//! flows (`open_native_project_folder`, `submit_project_creation`).
use super::*;
use crate::state::MissingRepository;
use zuse_protocol::{Device, FolderInspection, methods};

/// What the chosen folder holds, against the repository being looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FolderMatch {
    Checking,
    /// A checkout of the repository; `root` is its top folder.
    Here {
        root: String,
    },
    Empty,
    /// Something else: another repository's checkout, or unrelated files.
    Other {
        repository: Option<String>,
    },
    Failed(String),
}

pub(super) fn folder_match(
    repository: &MissingRepository,
    found: &FolderInspection,
) -> FolderMatch {
    use zuse_protocol::presentation::{repository_key, repository_owner_and_name};
    if found.empty {
        return FolderMatch::Empty;
    }
    let remote = found.remote_repository.as_deref();
    match (&found.git_root, remote) {
        (Some(root), Some(remote))
            if repository_key(remote).as_deref() == Some(repository.key.as_str()) =>
        {
            FolderMatch::Here { root: root.clone() }
        }
        _ => FolderMatch::Other {
            repository: remote.and_then(repository_owner_and_name),
        },
    }
}

pub(super) struct MissingFolder {
    owner: Entity<AppState>,
    device: String,
    repository: MissingRepository,
    pub(super) path: String,
    pub(super) found: FolderMatch,
    /// Keyboard focus, so Escape closes the dialog; taken on first render.
    focus: FocusHandle,
    focus_pending: bool,
    _task: Option<Task<()>>,
}

impl MissingFolder {
    fn name(&self) -> String {
        zuse_protocol::presentation::repository_owner_and_name(&self.repository.clone_url)
            .unwrap_or_else(|| self.repository.key.clone())
    }
}

/// The folder's own name and its parent, for cloning straight into it.
fn split_folder(path: &str) -> Option<(String, String)> {
    let path = std::path::Path::new(path.trim_end_matches(['/', '\\']));
    let name = path.file_name()?.to_string_lossy().into_owned();
    let parent = path.parent()?.to_string_lossy().into_owned();
    Some((parent, name))
}

/// Whether submitting `field` through the project flow keeps it as chosen.
fn untrimmed(field: &str) -> bool {
    field.trim() == field
}

impl Shell {
    /// The missing project's computer and repository, when its folder can be
    /// picked with the system picker (this computer, native window).
    fn missing_project_target(
        &self,
        cx: &App,
    ) -> Option<(Entity<AppState>, String, MissingRepository)> {
        let key = self.chat_surface.read(cx).computer_key();
        let owner = self.computers.client_of(&key)?;
        let state = owner.read(cx);
        let repository = state.missing_repository.clone()?;
        let device = state.effective_device_id()?;
        let native = owner == self.state && crate::computers::picks_folders_here(&owner, cx);
        native.then_some((owner, device, repository))
    }

    /// The strip's "Choose folder": the system folder picker, then the
    /// dialog. On another computer it falls back to the clone flow, whose
    /// destination browser works there.
    pub(super) fn choose_missing_project_folder(&mut self, cx: &mut Context<Self>) {
        let Some((owner, device, repository)) = self.missing_project_target(cx) else {
            self.clone_missing_project(cx);
            return;
        };
        // A workspace switch while the picker is up retires this flow.
        let scope = self.private_pane_scope.clone();
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path = path.to_string_lossy().into_owned();
            this.update(cx, |shell, cx| {
                if shell.private_pane_scope == scope {
                    shell.inspect_missing_folder(owner, device, repository, path, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    fn inspect_missing_folder(
        &mut self,
        owner: Entity<AppState>,
        device: String,
        repository: MissingRepository,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let engine = owner.read(cx).engine().cloned();
        let target = path.clone();
        let task = engine.map(|engine| {
            cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call_as::<FolderInspection>(
                        methods::INSPECT_FOLDER,
                        serde_json::json!({ "path": target }),
                    )
                    .await;
                this.update(cx, |shell, cx| {
                    let Some(dialog) = shell.missing_folder.as_mut().filter(|d| d.path == target)
                    else {
                        return;
                    };
                    dialog.found = match result {
                        Ok(found) => {
                            dialog.path = found.path.clone();
                            folder_match(&dialog.repository, &found)
                        }
                        Err(error) => FolderMatch::Failed(error.to_string()),
                    };
                    cx.notify();
                })
                .ok();
            })
        });
        self.missing_folder = Some(MissingFolder {
            owner,
            device,
            repository,
            path,
            found: if task.is_some() {
                FolderMatch::Checking
            } else {
                FolderMatch::Failed("Zuse isn't connected yet. Try again in a moment.".into())
            },
            focus: cx.focus_handle(),
            focus_pending: true,
            _task: task,
        });
        cx.notify();
    }

    fn missing_folder_device(&self, dialog: &MissingFolder, cx: &App) -> Option<Device> {
        dialog
            .owner
            .read(cx)
            .devices
            .iter()
            .find(|d| d.id == dialog.device)
            .cloned()
    }

    /// The folder already holds the repository: add it as a project.
    fn link_missing_folder(&mut self, root: String, cx: &mut Context<Self>) {
        let Some(dialog) = self.missing_folder.take() else {
            return;
        };
        self.open_project_setup_on(dialog.owner.clone(), Some(dialog.device.clone()), cx);
        let device = self
            .project_setup
            .take()
            .and_then(|setup| setup.device)
            .or_else(|| self.missing_folder_device(&dialog, cx));
        match device {
            Some(device) => self.open_native_project_folder(device, root, cx),
            None => self.close_add_space(cx),
        }
        cx.notify();
    }

    /// Clone the repository as `parent/name` through the project flow, which
    /// shows progress and errors in the composer.
    fn clone_missing_into(&mut self, parent: String, name: String, cx: &mut Context<Self>) {
        // The project flow trims its fields; a folder whose path starts or
        // ends with whitespace would land somewhere other than the one chosen.
        if !untrimmed(&parent) || !untrimmed(&name) {
            if let Some(dialog) = self.missing_folder.as_mut() {
                dialog.found = FolderMatch::Failed(
                    "Zuse can’t clone into a folder whose name starts or ends with a space. Choose another folder.".into(),
                );
                cx.notify();
            }
            return;
        }
        let Some(dialog) = self.missing_folder.take() else {
            return;
        };
        self.open_project_setup_on(dialog.owner, Some(dialog.device), cx);
        self.project_mode(project_setup::Mode::Clone, cx);
        self.project_continue_with_url(dialog.repository.clone_url, cx);
        if let Some(setup) = &self.project_setup {
            setup
                .parent
                .update(cx, |input, cx| input.set_text(parent, cx));
            setup.name.update(cx, |input, cx| input.set_text(name, cx));
        }
        self.submit_project_creation(cx);
    }

    pub(super) fn close_missing_folder(&mut self, cx: &mut Context<Self>) {
        self.missing_folder = None;
        self.focus_composer(cx);
        cx.notify();
    }

    pub(super) fn render_missing_folder_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.missing_folder.as_mut()?;
        if std::mem::take(&mut dialog.focus_pending) {
            window.focus(&dialog.focus, cx);
        }
        let dialog = self.missing_folder.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let name = dialog.name();
        let repo_name = project_setup::clone_name(&dialog.repository.clone_url);
        // The state at a glance: found (green), empty (neutral), not a match
        // (amber), unreadable (red).
        let (glyph, tone, title, body) = match &dialog.found {
            FolderMatch::Checking => (
                None,
                theme.text_muted,
                "Checking folder…".to_owned(),
                format!("Looking for {name}."),
            ),
            FolderMatch::Here { .. } => (
                Some(crate::icons::CHECK_CIRCLE),
                theme.success,
                format!("Found {name}"),
                "This folder is already a checkout. Zuse will use it for this project.".to_owned(),
            ),
            FolderMatch::Empty => (
                Some(crate::icons::FOLDER),
                theme.text_muted,
                "Empty folder".to_owned(),
                format!("Clone {name} into this folder."),
            ),
            FolderMatch::Other { repository } => (
                Some(crate::icons::DANGER_TRIANGLE),
                theme.warning,
                format!("Not a checkout of {name}"),
                format!(
                    "{} Clone {name} into a new {repo_name} folder inside it, or choose another.",
                    match repository {
                        Some(other) => format!("This folder holds {other}."),
                        None => "This folder already has other files.".to_owned(),
                    }
                ),
            ),
            FolderMatch::Failed(error) => (
                Some(crate::icons::DANGER_TRIANGLE),
                theme.danger,
                "Couldn’t read this folder".to_owned(),
                error.clone(),
            ),
        };
        let badge = div()
            .flex_none()
            .size(px(32.))
            .rounded(px(9.))
            .bg(if tone == theme.text_muted {
                theme.hairline(0.07)
            } else {
                tone.opacity(0.14)
            })
            .flex()
            .items_center()
            .justify_center()
            .child(match glyph {
                Some(glyph) => icon(glyph)
                    .size(px(16.))
                    .text_color(tone)
                    .into_any_element(),
                None => crate::loaders::retro_loader(
                    "missing-folder-checking",
                    14.,
                    theme.loader_glyph(),
                ),
            });
        let header = div().flex().items_start().gap(px(12.)).child(badge).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(popover::dialog_title(&theme, &title))
                .child(popover::dialog_body(&theme, body)),
        );
        let path_line = div()
            .mt(px(16.))
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .bg(theme.hairline(0.05))
            .child(
                icon(crate::icons::FOLDER)
                    .flex_none()
                    .size(px(13.))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(theme.text)
                    .font_family(theme.font_mono.clone())
                    .child(SensitiveText::new(dialog.path.clone())),
            );
        let cancel = popover::btn_ghost(&theme, "Cancel", "missing-folder-cancel")
            .id("missing-folder-cancel")
            .on_click(cx.listener(|this, _, _, cx| this.close_missing_folder(cx)));
        let pick_again = popover::btn_ghost(&theme, "Choose another", "missing-folder-again")
            .id("missing-folder-again")
            .on_click(cx.listener(|this, _, _, cx| {
                this.missing_folder = None;
                this.choose_missing_project_folder(cx);
            }));
        let path = dialog.path.clone();
        // Choosing again sits apart on the left; Cancel and the main action
        // on the right.
        let footer = popover::dialog_footer(&theme);
        let footer = match dialog.found.clone() {
            FolderMatch::Checking => footer.child(cancel),
            FolderMatch::Here { root } => footer
                .child(pick_again)
                .child(div().flex_1())
                .child(cancel)
                .child(
                    popover::btn_primary(&theme, "Use this folder")
                        .id("missing-folder-link")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.link_missing_folder(root.clone(), cx)
                        })),
                ),
            FolderMatch::Empty => footer
                .child(pick_again)
                .child(div().flex_1())
                .child(cancel)
                .child(
                    popover::btn_primary(&theme, "Clone here")
                        .id("missing-folder-clone-here")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some((parent, name)) = split_folder(&path) {
                                this.clone_missing_into(parent, name, cx);
                            }
                        })),
                ),
            FolderMatch::Other { .. } => footer
                .child(pick_again)
                .child(div().flex_1())
                .child(cancel)
                .child(
                    popover::btn_primary(&theme, "Clone into new folder")
                        .id("missing-folder-clone-inside")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clone_missing_into(path.clone(), repo_name.clone(), cx)
                        })),
                ),
            FolderMatch::Failed(_) => footer.child(cancel).child(
                popover::btn_primary(&theme, "Choose another")
                    .id("missing-folder-retry")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.missing_folder = None;
                        this.choose_missing_project_folder(cx);
                    })),
            ),
        };
        let card = popover::dialog_card(&theme)
            .id("missing-folder-dialog")
            .track_focus(&dialog.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_missing_folder(cx);
                }
            }))
            .w(px(420.))
            .child(header)
            .child(path_line)
            .child(footer)
            .into_any_element();
        Some(popover::modal("missing-folder-modal", viewport, card))
    }
}

#[cfg(feature = "project-palette-fixture")]
impl Shell {
    /// The dialog in one state, without the system picker: `here`, `empty`
    /// or `other`.
    pub(super) fn fixture_missing_folder(&mut self, case: &str, cx: &mut Context<Self>) {
        let Some(repository) = self.state.read(cx).missing_repository.clone() else {
            return;
        };
        let (path, found) = match case {
            "here" => (
                "/Users/alex/code/api",
                FolderMatch::Here {
                    root: "/Users/alex/code/api".into(),
                },
            ),
            "empty" => ("/Users/alex/code/api", FolderMatch::Empty),
            _ => (
                "/Users/alex/code/website",
                FolderMatch::Other {
                    repository: Some("acme/website".into()),
                },
            ),
        };
        self.missing_folder = Some(MissingFolder {
            owner: self.state.clone(),
            device: "local".into(),
            repository,
            path: path.into(),
            found,
            focus: cx.focus_handle(),
            focus_pending: true,
            _task: None,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> MissingRepository {
        MissingRepository::new("github.com/opcodehq/delulu", None).unwrap()
    }

    fn inspection(empty: bool, root: Option<&str>, remote: Option<&str>) -> FolderInspection {
        FolderInspection {
            path: "/code/delulu".into(),
            empty,
            git_root: root.map(str::to_owned),
            remote_repository: remote.map(str::to_owned),
        }
    }

    #[test]
    fn a_folder_matches_its_repository_whatever_the_remote_spelling() {
        let found = inspection(
            false,
            Some("/code/delulu"),
            Some("github.com/OpcodeHQ/Delulu"),
        );
        assert_eq!(
            folder_match(&repository(), &found),
            FolderMatch::Here {
                root: "/code/delulu".into()
            }
        );
    }

    #[test]
    fn empty_and_unrelated_folders_offer_a_clone() {
        assert_eq!(
            folder_match(&repository(), &inspection(true, None, None)),
            FolderMatch::Empty
        );
        assert_eq!(
            folder_match(
                &repository(),
                &inspection(false, Some("/code/api"), Some("github.com/opcodehq/api"))
            ),
            FolderMatch::Other {
                repository: Some("opcodehq/api".into())
            }
        );
        assert_eq!(
            folder_match(&repository(), &inspection(false, None, None)),
            FolderMatch::Other { repository: None }
        );
    }

    #[test]
    fn padded_folder_names_are_not_submitted() {
        let (parent, name) = split_folder("/tmp/ api").unwrap();
        assert!(untrimmed(&parent));
        assert!(!untrimmed(&name));
    }

    #[test]
    fn cloning_into_a_folder_splits_its_parent_and_name() {
        assert_eq!(
            split_folder("/Users/alex/code/delulu/"),
            Some(("/Users/alex/code".into(), "delulu".into()))
        );
    }
}
