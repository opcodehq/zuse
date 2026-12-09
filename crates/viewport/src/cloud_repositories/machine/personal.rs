use super::*;

impl RepositoryPanel {
    pub(in crate::cloud_repositories) fn personal_machine_dirty(&self, cx: &App) -> bool {
        self.machine
            .version
            .as_ref()
            .and_then(|v| v.personal.as_ref())
            .is_some_and(|p| {
                self.machine.personal_instructions.read(cx).value(cx).trim()
                    != p.instructions.trim()
            })
    }
    pub(super) fn save_personal_machine(&mut self, cx: &mut Context<Self>) {
        let Some(skills) = self
            .machine
            .version
            .as_ref()
            .and_then(|v| v.personal.as_ref())
            .map(|p| p.skills.clone())
        else {
            return;
        };
        self.save_personal_skills(skills, cx);
    }
    /// Saves your instructions as typed with `skills` as your skill list.
    pub(super) fn save_personal_skills(
        &mut self,
        skills: Vec<MachineSkill>,
        cx: &mut Context<Self>,
    ) {
        let Some(personal) = self
            .machine
            .version
            .as_ref()
            .and_then(|v| v.personal.clone())
        else {
            return;
        };
        if self.pending.values().any(|p| p.kind.starts_with("machine")) {
            return;
        }
        let recipe = MachineRecipe {
            instructions: self.machine.personal_instructions.read(cx).value(cx),
            skills,
            ..Default::default()
        };
        if let Err(code) = recipe.validate_personal() {
            self.machine.error = Some(match code {
                "machine_recipe_text_too_large" => {
                    "Keep your instructions and each skill under 64 KiB.".into()
                }
                "machine_recipe_too_many_entries" => "You can keep up to 64 skills.".into(),
                _ => {
                    "Skill names use lowercase letters, digits, - and _, and must be unique.".into()
                }
            });
            cx.notify();
            return;
        }
        self.machine.error = None;
        self.machine.notice = None;
        self.call(
            "machine-personal-save",
            methods::CLOUD_MACHINE_SAVE,
            json!({"expectedRevision":personal.revision,"recipe":recipe,"scope":"personal"}),
            cx,
        );
        cx.notify();
    }
}

impl RepositoryPanel {
    /// The caller's own instructions and skills in a workspace.
    pub(super) fn personal_machine_section(
        &self,
        version: &MachineVersion,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        use super::form;
        use super::presentation::MenuItem;
        use crate::cloud_settings::kit;
        let personal = version.personal.as_ref()?;
        let mut body = column().child(
            column()
                .gap(px(6.))
                .p(px(kit::INSET))
                .child(kit::title_with_tip(
                    "Instructions",
                    "Your own preferences, added after the workspace's in the chats you start.",
                ))
                .child(form::script_box(self.machine.personal_instructions.clone())),
        );
        for (i, skill) in personal.skills.iter().enumerate() {
            if self.machine.skill_edit == Some(Some(i)) {
                body = body.child(self.skill_editor(busy, cx));
                continue;
            }
            let summary = skill
                .content
                .lines()
                .map(str::trim)
                .find(|line| line.starts_with("description:"))
                .map(|line| line.trim_start_matches("description:").trim().to_owned())
                .unwrap_or_else(|| format!("{} lines", skill.content.lines().count()));
            let name = skill.name.clone();
            let menu = self.overflow_menu(
                SharedString::from(format!("cloud-skill-more-{name}")),
                format!("More for {name}").into(),
                busy,
                vec![
                    MenuItem {
                        id: SharedString::from(format!("cloud-skill-edit-{name}")),
                        glyph: "pen",
                        label: "Edit".into(),
                        danger: false,
                        run: std::rc::Rc::new(move |this: &mut RepositoryPanel, _, cx| {
                            this.open_skill(Some(i), cx)
                        }),
                    },
                    MenuItem {
                        id: SharedString::from(format!("cloud-skill-remove-{name}")),
                        glyph: "trash-bin-minimalistic",
                        label: "Remove".into(),
                        danger: true,
                        run: std::rc::Rc::new(move |this: &mut RepositoryPanel, _, cx| {
                            this.remove_skill(i, cx)
                        }),
                    },
                ],
                cx,
            );
            body = body.child(kit::row_item(
                false,
                Some(kit::icon_tile("document", 28.).into_any_element()),
                name,
                summary,
                Some(menu),
            ));
        }
        if self.machine.skill_edit == Some(None) {
            body = body.child(self.skill_editor(busy, cx));
        }
        let add = (self.machine.skill_edit.is_none()).then(|| {
            cs::icon_label_button("cloud-skill-add", "plus", "Add skill", false, busy, false)
                .on_click(cx.listener(|this, _, _, cx| this.open_skill(None, cx)))
                .into_any_element()
        });
        Some(kit::section(
            "Your instructions and skills",
            PERSONAL_NOTE,
            add,
            body,
        ))
    }

    fn skill_editor(&self, busy: bool, cx: &mut Context<Self>) -> Div {
        use super::form;
        use crate::cloud_settings::kit;
        let adding = self.machine.skill_edit == Some(None);
        column()
            .gap(px(10.))
            .p(px(kit::INSET))
            .border_t_1()
            .border_color(kit::hairline())
            .bg(s::frame_bg().opacity(0.35))
            .child(s::title_text(if adding { "New skill" } else { "Edit skill" }))
            .child(
                row()
                    .items_center()
                    .gap(px(10.))
                    .child(div().w(px(96.)).flex_none().child(kit::title_with_tip(
                        "Name",
                        "Lowercase letters, digits, - and _. A skill with the same name as a workspace skill replaces it in your chats.",
                    )))
                    .child(form::line_field(self.machine.skill_name.clone())),
            )
            .child(
                column()
                    .gap(px(6.))
                    .child(kit::title_with_tip(
                        "SKILL.md",
                        "The skill's instructions, with a name and description in its front matter.",
                    ))
                    .child(form::script_box(self.machine.skill_content.clone())),
            )
            .child(
                row()
                    .justify_end()
                    .gap(px(6.))
                    .child(kit::quiet_button("cloud-skill-cancel", "Cancel").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.machine.skill_edit = None;
                            this.machine.error = None;
                            cx.notify();
                        }),
                    ))
                    .child(
                        kit::primary_button(
                            "cloud-skill-save",
                            if busy {
                                "Saving…"
                            } else if adding {
                                "Add skill"
                            } else {
                                "Save skill"
                            },
                            !busy,
                        )
                        .when(!busy, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.save_skill(cx)))
                        }),
                    ),
            )
    }
}
