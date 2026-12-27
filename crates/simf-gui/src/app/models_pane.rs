//! Models that vendors publish, which SimF does not ship: Get the model… says where one is
//! and takes the file the user downloaded; Add a model file… makes a part of any other.
//! Delete takes one out of the models folder again.
//! What is in a file is `simf_models`'s to read and to check.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Id, RichText};
use simf_models::{Added, Deletion, Installed, KNOWN, KnownModel, ModelFile, Problem, Subcircuit};
use simf_schematic::{PartKind, Rotation};

use super::{SimfApp, has_extension};
use crate::dialog::{Buttons, Pressed};
use crate::editor::Tool;
use crate::{said, theme};

/// The models' folder, and the dialog about one.
#[derive(Debug, Default)]
pub(super) struct ModelsPane {
    folder: Option<PathBuf>,
    /// What is in the folder.
    installed: Vec<Installed>,
    asked: Option<Asked>,
}

/// The dialog that is open.
#[derive(Debug)]
struct Asked {
    about: About,
    /// What went wrong with the last file or name given.
    error: Option<String>,
}

#[derive(Debug)]
enum About {
    /// Where this model is, waiting for the file.
    Get(&'static KnownModel),
    /// A file whose model one of SimF's parts needs, and what must be asked about it.
    Known {
        known: &'static KnownModel,
        model: ModelFile,
        /// The files it would replace.
        replaces: Vec<PathBuf>,
    },
    /// A file to make a part of.
    New(New),
    /// Whether to delete it.
    Delete(Installed, Deletion),
    /// Only the error.
    Refused,
}

#[derive(Debug)]
struct New {
    models: Vec<ModelFile>,
    /// The subcircuit chosen, among those of all the models ([`New::subcircuits`]).
    chosen: usize,
    /// What the part will be called.
    name: String,
    replaces: Vec<PathBuf>,
}

impl New {
    fn subcircuits(&self) -> Vec<(&ModelFile, &Subcircuit)> {
        let read = |m| Some((m, ModelFile::subcircuits(m)?));
        self.models
            .iter()
            .filter_map(read)
            .flat_map(|(m, all)| all.iter().map(move |s| (m, s)))
            .collect()
    }

    /// Chooses the subcircuit `k`, with a name that is free.
    fn choose(&mut self, k: usize, folder: &Path) {
        let (model, subcircuit) = self.subcircuits()[k];
        self.name = simf_models::suggest_name(&model.name, subcircuit, folder);
        self.chosen = k;
        self.replaces.clear();
    }
}

/// The model of SimF's own parts that an error of a run says is missing.
pub(super) fn missing_model(message: &str) -> Option<&'static KnownModel> {
    KNOWN
        .iter()
        .find(|k| message.contains(&format!("cannot find the model file `{}`", k.file)))
}

/// Whether a file dropped on the window is a model, or an archive with some, by its name:
/// some vendors end them in a number (`UA741.301`).
pub(super) fn is_model(path: &Path) -> bool {
    ["zip", "lib", "mod", "sub"]
        .iter()
        .any(|e| has_extension(path, e))
        || path.extension().is_some_and(|e| {
            e.to_string_lossy()
                .starts_with(|c: char| c.is_ascii_digit())
        })
}

/// The names of `paths`, for a question.
fn names(paths: &[PathBuf]) -> String {
    let names: Vec<String> = paths
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| format!("`{}`", n.to_string_lossy()))
        .collect();
    names.join(" and ")
}

/// The pins of `subcircuit`, each with the node it is if that has another name.
fn pins_text(subcircuit: &Subcircuit) -> String {
    let pins = subcircuit.pins.iter().zip(&subcircuit.nodes);
    let pins: Vec<String> = pins
        .map(|(pin, node)| match pin == node {
            true => pin.clone(),
            false => format!("{pin} ({node})"),
        })
        .collect();
    pins.join(", ")
}

/// A paragraph, its names written as code.
pub(super) fn text(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.add(egui::Label::new(said::job(text, &font, color)).wrap());
}

impl SimfApp {
    /// Keeps the user's models in `folder`, and looks for parts and models there after
    /// every other folder.
    pub fn set_models_folder(&mut self, folder: PathBuf) {
        self.models.folder = Some(folder.clone());
        if !self.libraries.contains(&folder) {
            self.libraries.push(folder);
            self.properties = crate::properties::Properties::new(self.libraries.clone());
        }
        self.reload_library();
    }

    /// Opens Get the model… for `known`.
    pub fn get_model(&mut self, known: &'static KnownModel) {
        self.models.asked = Some(Asked {
            about: About::Get(known),
            error: None,
        });
    }

    /// Looks at what is in the models folder.
    pub(super) fn reload_models(&mut self) {
        let folder = self.models.folder.as_deref();
        self.models.installed = folder.map(simf_models::installed).unwrap_or_default();
    }

    /// The model in the models folder that the parts list's component `name`, of the file
    /// `file`, is made of or needs.
    pub(super) fn installed_model(&self, name: &str, file: &str) -> Option<&Installed> {
        self.models
            .installed
            .iter()
            .find(|m| match &m.component_file {
                Some(path) => path == Path::new(file),
                None => m.component.eq_ignore_ascii_case(name),
            })
    }

    /// Asks whether to delete `what` from the models folder.
    pub(super) fn ask_delete_model(&mut self, what: Installed) {
        let folder = self.models.folder.clone().unwrap_or_default();
        let deletion = simf_models::deletion(&what, &folder);
        self.models.asked = Some(Asked {
            about: About::Delete(what, deletion),
            error: None,
        });
    }

    fn delete_model(&mut self, what: Installed, deletion: Deletion) {
        let deleted = simf_models::delete(&deletion.files);
        // Even if not all went.
        self.reload_library();
        if let Err(e) = deleted {
            self.models.asked = Some(Asked {
                about: About::Delete(what, deletion),
                error: Some(e),
            });
            return;
        }
        let placing = |kind: &PartKind| match kind {
            PartKind::Component(c) => c.eq_ignore_ascii_case(&what.component),
            PartKind::Element(_) => false,
        };
        if what.component_file.is_some()
            && matches!(&self.editor.tool, Tool::Place { kind, .. } if placing(kind))
        {
            self.editor.set_tool(Tool::Select);
        }
        self.status = Some(format!("Deleted {}", names(&deletion.files)));
    }

    /// The names of the circuit's parts that are the component `name`.
    fn parts_of(&self, name: &str) -> Vec<String> {
        let is = |kind: &PartKind| matches!(kind, PartKind::Component(c) if c.eq_ignore_ascii_case(name));
        let parts = self.document.schematic().parts.iter();
        parts
            .filter(|p| is(&p.kind))
            .map(|p| p.name.clone())
            .collect()
    }

    /// Whether a dialog about a model is open.
    pub fn model_dialog_open(&self) -> bool {
        self.models.asked.is_some()
    }

    /// Asks for a downloaded file, then [`SimfApp::offer_model`].
    fn choose_model_file(&mut self) {
        let dialog = rfd::FileDialog::new()
            .set_title("The model file, or the ZIP file it came in")
            .add_filter("Any file", &["*"]);
        if let Some(path) = dialog.pick_file() {
            self.offer_model(&path);
        }
    }

    /// Takes the file `path`, which the user downloaded (chosen in a dialog, or dropped on
    /// the window): adds it at once if it is a model of one of SimF's parts, in the version
    /// SimF was tested with; else asks what must be asked.
    pub fn offer_model(&mut self, path: &Path) {
        if self.live.is_some() {
            self.status = Some("Stop Play (Esc) to add a model".into());
            return;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let wanted = match &self.models.asked {
            Some(Asked {
                about: About::Get(known),
                ..
            }) => Some(*known),
            _ => None,
        };
        // Get the model… stays, to give it another file.
        let refuse = |app: &mut Self, why: String| {
            app.models.asked = Some(Asked {
                about: wanted.map_or(About::Refused, About::Get),
                error: Some(format!("`{name}`: {why}")),
            });
        };
        let Some(folder) = self.models.folder.clone() else {
            refuse(self, "SimF has no folder to put it in".into());
            return;
        };
        let mut models = match simf_models::open(path, &folder) {
            Ok(models) => models,
            Err(e) => return refuse(self, e.to_string()),
        };
        // The one asked for, if one was; else the first known.
        let place = models
            .iter()
            .position(|m| m.known().is_some_and(|k| wanted.is_none_or(|w| w == k)));
        if let Some(k) = place
            && let Some(known) = models[k].known()
        {
            let model = models.swap_remove(k);
            if model.is_tested() {
                self.add_known_model(known, model, false);
            } else {
                self.models.asked = Some(Asked {
                    about: About::Known {
                        known,
                        model,
                        replaces: Vec::new(),
                    },
                    error: None,
                });
            }
            return;
        }
        if let Some(wanted) = wanted {
            return refuse(self, format!("there is no `{}` in it", wanted.file));
        }
        let unread: Vec<String> = models
            .iter()
            .filter_map(|m| Some(format!("`{}`: {}", m.name, m.subcircuits.as_ref().err()?)))
            .collect();
        let mut new = New {
            models,
            chosen: 0,
            name: String::new(),
            replaces: Vec::new(),
        };
        if new.subcircuits().is_empty() {
            return refuse(self, unread.join("; "));
        }
        new.choose(0, &folder);
        self.models.asked = Some(Asked {
            about: About::New(new),
            error: (!unread.is_empty()).then(|| unread.join("; ")),
        });
    }

    fn add_known_model(&mut self, known: &'static KnownModel, model: ModelFile, replace: bool) {
        let folder = self.models.folder.clone().unwrap_or_default();
        let tested = model.is_tested();
        let (about, error) = match simf_models::add_known(&model, known, &folder, replace) {
            Ok(_) => {
                let version = if tested {
                    "the version SimF was tested with"
                } else {
                    "another version than SimF was tested with"
                };
                self.model_added(format!("Added `{}`, {version}", known.file));
                return;
            }
            Err(Problem::Exists(replaces)) => (
                About::Known {
                    known,
                    model,
                    replaces,
                },
                None,
            ),
            Err(e) => (About::Get(known), Some(format!("`{}`: {e}", known.file))),
        };
        self.models.asked = Some(Asked { about, error });
    }

    fn add_new_model(&mut self, mut new: New) {
        let folder = self.models.folder.clone().unwrap_or_default();
        let (model, subcircuit) = new.subcircuits()[new.chosen];
        let replace = !new.replaces.is_empty();
        let added = simf_models::add(model, &subcircuit.name, new.name.trim(), &folder, replace);
        let error = match added {
            Ok(Added { component, .. }) => {
                self.model_added(format!(
                    "Added `{component}`: click on the sheet to place it"
                ));
                if self.sheet_shown() {
                    self.editor.set_tool(Tool::Place {
                        kind: PartKind::Component(component),
                        rotation: Rotation::R0,
                        mirror: false,
                    });
                } else {
                    self.status = Some(format!("Added `{component}` to the parts list"));
                }
                return;
            }
            Err(Problem::Exists(replaces)) => {
                new.replaces = replaces;
                None
            }
            Err(e) => Some(e.to_string()),
        };
        self.models.asked = Some(Asked {
            about: About::New(new),
            error,
        });
    }

    /// A model was added: parts that lacked it have it, so what a run said of that is over.
    fn model_added(&mut self, said: String) {
        self.models.asked = None;
        self.reload_library();
        let folder = self.models.folder.clone().unwrap_or_default();
        self.problems
            .retain(|p| missing_model(&p.message).is_none_or(|k| !folder.join(k.file).is_file()));
        self.status = Some(said);
    }

    /// The Place menu's items about models.
    pub(super) fn models_menu(&mut self, ui: &mut egui::Ui) {
        let can = self.live.is_none() && !self.waves_only;
        ui.add_enabled_ui(can, |ui| {
            ui.menu_button("Get a model", |ui| {
                for known in KNOWN {
                    let name = format!("{} ({})", known.part, known.terms.vendor);
                    if ui.button(name).clicked() {
                        self.get_model(known);
                        ui.close();
                    }
                }
            });
            if ui
                .button("Add a model file…")
                .on_hover_text(
                    "Makes a part of a SPICE model you downloaded, or of the ZIP file it came in",
                )
                .clicked()
            {
                ui.close();
                self.choose_model_file();
            }
            let any = !self.models.installed.is_empty();
            let menu = ui.add_enabled_ui(any, |ui| {
                ui.menu_button("Delete a model", |ui| {
                    let mut chosen = None;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for model in &self.models.installed {
                            // Two may have one title.
                            let name = match &model.component_file {
                                Some(_) if model.title != model.component => {
                                    format!("{} ({})…", model.title, model.component)
                                }
                                _ => format!("{}…", model.title),
                            };
                            if ui.button(name).clicked() {
                                chosen = Some(model.clone());
                            }
                        }
                    });
                    if let Some(model) = chosen {
                        self.ask_delete_model(model);
                        ui.close();
                    }
                });
            });
            if !any {
                menu.response
                    .on_disabled_hover_text("You have added no model yet");
            }
        });
        let folder = self.models.folder.as_ref().filter(|f| f.is_dir());
        if ui
            .add_enabled(
                folder.is_some(),
                egui::Button::new("Open the models folder"),
            )
            .on_disabled_hover_text("You have added no model yet")
            .clicked()
        {
            ui.close();
            let program = if cfg!(windows) {
                "explorer"
            } else if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            if let Some(folder) = folder
                && let Err(e) = std::process::Command::new(program).arg(folder).spawn()
            {
                self.status = Some(format!("Cannot open {}: {e}", folder.display()));
            }
        }
    }

    /// The dialog about a model, if one is open.
    pub(super) fn models_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut asked) = self.models.asked.take() else {
            return;
        };
        let folder = self.models.folder.clone().unwrap_or_default();
        let used = match &asked.about {
            About::Delete(what, _) => self.parts_of(&what.component),
            _ => Vec::new(),
        };
        let mut pressed = None;
        let modal = egui::Modal::new(Id::unique("model")).show(ctx, |ui| {
            ui.set_width(460.0);
            let error = asked.error.as_deref();
            pressed = match &mut asked.about {
                About::Get(known) => get_ui(ui, known, error),
                About::Known {
                    known, replaces, ..
                } => known_ui(ui, known, replaces, error),
                About::New(new) => new_ui(ui, new, &folder, error),
                About::Delete(what, deletion) => delete_ui(ui, what, deletion, &used, error),
                About::Refused => {
                    ui.heading("Add a model");
                    error_ui(ui, error);
                    Buttons::close().show(ui).map(|_| Pressed::Cancel)
                }
            };
        });
        if pressed == Some(Pressed::Cancel) || (pressed.is_none() && modal.should_close()) {
            return;
        }
        if pressed != Some(Pressed::Main) {
            self.models.asked = Some(asked);
            return;
        }
        match asked.about {
            About::Get(_) => {
                self.models.asked = Some(asked);
                self.choose_model_file();
            }
            About::Known {
                known,
                model,
                replaces,
            } => self.add_known_model(known, model, !replaces.is_empty()),
            About::New(new) => self.add_new_model(new),
            About::Delete(what, deletion) => self.delete_model(what, deletion),
            About::Refused => {}
        }
    }
}

fn error_ui(ui: &mut egui::Ui, error: Option<&str>) {
    if let Some(error) = error {
        ui.add_space(6.0);
        text(ui, error, theme::of(ui.ctx()).error);
    }
}

fn get_ui(ui: &mut egui::Ui, known: &KnownModel, error: Option<&str>) -> Option<Pressed> {
    let colors = theme::of(ui.ctx());
    let vendor = known.terms.vendor;
    ui.heading(format!("Get the {} model", known.part));
    ui.add_space(4.0);
    text(
        ui,
        &format!(
            "The {} needs `{}`, a model that {vendor} publishes. SimF does not ship vendors' \
             models: you download it, and SimF does the rest.",
            known.part, known.file
        ),
        colors.text,
    );
    ui.add_space(8.0);
    text(
        ui,
        &format!("1. In your browser, download {}.", known.download),
        colors.text,
    );
    // Some links are the file itself.
    let link = if known.link.ends_with(".zip") {
        "Download it in your browser"
    } else {
        "Open the vendor's page"
    };
    if ui.button(link).on_hover_text(known.link).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(known.link));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            RichText::new(format!(
                "{vendor}'s terms, as read on {}: {}.",
                known.terms.read, known.terms.summary
            ))
            .color(colors.weak),
        );
        ui.hyperlink_to("Read them", known.terms.url);
    });
    ui.add_space(8.0);
    text(
        ui,
        "2. Drop the file you downloaded on this window, or choose it. No need to unpack it.",
        colors.text,
    );
    error_ui(ui, error);
    Buttons::new("Choose the file…").show(ui)
}

fn known_ui(
    ui: &mut egui::Ui,
    known: &KnownModel,
    replaces: &[PathBuf],
    error: Option<&str>,
) -> Option<Pressed> {
    let colors = theme::of(ui.ctx());
    ui.heading(format!("Add the {} model?", known.part));
    ui.add_space(4.0);
    let (what, main) = if replaces.is_empty() {
        let what = format!(
            "This `{}` is another version than the one SimF was tested with. Vendors do update \
             their files: add it if you downloaded it from {}.",
            known.file, known.terms.vendor
        );
        (what, "Add")
    } else {
        let what = format!(
            "Your models folder has another {}. Circuits that use it will use the new one.",
            names(replaces)
        );
        (what, "Replace")
    };
    text(ui, &what, colors.text);
    error_ui(ui, error);
    Buttons::new(main).show(ui)
}

fn delete_ui(
    ui: &mut egui::Ui,
    what: &Installed,
    deletion: &Deletion,
    used: &[String],
    error: Option<&str>,
) -> Option<Pressed> {
    let colors = theme::of(ui.ctx());
    ui.heading(format!("Delete the {}?", what.title));
    ui.add_space(4.0);
    text(
        ui,
        &format!(
            "SimF deletes {} from your models folder. Circuits that use it will not run until \
             you add it again, from the file you downloaded.",
            names(&deletion.files)
        ),
        colors.text,
    );
    let users = deletion.users.join("`, `");
    if !users.is_empty() {
        ui.add_space(4.0);
        if what.component_file.is_some() {
            let kept = names(std::slice::from_ref(&what.model));
            text(
                ui,
                &format!("{kept} stays: `{users}` may use it."),
                colors.weak,
            );
        } else {
            text(
                ui,
                &format!("`{users}` may use it too, and will lack it."),
                colors.warn,
            );
        }
    }
    if !deletion.made_with.is_empty() {
        ui.add_space(4.0);
        let made = deletion.made_with.join("`, `");
        text(
            ui,
            &format!("`{made}` is made with it, and will not work without it."),
            colors.warn,
        );
    }
    if !used.is_empty() {
        ui.add_space(4.0);
        text(
            ui,
            &format!("This circuit uses it: `{}`.", used.join("`, `")),
            colors.warn,
        );
    }
    error_ui(ui, error);
    Buttons::new("Delete the model").without_enter().show(ui)
}

fn new_ui(ui: &mut egui::Ui, new: &mut New, folder: &Path, error: Option<&str>) -> Option<Pressed> {
    let colors = theme::of(ui.ctx());
    ui.heading("Add a model");
    ui.add_space(4.0);
    let all: Vec<(String, String)> = new
        .subcircuits()
        .iter()
        .map(|(m, s)| (format!("{} of {}", s.name, m.name), pins_text(s)))
        .collect();
    let mut chosen = new.chosen;
    egui::Grid::new("model").num_columns(2).show(ui, |ui| {
        let label = ui.label("Model").id;
        if all.len() == 1 {
            ui.label(&all[0].0);
        } else {
            let list = egui::ComboBox::from_id_salt("subcircuit")
                .selected_text(&all[chosen].0)
                .width(300.0)
                .truncate()
                .show_ui(ui, |ui| {
                    for (k, (name, _)) in all.iter().enumerate() {
                        ui.selectable_value(&mut chosen, k, name);
                    }
                });
            list.response.labelled_by(label);
        }
        ui.end_row();
        ui.label("Its pins");
        ui.add(egui::Label::new(&all[chosen].1).wrap());
        ui.end_row();
        let label = ui.label("Part's name").id;
        let field = ui.add(egui::TextEdit::singleline(&mut new.name).desired_width(200.0));
        if field.labelled_by(label).changed() {
            new.replaces.clear();
        }
        ui.end_row();
    });
    if chosen != new.chosen {
        new.choose(chosen, folder);
    }
    ui.add_space(4.0);
    let main = if new.replaces.is_empty() {
        text(
            ui,
            "It will be in the parts list under Added models, drawn as a box.",
            colors.weak,
        );
        "Add"
    } else {
        text(
            ui,
            &format!(
                "Your models folder has another {}. Circuits that use it will use the new one.",
                names(&new.replaces)
            ),
            colors.warn,
        );
        "Replace"
    };
    error_ui(ui, error);
    Buttons::new(main).can(!new.name.trim().is_empty()).show(ui)
}
