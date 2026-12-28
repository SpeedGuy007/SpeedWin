//! Progress model and stage runner shared by the native UI and the headless CLI.
//!
//! Every state change arrives as an `Event` from one worker thread. The UI only
//! renders the resulting `Snapshot`, so the progress rail, station cards,
//! telemetry rail and log are always in sync.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const STAGE_COUNT: usize = 4;
pub const STAGE_NAMES: [&str; STAGE_COUNT] = ["Drivers", "Windows Update", "WinGet", "Log"];
pub const STAGE_TITLES: [&str; STAGE_COUNT] = [
    "Reinstall drivers",
    "Install Windows updates",
    "Update WinGet packages",
    "Everything visible",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageStatus {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

impl StageStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Ready",
            Self::Running => "Running…",
            Self::Done => "Done",
            Self::Skipped => "Skipped",
            Self::Failed => "Failed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StageState {
    pub status: StageStatus,
    pub progress: f32, // 0.0 ..= 1.0
}

impl Default for StageState {
    fn default() -> Self {
        Self { status: StageStatus::Pending, progress: 0.0 }
    }
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub percent: u32,
    pub tag: &'static str,
    pub message: String,
    pub ok: bool,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub percent: f32,
    pub title: String,
    pub kicker: String,
    pub stages: [StageState; STAGE_COUNT],
    pub log: Vec<LogEntry>,
    pub running: bool,
    pub finished: bool,
    pub demo: bool,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            percent: 0.0,
            title: "Ready for the run".into(),
            kicker: "Overall progress".into(),
            stages: std::array::from_fn(|_| StageState::default()),
            log: Vec::new(),
            running: false,
            finished: false,
            demo: !cfg!(windows),
        }
    }
}

impl Snapshot {
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Step { stage, local, overall, tag, message, ok } => {
                self.stages[stage].status = StageStatus::Running;
                self.stages[stage].progress = local.clamp(0.0, 1.0);
                self.percent = overall.clamp(0.0, 100.0);
                self.kicker = "Active stage".into();
                self.title = STAGE_TITLES[stage].into();
                self.push_log(tag, message, ok);
            }
            Event::StageDone { stage, skipped, ok } => {
                self.stages[stage].status = if skipped {
                    StageStatus::Skipped
                } else if ok {
                    StageStatus::Done
                } else {
                    StageStatus::Failed
                };
                self.stages[stage].progress = if skipped { 0.0 } else { 1.0 };
            }
            Event::Report(message) => {
                self.percent = 100.0;
                self.kicker = "Run complete".into();
                self.title = "All done".into();
                self.push_log("Log", message, true);
            }
            Event::Finished { ok } => {
                self.running = false;
                self.finished = true;
                if !ok {
                    self.kicker = "Run finished with warnings".into();
                    self.title = "Check the log".into();
                }
            }
        }
    }

    fn push_log(&mut self, tag: &'static str, message: String, ok: bool) {
        self.log.push(LogEntry { percent: self.percent.round() as u32, tag, message, ok });
        if self.log.len() > 400 {
            self.log.drain(0..self.log.len() - 400);
        }
    }

    pub fn text_report(&self) -> String {
        let mut out = String::from("SpeedWin — System run report\n");
        out.push_str(&format!("Progress: {:.0} %\nDemo mode: {}\n\n", self.percent, self.demo));
        for (i, s) in self.stages.iter().enumerate() {
            out.push_str(&format!(
                "{:02} {:<16} {:<10} {:.0} %\n",
                i + 1,
                STAGE_NAMES[i],
                s.status.label(),
                s.progress * 100.0
            ));
        }
        out.push_str("\n--- Log ---\n");
        for entry in &self.log {
            out.push_str(&format!(
                "{:>3} %  {:<8}  {} {}\n",
                entry.percent,
                entry.tag,
                if entry.ok { "✓" } else { ">" },
                entry.message
            ));
        }
        out
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    Step {
        stage: usize,
        local: f32,
        overall: f32,
        tag: &'static str,
        message: String,
        ok: bool,
    },
    StageDone { stage: usize, skipped: bool, ok: bool },
    Report(String),
    Finished { ok: bool },
}

/// A stage-emitting sink used by the platform command layer.
pub trait Emit: Send {
    fn step(&mut self, local: f32, tag: &'static str, message: String, ok: bool);
    fn failed(&self) -> bool;
}

/// Applies each step to the worker's own snapshot (for the final report) and
/// forwards it to the UI channel.
struct DispatchEmit<'a> {
    tx: &'a std::sync::mpsc::Sender<Event>,
    snapshot: &'a mut Snapshot,
    stage: usize,
    from: f32,
    to: f32,
    failed: bool,
}

impl Emit for DispatchEmit<'_> {
    fn step(&mut self, local: f32, tag: &'static str, message: String, ok: bool) {
        let local = local.clamp(0.0, 1.0);
        if !ok {
            self.failed = true;
        }
        let overall = self.from + (self.to - self.from) * local;
        dispatch(
            Event::Step {
                stage: self.stage,
                local,
                overall,
                tag,
                message,
                ok,
            },
            self.snapshot,
            self.tx,
        );
    }

    fn failed(&self) -> bool {
        self.failed
    }
}

fn dispatch(ev: Event, snapshot: &mut Snapshot, tx: &std::sync::mpsc::Sender<Event>) {
    snapshot.apply(ev.clone());
    let _ = tx.send(ev);
}

/// Owns the optional worker thread and cancellation flag.
pub struct Runner {
    cancel: Option<Arc<AtomicBool>>,
}

impl Default for Runner {
    fn default() -> Self {
        Self { cancel: None }
    }
}

impl Runner {
    pub fn is_running(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| !c.is_cancelled())
    }

    pub fn cancel(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// `selected` chooses which of the three maintenance stages run; the report
    /// stage always runs at the end.
    pub fn start(
        &mut self,
        tx: std::sync::mpsc::Sender<Event>,
        selected: [bool; 3],
        demo: bool,
    ) {
        self.cancel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        thread::spawn(move || {
            let ok = run_stages(&tx, selected, demo, &cancel);
            let _ = tx.send(Event::Finished { ok });
        });
    }
}

trait AtomicCancel {
    fn is_cancelled(&self) -> bool;
}
impl AtomicCancel for AtomicBool {
    fn is_cancelled(&self) -> bool {
        self.load(Ordering::SeqCst)
    }
}

fn run_stages(
    tx: &std::sync::mpsc::Sender<Event>,
    selected: [bool; 3],
    demo: bool,
    cancel: &Arc<AtomicBool>,
) -> bool {
    // Overall ranges mirror the video: 0–25, 25–50, 50–90, 90–100.
    let ranges = [(0.0, 25.0), (25.0, 50.0), (50.0, 90.0), (90.0, 100.0)];
    let mut all_ok = true;
    let mut snapshot = Snapshot { demo, ..Snapshot::default() };

    for stage in 0..STAGE_COUNT {
        if cancel.is_cancelled() {
            break;
        }
        let (from, to) = ranges[stage];
        if stage < 3 && !selected[stage] {
            dispatch(Event::StageDone { stage, skipped: true, ok: true }, &mut snapshot, tx);
            continue;
        }

        let mut emit = DispatchEmit { tx, snapshot: &mut snapshot, stage, from, to, failed: false };
        let stage_ok = if demo {
            crate::commands::run_demo_stage(stage, &mut emit, cancel)
        } else {
            crate::commands::run_real_stage(stage, &mut emit, cancel)
        };
        let finished_ok = stage_ok && !emit.failed();
        all_ok &= finished_ok;
        dispatch(Event::StageDone { stage, skipped: false, ok: finished_ok }, &mut snapshot, tx);
    }

    if !cancel.is_cancelled() {
        let report = crate::commands::write_report(&snapshot);
        dispatch(Event::Report(report), &mut snapshot, tx);
    }
    all_ok
}

/// UTC timestamp without pulling in a date/time crate: "YYYY-MM-DD_HH-MM-SS".
pub fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}_{hour:02}-{minute:02}-{second:02}")
}

/// Sleep that returns early when cancelled.
pub fn wait_or_cancel(cancel: &Arc<AtomicBool>, dur: Duration) -> bool {
    let step = Duration::from_millis(20);
    let mut left = dur;
    while left > Duration::ZERO {
        if cancel.is_cancelled() {
            return false;
        }
        let slice = left.min(step);
        thread::sleep(slice);
        left -= slice;
    }
    !cancel.is_cancelled()
}
