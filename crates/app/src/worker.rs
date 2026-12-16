//! The camera thread: owns the camera, streams live frames, and runs measurements, so the window
//! never waits on the camera or on a measurement. The window talks to it through two channels,
//! plus one shared slot that holds only the newest live frame (a slow window drops frames
//! instead of queueing 5 MB each).

use crate::recipe::Recipe;
use camera::pylon::PylonCamera;
use camera::{Camera, RetryPolicy};
use metrology_core::diameter::{
    measure_diameter, scan_edges, Diameter, DiameterError, DiameterWindow, EdgeScan,
};
use metrology_core::field::FieldMap;
use metrology_core::image::ImageView;
use metrology_core::locate::{find_part, follow, LocateError, PartPosition};
use metrology_core::thread_measure::{measure_thread, ThreadFit};
use metrology_core::thread_teeth::{inspect, TeethReport, ThreadSpec};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Diameter,
    Thread,
}

/// What one feature of a measurement was asked to do.
#[derive(Debug, Clone, PartialEq)]
pub struct FeatureJob {
    pub mode: Mode,
    pub window: DiameterWindow,
    pub tpi: f64,
}

/// What one measurement was asked to do: every feature, on the same averaged image. Kept with
/// its result so a result can be recognised as belonging to settings that have since changed,
/// and judged and logged against the recipe as it was when asked (`recipe`, a snapshot), never
/// against edits made while the camera was grabbing.
#[derive(Clone)]
pub struct Job {
    pub features: Vec<FeatureJob>,
    pub recipe: Recipe,
    pub recipe_name: String,
    pub calibration: Arc<FieldMap>,
}

pub enum Cmd {
    Connect,
    Disconnect,
    Live(bool),
    Measure(Job),
    Quit,
}

/// An 8-bit gray frame for display; the full image is `scale` times larger in each direction.
pub struct Frame8 {
    pub width: usize,
    pub height: usize,
    pub scale: usize,
    pub pixels: Vec<u8>,
}

pub type LiveSlot = Arc<Mutex<Option<Frame8>>>;

/// Set by the window when it is zoomed in far enough that a half-size live frame would be
/// magnified on screen; the live stream then sends full-resolution frames.
pub type FullRes = Arc<AtomicBool>;

pub struct ThreadOutcome {
    pub scan: EdgeScan,
    pub fit: Result<ThreadFit, String>,
    pub teeth: Result<TeethReport, String>,
}

/// A failed scan keeps its typed error, so the verdict can tell an empty fixture from a bad
/// window.
pub enum Outcome {
    Diameter(Result<Diameter, DiameterError>),
    Thread(Result<Box<ThreadOutcome>, DiameterError>),
    /// The windows follow the part, and it was not where they could follow it: nothing was
    /// measured.
    NotPlaced(NotPlaced),
}

/// Farthest the part may sit from where the windows were taught, pixels (about 3 mm): further
/// is a part the robot put down wrongly, not one to measure.
pub const MAX_SHIFT_PX: i64 = 100;

/// Why windows that follow the part could not be placed.
#[derive(Debug, Clone, PartialEq)]
pub enum NotPlaced {
    NotFound(LocateError),
    /// The part sits this far (rows, columns) from where the windows were taught.
    Misplaced {
        rows: i64,
        cols: i64,
    },
    /// Moved with the part, a window would leave the image.
    OffImage,
}

impl NotPlaced {
    /// Fixed upper-case word for machines.
    pub fn code(&self) -> &'static str {
        match self {
            NotPlaced::NotFound(e) => e.code(),
            NotPlaced::Misplaced { .. } | NotPlaced::OffImage => "PART_MISPLACED",
        }
    }
}

impl std::fmt::Display for NotPlaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotPlaced::NotFound(e) => e.fmt(f),
            NotPlaced::Misplaced { rows, cols } => {
                let way = |d: &i64, plus: &str, minus: &str| match d.signum() {
                    1 => format!("{d} px {plus}"),
                    -1 => format!("{} px {minus}", -d),
                    _ => "level".to_string(),
                };
                write!(
                    f,
                    "the part sits {} and {} from where the boxes were taught (at most {MAX_SHIFT_PX} px either way)",
                    way(rows, "lower", "higher"),
                    way(cols, "to the right", "to the left"),
                )
            }
            NotPlaced::OffImage => write!(
                f,
                "with the part where it sits, a box would reach off the image"
            ),
        }
    }
}

/// How far (rows, columns) the part moved from `taught` to `now`.
pub fn shift_between(taught: PartPosition, now: PartPosition) -> (i64, i64) {
    (
        now.top_row as i64 - taught.top_row as i64,
        (now.centre_col - taught.centre_col).round() as i64,
    )
}

/// The windows to measure: the taught ones moved with the part when the recipe follows it
/// (`taught` is where it stood then, `found` where it is now), else as drawn. An image of
/// `width` x `height`.
pub fn place(
    windows: &[DiameterWindow],
    taught: Option<PartPosition>,
    found: &Result<PartPosition, LocateError>,
    width: usize,
    height: usize,
) -> Result<Vec<DiameterWindow>, NotPlaced> {
    let Some(taught) = taught else {
        return Ok(windows.to_vec());
    };
    let now = (*found).map_err(NotPlaced::NotFound)?;
    let (rows, cols) = shift_between(taught, now);
    if rows.abs() > MAX_SHIFT_PX || cols.abs() > MAX_SHIFT_PX {
        return Err(NotPlaced::Misplaced { rows, cols });
    }
    windows
        .iter()
        .map(|&w| follow(w, taught, now, width, height).ok_or(NotPlaced::OffImage))
        .collect()
}

pub struct Measured {
    pub job: Job,
    /// One per feature of the job, in its order.
    pub outcomes: Vec<Outcome>,
    /// Where the part was found in this image (whether or not the windows follow it).
    pub found: Result<PartPosition, LocateError>,
    pub grab: Duration,
    pub compute: Duration,
}

pub enum Event {
    Status(String),
    Connected(bool),
    /// A new live frame is waiting in the slot.
    FrameReady,
    LiveStopped,
    Measured(Box<Measured>, Frame8),
    MeasureFailed(String),
}

const BURST: usize = 8;

fn to_u8(pixels: &[f32]) -> Vec<u8> {
    pixels
        .iter()
        .map(|p| p.round().clamp(0.0, 255.0) as u8)
        .collect()
}

/// Half-size copy (2 x 2 mean) of an 8-bit frame, for the live view.
pub fn halve(pixels: &[u8], width: usize, height: usize) -> Frame8 {
    let (w, h) = (width / 2, height / 2);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (r0, r1) = (&pixels[2 * y * width..], &pixels[(2 * y + 1) * width..]);
        for x in 0..w {
            let sum = u32::from(r0[2 * x])
                + u32::from(r0[2 * x + 1])
                + u32::from(r1[2 * x])
                + u32::from(r1[2 * x + 1]);
            out.push(((sum + 2) / 4) as u8);
        }
    }
    Frame8 {
        width: w,
        height: h,
        scale: 2,
        pixels: out,
    }
}

/// One live frame for display: full resolution when asked, else a half-size copy.
pub fn live_frame(pixels: &[u8], width: usize, height: usize, full: bool) -> Frame8 {
    if full {
        Frame8 {
            width,
            height,
            scale: 1,
            pixels: pixels.to_vec(),
        }
    } else {
        halve(pixels, width, height)
    }
}

/// Find the part, place the windows, and measure every feature: where the part is, and one
/// outcome per feature.
fn run_job(job: &Job, img: &ImageView) -> (Result<PartPosition, LocateError>, Vec<Outcome>) {
    let found = find_part(img);
    let taught: Vec<DiameterWindow> = job.features.iter().map(|f| f.window).collect();
    match place(&taught, job.recipe.part, &found, img.width(), img.height()) {
        Ok(windows) => {
            let outcomes = job
                .features
                .iter()
                .zip(&windows)
                .map(|(f, &w)| run_feature(f, w, &job.calibration, img))
                .collect();
            (found, outcomes)
        }
        Err(why) => {
            let outcomes = job
                .features
                .iter()
                .map(|_| Outcome::NotPlaced(why.clone()))
                .collect();
            (found, outcomes)
        }
    }
}

fn run_feature(
    job: &FeatureJob,
    window: DiameterWindow,
    map: &FieldMap,
    img: &ImageView,
) -> Outcome {
    let to_mm = |x: f64, y: f64| map.to_mm(x, y);
    match job.mode {
        Mode::Diameter => Outcome::Diameter(measure_diameter(img, &to_mm, window)),
        Mode::Thread => Outcome::Thread(scan_edges(img, &to_mm, window).map(|scan| {
            let fit = measure_thread(&scan.left_mm, &scan.right_mm).map_err(|e| format!("{e:?}"));
            let teeth = inspect(&scan.left_mm, &scan.right_mm, &ThreadSpec::unified(job.tpi))
                .map_err(|e| format!("{e:?}"));
            Box::new(ThreadOutcome { scan, fit, teeth })
        })),
    }
}

/// Start the worker; `repaint` wakes the window whenever an event is sent.
pub fn spawn(
    cmds: Receiver<Cmd>,
    events: Sender<Event>,
    slot: LiveSlot,
    full_res: FullRes,
    repaint: impl Fn() + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let send = |e: Event| {
            let _ = events.send(e);
            repaint();
        };
        let mut cam: Option<PylonCamera> = None;
        let mut live = false;
        loop {
            // while live, poll for commands without waiting; otherwise sleep until one arrives
            let cmd = if live && cam.is_some() {
                match cmds.try_recv() {
                    Ok(c) => Some(c),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(_) => return,
                }
            } else {
                match cmds.recv_timeout(Duration::from_millis(200)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            match cmd {
                Some(Cmd::Quit) => return,
                Some(Cmd::Connect) => match PylonCamera::open(0) {
                    Ok(c) => {
                        let (w, h) = c.size();
                        cam = Some(c);
                        send(Event::Connected(true));
                        send(Event::Status(format!("camera connected, {w} x {h}")));
                    }
                    Err(e) => send(Event::Status(format!("could not open the camera: {e}"))),
                },
                Some(Cmd::Disconnect) => {
                    live = false;
                    cam = None;
                    send(Event::Connected(false));
                    send(Event::Status("camera disconnected".into()));
                }
                Some(Cmd::Live(on)) => live = on,
                Some(Cmd::Measure(job)) => match cam.as_mut() {
                    None => send(Event::MeasureFailed("connect the camera first".into())),
                    Some(c) => {
                        let t0 = Instant::now();
                        match c.grab_mean(BURST, RetryPolicy::default()) {
                            Ok(m) => {
                                let grab = t0.elapsed();
                                let t1 = Instant::now();
                                match ImageView::new(m.width, m.height, &m.pixels) {
                                    Some(img) => {
                                        let (found, outcomes) = run_job(&job, &img);
                                        let frame = Frame8 {
                                            width: m.width,
                                            height: m.height,
                                            scale: 1,
                                            pixels: to_u8(&m.pixels),
                                        };
                                        let measured = Measured {
                                            job,
                                            outcomes,
                                            found,
                                            grab,
                                            compute: t1.elapsed(),
                                        };
                                        send(Event::Measured(Box::new(measured), frame));
                                    }
                                    None => send(Event::MeasureFailed(
                                        "the camera returned an image of the wrong size".into(),
                                    )),
                                }
                            }
                            Err(e) => send(Event::MeasureFailed(format!("grab failed: {e}"))),
                        }
                    }
                },
                None => {}
            }
            if live {
                if let Some(c) = cam.as_mut() {
                    let (w, h) = c.size();
                    match c.grab() {
                        Ok(f) => {
                            let full = full_res.load(Ordering::Relaxed);
                            let frame = live_frame(f.pixels(), w, h, full);
                            // only wake the window if it has consumed the previous frame
                            let fresh = slot.lock().map(|mut s| s.replace(frame).is_none());
                            if fresh.unwrap_or(false) {
                                send(Event::FrameReady);
                            }
                        }
                        Err(e) => {
                            live = false;
                            send(Event::LiveStopped);
                            send(Event::Status(format!("live view stopped: {e}")));
                        }
                    }
                    // about 8 frames a second is plenty for aiming and costs the link little
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halve_averages_two_by_two_blocks_with_rounding() {
        // 4 x 2: blocks (10, 20, 30, 41) -> 25.25 -> 25 and (0, 0, 0, 1) -> 0.25 -> 0
        let px = [10, 20, 0, 0, 30, 41, 0, 1];
        let f = halve(&px, 4, 2);
        assert_eq!((f.width, f.height, f.scale), (2, 1, 2));
        assert_eq!(f.pixels, vec![25, 0]);
        // 255 stays 255 (no overflow in the sum)
        assert_eq!(halve(&[255; 16], 4, 4).pixels, vec![255; 4]);
    }

    #[test]
    fn live_frame_is_full_resolution_only_when_asked() {
        let px = [10, 20, 0, 0, 30, 41, 0, 1];
        let full = live_frame(&px, 4, 2, true);
        assert_eq!((full.width, full.height, full.scale), (4, 2, 1));
        assert_eq!(full.pixels, px.to_vec());
        let half = live_frame(&px, 4, 2, false);
        assert_eq!((half.width, half.height, half.scale), (2, 1, 2));
        assert_eq!(half.pixels, vec![25, 0]);
    }

    #[test]
    fn windows_follow_the_part_only_when_taught_and_never_too_far() {
        let w = [DiameterWindow {
            rows: (900, 1000),
            cols: (1000, 1500),
        }];
        let at = |top_row, centre_col| PartPosition {
            top_row,
            centre_col,
        };
        let taught = Some(at(100, 1250.0));
        // fixed windows stay put wherever the part is, even if it was not found
        assert_eq!(
            place(&w, None, &Err(LocateError::NoPart), 2448, 2048),
            Ok(w.to_vec())
        );
        // followed: moved by the part's move
        assert_eq!(
            place(&w, taught, &Ok(at(130, 1230.4)), 2448, 2048),
            Ok(vec![DiameterWindow {
                rows: (930, 1030),
                cols: (980, 1480),
            }])
        );
        // no part, or one too far off: refused with the robot's code
        let none = place(&w, taught, &Err(LocateError::NoPart), 2448, 2048).unwrap_err();
        assert_eq!(none.code(), "PART_NOT_FOUND");
        let far = place(&w, taught, &Ok(at(100, 1351.0)), 2448, 2048).unwrap_err();
        assert_eq!(far, NotPlaced::Misplaced { rows: 0, cols: 101 });
        assert_eq!(far.code(), "PART_MISPLACED");
        // within the limit, but the moved window would leave the image
        assert_eq!(
            far.to_string(),
            "the part sits level and 101 px to the right from where the boxes were taught (at most 100 px either way)"
        );
        let up = NotPlaced::Misplaced { rows: -5, cols: -3 }.to_string();
        assert!(
            up.starts_with("the part sits 5 px higher and 3 px to the left"),
            "{up}"
        );
        // within the limit, but the moved window would leave the image: said as that
        let edge = place(&w, taught, &Ok(at(100, 1270.0)), 1510, 2048).unwrap_err();
        assert_eq!(edge, NotPlaced::OffImage);
        assert_eq!(edge.code(), "PART_MISPLACED");
    }

    #[test]
    fn to_u8_rounds_and_clamps() {
        assert_eq!(
            to_u8(&[0.4, 0.5, 254.6, 300.0, -3.0]),
            vec![0, 1, 255, 255, 0]
        );
    }
}
