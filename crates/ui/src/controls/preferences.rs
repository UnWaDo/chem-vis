use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Mouse,
    Keys,
    Modules,
}

pub(crate) struct Preferences {
    controls: Controls,
    modules: molviz_app::modules::Selection,
    tab: Tab,
    search: String,
    capturing: Option<(Action, usize)>,
    conflict: Option<(Action, usize, Chord, Action)>,
    error: Option<String>,
}

fn label(action: Action) -> &'static str {
    ACTIONS.iter().find(|a| a.0 == action).unwrap().1
}

impl MolvizApp {
    pub(crate) fn preferences_dialog(&mut self, ctx: &egui::Context) {
        let editing = self.editing() || self.navigation.has_editor();
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        let calculating = self.calculation.running();
        #[cfg(any(
            not(feature = "calculation"),
            target_arch = "wasm32",
            target_os = "android"
        ))]
        let calculating = false;
        let Some(p) = &mut self.preferences else {
            return;
        };
        let mut close = false;
        let size = ctx.content_rect().size();
        let recording = p.capturing.is_some();
        let body_height = (size.y - 180.).clamp(95., 520.);
        let modal = widgets::form_modal(egui::Id::unique("settings"), size.y, body_height).show(
            ctx,
            |ui| {
                ui.set_width((size.x - 42.).clamp(210., 560.));
                ui.horizontal(|ui| {
                    ui.heading("Settings");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close |= Icon::Close.action(ui, "Close settings").clicked();
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    let tab = p.tab;
                    ui.selectable_value(&mut p.tab, Tab::Mouse, "Mouse & touch");
                    ui.selectable_value(&mut p.tab, Tab::Keys, "Shortcuts");
                    ui.selectable_value(&mut p.tab, Tab::Modules, "Modules");
                    if tab != p.tab {
                        p.capturing = None;
                        p.conflict = None;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt(("preferences", p.tab as u8))
                    .max_height(body_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| match p.tab {
                        Tab::Mouse => p.mouse(ui),
                        Tab::Keys => p.shortcuts(ui),
                        Tab::Modules => {
                            modules::choices(ui, &mut p.modules, editing, calculating);
                            #[cfg(feature = "plugins")]
                            if p.modules.enabled(Builtin::Plugins) {
                                self.extensions
                                    .settings(ui, &mut self.viewer, &mut p.modules);
                            }
                        }
                    });
                ui.separator();
                if let Some((action, _)) = p.capturing {
                    ui.strong(format!("Press keys for {}. Esc cancels.", label(action)));
                }
                if let Some((action, slot, key, old)) = p.conflict {
                    ui.label(format!(
                        "{} is assigned to {}.",
                        key.label(true),
                        label(old)
                    ));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(format!("Move to {}", label(action))).clicked() {
                            p.controls.bind(action, slot, key);
                            p.conflict = None;
                        }
                        if ui.button("Keep binding").clicked() {
                            p.conflict = None;
                        }
                    });
                }
                if let Some(e) = &p.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Reset tab").clicked() {
                        let defaults = Controls::default();
                        match p.tab {
                            Tab::Keys => p.controls.bindings = defaults.bindings,
                            Tab::Modules => p.modules = Default::default(),
                            Tab::Mouse => {
                                p.controls = Controls {
                                    bindings: p.controls.bindings.clone(),
                                    key_speed: p.controls.key_speed,
                                    ..defaults
                                }
                            }
                        }
                        if p.tab == Tab::Keys {
                            p.controls.key_speed = 1.;
                        }
                        p.capturing = None;
                        p.conflict = None;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add_enabled(
                            p.capturing.is_none() && p.conflict.is_none(),
                            egui::Button::new("Apply"),
                        )
                        .clicked()
                    {
                        match toml::to_string(&p.controls)
                            .map_err(|e| e.to_string())
                            .and_then(|text| self.viewer.apply_preferences(p.modules.clone(), text))
                        {
                            Ok(()) => {
                                self.controls = p.controls.clone();
                                #[cfg(feature = "view")]
                                if !p.modules.enabled(Builtin::View) {
                                    self.view_panel.new_document();
                                    self.view_panel.open = false;
                                }
                                close = true;
                            }
                            Err(e) => p.error = Some(e.to_string()),
                        }
                    }
                });
            },
        );
        if close || !recording && modal.should_close() {
            self.preferences = None;
            #[cfg(feature = "plugins")]
            self.extensions.clear_settings();
        }
    }

    pub(crate) fn open_preferences(&mut self) {
        self.preferences = Some(Preferences {
            controls: self.controls.clone(),
            modules: self.viewer.modules().clone(),
            tab: Tab::Mouse,
            search: String::new(),
            capturing: None,
            conflict: None,
            error: None,
        });
    }
}

impl Preferences {
    fn mouse(&mut self, ui: &mut egui::Ui) {
        ui.strong("Camera");
        let p = &mut self.controls;
        egui::Grid::new("mouse actions")
            .num_columns(2)
            .spacing(vec2(12., 7.))
            .show(ui, |ui| {
                for (action, name) in
                    p.drag
                        .iter_mut()
                        .zip(["Left drag", "Right drag", "Middle drag"])
                {
                    ui.label(name);
                    egui::ComboBox::from_id_salt(name)
                        .selected_text(format!("{action:?}"))
                        .show_ui(ui, |ui| {
                            for option in
                                [Drag::Rotate, Drag::Pan, Drag::Zoom, Drag::Roll, Drag::Off]
                            {
                                ui.selectable_value(action, option, format!("{option:?}"));
                            }
                        });
                    ui.end_row();
                }
                ui.label("Wheel");
                let wheel_label = |w| match w {
                    Wheel::Zoom => "Zoom",
                    Wheel::Steps => "Frame / mode",
                    Wheel::Roll => "Roll",
                    Wheel::Off => "Off",
                };
                egui::ComboBox::from_id_salt("wheel")
                    .selected_text(wheel_label(p.wheel))
                    .width(135.)
                    .show_ui(ui, |ui| {
                        for option in [Wheel::Zoom, Wheel::Steps, Wheel::Roll, Wheel::Off] {
                            ui.selectable_value(&mut p.wheel, option, wheel_label(option));
                        }
                    });
                ui.end_row();
            });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.reverse_x, "Invert X");
            ui.checkbox(&mut p.reverse_y, "Invert Y");
            ui.checkbox(&mut p.reverse_wheel, "Reverse wheel");
        });
        ui.weak("Editing atoms and bonds takes priority over a left drag on the model.");
        ui.separator();
        ui.strong("Sensitivity");
        for (name, value) in [
            ("Rotate / roll", &mut p.orbit_speed),
            ("Pan", &mut p.pan_speed),
            ("Zoom", &mut p.zoom_speed),
        ] {
            sensitivity(ui, name, value);
        }
        ui.separator();
        ui.strong("Viewer");
        ui.checkbox(&mut p.click_selects, "Select atoms on click");
        ui.checkbox(&mut p.double_click_fits, "Fit on double-click");
        ui.checkbox(&mut p.hover_atoms, "Show atom details on hover");
        ui.separator();
        ui.strong("Multi-touch");
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.touch_pan, "Pan");
            ui.checkbox(&mut p.touch_roll, "Roll");
            ui.checkbox(&mut p.touch_zoom, "Pinch to zoom");
        });
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui) {
        if let Some((action, slot)) = self.capturing {
            let captured = ui.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        repeat: false,
                        ..
                    } => Some(Chord::new(*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some(key) = captured {
                self.capturing = None;
                if key.key != Key::Escape {
                    if let Some(old) = self.controls.assigned(key).filter(|&v| v != action) {
                        self.conflict = Some((action, slot, key, old));
                    } else {
                        self.controls.bind(action, slot, key);
                    }
                }
            }
        }
        ui.add_enabled(
            self.capturing.is_none(),
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Filter actions")
                .desired_width(f32::INFINITY),
        );
        sensitivity(ui, "Camera speed", &mut self.controls.key_speed);
        ui.weak("Click a binding to change it. Use + for a second shortcut. Esc is reserved for cancel.");
        let query = self.search.trim().to_ascii_lowercase();
        for &(action, name, _) in ACTIONS {
            let module = match action {
                Calculate => Some(Builtin::Calculation),
                New | Edit | Undo | Redo | SelectAll | Delete => Some(Builtin::Editor),
                View => Some(Builtin::View),
                _ => None,
            };
            if module.is_some_and(|m| !self.modules.enabled(m)) {
                continue;
            }
            if !name.to_ascii_lowercase().contains(&query) {
                continue;
            }
            let keys = self.controls.bindings.get_mut(&action).unwrap();
            let compact = ui.available_width() < 445.;
            ui.push_id(action as usize, |ui| {
                ui.separator();
                if compact {
                    ui.label(name);
                }
                ui.horizontal_wrapped(|ui| {
                    if !compact {
                        ui.add_sized([174., 24.], egui::Label::new(name));
                    }
                    let mut remove = None;
                    for (i, key) in keys.iter().enumerate() {
                        if ui
                            .add(egui::Button::selectable(
                                self.capturing == Some((action, i)),
                                key.label(true),
                            ))
                            .clicked()
                        {
                            self.capturing = Some((action, i));
                            self.conflict = None;
                        }
                        if ui
                            .small_button("×")
                            .on_hover_text("Remove binding")
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    }
                    if let Some(i) = remove {
                        keys.remove(i);
                        self.capturing = None;
                        self.conflict = None;
                    }
                    if keys.len() < 2
                        && ui
                            .button(if keys.is_empty() { "Set shortcut" } else { "+" })
                            .clicked()
                    {
                        self.capturing = Some((action, keys.len()));
                        self.conflict = None;
                    }
                });
            });
        }
    }
}

fn sensitivity(ui: &mut egui::Ui, name: &str, speed: &mut f32) {
    let width = ui.available_width();
    let label = (width * 0.32).clamp(70., 100.);
    ui.horizontal(|ui| {
        ui.add_sized([label, 24.], egui::Label::new(name));
        ui.spacing_mut().slider_width = (width - label - 84.).clamp(44., 235.);
        if ui
            .add(
                egui::Slider::new(speed, 0.1..=4.)
                    .fixed_decimals(2)
                    .suffix("×"),
            )
            .double_clicked()
        {
            *speed = 1.;
        }
    });
}
