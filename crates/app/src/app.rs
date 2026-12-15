//! The window: a zoomable live view in the middle, controls and results on the right.
//!
//! Layout follows what worked in the reviewed tools: one image stage, a top bar of the few
//! actions (connect, live, measure), and an inspector with the settings and the results table.
//! Nothing here measures anything or decides anything: it builds a `Job`, the camera thread runs
//! it, `metrology_core::verdict` decides whether the reading can be believed and what the verdict
//! is, and this file only shows that. A reading that cannot be believed shows no verdict and no
//! number (unless the user asks to see it, and then it is marked as not trusted).

use crate::judge::{judge, Call, DiameterCriteria, Judgement};
use crate::recipe::{self, LimitsIn, Recipe};
use crate::settings::Settings;
use crate::view::{self, View};
use crate::worker::{
    self, Cmd, Event, Frame8, FullRes, Job, LiveSlot, Measured, Mode, Outcome, ThreadOutcome,
};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, Vec2};
use metrology_core::diameter::{Diameter, DiameterWindow};
use metrology_core::field::FieldMap;
use metrology_core::thread_standard::{
    fit as fit_range, unified_catalog, Fit, ThreadLimits, MM_PER_IN,
};
use metrology_core::thread_teeth::{Defect, Side};
use metrology_core::tolerance::Spec;
use metrology_core::verdict::assess_scan;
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

const GREEN: Color32 = Color32::from_rgb(40, 160, 70);
const AMBER: Color32 = Color32::from_rgb(220, 160, 20);
const RED: Color32 = Color32::from_rgb(210, 50, 50);
const GREY: Color32 = Color32::from_rgb(110, 110, 120);

pub struct App {
    cmds: Sender<Cmd>,
    events: Receiver<Event>,
    slot: LiveSlot,
    status: String,
    connected: bool,
    live: bool,
    mode: Mode,
    cal_path: String,
    calibration: Option<Arc<FieldMap>>,
    cal_note: String,
    rows: (usize, usize),
    cols: (usize, usize),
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
    apply_tolerance: bool,
    nominal_in: f64,
    plus_in: f64,
    minus_in: f64,
    guard_in: f64,
    catalog: Vec<ThreadLimits>,
    chosen: usize,
    limits_in: LimitsIn,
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
        let catalog = unified_catalog();
        let mut app = App {
            cmds: cmd_tx,
            events: ev_rx,
            slot,
            status: "starting".into(),
            connected: false,
            live: false,
            mode: Mode::Diameter,
            cal_path: saved.cal_path,
            calibration: None,
            cal_note: String::new(),
            rows: (0, 1),
            cols: (0, 1),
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
            apply_tolerance: false,
            nominal_in: 0.0,
            plus_in: 0.0,
            minus_in: 0.0,
            guard_in: 0.0,
            limits_in: LimitsIn::of(&catalog[0]),
            catalog,
            chosen: 0,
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
            rows: self.rows,
            cols: self.cols,
            thread_mode: self.mode == Mode::Thread,
            apply_tolerance: self.apply_tolerance,
            nominal_in: self.nominal_in,
            plus_in: self.plus_in,
            minus_in: self.minus_in,
            guard_in: self.guard_in,
            thread_size: self.catalog[self.chosen].name.clone(),
            limits_in: self.limits_in,
        }
    }

    /// Put `r` into the editor. The size is always a catalogue size (parsing keeps the default
    /// for any other); the fallback only guards against that changing.
    fn apply_recipe(&mut self, r: &Recipe) {
        self.mode = if r.thread_mode {
            Mode::Thread
        } else {
            Mode::Diameter
        };
        (self.rows, self.cols) = (r.rows, r.cols);
        self.apply_tolerance = r.apply_tolerance;
        (self.nominal_in, self.plus_in) = (r.nominal_in, r.plus_in);
        (self.minus_in, self.guard_in) = (r.minus_in, r.guard_in);
        match self.catalog.iter().position(|t| t.name == r.thread_size) {
            Some(i) => (self.chosen, self.limits_in) = (i, r.limits_in),
            None => (self.chosen, self.limits_in) = (0, LimitsIn::of(&self.catalog[0])),
        }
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
            .is_some_and(|r| *r != self.recipe());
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

    fn tpi(&self) -> f64 {
        self.catalog[self.chosen].tpi()
    }

    /// The limits as they stand in the editor, in millimetres.
    fn limits_mm(&self) -> ThreadLimits {
        let mut l = self.catalog[self.chosen].clone();
        let l_in = self.limits_in;
        l.major_max_mm = l_in.major_max * MM_PER_IN;
        l.major_min_mm = l_in.major_min * MM_PER_IN;
        l.minor_max_mm = l_in.minor_max * MM_PER_IN;
        l.minor_min_mm = l_in.minor_min * MM_PER_IN;
        l.pd_max_mm = l_in.pd_max * MM_PER_IN;
        l.pd_min_mm = l_in.pd_min * MM_PER_IN;
        l
    }

    fn window(&self) -> DiameterWindow {
        DiameterWindow {
            rows: self.rows,
            cols: self.cols,
        }
    }

    /// The tolerance as it stands in the editor: `None` when switched off.
    fn diameter_criteria(&self) -> DiameterCriteria {
        DiameterCriteria {
            spec: self
                .apply_tolerance
                .then(|| Spec::new(self.nominal_in, self.plus_in, self.minus_in)),
            guard_in: self.guard_in,
        }
    }

    /// The verdict of `m` against the settings now in the editor.
    fn judgement(&self, m: &Measured) -> Judgement {
        judge(&m.outcome, &self.diameter_criteria(), &self.limits_mm())
    }

    /// True when `m` was measured with the mode, window, thread and calibration now selected.
    fn is_current(&self, m: &Measured) -> bool {
        m.job.mode == self.mode
            && m.job.window == self.window()
            && (m.job.tpi - self.tpi()).abs() < 1e-9
            && self
                .calibration
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &m.job.calibration))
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
        let Some(cal) = self.calibration.clone() else {
            self.status = "load a calibration first".into();
            return;
        };
        if !self.connected || self.busy {
            return;
        }
        self.busy = true;
        self.status = "measuring".into();
        let job = Job {
            mode: self.mode,
            window: self.window(),
            tpi: self.tpi(),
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
    fn log_measurement(&mut self, m: &Measured) {
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let j = self.judgement(m);
        let mode = match m.job.mode {
            Mode::Diameter => "diameter",
            Mode::Thread => "thread",
        };
        // the raw reading is logged even when untrusted: the verdict and notes say why
        let value = match &m.outcome {
            Outcome::Diameter(Ok(d)) => format!("{:.5} in", d.diameter_mm / MM_PER_IN),
            Outcome::Thread(Ok(t)) => t.fit.as_ref().map_or(String::new(), |f| {
                format!("pitch diameter {:.5} in", f.pd_mm / MM_PER_IN)
            }),
            Outcome::Diameter(Err(_)) | Outcome::Thread(Err(_)) => String::new(),
        };
        let (verdict, notes) = (j.call.label(), j.notes());
        let line = crate::log::row(unix, mode, &value, verdict, &notes);
        if let Err(e) = crate::log::append("measurements.csv", &line) {
            self.status = format!("could not write measurements.csv: {e}");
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
            if ui
                .add_enabled(self.connected && !self.busy, measure)
                .clicked()
            {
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
                        self.cols = (x0 as usize, x1 as usize);
                        self.rows = (y0 as usize, y1 as usize);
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
        // the scan window
        let roi = Rect::from_two_pos(
            to_screen(self.cols.0 as f64, self.rows.0 as f64),
            to_screen(self.cols.1 as f64, self.rows.1 as f64),
        );
        painter.rect_stroke(
            roi,
            0.0,
            Stroke::new(1.0, Color32::from_rgb(230, 200, 40)),
            egui::StrokeKind::Inside,
        );
        // the measured edges, only while they belong to the window drawn
        if let Some(m) = self.last.as_ref().filter(|m| self.is_current(m)) {
            let (left, right): (&[Px], &[Px]) = match &m.outcome {
                Outcome::Diameter(Ok(d)) => (&d.left_px, &d.right_px),
                Outcome::Thread(Ok(t)) => (&t.scan.left_px, &t.scan.right_px),
                _ => (&[], &[]),
            };
            let step = (left.len() / 120).max(1);
            for (l, r) in left.iter().step_by(step).zip(right.iter().step_by(step)) {
                painter.circle_filled(to_screen(l.0, l.1), 1.8, Color32::from_rgb(60, 220, 255));
                painter.circle_filled(to_screen(r.0, r.1), 1.8, Color32::from_rgb(255, 150, 60));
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
            "drag: scan window    pinch or wheel: zoom    two-finger scroll or right-drag: pan    double-click: fit"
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
        ui.horizontal(|ui| {
            ui.label("Mode");
            ui.selectable_value(&mut self.mode, Mode::Diameter, "Diameter");
            ui.selectable_value(&mut self.mode, Mode::Thread, "Thread");
        });
        ui.separator();
        ui.collapsing("Calibration and scan window", |ui| {
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.cal_path);
                if ui.button("Load").clicked() {
                    self.load_calibration();
                }
            });
            ui.label(&self.cal_note);
            let (iw, ih) = self.image_size;
            ui.horizontal(|ui| {
                ui.label("rows");
                ui.add(egui::DragValue::new(&mut self.rows.0).range(0..=ih));
                ui.add(egui::DragValue::new(&mut self.rows.1).range(0..=ih));
                ui.label("columns");
                ui.add(egui::DragValue::new(&mut self.cols.0).range(0..=iw));
                ui.add(egui::DragValue::new(&mut self.cols.1).range(0..=iw));
            });
        });
        ui.separator();
        match self.mode {
            Mode::Diameter => self.diameter_panel(ui),
            Mode::Thread => self.thread_panel(ui),
        }
    }

    /// The measurement to show, or why there is none.
    fn current_result(&self, ui: &mut egui::Ui, hint: &str) -> bool {
        match &self.last {
            None => {
                ui.label(hint);
                false
            }
            Some(m) if !self.is_current(m) => {
                ui.colored_label(
                    AMBER,
                    "The mode, scan window, thread or calibration changed since the last measurement. Press Measure.",
                );
                false
            }
            Some(_) => true,
        }
    }

    fn diameter_panel(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.apply_tolerance, "Apply tolerance (PASS / FAIL)");
        ui.add_enabled_ui(self.apply_tolerance, |ui| self.tolerance_fields(ui));
        ui.separator();
        if !self.current_result(ui, "Put the part in the light and press Measure.") {
            return;
        }
        let Some(m) = &self.last else { return };
        let j = self.judgement(m);
        match &m.outcome {
            Outcome::Diameter(Ok(d)) => {
                let spec = self.diameter_criteria().spec.flatten();
                let secs = (m.grab + m.compute).as_secs_f64();
                let mut show_anyway = self.show_untrusted;
                show_diameter(ui, d, &j, spec, secs, &mut show_anyway);
                self.show_untrusted = show_anyway;
            }
            Outcome::Diameter(Err(_)) => {
                judgement_block(ui, &j);
                ui.label("The scan window must hold the part with background on both sides.");
            }
            Outcome::Thread(_) => {}
        }
    }

    fn tolerance_fields(&mut self, ui: &mut egui::Ui) {
        ui.strong("Tolerance (inches)");
        egui::Grid::new("spec").show(ui, |ui| {
            let field = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
                ui.label(label);
                ui.add(egui::DragValue::new(v).speed(0.0001).fixed_decimals(4));
                ui.end_row();
            };
            field(ui, "nominal", &mut self.nominal_in);
            field(ui, "+ upper", &mut self.plus_in);
            field(ui, "- lower", &mut self.minus_in);
            field(ui, "guard band", &mut self.guard_in);
        });
    }

    fn thread_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("Thread (class 2A limits, editable)");
        let current = self.catalog[self.chosen].name.clone();
        egui::ComboBox::from_label("size")
            .selected_text(current)
            .show_ui(ui, |ui| {
                for i in 0..self.catalog.len() {
                    let name = self.catalog[i].name.clone();
                    if ui.selectable_value(&mut self.chosen, i, name).clicked() {
                        self.limits_in = LimitsIn::of(&self.catalog[i]);
                    }
                }
            });
        egui::Grid::new("limits").show(ui, |ui| {
            let field = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
                ui.label(label);
                ui.add(egui::DragValue::new(v).speed(0.0001).fixed_decimals(4));
                ui.end_row();
            };
            field(ui, "major max (in)", &mut self.limits_in.major_max);
            field(ui, "major min (in)", &mut self.limits_in.major_min);
            field(ui, "minor max (in)", &mut self.limits_in.minor_max);
            field(ui, "minor min (in)", &mut self.limits_in.minor_min);
            field(ui, "pitch dia max (in)", &mut self.limits_in.pd_max);
            field(ui, "pitch dia min (in)", &mut self.limits_in.pd_min);
        });
        ui.separator();
        if !self.current_result(
            ui,
            "Put the threaded section in the light and press Measure.",
        ) {
            return;
        }
        let limits = self.limits_mm();
        let Some(m) = &self.last else { return };
        let j = self.judgement(m);
        match &m.outcome {
            Outcome::Thread(Ok(t)) => {
                let mut show_anyway = self.show_untrusted;
                show_thread(
                    ui,
                    t,
                    &j,
                    &limits,
                    (m.grab + m.compute).as_secs_f64(),
                    &mut show_anyway,
                );
                self.show_untrusted = show_anyway;
            }
            Outcome::Thread(Err(_)) => judgement_block(ui, &j),
            Outcome::Diameter(_) => {}
        }
    }
}

/// A verdict as a block that fills the panel width, readable from arm's length.
fn big_chip(ui: &mut egui::Ui, text: &str, colour: Color32) {
    egui::Frame::new()
        .fill(colour)
        .corner_radius(6.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(text)
                        .size(30.0)
                        .strong()
                        .color(Color32::WHITE),
                );
            });
        });
}

/// The call as a big chip (none for a plain reading) and the reasons under it.
fn judgement_block(ui: &mut egui::Ui, j: &Judgement) {
    let colour = match j.call {
        Call::Pass => GREEN,
        Call::Warn => AMBER,
        Call::Fail => RED,
        Call::NoVerdict | Call::NoMeasurement | Call::NoTolerance => GREY,
    };
    if j.call != Call::NoTolerance {
        big_chip(ui, j.call.label(), colour);
    }
    let text = if j.call == Call::Fail { RED } else { AMBER };
    // the code is what the robot link and the log report, so the operator can match them
    for why in &j.reasons {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(text, why.to_string());
            ui.label(RichText::new(why.code()).small().color(GREY));
        });
    }
}

fn show_diameter(
    ui: &mut egui::Ui,
    d: &Diameter,
    j: &Judgement,
    // the valid tolerance applied, for the deviation line
    spec: Option<Spec>,
    secs: f64,
    show_anyway: &mut bool,
) {
    let inches = d.diameter_mm / MM_PER_IN;
    // a judgement carries values only for a reading that can be believed
    if !j.values.is_empty() {
        ui.label(RichText::new(format!("{inches:.5} in")).size(40.0).strong());
        ui.label(format!("{:.4} mm", d.diameter_mm));
        judgement_block(ui, j);
        if let Some(spec) = spec {
            let dev = spec.deviation(inches);
            let arrow = if dev >= 0.0 { "▲" } else { "▼" };
            let (lo, hi) = spec.limits();
            ui.label(format!(
                "{arrow} {:+.1} µm from nominal   (limits {lo:.4} to {hi:.4} in)",
                dev * MM_PER_IN * 1000.0
            ));
        }
    } else {
        judgement_block(ui, j);
        ui.checkbox(show_anyway, "show the reading anyway (not trusted)");
        if *show_anyway {
            ui.label(
                RichText::new(format!("{inches:.5} in  (NOT TRUSTED)"))
                    .size(24.0)
                    .color(GREY),
            );
        }
    }
    ui.separator();
    egui::Grid::new("diameter details").show(ui, |ui| {
        let row = |ui: &mut egui::Ui, k: &str, v: String| {
            ui.label(k);
            ui.label(v);
            ui.end_row();
        };
        row(
            ui,
            "rows measured",
            format!("{} ({} skipped)", d.rows_used, d.rows_skipped),
        );
        row(
            ui,
            "spread between rows",
            format!("{:.2} µm", d.row_sd_mm * 1000.0),
        );
        row(ui, "taper", format!("{:+.4} mm per mm", d.taper));
        row(ui, "tilt", format!("{:+.2}°", d.tilt_deg));
        row(
            ui,
            "light balance",
            d.illumination_imbalance
                .map_or("not judged".to_string(), |i| format!("{:+.1} %", i * 200.0)),
        );
        row(ui, "time", format!("{secs:.2} s"));
    });
}

fn defect_text(d: &Defect) -> String {
    match d {
        Defect::Missing => "broken / missing".into(),
        Defect::LowCrest { short_mm } => format!("crest low {short_mm:.2} mm"),
        Defect::ShallowRoot { high_mm } => format!("root shallow {high_mm:.2} mm"),
        Defect::Shifted { offset_mm } => format!("shifted {offset_mm:+.2} mm"),
        Defect::Narrow { width_mm } => format!("narrow {width_mm:.2} mm"),
        Defect::Wide { width_mm: Some(w) } => format!("wide {w:.2} mm"),
        Defect::Wide { width_mm: None } => "wide".into(),
        Defect::BadFlank {
            falling,
            half_angle_deg,
        } => format!(
            "{} flank {half_angle_deg:.0}°",
            if *falling { "lower" } else { "upper" }
        ),
        Defect::NoFlank { falling } => format!(
            "{} flank not measurable",
            if *falling { "lower" } else { "upper" }
        ),
    }
}

fn fit_label(ui: &mut egui::Ui, what: &str, d_mm: f64, lo: f64, hi: f64) {
    let (text, colour) = match fit_range(d_mm, lo, hi) {
        Fit::Within => ("within", GREEN),
        Fit::Below => ("BELOW MIN", RED),
        Fit::Above => ("ABOVE MAX", RED),
        Fit::Invalid => ("LIMITS NOT VALID", GREY),
    };
    ui.horizontal(|ui| {
        ui.label(format!(
            "{what}: {:.4} in  ({:.4} to {:.4})",
            d_mm / MM_PER_IN,
            lo / MM_PER_IN,
            hi / MM_PER_IN
        ));
        ui.colored_label(colour, text);
    });
}

fn show_thread(
    ui: &mut egui::Ui,
    t: &ThreadOutcome,
    j: &Judgement,
    lim: &ThreadLimits,
    secs: f64,
    show_anyway: &mut bool,
) {
    judgement_block(ui, j);
    ui.separator();
    if !assess_scan(&t.scan).is_empty() {
        ui.checkbox(show_anyway, "show the numbers anyway (not trusted)");
        if !*show_anyway {
            return;
        }
        ui.colored_label(
            GREY,
            "NOT TRUSTED: the readings below were taken in poor conditions",
        );
    }
    if let Ok(rep) = &t.teeth {
        ui.strong("Diameters against the limits");
        fit_label(
            ui,
            "major (crest)",
            2.0 * rep.reference_crest_r_mm,
            lim.major_min_mm,
            lim.major_max_mm,
        );
        fit_label(
            ui,
            "minor (root)",
            2.0 * rep.reference_root_r_mm,
            lim.minor_min_mm,
            lim.minor_max_mm,
        );
        ui.separator();
        ui.strong("Teeth (side, number from the top)");
        egui::Grid::new("teeth").striped(true).show(ui, |ui| {
            for h in ["", "crest Ø in", "upper °", "lower °", "verdict"] {
                ui.strong(h);
            }
            ui.end_row();
            for tooth in &rep.teeth {
                let side = if tooth.side == Side::Left { "L" } else { "R" };
                ui.label(format!("{side}{}", tooth.index));
                ui.label(format!("{:.4}", 2.0 * tooth.crest_r_mm / MM_PER_IN));
                let ang = |a: Option<f64>| a.map_or("-".to_string(), |a| format!("{a:.0}"));
                ui.label(ang(tooth.rise_half_angle_deg));
                ui.label(ang(tooth.fall_half_angle_deg));
                if tooth.defects.is_empty() {
                    ui.colored_label(GREEN, "ok");
                } else {
                    let text = tooth
                        .defects
                        .iter()
                        .map(defect_text)
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.colored_label(RED, text);
                }
                ui.end_row();
            }
        });
        ui.separator();
    }
    ui.strong("Whole-thread fit");
    match &t.fit {
        Ok(f) => {
            ui.label(format!(
                "pitch diameter {:.5} in   major {:.5} in   minor {:.5} in",
                f.pd_mm / MM_PER_IN,
                f.major_mm / MM_PER_IN,
                f.minor_mm / MM_PER_IN
            ));
            fit_label(ui, "pitch diameter", f.pd_mm, lim.pd_min_mm, lim.pd_max_mm);
            ui.label(format!("pitch {:.4} mm = {:.3} TPI", f.pitch_mm, f.tpi));
            ui.label(format!(
                "flank half angles: left {:.1}° / {:.1}°, right {:.1}° / {:.1}°",
                f.left_flank.rise_half_angle_deg,
                f.left_flank.fall_half_angle_deg,
                f.right_flank.rise_half_angle_deg,
                f.right_flank.fall_half_angle_deg
            ));
        }
        Err(e) => {
            ui.colored_label(
                AMBER,
                format!("The thread is too damaged or too short to fit as a whole: {e}"),
            );
        }
    }
    ui.label(format!("time {secs:.2} s"));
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
