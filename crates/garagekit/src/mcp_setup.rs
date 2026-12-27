//! Configure the bundled stdio server without changing any client settings.
use crate::{icons, theme};
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};

pub(crate) struct Setup {
    pub(super) server: PathBuf,
    build: bool,
    output: Option<PathBuf>,
    allow_fixes: bool,
    copied: bool,
}

impl Setup {
    pub fn new() -> Self {
        let server = std::env::current_exe()
            .map(|path| {
                path.with_file_name(format!("garagekit-mcp{}", std::env::consts::EXE_SUFFIX))
            })
            .unwrap_or_default();
        Self {
            server,
            build: false,
            output: None,
            allow_fixes: false,
            copied: false,
        }
    }

    fn config(&self, root: &Path) -> Result<String, &'static str> {
        if !self.server.is_file() {
            return Err(
                "Keep garagekit-mcp.exe beside GarageKit.exe. Extract both files from the Windows ZIP.",
            );
        }
        let mut args = vec!["--root".to_owned(), root.display().to_string()];
        if self.build {
            let output = self
                .output
                .as_ref()
                .ok_or("Choose a separate output folder for new packs.")?;
            let a = root
                .canonicalize()
                .map_err(|_| "Open the resources folder again.")?;
            let b = output
                .canonicalize()
                .map_err(|_| "Choose an existing output folder.")?;
            if a.starts_with(&b) || b.starts_with(&a) {
                return Err(
                    "Choose separate folders. The output and resources folders cannot contain each other.",
                );
            }
            args.push("--output".to_owned());
            args.push(output.display().to_string());
        }
        if self.allow_fixes {
            args.push("--allow-fixes".to_owned());
        }
        let value = serde_json::json!({"mcpServers":{"garagekit":{"command":self.server.display().to_string(),"args":args}}});
        serde_json::to_string_pretty(&value).map_err(|_| "Could not create the MCP configuration.")
    }

    fn permissions(&mut self, ui: &mut egui::Ui, root: &Path) {
        ui.label("Your client starts GarageKit MCP on this PC. It can scan this folder, inspect cars and conflicts, and preview changes.");
        ui.add_space(6.0);
        ui.label(theme::caption("Resources folder"));
        ui.add(egui::Label::new(theme::tech(root.display().to_string())).wrap());
        ui.label(theme::muted("Scans include resources hidden in the app. Your AI client may send results to its model provider."));
        ui.add_space(10.0);
        ui.label(theme::caption("Optional permissions"));
        if ui
            .checkbox(&mut self.build, "Build packs in a separate folder")
            .changed()
        {
            self.copied = false;
        }
        if self.build {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(icons::label(icons::OPEN_FOLDER, "Choose output folder…"))
                    .clicked()
                    && let Some(folder) = rfd::FileDialog::new()
                        .set_title("Where can the AI client build new packs?")
                        .pick_folder()
                {
                    self.output = Some(folder);
                    self.copied = false;
                }
                if let Some(output) = &self.output {
                    ui.add(egui::Label::new(theme::tech(output.display().to_string())).wrap());
                }
            });
            ui.label(theme::muted("After a preview, the client can create new packs here without asking again. Existing folders stay untouched."));
        }
        if ui
            .checkbox(
                &mut self.allow_fixes,
                "Allow conflict repairs with my confirmation",
            )
            .changed()
        {
            self.copied = false;
        }
        if self.allow_fixes {
            ui.colored_label(theme::pal().warn, "A Windows dialog asks before each edit. Approved changes update the original metadata and create backups.");
        }
        ui.add_space(8.0);
        ui.label("Paste the JSON into your client's MCP settings and reconnect. To change access later, replace or remove that entry.");
    }

    fn footer(&mut self, ui: &mut egui::Ui, root: &Path) -> bool {
        let p = theme::pal();
        let config = self.config(root);
        if let Err(reason) = config.as_ref() {
            ui.colored_label(p.warn, *reason);
        }
        ui.horizontal(|ui| {
            let close = ui.button("Close").clicked();
            if self.copied {
                ui.colored_label(p.good, "Copied");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = icons::label(icons::COPY, "Copy MCP config");
                if let Ok(text) = config {
                    if theme::accent_button(ui, &label).clicked() {
                        ui.ctx().copy_text(text);
                        self.copied = true;
                    }
                } else {
                    ui.add_enabled(false, egui::Button::new(label));
                }
            });
            close
        })
        .inner
    }

    /// Return true when the user dismisses the modal.
    pub fn show(&mut self, ctx: &egui::Context, root: &Path) -> bool {
        let p = theme::pal();
        let modal = egui::Modal::new(egui::Id::unique("mcp_setup")).show(ctx, |ui| {
            egui::Frame::new()
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 80.0).clamp(320.0, 560.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Connect an AI client")
                                .font(theme::semibold(19.0))
                                .color(p.text),
                        );
                        if !self.build && !self.allow_fixes {
                            theme::badge(ui, "Read only", p.good);
                        }
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 178.0).max(180.0))
                        .auto_shrink([false, true])
                        .show(ui, |ui| self.permissions(ui, root));
                    ui.add_space(6.0);
                    self.footer(ui, root)
                })
                .inner
        });
        modal.inner || modal.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_read_only_by_default_and_preserves_windows_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cars [test] à");
        let out = dir.path().join("build output");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&out).unwrap();
        let mut setup = Setup::new();
        setup.server = std::env::current_exe().unwrap();
        let value = |setup: &Setup| {
            let cfg: serde_json::Value =
                serde_json::from_str(&setup.config(&root).unwrap()).unwrap();
            cfg["mcpServers"]["garagekit"].clone()
        };
        assert_eq!(value(&setup)["args"], serde_json::json!(["--root", root]));
        setup.build = true;
        assert!(setup.config(&root).is_err());
        setup.output = Some(root.clone());
        assert!(setup.config(&root).is_err());
        setup.output = Some(out.clone());
        setup.allow_fixes = true;
        assert_eq!(
            value(&setup)["args"],
            serde_json::json!(["--root", root, "--output", out, "--allow-fixes"])
        );
        setup.build = false;
        assert_eq!(
            value(&setup)["args"],
            serde_json::json!(["--root", root, "--allow-fixes"])
        );
    }
}
