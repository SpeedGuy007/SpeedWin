//! SpeedWin — native Windows 11 maintenance app in Rust.
//!
//! The interface is a direct implementation of the instrument shown in the
//! promo film: one visible run through Drivers, Windows Update, WinGet and a
//! readable report, with a live progress rail and a telemetry log.

mod commands;
mod engine;

use std::sync::{mpsc, Arc};

use eframe::egui;
use egui::{
    Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout,
    RichText, Sense, SidePanel, Stroke, StrokeKind, TopBottomPanel, Vec2,
};
use engine::{Event, Runner, Snapshot, StageStatus, STAGE_NAMES};

const DISPLAY: &str = "SpeedWin Display";
const MONO: &str = "SpeedWin Mono";
const MONO_MEDIUM: &str = "SpeedWin Mono Medium";

const SIGNAL: Color32 = Color32::from_rgb(241, 78, 31);
const SIGNAL_SOFT: Color32 = Color32::from_rgb(245, 183, 159);
const OK: Color32 = Color32::from_rgb(140, 216, 177);
const PANEL: Color32 = Color32::from_rgb(21, 24, 29);
const PANEL_2: Color32 = Color32::from_rgb(29, 34, 41);
const RAIL: Color32 = Color32::from_rgb(18, 21, 26);
const LOG_BG: Color32 = Color32::from_rgb(16, 19, 23);
const LINE: Color32 = Color32::from_rgb(50, 56, 66);
const TRACK: Color32 = Color32::from_rgb(42, 48, 57);
const TEXT: Color32 = Color32::from_rgb(242, 243, 245);
const SOFT: Color32 = Color32::from_rgb(181, 189, 200);
const MUTED: Color32 = Color32::from_rgb(141, 150, 163);
const DIM: Color32 = Color32::from_rgb(117, 126, 139);

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let cli_demo = args.iter().any(|a| a == "--demo");
    let headless = args.iter().any(|a| a == "--no-gui");
    let demo = cli_demo || !cfg!(windows);

    if headless {
        return run_headless(demo);
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(Vec2::new(1280.0, 760.0))
            .with_min_inner_size(Vec2::new(980.0, 620.0))
            .with_title("SpeedWin — Windows 11"),
        ..Default::default()
    };

    eframe::run_native(
        "SpeedWin",
        options,
        Box::new(move |cc| {
            setup_fonts(&cc.egui_ctx);
            setup_style(&cc.egui_ctx);
            Ok(Box::new(SpeedWinApp::new(demo, cli_demo)))
        }),
    )
}

/// Text-only run for automation and verification on any platform.
fn run_headless(demo: bool) -> eframe::Result<()> {
    let (tx, rx) = mpsc::channel::<Event>();
    let mut runner = Runner::default();
    runner.start(tx, [true, true, true], demo);
    let mut snap = Snapshot { demo, ..Snapshot::default() };
    for ev in rx {
        snap.apply(ev.clone());
        if let Event::Step { tag, message, ok, .. } = &ev {
            println!("[{tag:>8}] {} {message}", if *ok { "OK" } else { "!!" });
        }
    }
    println!("{:.0} % — {}", snap.percent, snap.title);
    println!("{}", snap.text_report());
    Ok(())
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        DISPLAY.to_owned(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/SpaceGrotesk[wght].ttf"))),
    );
    fonts.font_data.insert(
        MONO.to_owned(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"))),
    );
    fonts.font_data.insert(
        MONO_MEDIUM.to_owned(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf"))),
    );
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, DISPLAY.to_owned());
    fonts
        .families
        .get_mut(&FontFamily::Monospace)
        .unwrap()
        .insert(0, MONO.to_owned());
    fonts
        .families
        .insert(FontFamily::Name(DISPLAY.into()), vec![DISPLAY.to_owned()]);
    fonts
        .families
        .insert(FontFamily::Name(MONO.into()), vec![MONO.to_owned(), MONO_MEDIUM.to_owned()]);
    ctx.set_fonts(fonts);
}

fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    style.visuals.panel_fill = PANEL;
    style.visuals.window_fill = PANEL;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.widgets.noninteractive.bg_fill = PANEL_2;
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, SOFT);
    style.visuals.widgets.inactive.bg_fill = PANEL_2;
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 44, 53);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.active.bg_fill = SIGNAL;
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    style.visuals.selection.bg_fill = SIGNAL;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, SIGNAL);
    style.visuals.faint_bg_color = PANEL_2;
    ctx.set_style(style);
}

fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DISPLAY.into()))
}
fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MONO.into()))
}
fn label(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(mono(size)).color(color)
}

struct SpeedWinApp {
    snapshot: Snapshot,
    runner: Runner,
    rx: mpsc::Receiver<Event>,
    selected: [bool; 3],
    demo: bool,
    cli_demo: bool,
    elevated: bool,
}

impl SpeedWinApp {
    fn new(demo: bool, cli_demo: bool) -> Self {
        Self {
            snapshot: Snapshot { demo, ..Snapshot::default() },
            runner: Runner::default(),
            rx: mpsc::channel::<Event>().1,
            selected: [true, true, true],
            demo,
            cli_demo,
            elevated: commands::is_elevated(),
        }
    }

    fn start(&mut self) {
        self.snapshot = Snapshot {
            demo: self.demo,
            ..Snapshot::default()
        };
        let (tx, rx) = mpsc::channel::<Event>();
        self.rx = rx;
        self.runner.start(tx, self.selected, self.demo);
        self.snapshot.running = true;
    }

    fn paint_logo(&self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::hover());
        let p = ui.painter();
        p.rect_stroke(
            rect.shrink(1.0),
            CornerRadius::ZERO,
            Stroke::new(1.5_f32, TEXT),
            StrokeKind::Middle,
        );
        let x = rect.left() + 6.0;
        let w = rect.width() - 11.0;
        for (i, col) in [(0.35, TEXT), (0.64, SIGNAL)] {
            let y = rect.top() + rect.height() * i;
            p.line_segment([egui::pos2(x, y), egui::pos2(x + w * 0.65, y)], Stroke::new(2.2_f32, col));
            p.line_segment(
                [egui::pos2(x + w * 0.65, y), egui::pos2(x + w * 0.45, y + 4.5)],
                Stroke::new(2.2_f32, col),
            );
            p.line_segment(
                [egui::pos2(x + w * 0.45, y + 4.5), egui::pos2(x + w, y + 4.5)],
                Stroke::new(2.2_f32, col),
            );
        }
    }
}

impl eframe::App for SpeedWinApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(ev) = self.rx.try_recv() {
            self.snapshot.apply(ev);
        }
        if self.runner.is_running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        // ── Top bar ────────────────────────────────────────────────────────
        TopBottomPanel::top("bar")
            .exact_height(58.0)
            .frame(Frame::NONE.fill(PANEL))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(24.0);
                    self.paint_logo(ui);
                    ui.add_space(10.0);
                    ui.label(RichText::new("SpeedWin").font(display(20.0)).strong().color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(24.0);
                        let mode = if self.demo { "Demo mode" } else { "System run" };
                        ui.label(label(mode, 11.0, MUTED));
                        ui.add_space(14.0);
                        ui.separator();
                        ui.add_space(14.0);
                        ui.label(label("Windows 11 · Rust", 11.0, SOFT));
                    });
                });
                hairline(ui, LINE);
            });

        // ── Right telemetry rail ──────────────────────────────────────────
        SidePanel::right("rail")
            .exact_width(288.0)
            .resizable(false)
            .frame(Frame::NONE.fill(RAIL))
            .show(ctx, |ui| {
                ui.add_space(24.0);
                ui.label(label("Log", 11.0, MUTED));
                ui.add_space(12.0);
                for (i, name) in [
                    "Device drivers",
                    "Update check",
                    "WinGet packages",
                    "System report",
                ]
                .iter()
                .enumerate()
                {
                    let state = &self.snapshot.stages[i];
                    let (txt, col) = match state.status {
                        StageStatus::Pending => ("waiting", DIM),
                        StageStatus::Running => ("running…", SIGNAL_SOFT),
                        StageStatus::Done => ("✓ done", OK),
                        StageStatus::Skipped => ("skipped", DIM),
                        StageStatus::Failed => ("failed", SIGNAL),
                    };
                    ui.horizontal(|ui| {
                        ui.label(label(*name, 12.0, SOFT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(label(txt, 11.0, col));
                        });
                    });
                    hairline(ui, Color32::from_rgb(38, 44, 53));
                    ui.add_space(10.0);
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(22.0);
                    ui.label(label("Free & Open Source", 11.0, SOFT));
                    ui.label(label("Windows 11 only", 11.0, DIM));
                    let admin = if self.elevated { "Administrator: yes" } else { "Administrator: no" };
                    ui.label(label(admin, 11.0, if self.elevated { OK } else { SIGNAL_SOFT }));
                });
            });

        // ── Main instrument ───────────────────────────────────────────────
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(PANEL))
            .show(ctx, |ui| {
                ui.add_space(22.0);
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    ui.vertical(|ui| {
                        ui.label(label(self.snapshot.kicker.clone(), 11.0, MUTED));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(self.snapshot.title.clone())
                                .font(display(28.0))
                                .color(TEXT),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::BOTTOM), |ui| {
                        ui.add_space(28.0);
                        let pct = self.snapshot.percent.round() as u32;
                        let full = format!("{pct:>3} %");
                        let galley = ui.fonts(|f| f.layout_no_wrap(full, display(64.0), TEXT));
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(galley.size().x + 6.0, 68.0),
                            Sense::hover(),
                        );
                        ui.painter().galley(egui::pos2(rect.left(), rect.top() + 2.0), galley, TEXT);
                    });
                });
                ui.add_space(18.0);

                // Progress rail + tick marks
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    let width = ui.available_width() - 28.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, CornerRadius::ZERO, TRACK);
                    let fill_w = rect.width() * (self.snapshot.percent / 100.0).clamp(0.0, 1.0);
                    if fill_w > 0.0 {
                        p.rect_filled(
                            egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height())),
                            CornerRadius::ZERO,
                            SIGNAL,
                        );
                    }
                    let ticks = (rect.width() / 21.0) as usize;
                    for i in 1..ticks {
                        let x = rect.left() + i as f32 * 21.0;
                        p.line_segment(
                            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                            Stroke::new(2.0_f32, PANEL),
                        );
                    }
                });
                ui.add_space(20.0);

                // Four station cards
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    let width = ui.available_width() - 28.0;
                    ui.columns(4, |cols| {
                        for (i, col) in cols.iter_mut().enumerate() {
                            col.set_width(width / 4.0 - 6.0);
                            station_card(col, i, &self.snapshot);
                        }
                    });
                });
                ui.add_space(16.0);

                // Log box
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    let avail = ui.available_size_before_wrap();
                    let rect = egui::Rect::from_min_size(
                        ui.cursor().min,
                        Vec2::new(avail.x - 28.0, avail.y - 92.0),
                    );
                    ui.allocate_rect(rect, Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, CornerRadius::ZERO, LOG_BG);
                    p.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0_f32, LINE), StrokeKind::Middle);

                    let inner = rect.shrink(12.0);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner)
                            .layout(Layout::top_down(Align::LEFT)),
                    );
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .show(&mut child, |ui| {
                            if self.snapshot.log.is_empty() {
                                ui.label(
                                    label("> SpeedWin ready. Start the run to see each step.", 12.0, MUTED),
                                );
                            }
                            for entry in &self.snapshot.log {
                                let tag_col = if entry.ok { SIGNAL } else { SIGNAL_SOFT };
                                ui.horizontal(|ui| {
                                    ui.label(label(format!("{:>3} %", entry.percent), 11.0, DIM));
                                    ui.add_space(8.0);
                                    ui.label(label(entry.tag, 11.0, tag_col));
                                    ui.add_space(10.0);
                                    let msg_col = if entry.ok { SOFT } else { SIGNAL_SOFT };
                                    ui.label(label(&entry.message, 11.5, msg_col));
                                });
                            }
                        });
                });

                // Actions
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    let running = self.runner.is_running();
                    let btn_text = if running { "Cancel" } else { "Start run" };
                    let btn = egui::Button::new(
                        RichText::new(btn_text).font(mono(12.0)).color(Color32::WHITE),
                    )
                    .fill(SIGNAL)
                    .stroke(Stroke::new(1.0_f32, SIGNAL))
                    .corner_radius(CornerRadius::ZERO)
                    .min_size(Vec2::new(126.0, 34.0));
                    if ui.add(btn).clicked() {
                        if running {
                            self.runner.cancel();
                        } else {
                            self.start();
                        }
                    }
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(label("Reset", 12.0, SOFT))
                                .fill(PANEL_2)
                                .stroke(Stroke::new(1.0_f32, LINE))
                                .corner_radius(CornerRadius::ZERO)
                                .min_size(Vec2::new(82.0, 34.0)),
                        )
                        .clicked()
                    {
                        self.runner.cancel();
                        self.snapshot = Snapshot { demo: self.demo, ..Snapshot::default() };
                    }

                    ui.add_space(16.0);
                    ui.label(label("Stages:", 11.0, DIM));
                    for i in 0..3 {
                        ui.add_space(6.0);
                        let text_col = if self.selected[i] { SOFT } else { DIM };
                        if ui
                            .checkbox(&mut self.selected[i], label(STAGE_NAMES[i], 11.0, text_col))
                            .changed()
                        {
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(28.0);
                        if cfg!(windows) && !self.cli_demo {
                            ui.add_space(10.0);
                            ui.checkbox(&mut self.demo, label("Demo mode", 11.0, SOFT));
                        }
                        ui.label(label("v0.1.0", 11.0, DIM));
                    });
                });
                ui.add_space(14.0);
            });
    }
}

fn hairline(ui: &mut egui::Ui, color: Color32) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [egui::pos2(rect.left(), rect.top()), egui::pos2(rect.right(), rect.top())],
        Stroke::new(1.0_f32, color),
    );
}

fn station_card(ui: &mut egui::Ui, idx: usize, snap: &Snapshot) {
    let state = &snap.stages[idx];
    let height = 124.0;
    let rect = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), height));
    ui.allocate_rect(rect, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, PANEL_2);
    p.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0_f32, LINE), StrokeKind::Middle);
    let accent = match state.status {
        StageStatus::Running => SIGNAL,
        StageStatus::Done => OK,
        StageStatus::Failed => SIGNAL,
        _ => Color32::from_rgb(75, 83, 96),
    };
    p.rect_filled(
        egui::Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())),
        CornerRadius::ZERO,
        accent,
    );

    let inner = rect.shrink2(Vec2::new(14.0, 12.0));
    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner)
                            .layout(Layout::top_down(Align::LEFT)),
                    );
    child.label(label(format!("{:02}", idx + 1), 11.0, DIM));
    child.add_space(8.0);
    child.label(RichText::new(STAGE_NAMES[idx]).font(display(17.0)).color(TEXT));
    let meta_col = match state.status {
        StageStatus::Running => SIGNAL_SOFT,
        StageStatus::Done => OK,
        StageStatus::Failed => SIGNAL,
        _ => MUTED,
    };
    child.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
        let bar = egui::Rect::from_min_size(
            egui::pos2(inner.left(), inner.bottom() - 5.0),
            Vec2::new(inner.width(), 5.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::ZERO, TRACK);
        if state.progress > 0.0 {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * state.progress, 5.0)),
                CornerRadius::ZERO,
                if state.status == StageStatus::Done { OK } else { SIGNAL },
            );
        }
        ui.add_space(10.0);
        ui.label(label(state.status.label(), 10.5, meta_col));
    });
}
