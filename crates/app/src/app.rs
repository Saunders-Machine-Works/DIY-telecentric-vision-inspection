//! The window: a zoomable live view in the middle, controls and results on the right.
//!
//! Layout follows what worked in the reviewed tools: one image stage, a top bar of the few
//! actions (connect, live, measure), and an inspector with the settings and the results table.
//! A part is measured as its recipe's features (a thread, plain diameters, ...), each in its own
//! scan window on the same image. Nothing here measures anything or decides anything: it builds
//! a `Job`, the camera thread runs it, `judge` decides whether each reading can be believed and
//! what the verdicts are, and this file (with `results`) only shows that. A reading that cannot be believed shows no verdict and no
//! number (unless the user asks to see it, and then it is marked as not trusted).

use crate::drawing::{self, Callout, Found};
use crate::judge::{judge_feature, judge_part, DiameterCriteria};
use crate::placement;
use crate::recipe::{self, catalog, Feature, LimitsIn, Recipe, MAX_FEATURES};
use crate::results::{
    big_chip, call_colour, judgement_block, show_diameter, show_thread, AMBER, GREEN, GREY,
    PART_CHIP, RED,
};
use crate::settings::Settings;
use crate::view::{self, View};
use crate::worker::{
    self, shift_between, Cmd, Event, FeatureJob, Frame8, FullRes, Job, LiveSlot, Measured, Mode,
    Outcome,
};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, Vec2};
use metrology_core::field::FieldMap;
use metrology_core::image::ImageView;
use metrology_core::locate::{self, PartPosition};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

type Px = (f64, f64);

/// Where recipes live, relative to the data folder (beside `captures/`).
const RECIPE_DIR: &str = "recipes";

/// A recipe action that replaces something and so waits for a second click.
#[derive(Clone)]
enum Confirm {
    /// Save the setup over this existing recipe.
    Overwrite(String),
    /// Load this recipe, discarding unsaved edits.
    Load(String),
}

pub struct App {
    cmds: Sender<Cmd>,
    events: Receiver<Event>,
    slot: LiveSlot,
    status: String,
    connected: bool,
    live: bool,
    cal_path: String,
    calibration: Option<Arc<FieldMap>>,
    cal_note: String,
    texture: Option<TextureHandle>,
    /// The frame on screen, kept for the pixel readout and to re-upload with another filter.
    frame: Option<Frame8>,
    /// The texture currently draws pixels as sharp squares (nearest neighbour).
    sharp: bool,
    full_res: FullRes,
    image_size: (usize, usize),
    view: View,
    /// The image stage's rectangle on screen, from the last frame drawn.
    viewport: Rect,
    fit_view: bool,
    /// The view is showing the whole image; it refits when the window is resized.
    fitted: bool,
    /// When a click zoomed in with the zoom box armed: a second click right after it must not
    /// count as a double-click (which would reset the view).
    armed_click_at: f64,
    /// The next left-drag draws a zoom box instead of the scan window.
    zoom_box_armed: bool,
    /// Zoom box being drawn: anchor and current corner, in image pixels.
    zoom_drag: Option<(Vec2, Vec2)>,
    /// The part's features as they stand in the editor (never empty), and the one being edited
    /// (whose scan window a left-drag draws).
    features: Vec<Feature>,
    sel: usize,
    /// Where the part stood when the scan windows were taught, if they follow the part.
    part: Option<PartPosition>,
    /// What the last "Place boxes by size" did, one line per feature (and whether it failed).
    placed: Vec<(String, bool)>,
    /// The drawing's path, the callouts found in it, and the last drawing message (and
    /// whether it reports a failure).
    drawing_path: String,
    drawing: Vec<Found>,
    /// Which callouts are ticked to become features (one per callout).
    drawing_ticked: Vec<bool>,
    drawing_note: String,
    drawing_failed: bool,
    /// Open the drawing section on the next frame (a drawing was just loaded or dropped).
    drawing_reveal: bool,
    show_untrusted: bool,
    /// The recipe last loaded or saved, and its contents then (to show unsaved edits).
    recipe_name: String,
    recipe_saved: Option<Recipe>,
    /// Name typed in the Save box, the recipes on disk, and the last recipe message (and
    /// whether it reports a failure).
    recipe_entry: String,
    recipe_list: Vec<String>,
    recipe_note: String,
    recipe_failed: bool,
    /// A recipe action waiting for the operator to confirm it.
    recipe_confirm: Option<Confirm>,
    /// After a measurement the measured image stays on screen until Live is switched on again.
    hold_image: bool,
    roi_anchor: Option<Vec2>,
    last: Option<Box<Measured>>,
    busy: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (cmd_tx, cmd_rx) = channel();
        let (ev_tx, ev_rx) = channel();
        let slot: LiveSlot = Arc::new(Mutex::new(None));
        let ctx = cc.egui_ctx.clone();
        let full_res: FullRes = Arc::new(AtomicBool::new(false));
        worker::spawn(cmd_rx, ev_tx, slot.clone(), full_res.clone(), move || {
            ctx.request_repaint()
        });
        // Cmd/Ctrl +/- zoom the image, not the whole interface
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let saved = cc
            .storage
            .and_then(|s| s.get_string("settings"))
            .map(|t| Settings::from_text(&t))
            .unwrap_or_default();
        let mut app = App {
            cmds: cmd_tx,
            events: ev_rx,
            slot,
            status: "starting".into(),
            connected: false,
            live: false,
            cal_path: saved.cal_path,
            calibration: None,
            cal_note: String::new(),
            texture: None,
            frame: None,
            sharp: false,
            full_res,
            image_size: (2448, 2048),
            view: View {
                zoom: 0.3,
                center: Vec2::new(1224.0, 1024.0),
            },
            viewport: Rect::from_min_size(Pos2::ZERO, Vec2::splat(1.0)),
            fit_view: true,
            fitted: true,
            armed_click_at: f64::NEG_INFINITY,
            zoom_box_armed: false,
            zoom_drag: None,
            features: Vec::new(),
            sel: 0,
            part: None,
            placed: Vec::new(),
            drawing_path: String::new(),
            drawing: Vec::new(),
            drawing_ticked: Vec::new(),
            drawing_note: String::new(),
            drawing_failed: false,
            drawing_reveal: false,
            show_untrusted: false,
            recipe_entry: String::new(),
            recipe_saved: None,
            recipe_list: recipe::list(Path::new(RECIPE_DIR)),
            recipe_note: String::new(),
            recipe_failed: false,
            recipe_confirm: None,
            recipe_name: String::new(),
            hold_image: false,
            roi_anchor: None,
            last: None,
            busy: false,
        };
        app.apply_recipe(&saved.recipe);
        // the saved setup may have been edited after the recipe was loaded: only call it that
        // recipe again if it still matches the file
        let current = app.recipe();
        match recipe::matching_name(Path::new(RECIPE_DIR), &saved.recipe_name, &current) {
            Some(name) => {
                app.recipe_entry = name.clone();
                (app.recipe_name, app.recipe_saved) = (name, Some(current));
            }
            None if !saved.recipe_name.is_empty() => app.recipe_message(
                format!(
                    "the setup no longer matches recipe {}: load it again or save under a name",
                    saved.recipe_name
                ),
                true,
            ),
            None => {}
        }
        app.load_calibration();
        let _ = app.cmds.send(Cmd::Connect);
        app
    }

    fn settings(&self) -> Settings {
        Settings {
            cal_path: self.cal_path.clone(),
            recipe_name: self.recipe_name.clone(),
            recipe: self.recipe(),
        }
    }

    /// The part setup as it stands in the editor.
    fn recipe(&self) -> Recipe {
        Recipe {
            features: self.features.clone(),
            part: self.part,
        }
    }

    /// Put `r` into the editor, editing its first feature.
    fn apply_recipe(&mut self, r: &Recipe) {
        self.features = r.features.clone();
        self.part = r.part;
        if self.features.is_empty() {
            self.features.push(Feature::default());
        }
        self.sel = 0;
    }

    /// The feature being edited.
    fn feature(&self) -> &Feature {
        &self.features[self.sel]
    }

    fn recipe_message(&mut self, text: String, failed: bool) {
        (self.recipe_note, self.recipe_failed) = (text, failed);
    }

    fn load_recipe(&mut self, name: &str) {
        match recipe::load(Path::new(RECIPE_DIR), name) {
            Ok((name, r)) => {
                self.apply_recipe(&r);
                self.recipe_message(format!("loaded {name}"), false);
                self.recipe_entry = name.clone();
                (self.recipe_name, self.recipe_saved) = (name, Some(r));
            }
            Err(e) => {
                let kept = match self.recipe_name.as_str() {
                    "" => "the setup is unchanged".to_string(),
                    n => format!("still on {n}"),
                };
                self.recipe_message(format!("{e} ({kept})"), true);
            }
        }
    }

    fn save_recipe(&mut self, name: &str) {
        let r = self.recipe();
        match recipe::save(Path::new(RECIPE_DIR), name, &r) {
            Ok(name) => {
                self.recipe_message(format!("saved {name}"), false);
                self.recipe_entry = name.clone();
                (self.recipe_name, self.recipe_saved) = (name, Some(r));
            }
            Err(e) => self.recipe_message(e, true),
        }
        self.recipe_list = recipe::list(Path::new(RECIPE_DIR));
    }

    /// The recipe section: pick one to load it, or type a name and save the setup as it stands.
    /// Overwriting a recipe, or loading one over unsaved edits, asks first.
    fn recipe_panel(&mut self, ui: &mut egui::Ui) {
        let dir = Path::new(RECIPE_DIR);
        let edited = self
            .recipe_saved
            .as_ref()
            .is_some_and(|r| r.features != self.features);
        // while a prompt is open nothing else may change which recipe it is about: a Replace
        // confirmed after loading another recipe would write that one's setup over this one
        let idle = self.recipe_confirm.is_none();
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Recipe");
                let shown = match (self.recipe_name.as_str(), edited) {
                    ("", _) => "none".to_string(),
                    (n, false) => n.to_string(),
                    (n, true) => format!("{n} (edited, not saved)"),
                };
                let mut pick = None;
                egui::ComboBox::from_id_salt("recipe")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for n in &self.recipe_list {
                            if ui.selectable_label(*n == self.recipe_name, n).clicked() {
                                pick = Some(n.clone());
                            }
                        }
                    })
                    .response
                    .on_hover_text(
                        "Load a saved part setup: mode, scan window, tolerance or thread limits",
                    );
                if let Some(n) = pick {
                    if edited {
                        self.recipe_confirm = Some(Confirm::Load(n));
                    } else {
                        self.load_recipe(&n);
                    }
                }
                if ui
                    .button("⟳")
                    .on_hover_text("Re-read the recipes folder")
                    .clicked()
                {
                    self.recipe_list = recipe::list(dir);
                }
            });
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.recipe_entry)
                        .hint_text("part number, e.g. BOLT-1-4-20")
                        .desired_width(220.0),
                );
                let name = self.recipe_entry.trim().to_string();
                if ui
                    .add_enabled(recipe::valid_name(&name), egui::Button::new("Save"))
                    .on_disabled_hover_text("Letters, digits, '.', '-' or '_' only, no spaces")
                    .clicked()
                {
                    // read the folder now: a recipe may have been added since it was last listed
                    match recipe::resolve(dir, &name) {
                        Some(existing) => self.recipe_confirm = Some(Confirm::Overwrite(existing)),
                        None => self.save_recipe(&name),
                    }
                }
            });
        });
        if let Some(c) = self.recipe_confirm.clone() {
            let (question, yes) = match &c {
                Confirm::Overwrite(n) => {
                    (format!("Replace recipe {n} with this setup?"), "Replace")
                }
                Confirm::Load(n) => (
                    format!("Load {n}? The edits to {} are not saved.", self.recipe_name),
                    "Load",
                ),
            };
            egui::Frame::new()
                .stroke(Stroke::new(1.0, AMBER))
                .corner_radius(4.0)
                .inner_margin(6.0)
                .show(ui, |ui| {
                    ui.label(question);
                    ui.horizontal(|ui| {
                        if ui.button(yes).clicked() {
                            self.recipe_confirm = None;
                            match &c {
                                Confirm::Overwrite(n) => self.save_recipe(n),
                                Confirm::Load(n) => self.load_recipe(n),
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.recipe_confirm = None;
                        }
                    });
                });
        }
        if !self.recipe_note.is_empty() {
            let colour = if self.recipe_failed { RED } else { GREEN };
            ui.colored_label(colour, &self.recipe_note);
        }
    }

    /// What the camera thread is asked to measure for each feature.
    fn feature_jobs(&self) -> Vec<FeatureJob> {
        self.features
            .iter()
            .map(|f| FeatureJob {
                mode: if f.thread_mode {
                    Mode::Thread
                } else {
                    Mode::Diameter
                },
                window: f.window(),
                tpi: f.tpi(),
            })
            .collect()
    }

    /// True when `m` was measured with exactly the features and calibration now shown. Any edit
    /// (a tolerance too) asks for a new measurement, so the screen always shows the verdict the
    /// log recorded for it.
    fn is_current(&self, m: &Measured) -> bool {
        m.job.recipe.features == self.features
            && m.job.recipe.part == self.part
            && self
                .calibration
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &m.job.calibration))
    }

    /// How far (rows, columns) the part in the measured image on screen sits from where the
    /// boxes were taught: they are drawn moved by that much. Zero for fixed boxes, a live image,
    /// or a part that was not found.
    fn shown_shift(&self) -> (i64, i64) {
        match (self.part, self.hold_image, self.last.as_deref()) {
            (Some(taught), true, Some(Measured { found: Ok(now), .. })) => {
                shift_between(taught, *now)
            }
            _ => (0, 0),
        }
    }

    /// Make the boxes follow the part, taught from the part in the measured image on screen
    /// (`follow`), or stay fixed. Either way every box stays where it is drawn now.
    fn set_following(&mut self, follow: bool) {
        let shift = self.shown_shift();
        let size = self.image_size;
        for f in &mut self.features {
            // a box the part's move would push off the image stays as taught
            if let Some((rows, cols)) = shifted((f.rows, f.cols), shift, size) {
                (f.rows, f.cols) = (rows, cols);
            }
        }
        let found = self.last.as_deref().and_then(|m| m.found.ok());
        self.part = if follow { found } else { None };
        let note = match self.part {
            Some(p) => format!(
                "the boxes now follow the part: taught with its end at row {} (save the recipe to keep it)",
                p.top_row
            ),
            None => "the boxes now stay where they are drawn".to_string(),
        };
        self.recipe_message(note, false);
    }

    /// Fixed boxes, or boxes that follow the part, and the buttons to switch.
    fn part_position_ui(&mut self, ui: &mut egui::Ui) {
        let found = self
            .last
            .as_deref()
            .filter(|_| self.hold_image)
            .map(|m| m.found);
        let teachable = matches!(found, Some(Ok(_)));
        let why_not = match found {
            None => "Measure a part first: where it stands is taught from the measured image"
                .to_string(),
            Some(Err(e)) => format!("Cannot follow this part: {e}"),
            Some(Ok(_)) => String::new(),
        };
        ui.horizontal_wrapped(|ui| match self.part {
            None => {
                ui.label("Boxes: fixed where drawn.");
                if ui
                    .add_enabled(teachable, egui::Button::new("Follow the part"))
                    .on_hover_text(
                        "Each measurement finds the part's top end and moves every box with it, \
                         so a part set down a little differently is still measured in the right \
                         place. Taught from the measured image on screen: the boxes must sit right \
                         on it.",
                    )
                    .on_disabled_hover_text(&why_not)
                    .clicked()
                {
                    self.set_following(true);
                }
            }
            Some(p) => {
                ui.label(format!(
                    "Boxes: follow the part (taught with its end at row {}).",
                    p.top_row
                ));
                if ui
                    .add_enabled(teachable, egui::Button::new("Teach again"))
                    .on_hover_text(
                        "Teach from the measured image on screen, with the boxes where they are drawn now",
                    )
                    .on_disabled_hover_text(&why_not)
                    .clicked()
                {
                    self.set_following(true);
                }
                if ui
                    .button("Fixed boxes")
                    .on_hover_text("Stop following the part: the boxes stay where they are drawn now")
                    .clicked()
                {
                    self.set_following(false);
                }
            }
        });
    }

    /// The last measurement, if it belongs to the setup now shown.
    fn current(&self) -> Option<&Measured> {
        self.last.as_deref().filter(|m| self.is_current(m))
    }

    fn load_calibration(&mut self) {
        match std::fs::read_to_string(&self.cal_path)
            .map_err(|e| e.to_string())
            .and_then(|t| FieldMap::from_text(&t))
        {
            Ok(map) => {
                let (x0, x1, y0, y1) = map.region();
                self.cal_note = format!(
                    "degree {}, region x {x0:.0} to {x1:.0}, y {y0:.0} to {y1:.0} px",
                    map.degree()
                );
                self.calibration = Some(Arc::new(map));
            }
            Err(e) => {
                self.calibration = None;
                self.cal_note = format!("not loaded: {e}");
            }
        }
    }

    fn start_measure(&mut self) {
        let recipe = self.recipe();
        let refused = measure_refusal(
            self.calibration.is_some(),
            self.connected,
            self.busy,
            &recipe,
        );
        let (Ok(()), Some(cal)) = (refused.clone(), self.calibration.clone()) else {
            if let Err(why) = refused {
                self.status = format!("cannot measure: {why}");
            }
            return;
        };
        self.busy = true;
        self.status = "measuring".into();
        let job = Job {
            features: self.feature_jobs(),
            recipe_name: logged_name(&self.recipe_name, self.recipe_saved.as_ref(), &recipe),
            recipe,
            calibration: cal,
        };
        let _ = self.cmds.send(Cmd::Measure(job));
    }

    fn set_frame(&mut self, ctx: &egui::Context, f: Frame8) {
        // coordinates everywhere are full-image pixels; a half-size live frame is drawn stretched
        self.image_size = (f.width * f.scale, f.height * f.scale);
        self.frame = Some(f);
        self.upload(ctx);
    }

    /// Send the frame on screen to the GPU with the filter the current zoom calls for.
    fn upload(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.frame else { return };
        let img = egui::ColorImage::from_gray([f.width, f.height], &f.pixels);
        let options = texture_options(self.sharp);
        match &mut self.texture {
            Some(t) => t.set(img, options),
            None => self.texture = Some(ctx.load_texture("view", img, options)),
        }
    }

    fn image_vec(&self) -> Vec2 {
        Vec2::new(self.image_size.0 as f32, self.image_size.1 as f32)
    }

    /// Where keyboard and button zooms centre: the pointer if it is over the image, else the
    /// middle of the view.
    fn zoom_anchor(&self, ctx: &egui::Context) -> Pos2 {
        ctx.pointer_hover_pos()
            .filter(|p| self.viewport.contains(*p))
            .unwrap_or(self.viewport.center())
    }

    fn zoom_step(&mut self, ctx: &egui::Context, up: bool, anchor: Pos2) {
        let ppp = ctx.pixels_per_point();
        let image = self.image_vec();
        let lim = view::limits(self.viewport.size(), image, ppp);
        let z = view::step(self.view.zoom, ppp, up);
        self.view.zoom_to(self.viewport, image, anchor, z, lim);
    }

    fn zoom_one_to_one(&mut self, ctx: &egui::Context, anchor: Pos2) {
        let ppp = ctx.pixels_per_point();
        let image = self.image_vec();
        let lim = view::limits(self.viewport.size(), image, ppp);
        self.view
            .zoom_to(self.viewport, image, anchor, 1.0 / ppp, lim);
    }

    fn set_zoom_box(&mut self, armed: bool) {
        self.zoom_box_armed = armed;
        self.zoom_drag = None;
    }

    /// The row of zoom controls above the image.
    fn zoom_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let centre = self.viewport.center();
        ui.horizontal(|ui| {
            let small = Vec2::new(28.0, 22.0);
            if ui
                .add(egui::Button::new(RichText::new("-").size(16.0)).min_size(small))
                .on_hover_text("Zoom out  ( - )")
                .clicked()
            {
                self.zoom_step(&ctx, false, centre);
            }
            let pct = view::percent(self.view.zoom, ppp);
            let pct_text = if pct < 10.0 {
                format!("{pct:.1} %")
            } else {
                format!("{pct:.0} %")
            };
            ui.add_sized(Vec2::new(56.0, 22.0), egui::Label::new(pct_text))
                .on_hover_text("100 % = one sensor pixel per screen pixel");
            if ui
                .add(egui::Button::new(RichText::new("+").size(16.0)).min_size(small))
                .on_hover_text("Zoom in  ( + )")
                .clicked()
            {
                self.zoom_step(&ctx, true, centre);
            }
            if ui
                .button("1:1")
                .on_hover_text("One sensor pixel per screen pixel  ( 1 )")
                .clicked()
            {
                self.zoom_one_to_one(&ctx, centre);
            }
            if ui
                .button("Reset")
                .on_hover_text("Fit the whole image  ( 0, or double-click the image )")
                .clicked()
            {
                self.fit_view = true;
            }
            let mut armed = self.zoom_box_armed;
            if ui
                .toggle_value(&mut armed, "Zoom to box (Z)")
                .on_hover_text(
                    "Then drag a box on the image to fill the view with it. Esc cancels.",
                )
                .changed()
            {
                self.set_zoom_box(armed);
            }
            ui.separator();
            let detail = if view::pixel_grid(self.view.zoom, ppp) {
                "sensor pixels outlined"
            } else if view::sharp_pixels(self.view.zoom, ppp) {
                "sensor pixels shown sharp"
            } else {
                ""
            };
            ui.label(RichText::new(detail).color(Color32::GRAY));
        });
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        loop {
            let ev = match self.events.try_recv() {
                Ok(ev) => ev,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.status = "the camera thread stopped: restart the app".into();
                    (self.connected, self.live, self.busy) = (false, false, false);
                    break;
                }
            };
            match ev {
                Event::Status(s) => self.status = s,
                Event::Connected(c) => {
                    self.connected = c;
                    if !c {
                        self.live = false;
                        self.busy = false;
                    }
                }
                Event::LiveStopped => self.live = false,
                Event::FrameReady => {
                    let frame = self.slot.lock().ok().and_then(|mut s| s.take());
                    if let Some(f) = frame.filter(|_| !self.hold_image) {
                        self.set_frame(ctx, f);
                    }
                }
                Event::Measured(m, f) => {
                    self.set_frame(ctx, f);
                    self.status = format!(
                        "measured in {:.2} s (grab {:.2} s, compute {:.2} s)",
                        (m.grab + m.compute).as_secs_f64(),
                        m.grab.as_secs_f64(),
                        m.compute.as_secs_f64()
                    );
                    // the measured image stays on screen: stop the live stream so the button
                    // does not claim a stream that is being discarded
                    self.hold_image = true;
                    if self.live {
                        self.live = false;
                        let _ = self.cmds.send(Cmd::Live(false));
                    }
                    self.log_measurement(&m);
                    self.last = Some(m);
                    self.busy = false;
                }
                Event::MeasureFailed(why) => {
                    self.status = format!("measurement failed: {why}");
                    self.busy = false;
                }
            }
        }
    }

    /// One line per measurement in `measurements.csv`, with the verdict as it stood.
    /// The measurement's rows in `measurements.csv`, judged against the recipe it was taken
    /// with.
    fn log_measurement(&mut self, m: &Measured) {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let rows = crate::log::part_rows(id, &m.job.recipe_name, &m.job.recipe, &m.outcomes);
        match crate::log::append(Path::new("measurements.csv"), &rows) {
            Ok(None) => {}
            Ok(Some(old)) => {
                self.status = format!(
                    "measurements.csv has new columns: the old file was kept as {}",
                    old.display()
                );
            }
            Err(e) => self.status = format!("could not write measurements.csv: {e}"),
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Thread Vision");
            ui.separator();
            if self.connected {
                if ui.button("Disconnect").clicked() {
                    let _ = self.cmds.send(Cmd::Disconnect);
                }
            } else if ui.button("Connect camera").clicked() {
                let _ = self.cmds.send(Cmd::Connect);
            }
            let live_label = if self.live { "Live: on" } else { "Live: off" };
            if ui
                .add_enabled(self.connected, egui::Button::new(live_label))
                .clicked()
            {
                self.live = !self.live;
                if self.live {
                    self.hold_image = false;
                }
                let _ = self.cmds.send(Cmd::Live(self.live));
            }
            let measure = egui::Button::new(RichText::new("Measure (M)").strong().size(18.0))
                .min_size(Vec2::new(150.0, 30.0));
            let name_problem = self.recipe().name_problem();
            let resp = ui.add_enabled(
                self.connected && !self.busy && name_problem.is_none(),
                measure,
            );
            let resp = match &name_problem {
                Some(why) => resp.on_disabled_hover_text(format!("Fix the features first: {why}")),
                None => resp,
            };
            if resp.clicked() {
                self.start_measure();
            }
            ui.separator();
            if self.calibration.is_none() {
                ui.colored_label(RED, "no calibration loaded");
                ui.separator();
            }
            ui.label(&self.status);
        });
    }

    fn stage(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let resized = self.viewport.size() != rect.size();
        self.viewport = rect;
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let image = self.image_vec();
        let lim = view::limits(rect.size(), image, ppp);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(18));
        let now = ctx.input(|i| i.time);
        let double_click =
            resp.double_clicked() && !self.zoom_box_armed && now - self.armed_click_at > 0.6;
        if self.fit_view || double_click || (self.fitted && resized) {
            self.view = View::fit(rect.size(), image);
            self.fit_view = false;
        }

        // Trackpad: pinch zooms, two-finger scroll pans. Mouse wheel zooms. Both zoom about the
        // pointer. Cmd/Ctrl-scroll arrives as a zoom too (egui folds it into zoom_delta).
        if resp.hovered() {
            let anchor = resp.hover_pos().unwrap_or(rect.center());
            let (pinch, pan, notches) = ui.input(|i| {
                let (mut pan, mut notches) = (Vec2::ZERO, 0.0f32);
                for e in &i.events {
                    let egui::Event::MouseWheel {
                        unit,
                        delta,
                        source,
                        modifiers,
                        ..
                    } = e
                    else {
                        continue;
                    };
                    if modifiers.command || modifiers.ctrl {
                        continue; // egui turns these into zoom_delta
                    }
                    match source {
                        egui::MouseWheelSource::Trackpad | egui::MouseWheelSource::Momentum => {
                            pan += *delta
                        }
                        _ => {
                            notches += match unit {
                                egui::MouseWheelUnit::Line => delta.y,
                                egui::MouseWheelUnit::Point => delta.y / 50.0,
                                egui::MouseWheelUnit::Page => delta.y * 10.0,
                            }
                        }
                    }
                }
                (i.zoom_delta(), pan, notches)
            });
            if pinch != 1.0 {
                self.view.zoom_about(rect, image, anchor, pinch, lim);
            }
            if pan != Vec2::ZERO {
                self.view.pan_by(pan, image);
            }
            if notches != 0.0 {
                self.view
                    .zoom_about(rect, image, anchor, 1.2f32.powf(notches), lim);
            }
        }
        if resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
        {
            self.view.pan_by(resp.drag_delta(), image);
        }

        // Left button: a zoom box when armed, otherwise the scan window.
        let to_img = |v: View, p: Pos2| v.to_image(rect, p).clamp(Vec2::ZERO, image);
        if resp.drag_started_by(egui::PointerButton::Primary) {
            // where the button went down, not where the drag threshold was crossed
            let origin = ctx.input(|i| i.pointer.press_origin());
            if let Some(p) = origin.or(resp.interact_pointer_pos()) {
                let a = to_img(self.view, p);
                if self.zoom_box_armed {
                    self.zoom_drag = Some((a, a));
                } else if self.part.is_some() && !self.hold_image {
                    // where the part is in a live image is not known: a box drawn there could
                    // not be kept relative to the part
                    self.status = "the boxes follow the part: press Measure, then draw them on the measured image".into();
                } else {
                    self.roi_anchor = Some(a);
                }
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = resp.interact_pointer_pos() {
                let img = to_img(self.view, p);
                if let Some((a, _)) = self.zoom_drag {
                    self.zoom_drag = Some((a, img));
                } else if let Some(a) = self.roi_anchor {
                    let (x0, x1, y0, y1) = (
                        a.x.min(img.x),
                        a.x.max(img.x),
                        a.y.min(img.y),
                        a.y.max(img.y),
                    );
                    if x1 - x0 >= 20.0 && y1 - y0 >= 20.0 {
                        // drawn on the part as it sits now: kept as where it was taught
                        let (dy, dx) = self.shown_shift();
                        let drawn = ((y0 as usize, y1 as usize), (x0 as usize, x1 as usize));
                        match shifted(drawn, (-dy, -dx), self.image_size) {
                            Some((rows, cols)) => {
                                let f = &mut self.features[self.sel];
                                (f.rows, f.cols) = (rows, cols);
                            }
                            None => {
                                self.status = "that box would leave the image where the boxes were taught: draw it further from the edge".into();
                            }
                        }
                    }
                }
            }
        }
        if resp.drag_stopped() {
            if let Some((a, b)) = self.zoom_drag.take() {
                let on_screen = (b - a).abs() * self.view.zoom;
                if on_screen.x >= 8.0 && on_screen.y >= 8.0 {
                    self.view = View::boxed(rect, image, a, b, lim);
                }
                self.zoom_box_armed = false;
            }
            self.roi_anchor = None;
        }
        // a click (no drag) while armed zooms one step in at that point
        if self.zoom_box_armed && resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                self.zoom_step(&ctx, true, p);
            }
            self.set_zoom_box(false);
            self.armed_click_at = now;
        }
        if resp.hovered() {
            let icon = if self.zoom_box_armed {
                egui::CursorIcon::ZoomIn
            } else if resp.dragged_by(egui::PointerButton::Secondary) {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Crosshair
            };
            ctx.set_cursor_icon(icon);
        }

        // Detail follows the zoom: full-resolution live frames once a half-size frame would be
        // magnified, sharp sensor pixels past 2 screen pixels each, a pixel grid past 12.
        let full_now = self.full_res.load(Ordering::Relaxed);
        self.full_res.store(
            view::wants_full_res(self.view.zoom, ppp, full_now),
            Ordering::Relaxed,
        );
        self.fitted = self.view == View::fit(rect.size(), image);
        let sharp = view::sharp_pixels(self.view.zoom, ppp);
        if sharp != self.sharp {
            self.sharp = sharp;
            self.upload(&ctx);
        }

        let v = self.view;
        let to_screen = |x: f64, y: f64| v.to_screen(rect, Vec2::new(x as f32, y as f32));
        if let Some(tex) = &self.texture {
            let image_rect = v.image_rect(rect, image);
            painter.image(
                tex.id(),
                image_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            if view::pixel_grid(v.zoom, ppp) {
                // pixel borders lie half way between pixel centres
                let lo = (v.to_image(rect, rect.min) + Vec2::splat(0.5))
                    .floor()
                    .max(Vec2::ZERO)
                    - Vec2::splat(0.5);
                let hi = (v.to_image(rect, rect.max) + Vec2::splat(0.5))
                    .ceil()
                    .min(image)
                    - Vec2::splat(0.5);
                let grid = Stroke::new(
                    1.0 / ppp,
                    Color32::from_rgba_unmultiplied(128, 128, 128, 90),
                );
                let mut x = lo.x;
                while x <= hi.x {
                    painter.line_segment(
                        [
                            v.to_screen(rect, Vec2::new(x, lo.y)),
                            v.to_screen(rect, Vec2::new(x, hi.y)),
                        ],
                        grid,
                    );
                    x += 1.0;
                }
                let mut y = lo.y;
                while y <= hi.y {
                    painter.line_segment(
                        [
                            v.to_screen(rect, Vec2::new(lo.x, y)),
                            v.to_screen(rect, Vec2::new(hi.x, y)),
                        ],
                        grid,
                    );
                    y += 1.0;
                }
            }
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "no image yet: connect the camera and press Live or Measure",
                egui::FontId::proportional(16.0),
                Color32::GRAY,
            );
        }
        // every feature's scan window, the one being edited brighter, each with its name; moved
        // with the part in a measured image when the boxes follow it
        let shift = self.shown_shift();
        for (i, f) in self.features.iter().enumerate() {
            // a box moved off the image is not drawn: that measurement says PART_MISPLACED
            let Some((rows, cols)) = shifted((f.rows, f.cols), shift, self.image_size) else {
                continue;
            };
            let roi = Rect::from_two_pos(
                to_screen(cols.0 as f64, rows.0 as f64),
                to_screen(cols.1 as f64, rows.1 as f64),
            );
            let (width, colour) = if i == self.sel {
                (2.0, Color32::from_rgb(230, 200, 40))
            } else {
                (1.0, Color32::from_rgb(150, 135, 70))
            };
            painter.rect_stroke(
                roi,
                0.0,
                Stroke::new(width, colour),
                egui::StrokeKind::Inside,
            );
            text_on_plate(
                &painter,
                roi.left_top() + Vec2::new(3.0, 3.0),
                egui::Align2::LEFT_TOP,
                &f.name,
                egui::FontId::proportional(13.0),
                colour,
            );
        }
        // the selected feature's measured edges, only while they belong to the windows drawn
        if let Some(m) = self.current() {
            if let Some(o) = m.outcomes.get(self.sel) {
                let (left, right): (&[Px], &[Px]) = match o {
                    Outcome::Diameter(Ok(d)) => (&d.left_px, &d.right_px),
                    Outcome::Thread(Ok(t)) => (&t.scan.left_px, &t.scan.right_px),
                    _ => (&[], &[]),
                };
                let step = (left.len() / 120).max(1);
                for (l, r) in left.iter().step_by(step).zip(right.iter().step_by(step)) {
                    painter.circle_filled(
                        to_screen(l.0, l.1),
                        1.8,
                        Color32::from_rgb(60, 220, 255),
                    );
                    painter.circle_filled(
                        to_screen(r.0, r.1),
                        1.8,
                        Color32::from_rgb(255, 150, 60),
                    );
                }
            }
        }
        // the zoom box being drawn
        if let Some((a, b)) = self.zoom_drag {
            let r = Rect::from_two_pos(v.to_screen(rect, a), v.to_screen(rect, b));
            painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(80, 180, 255, 30));
            painter.rect_stroke(
                r,
                0.0,
                Stroke::new(1.5, Color32::from_rgb(80, 180, 255)),
                egui::StrokeKind::Inside,
            );
        }

        let hint = if self.zoom_box_armed {
            "drag a box to zoom to it    click: zoom in one step    Esc: cancel"
        } else {
            "drag: scan window of the selected feature    pinch or wheel: zoom    two-finger scroll or right-drag: pan    double-click: fit"
        };
        let hint_color = if self.zoom_box_armed {
            Color32::from_rgb(80, 180, 255)
        } else {
            Color32::from_gray(150)
        };
        text_on_plate(
            &painter,
            rect.left_bottom() + Vec2::new(8.0, -8.0),
            egui::Align2::LEFT_BOTTOM,
            hint,
            egui::FontId::proportional(12.0),
            hint_color,
        );
        // pixel readout under the pointer
        if let (Some(p), Some(f)) = (resp.hover_pos(), &self.frame) {
            if let Some((x, y)) = view::pixel_at(v.to_image(rect, p), image) {
                let gray = f
                    .pixels
                    .get((y / f.scale) * f.width + x / f.scale)
                    .copied()
                    .unwrap_or(0);
                // a half-size live frame holds 2 x 2 means, not this pixel's own value
                let gray = if f.scale == 1 {
                    format!("gray {gray}")
                } else {
                    format!("gray ~{gray} (2x2)")
                };
                text_on_plate(
                    &painter,
                    rect.right_bottom() + Vec2::new(-8.0, -8.0),
                    egui::Align2::RIGHT_BOTTOM,
                    &format!("x {x}   y {y}   {gray}"),
                    egui::FontId::monospace(12.0),
                    Color32::from_gray(225),
                );
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        self.recipe_panel(ui);
        ui.separator();
        self.features_panel(ui);
        ui.separator();
        self.drawing_panel(ui);
        ui.separator();
        self.feature_editor(ui);
        ui.separator();
        ui.collapsing("Calibration", |ui| {
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.cal_path);
                if ui.button("Load").clicked() {
                    self.load_calibration();
                }
            });
            ui.label(&self.cal_note);
        });
    }

    /// The part's verdict and its features, each with its own verdict: click one to edit it.
    fn features_panel(&mut self, ui: &mut egui::Ui) {
        let part = self
            .current()
            .map(|m| judge_part(&m.outcomes, &self.features));
        // with one feature its own chip below says the same
        if let (Some(p), true) = (&part, self.features.len() > 1) {
            let names: Vec<&str> = p
                .deciding()
                .into_iter()
                .map(|i| self.features[i].name.as_str())
                .collect();
            let text = match names.as_slice() {
                [] => format!("PART {}", p.call.label()),
                n => format!("PART {}: {}", p.call.label(), n.join(", ")),
            };
            big_chip(ui, &text, call_colour(p.call), PART_CHIP);
        } else if part.is_none() && self.last.is_some() {
            ui.colored_label(
                AMBER,
                "The setup changed since the last measurement. Press Measure.",
            );
        }
        ui.strong("Features");
        let mut pick = None;
        egui::Grid::new("features").striped(true).show(ui, |ui| {
            for (i, f) in self.features.iter().enumerate() {
                if ui.selectable_label(i == self.sel, &f.name).clicked() {
                    pick = Some(i);
                }
                ui.label(if f.thread_mode {
                    format!("thread {}", f.thread_size)
                } else {
                    format!("diameter {:.4} in", f.nominal_in)
                });
                match part.as_ref().and_then(|p| p.features.get(i)) {
                    Some(j) => ui.colored_label(call_colour(j.call), j.call.label()),
                    None => ui.label(""),
                };
                ui.end_row();
            }
        });
        if let Some(i) = pick {
            if i != self.sel {
                // "show anyway" was asked for one feature's untrusted reading, not every one
                self.show_untrusted = false;
            }
            self.sel = i;
        }
        ui.horizontal(|ui| {
            let room = self.features.len() < MAX_FEATURES;
            let add_diameter = ui.add_enabled(room, egui::Button::new("+ Diameter"));
            let add_thread = ui.add_enabled(room, egui::Button::new("+ Thread"));
            if add_diameter.clicked() || add_thread.clicked() {
                // the new feature starts on the selected one's window, where it can be seen
                let mut f = Feature {
                    name: next_feature_name(&self.features),
                    thread_mode: add_thread.clicked(),
                    ..self.feature().clone()
                };
                if !f.thread_mode {
                    f.apply_tolerance = false;
                }
                f.rows = offset_window(f.rows, self.image_size.1);
                f.cols = offset_window(f.cols, self.image_size.0);
                self.recipe_message(
                    format!(
                        "added {}: drag on the image to place its scan window",
                        f.name
                    ),
                    false,
                );
                self.features.push(f);
                self.sel = self.features.len() - 1;
                self.show_untrusted = false;
            }
            let removable = self.features.len() > 1;
            if ui
                .add_enabled(
                    removable,
                    egui::Button::new(format!("Remove {}", self.feature().name)),
                )
                .on_disabled_hover_text("A part needs at least one feature")
                .clicked()
            {
                self.features.remove(self.sel);
                self.sel = self.sel.min(self.features.len() - 1);
            }
        });
        self.part_position_ui(ui);
        let measured = self.hold_image
            && self.calibration.is_some()
            && self.frame.as_ref().is_some_and(|f| f.scale == 1);
        if ui
            .add_enabled(measured, egui::Button::new("Place boxes by size"))
            .on_hover_text(
                "Finds the plain diameters and threads of the part in the measured image on screen and puts each feature's box on the one of its size. Check each box on the image before measuring.",
            )
            .on_disabled_hover_text(
                "Measure a part first (with the calibration loaded): the boxes are placed on the measured image",
            )
            .clicked()
        {
            self.place_by_size();
        }
        for (line, failed) in &self.placed {
            ui.colored_label(if *failed { RED } else { GREEN }, line);
        }
    }

    /// Put every feature's box on the section of the measured part whose size matches its
    /// tolerance or thread; a feature with no match keeps its box, and says why.
    fn place_by_size(&mut self) {
        let (Some(frame), Some(cal)) = (self.frame.as_ref(), self.calibration.clone()) else {
            return;
        };
        // boxes that follow the part are kept relative to where it was taught: that needs the
        // part's position in this image
        if self.part.is_some() {
            if let Some(Err(e)) = self.last.as_deref().map(|m| m.found) {
                self.placed = vec![(
                    format!("cannot place boxes that follow the part: {e}"),
                    true,
                )];
                return;
            }
        }
        let pixels: Vec<f32> = frame.pixels.iter().map(|&p| f32::from(p)).collect();
        let Some(img) = ImageView::new(frame.width, frame.height, &pixels) else {
            return;
        };
        let to_mm = |x: f64, y: f64| cal.to_mm(x, y);
        let sections = locate::sections(&img, &to_mm, (0, frame.height));
        // boxes are found where the part sits in this image, and kept as where they were taught
        let (dy, dx) = self.shown_shift();
        let size = self.image_size;
        self.placed = self
            .features
            .iter_mut()
            .map(|f| match placement::place(f, &sections) {
                Ok((w, note)) => match shifted((w.rows, w.cols), (-dy, -dx), size) {
                    Some((rows, cols)) => {
                        (f.rows, f.cols) = (rows, cols);
                        (note, false)
                    }
                    None => (
                        format!(
                            "{}: its box would leave the image where the boxes were taught",
                            f.name
                        ),
                        true,
                    ),
                },
                Err(why) => (why, true),
            })
            .collect();
        if sections.is_empty() {
            self.placed.insert(
                0,
                (
                    "no part found inside the calibrated region of the image".into(),
                    true,
                ),
            );
        }
    }

    fn load_drawing(&mut self) {
        self.drawing_reveal = true;
        let path = std::path::PathBuf::from(pasted_path(&self.drawing_path));
        match drawing::pdf_text(&path) {
            Ok(text) => {
                self.drawing = drawing::callouts(&text);
                self.drawing_ticked = vec![false; self.drawing.len()];
                (self.drawing_note, self.drawing_failed) = match self.drawing.len() {
                    0 => (
                        "No tolerances found. The PDF may hold its text as lines (a scan, or fonts exported as geometry): export it again with text kept as text.".into(),
                        true,
                    ),
                    n => (
                        format!("{n} callouts found: tick the ones to check and add them as features, or use one for the selected feature"),
                        false,
                    ),
                };
            }
            Err(e) => {
                self.drawing.clear();
                self.drawing_ticked.clear();
                (self.drawing_note, self.drawing_failed) = (e, true);
            }
        }
    }

    /// Tolerances from a drawing: load a CAD PDF, then tick the callouts to check and add them
    /// as features, or use one for the selected feature. Nothing is applied until the operator
    /// picks it.
    fn drawing_panel(&mut self, ui: &mut egui::Ui) {
        let mut pick: Option<usize> = None;
        let mut add = false;
        let reveal = std::mem::take(&mut self.drawing_reveal);
        egui::CollapsingHeader::new("Drawing: take tolerances from a PDF")
            .open(reveal.then_some(true))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let edited = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.drawing_path)
                                .hint_text("drop a PDF on the window or paste its path")
                                .desired_width(220.0),
                        )
                        .changed();
                    // an old failure no longer applies to a path being edited
                    if edited && self.drawing_failed {
                        self.drawing_note.clear();
                    }
                    if ui.button("Load").clicked() {
                        self.load_drawing();
                    }
                    if ui
                        .add_enabled(!self.drawing_path.is_empty(), egui::Button::new("Clear"))
                        .on_hover_text("Empty the path box")
                        .clicked()
                    {
                        self.drawing_path.clear();
                        if self.drawing_failed {
                            self.drawing_note.clear();
                        }
                    }
                });
                if !self.drawing_note.is_empty() {
                    let colour = if self.drawing_failed { RED } else { GREEN };
                    ui.colored_label(colour, &self.drawing_note);
                }
                let f = &self.features[self.sel];
                let ticked = self.drawing_ticked.iter().filter(|&&t| t).count();
                egui::ScrollArea::vertical()
                    .id_salt("callouts")
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for (i, (found, tick)) in self
                            .drawing
                            .iter()
                            .zip(&mut self.drawing_ticked)
                            .enumerate()
                        {
                            let usable = !matches!(found.callout, Callout::UnsupportedThread);
                            let is_thread = matches!(found.callout, Callout::Thread { .. });
                            ui.horizontal_wrapped(|ui| {
                                ui.add_enabled(usable, egui::Checkbox::without_text(tick))
                                    .on_hover_text("Tick to measure this: add it as a feature")
                                    .on_disabled_hover_text(
                                        "The app has no limits for this thread",
                                    );
                                ui.label(RichText::new(&found.text).monospace().strong());
                                ui.label(RichText::new(found.callout.kind()).small().color(GREY));
                            });
                            ui.horizontal(|ui| {
                                let fits = usable && is_thread == f.thread_mode;
                                if ui
                                    .add_enabled(
                                        fits,
                                        egui::Button::new(format!("Use for {}", f.name)),
                                    )
                                    .on_disabled_hover_text(if !usable {
                                        "The app has no limits for this thread"
                                    } else if is_thread {
                                        "Select a thread feature first"
                                    } else {
                                        "Select a diameter feature first"
                                    })
                                    .clicked()
                                {
                                    pick = Some(i);
                                }
                            });
                            ui.add_space(4.0);
                        }
                    });
                if !self.drawing.is_empty() {
                    let label = match ticked {
                        1 => "Add 1 ticked as a feature".to_string(),
                        n => format!("Add {n} ticked as features"),
                    };
                    let full = self.features.len() >= MAX_FEATURES
                        && self.features != [Feature::default()];
                    add = ui
                        .add_enabled(ticked > 0 && !full, egui::Button::new(label))
                        .on_disabled_hover_text(if full {
                            format!("A part has at most {MAX_FEATURES} features: remove one first")
                        } else {
                            "Tick the tolerances to measure first".to_string()
                        })
                        .clicked();
                }
            });
        if add {
            let picked: Vec<Found> = self
                .drawing
                .iter()
                .zip(&self.drawing_ticked)
                .filter(|(_, &t)| t)
                .map(|(f, _)| f.clone())
                .collect();
            let (features, note) =
                add_from_drawing(&self.features, &picked, self.sel, self.image_size);
            if features != self.features {
                self.sel = features.len() - 1;
                self.features = features;
                self.show_untrusted = false;
                self.drawing_ticked.iter_mut().for_each(|t| *t = false);
            }
            (self.drawing_note, self.drawing_failed) = note;
            return;
        }
        let Some(i) = pick else { return };
        let callout = self.drawing[i].callout.clone();
        let sel = self.sel;
        match drawing::apply(&callout, &mut self.features[sel]) {
            Ok(note) => (self.drawing_note, self.drawing_failed) = (note, false),
            Err(e) => (self.drawing_note, self.drawing_failed) = (e, true),
        }
    }

    /// The selected feature: its name, type, scan window, tolerance or thread, and its result.
    fn feature_editor(&mut self, ui: &mut egui::Ui) {
        let sel = self.sel;
        let clash = self
            .features
            .iter()
            .enumerate()
            .any(|(i, g)| i != sel && g.name.eq_ignore_ascii_case(&self.features[sel].name));
        let (iw, ih) = self.image_size;
        let f = &mut self.features[sel];
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(140.0));
            ui.selectable_value(&mut f.thread_mode, false, "Diameter");
            ui.selectable_value(&mut f.thread_mode, true, "Thread");
        });
        if !recipe::valid_name(&f.name) {
            ui.colored_label(
                RED,
                "Name: letters, digits, '.', '-' or '_' only, no spaces",
            );
        } else if clash {
            ui.colored_label(RED, "Another feature already has this name");
        }
        ui.horizontal(|ui| {
            ui.label("scan rows");
            ui.add(egui::DragValue::new(&mut f.rows.0).range(0..=ih));
            ui.add(egui::DragValue::new(&mut f.rows.1).range(0..=ih));
            ui.label("columns");
            ui.add(egui::DragValue::new(&mut f.cols.0).range(0..=iw));
            ui.add(egui::DragValue::new(&mut f.cols.1).range(0..=iw));
        });
        ui.separator();
        if f.thread_mode {
            self.thread_panel(ui);
        } else {
            self.diameter_panel(ui);
        }
    }

    /// The selected feature's measurement and its judgement, or why there is none.
    fn current_result(&self, ui: &mut egui::Ui, hint: &str) -> Option<&Outcome> {
        match &self.last {
            None => {
                ui.label(hint);
                None
            }
            Some(m) if !self.is_current(m) => {
                ui.colored_label(
                    AMBER,
                    "The features or the calibration changed since the last measurement. Press Measure.",
                );
                None
            }
            Some(m) => m.outcomes.get(self.sel),
        }
    }

    fn diameter_panel(&mut self, ui: &mut egui::Ui) {
        let f = &mut self.features[self.sel];
        ui.checkbox(&mut f.apply_tolerance, "Apply tolerance (PASS / FAIL)");
        ui.add_enabled_ui(f.apply_tolerance, |ui| tolerance_fields(ui, f));
        ui.separator();
        let secs = self
            .last
            .as_ref()
            .map_or(0.0, |m| (m.grab + m.compute).as_secs_f64());
        let Some(o) = self.current_result(ui, "Put the part in the light and press Measure.")
        else {
            return;
        };
        let f = self.feature();
        let j = judge_feature(o, f);
        match o {
            Outcome::Diameter(Ok(d)) => {
                let spec = DiameterCriteria::of(f).spec.flatten();
                let mut show_anyway = self.show_untrusted;
                show_diameter(ui, d, &j, spec, secs, &mut show_anyway);
                self.show_untrusted = show_anyway;
            }
            Outcome::Diameter(Err(_)) => {
                judgement_block(ui, &j);
                ui.label("The scan window must hold the part with background on both sides.");
            }
            Outcome::NotPlaced(_) => judgement_block(ui, &j),
            Outcome::Thread(_) => {}
        }
    }

    fn thread_panel(&mut self, ui: &mut egui::Ui) {
        let f = &mut self.features[self.sel];
        ui.strong("Thread (class 2A limits, editable)");
        egui::ComboBox::from_label("size")
            .selected_text(f.thread_size.clone())
            .show_ui(ui, |ui| {
                for t in catalog() {
                    if ui
                        .selectable_label(t.name == f.thread_size, &t.name)
                        .clicked()
                    {
                        f.thread_size = t.name.clone();
                        f.limits_in = LimitsIn::of(t);
                    }
                }
            });
        egui::Grid::new("limits").show(ui, |ui| {
            let field = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
                ui.label(label);
                ui.add(egui::DragValue::new(v).speed(0.0001).fixed_decimals(4));
                ui.end_row();
            };
            let l = &mut f.limits_in;
            field(ui, "major max (in)", &mut l.major_max);
            field(ui, "major min (in)", &mut l.major_min);
            field(ui, "minor max (in)", &mut l.minor_max);
            field(ui, "minor min (in)", &mut l.minor_min);
            field(ui, "pitch dia max (in)", &mut l.pd_max);
            field(ui, "pitch dia min (in)", &mut l.pd_min);
        });
        ui.separator();
        let secs = self
            .last
            .as_ref()
            .map_or(0.0, |m| (m.grab + m.compute).as_secs_f64());
        let Some(o) = self.current_result(
            ui,
            "Put the threaded section in the light and press Measure.",
        ) else {
            return;
        };
        let f = self.feature();
        let j = judge_feature(o, f);
        match o {
            Outcome::Thread(Ok(t)) => {
                let limits = f.limits_mm();
                let mut show_anyway = self.show_untrusted;
                show_thread(ui, t, &j, &limits, secs, &mut show_anyway);
                self.show_untrusted = show_anyway;
            }
            Outcome::Thread(Err(_)) | Outcome::NotPlaced(_) => judgement_block(ui, &j),
            Outcome::Diameter(_) => {}
        }
    }
}

fn tolerance_fields(ui: &mut egui::Ui, f: &mut Feature) {
    ui.strong("Tolerance (inches)");
    egui::Grid::new("spec").show(ui, |ui| {
        let field = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
            ui.label(label);
            ui.add(egui::DragValue::new(v).speed(0.0001).fixed_decimals(4));
            ui.end_row();
        };
        field(ui, "nominal", &mut f.nominal_in);
        field(ui, "+ upper", &mut f.plus_in);
        field(ui, "- lower", &mut f.minus_in);
        field(ui, "guard band", &mut f.guard_in);
    });
}

/// Why a measurement cannot start now (checked before anything is marked busy).
fn measure_refusal(
    calibrated: bool,
    connected: bool,
    busy: bool,
    recipe: &Recipe,
) -> Result<(), String> {
    if !calibrated {
        return Err("load a calibration first".into());
    }
    if !connected {
        return Err("connect the camera first".into());
    }
    if busy {
        return Err("a measurement is already running".into());
    }
    recipe.name_problem().map_or(Ok(()), Err)
}

/// The recipe name to log with a measurement: the name if the setup is still that recipe as
/// saved, marked "(edited)" if it was changed since, empty if there is none.
fn logged_name(name: &str, saved: Option<&Recipe>, current: &Recipe) -> String {
    match saved {
        Some(r) if !name.is_empty() && r.features != current.features => {
            format!("{name} (edited)")
        }
        _ => name.to_string(),
    }
}

/// A copy of the scan range `(lo, hi)` moved by a sixth of the image size `max`, back the other
/// way if it would leave the image, so a new feature's window does not hide under the one it
/// was copied from.
fn offset_window((lo, hi): (usize, usize), max: usize) -> (usize, usize) {
    let step = max / 6;
    if hi + step <= max {
        (lo + step, hi + step)
    } else {
        (lo.saturating_sub(step), hi.saturating_sub(step))
    }
}

/// `features` with a new feature for each of the `picked` callouts, named from the callout, with
/// the scan window of feature `sel` moved a step further for each feature (so no two new
/// windows sit on one another), and a note for the operator (and whether it reports a
/// failure). A setup that is still the untouched default feature is
/// replaced, not added to; callouts past the most features a recipe may have, or that cannot be
/// used, are left out and the note says so.
fn add_from_drawing(
    features: &[Feature],
    picked: &[Found],
    sel: usize,
    (width, height): (usize, usize),
) -> (Vec<Feature>, (String, bool)) {
    let fresh = features == [Feature::default()];
    let mut out: Vec<Feature> = if fresh { Vec::new() } else { features.to_vec() };
    let template = features[sel.min(features.len() - 1)].clone();
    let (mut added, mut skipped) = (Vec::new(), Vec::new());
    for found in picked {
        if out.len() >= MAX_FEATURES {
            skipped.push(format!(
                "{} (a recipe has at most {MAX_FEATURES} features)",
                found.text
            ));
            continue;
        }
        let taken: Vec<&str> = out.iter().map(|f| f.name.as_str()).collect();
        let mut f = Feature {
            name: drawing::feature_name(found, &taken),
            thread_mode: matches!(found.callout, Callout::Thread { .. }),
            ..template.clone()
        };
        let k = out.len();
        f.rows = spread_window(template.rows, k, height);
        f.cols = spread_window(template.cols, k, width);
        match drawing::apply(&found.callout, &mut f) {
            Ok(_) => {
                added.push(f.name.clone());
                out.push(f);
            }
            Err(e) => skipped.push(format!("{}: {e}", found.text)),
        }
    }
    if added.is_empty() {
        let why = format!("nothing added: {}", skipped.join("; "));
        return (features.to_vec(), (why, true));
    }
    let mut note = format!(
        "added {}{}: place each one's scan window on the image",
        added.join(", "),
        if fresh {
            " (in place of the empty F1)"
        } else {
            ""
        }
    );
    if !skipped.is_empty() {
        note.push_str(&format!("; left out {}", skipped.join("; ")));
    }
    (out, (note, !skipped.is_empty()))
}

/// The scan range `(lo, hi)` moved `k` steps of a sixth of the image size `max`, wrapping
/// round inside the image, so the windows of several new features do not hide one another.
fn spread_window((lo, hi): (usize, usize), k: usize, max: usize) -> (usize, usize) {
    let len = hi.saturating_sub(lo);
    let room = max.saturating_sub(len) + 1;
    let lo = (lo + k * (max / 6)) % room;
    (lo, lo + len)
}

/// A box `(rows, cols)` moved by `(dy, dx)`, or `None` if it would leave an image of `(width,
/// height)`: the same rule the measurement follows, so a box is drawn exactly where it will
/// be measured, and one that cannot be is not drawn.
#[allow(clippy::type_complexity)]
fn shifted(
    (rows, cols): ((usize, usize), (usize, usize)),
    (dy, dx): (i64, i64),
    (width, height): (usize, usize),
) -> Option<((usize, usize), (usize, usize))> {
    let mv = |(a, b): (usize, usize), d: i64, max: usize| {
        let (a, b) = (a as i64 + d, b as i64 + d);
        (a >= 0 && b <= max as i64 && a < b).then_some((a as usize, b as usize))
    };
    Some((mv(rows, dy, height)?, mv(cols, dx, width)?))
}

/// The file path in what was typed or pasted into a path box: the first quoted path if there
/// are quotes (Explorer's "Copy as path" adds them, and pasting twice repeats them), else the
/// text without surrounding spaces.
fn pasted_path(text: &str) -> &str {
    text.split('"')
        .map(str::trim)
        .find(|p| !p.is_empty())
        .unwrap_or("")
}

/// The first of F1, F2, ... that no feature uses yet.
fn next_feature_name(features: &[Feature]) -> String {
    (1..)
        .map(|n| format!("F{n}"))
        .find(|n| !features.iter().any(|f| f.name.eq_ignore_ascii_case(n)))
        .expect("an unused name exists")
}

/// Text on a dark translucent plate, so it stays readable over the bright backlight.
fn text_on_plate(
    painter: &egui::Painter,
    pos: Pos2,
    align: egui::Align2,
    text: &str,
    font: egui::FontId,
    color: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let r = align.anchor_size(pos, galley.size());
    painter.rect_filled(
        r.expand2(Vec2::new(6.0, 3.0)),
        4.0,
        Color32::from_rgba_unmultiplied(0, 0, 0, 170),
    );
    painter.galley(r.min, galley, color);
}

/// Linear (smooth) between sensor pixels until they are big enough to be worth seeing as squares;
/// mipmapped when shrunk, so a periodic thread does not alias into moire.
fn texture_options(sharp: bool) -> egui::TextureOptions {
    let magnification = if sharp {
        egui::TextureFilter::Nearest
    } else {
        egui::TextureFilter::Linear
    };
    egui::TextureOptions {
        magnification,
        // mipmaps only matter when shrinking; skip rebuilding them per live frame when magnified
        mipmap_mode: (!sharp).then_some(egui::TextureFilter::Linear),
        ..egui::TextureOptions::LINEAR
    }
}

impl App {
    /// Shortcuts, only while no text field has the keyboard: M measure, Z zoom box, Esc cancel,
    /// + / - zoom, 1 one-to-one, 0 fit (Cmd + / - / 0 as well).
    fn keyboard(&mut self, ctx: &egui::Context) {
        use egui::Key;
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        // letters only bare: Cmd-M (minimise) and Cmd-Z (undo) must not measure or arm the box
        let bare = ctx.input(|i| !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt);
        if bare && pressed(Key::M) {
            self.start_measure();
        }
        if bare && pressed(Key::Z) {
            self.set_zoom_box(!self.zoom_box_armed);
        }
        if pressed(Key::Escape) {
            self.set_zoom_box(false);
        }
        let anchor = self.zoom_anchor(ctx);
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.zoom_step(ctx, true, anchor);
        }
        if pressed(Key::Minus) {
            self.zoom_step(ctx, false, anchor);
        }
        if pressed(Key::Num1) {
            self.zoom_one_to_one(ctx, anchor);
        }
        if pressed(Key::Num0) {
            self.fit_view = true;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_events(&ctx);
        // a PDF dropped anywhere on the window is a drawing to read
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        });
        match dropped {
            Some(p) => {
                self.drawing_path = p.display().to_string();
                self.load_drawing();
            }
            None if ctx.input(|i| !i.raw.dropped_files.is_empty()) => {
                self.drawing_reveal = true;
                (self.drawing_note, self.drawing_failed) = (
                    "only PDF drawings can be read: drop a .pdf file".into(),
                    true,
                );
            }
            None => {}
        }
        if ctx.memory(|m| m.focused().is_none()) {
            self.keyboard(&ctx);
        }
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::right("inspector")
            .default_size(440.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| {
            self.zoom_bar(ui);
            self.stage(ui);
        });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string("settings", self.settings().to_text());
    }

    fn on_exit(&mut self) {
        let _ = self.cmds.send(Cmd::Quit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_moves_off_the_one_it_copies_and_stays_in_the_image() {
        // 2048 rows: a sixth is 341
        assert_eq!(offset_window((900, 1250), 2048), (1241, 1591));
        assert_eq!(offset_window((1700, 2000), 2048), (1359, 1659));
        assert_eq!(offset_window((100, 2040), 2048), (0, 1699));
    }

    #[test]
    fn a_refused_measurement_says_why_and_a_bad_name_blocks_it() {
        let ok = Recipe::default();
        assert_eq!(measure_refusal(true, true, false, &ok), Ok(()));
        assert_eq!(
            measure_refusal(false, true, false, &ok),
            Err("load a calibration first".into())
        );
        assert_eq!(
            measure_refusal(true, false, false, &ok),
            Err("connect the camera first".into())
        );
        assert_eq!(
            measure_refusal(true, true, true, &ok),
            Err("a measurement is already running".into())
        );
        let mut twins = Recipe::default();
        twins.features.push(Feature::default());
        assert_eq!(
            measure_refusal(true, true, false, &twins),
            Err("two features are named F1".into())
        );
    }

    #[test]
    fn an_edited_recipe_is_logged_as_edited() {
        let saved = Recipe::default();
        let mut edited = saved.clone();
        edited.features[0].nominal_in = 0.25;
        assert_eq!(logged_name("BOLT", Some(&saved), &saved), "BOLT");
        assert_eq!(logged_name("BOLT", Some(&saved), &edited), "BOLT (edited)");
        assert_eq!(logged_name("", None, &edited), "");
    }

    #[test]
    fn ticked_callouts_become_named_features_replacing_an_untouched_setup() {
        let found = drawing::callouts("1/2-13 UNC\n0.5000\n0.4990 (TARGET)\nM16x1.5");
        let picked = [found[0].clone(), found[1].clone(), found[2].clone()];
        let (features, (note, failed)) =
            add_from_drawing(&[Feature::default()], &picked, 0, (2448, 2048));
        // the default F1 is replaced; the metric thread is left out and the note says why
        let names: Vec<&str> = features.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["T1-2-13", "TARGET"]);
        assert!(features[0].thread_mode && !features[1].thread_mode);
        assert_eq!(features[0].thread_size, "1/2-13");
        assert!(features[1].apply_tolerance);
        assert!((features[1].nominal_in - 0.4995).abs() < 1e-9);
        assert!((features[1].plus_in - 0.0005).abs() < 1e-9);
        // each new window a step further on, so none hides another
        assert_ne!(features[1].rows, features[0].rows);
        assert!(failed, "{note}");
        assert!(note.starts_with("added T1-2-13, TARGET"), "{note}");
        assert!(note.contains("left out M16x1.5"), "{note}");

        // an edited setup is added to, and names already used are not taken again
        let (more, _) = add_from_drawing(&features, &picked[1..2], 1, (2448, 2048));
        let names: Vec<&str> = more.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["T1-2-13", "TARGET", "TARGET_2"]);

        // at most MAX_FEATURES: the rest are left out, and nothing usable leaves it unchanged
        let full = vec![features[1].clone(); MAX_FEATURES]
            .into_iter()
            .enumerate()
            .map(|(k, f)| Feature {
                name: format!("F{k}"),
                ..f
            })
            .collect::<Vec<_>>();
        let (same, (note, failed)) = add_from_drawing(&full, &picked[1..2], 0, (2448, 2048));
        assert_eq!(same, full);
        assert!(failed && note.starts_with("nothing added"), "{note}");
    }

    #[test]
    fn spread_windows_never_coincide_for_a_full_recipe_and_stay_in_the_image() {
        let (rows, cols) = ((940, 1460), (760, 1640));
        let placed: Vec<_> = (0..MAX_FEATURES)
            .map(|k| (spread_window(rows, k, 2048), spread_window(cols, k, 2448)))
            .collect();
        for (k, (r, c)) in placed.iter().enumerate() {
            assert_eq!((r.1 - r.0, c.1 - c.0), (520, 880), "size kept");
            assert!(r.1 <= 2048 && c.1 <= 2448, "{k}: {r:?} {c:?}");
            assert!(!placed[..k].contains(&(*r, *c)), "{k} repeats: {placed:?}");
        }
        assert_eq!(placed[0], (rows, cols));
    }

    #[test]
    fn a_box_is_shown_stored_and_measured_by_one_rule() {
        let size = (2448, 2048);
        let taught = ((900, 1000), (1000, 1500));
        // shown moved with the part, and a box drawn there is stored back as taught
        let shown = shifted(taught, (30, -20), size).unwrap();
        assert_eq!(shown, ((930, 1030), (980, 1480)));
        assert_eq!(shifted(shown, (-30, 20), size), Some(taught));
        // the same rule as the measurement: a box the move pushes off the image is refused,
        // never pushed back in (which would show it where it is not measured)
        assert_eq!(shifted(((10, 100), (0, 50)), (-11, 0), size), None);
        assert_eq!(shifted(((10, 100), (2300, 2440)), (0, 20), size), None);
        assert_eq!(
            shifted(((10, 100), (2300, 2440)), (0, 8), size),
            Some(((10, 100), (2308, 2448)))
        );
        // and agrees with what the worker measures
        let w = metrology_core::diameter::DiameterWindow {
            rows: taught.0,
            cols: taught.1,
        };
        let at = |top_row, centre_col| PartPosition {
            top_row,
            centre_col,
        };
        let placed = worker::place(
            &[w],
            Some(at(100, 1250.0)),
            &Ok(at(130, 1230.0)),
            size.0,
            size.1,
        );
        assert_eq!(placed.map(|v| (v[0].rows, v[0].cols)), Ok(shown));
    }

    #[test]
    fn a_path_pasted_once_or_several_times_is_read_as_one_path() {
        let one = r#""C:\Users\W\Downloads\Gen3 PlugJack Drawing.pdf""#;
        let path = r"C:\Users\W\Downloads\Gen3 PlugJack Drawing.pdf";
        assert_eq!(pasted_path(one), path);
        assert_eq!(pasted_path(&one.repeat(6)), path);
        assert_eq!(pasted_path(&format!("  {path}  ")), path);
        assert_eq!(pasted_path(r#" " " "#), "");
    }

    #[test]
    fn new_features_get_the_first_free_name() {
        let named = |n: &[&str]| -> Vec<Feature> {
            n.iter()
                .map(|n| Feature {
                    name: n.to_string(),
                    ..Feature::default()
                })
                .collect()
        };
        assert_eq!(next_feature_name(&named(&["F1"])), "F2");
        assert_eq!(next_feature_name(&named(&["F1", "f2", "SHANK"])), "F3");
        assert_eq!(next_feature_name(&named(&["THREAD"])), "F1");
    }
}
