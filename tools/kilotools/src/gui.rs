//! The window: one form per job, one job at a time, and a log below.

use crate::bench::{self, Mode, What};
use crate::task::Ctx;
use crate::{builder, datagen, icon};
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

const ACCENT: Color32 = Color32::from_rgb(90, 200, 255);
const GOOD: Color32 = Color32::from_rgb(110, 200, 130);
const BAD: Color32 = Color32::from_rgb(235, 110, 110);
/// Older log lines are dropped beyond this.
const MAX_LOG: usize = 5000;

pub fn run(root: PathBuf) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("kilotools")
            .with_inner_size([920.0, 720.0])
            .with_min_inner_size([680.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "kilotools",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(App::new(root)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("cannot open the window: {e}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Build,
    Bench,
    Ping,
    Datagen,
    Icon,
}

enum Event {
    Log(String),
    Done(Result<Option<PathBuf>, String>),
}

struct Job {
    name: &'static str,
    events: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

struct App {
    root: PathBuf,
    tab: Tab,
    job: Option<Job>,
    /// How the last job ended.
    outcome: Option<(String, bool)>,
    log: Vec<String>,
    reports: Vec<PathBuf>,

    build: builder::Options,
    build_target: String,
    bench: bench::Options,
    bench_binary: String,
    bench_cmd: String,
    bench_cwd: String,
    bench_players: String,
    ping_host: String,
    ping_port: u16,
    minecraft_dir: String,
    java: String,
    versions: Vec<(String, bool)>,
}

impl App {
    fn new(root: PathBuf) -> Self {
        let minecraft = datagen::default_minecraft_dir();
        let mut app = Self {
            tab: Tab::Build,
            job: None,
            outcome: None,
            log: Vec::new(),
            reports: Vec::new(),
            build: Default::default(),
            build_target: String::new(),
            bench: Default::default(),
            bench_binary: String::new(),
            bench_cmd: String::new(),
            bench_cwd: String::new(),
            bench_players: "50,100,200".into(),
            ping_host: "127.0.0.1".into(),
            ping_port: 25565,
            minecraft_dir: minecraft.to_string_lossy().into_owned(),
            java: "java".into(),
            versions: Vec::new(),
            root,
        };
        app.refresh_reports();
        app.refresh_versions();
        app
    }

    fn refresh_reports(&mut self) {
        self.reports = std::fs::read_dir(bench::reports_dir(&self.root))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "pdf"))
            .collect();
        self.reports.sort();
        self.reports.reverse();
    }

    fn refresh_versions(&mut self) {
        self.versions = datagen::installed_versions(Path::new(self.minecraft_dir.trim()))
            .into_iter()
            .map(|v| (v, false))
            .collect();
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        name: &'static str,
        work: impl FnOnce(&Ctx) -> anyhow::Result<Option<PathBuf>> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.log.clear();
        self.outcome = None;
        let (tx, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let job_ctx = {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            Ctx::new(
                move |line| {
                    let _ = tx.send(Event::Log(line));
                    ctx.request_repaint();
                },
                cancel.clone(),
            )
        };
        let ctx = ctx.clone();
        let thread = std::thread::spawn(move || {
            let result = work(&job_ctx).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Event::Done(result));
            ctx.request_repaint();
        });
        self.job = Some(Job {
            name,
            events,
            cancel,
            thread,
        });
    }

    fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let mut done = None;
        loop {
            match job.events.try_recv() {
                Ok(Event::Log(text)) => self.log.extend(text.lines().map(str::to_owned)),
                Ok(Event::Done(r)) => done = Some(r),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done.get_or_insert(Err("the job crashed".into()));
                    break;
                }
            }
        }
        let excess = self.log.len().saturating_sub(MAX_LOG);
        self.log.drain(..excess);
        if let Some(result) = done {
            let name = job.name;
            self.job = None;
            self.outcome = Some(match result {
                Ok(Some(path)) => (format!("{name}: {}", path.display()), true),
                Ok(None) => (format!("{name}: done"), true),
                Err(e) => (format!("{name}: {e}"), false),
            });
            self.refresh_reports();
        }
    }

    /// The button that starts a job; disabled while one runs.
    fn start_button(&self, ui: &mut egui::Ui, label: &str) -> bool {
        ui.add_space(10.0);
        let text = RichText::new(label).strong().size(15.0);
        let button = egui::Button::new(text).min_size(egui::vec2(150.0, 32.0));
        ui.add_enabled(self.job.is_none(), button).clicked()
    }

    fn build_tab(&mut self, ui: &mut egui::Ui) {
        title(
            ui,
            "Build",
            "Compile the server for this machine or another target.",
        );
        let o = &mut self.build;
        let mut debug = o.dev;
        ui.horizontal(|ui| {
            ui.label("Profile");
            ui.selectable_value(&mut debug, false, "Release");
            ui.selectable_value(&mut debug, true, "Debug");
        });
        o.dev = debug;
        ui.checkbox(&mut o.check, "Check formatting, lints and tests first");
        ui.checkbox(&mut o.package, "Package to dist/ with a SHA-256 file");
        ui.checkbox(&mut o.clean, "Clean first");
        ui.checkbox(&mut o.run, "Run the server afterwards (Stop ends it)");
        ui.horizontal(|ui| {
            ui.label("Target");
            field(ui, &mut self.build_target, "this machine");
        });
        if self.start_button(ui, "Build") {
            let mut o = self.build.clone();
            o.target = optional(&self.build_target);
            let root = self.root.clone();
            self.start(ui.ctx(), "Build", move |ctx| {
                builder::run(&root, &o, ctx).map(Some)
            });
        }
    }

    fn bench_tab(&mut self, ui: &mut egui::Ui) {
        title(
            ui,
            "Benchmark",
            "Measure startup and load. Results go to bench/reports as PDF and JSON.",
        );
        let o = &mut self.bench;
        ui.horizontal(|ui| {
            for (what, label) in [
                (What::All, "Everything"),
                (What::Startup, "Startup only"),
                (What::Load, "Load only"),
                (What::Players, "Players"),
            ] {
                ui.selectable_value(&mut o.what, what, label);
            }
        });
        ui.add_space(6.0);
        egui::Grid::new("bench")
            .num_columns(4)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                if matches!(o.what, What::All | What::Startup) {
                    ui.label("Cold starts");
                    ui.add(egui::DragValue::new(&mut o.runs).range(1..=1000));
                    ui.label("Settle time");
                    ui.add(
                        egui::DragValue::new(&mut o.settle)
                            .range(0.0..=60.0)
                            .speed(0.1)
                            .suffix(" s"),
                    );
                    ui.end_row();
                }
                if matches!(o.what, What::All | What::Players) {
                    ui.label("Players");
                    field(ui, &mut self.bench_players, "50,100,200");
                    ui.label("Time for each");
                    ui.add(
                        egui::DragValue::new(&mut o.duration)
                            .range(1.0..=3600.0)
                            .suffix(" s"),
                    );
                    ui.end_row();
                    ui.label("Chat every");
                    ui.add(
                        egui::DragValue::new(&mut o.chat_interval)
                            .range(0.1..=3600.0)
                            .suffix(" s"),
                    );
                    ui.label("Stalled clients");
                    ui.add(egui::DragValue::new(&mut o.stalled).range(0..=1000));
                    ui.end_row();
                }
                if matches!(o.what, What::All | What::Load) {
                    ui.label("Request");
                    egui::ComboBox::from_id_salt("mode")
                        .selected_text(o.mode.name())
                        .show_ui(ui, |ui| {
                            for m in Mode::ALL {
                                ui.selectable_value(&mut o.mode, m, m.name());
                            }
                        });
                    ui.label("Load time");
                    ui.add(
                        egui::DragValue::new(&mut o.duration)
                            .range(1.0..=3600.0)
                            .suffix(" s"),
                    );
                    ui.end_row();
                    ui.label("Clients");
                    ui.add(egui::DragValue::new(&mut o.concurrency).range(1..=20000));
                    ui.label("Client threads");
                    ui.add(egui::DragValue::new(&mut o.threads).range(1..=256));
                    ui.end_row();
                }
                ui.label("Server threads");
                ui.add(egui::DragValue::new(&mut o.workers).range(0..=256));
                ui.label("Port");
                ui.add(egui::DragValue::new(&mut o.port).range(1..=65535));
                ui.end_row();
            });
        let mut build = !o.no_build;
        ui.checkbox(&mut build, "Build a release first");
        o.no_build = !build;
        ui.collapsing("More options", |ui| {
            egui::Grid::new("more")
                .num_columns(2)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Server CPUs");
                    field(ui, &mut o.server_cpus, "auto, none, 2,3 or 0-5");
                    ui.end_row();
                    ui.label("Idle and cooldown");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut o.idle)
                                .range(0.0..=600.0)
                                .suffix(" s"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut o.cooldown)
                                .range(0.0..=600.0)
                                .suffix(" s"),
                        );
                    });
                    ui.end_row();
                    ui.label("Probe interval");
                    ui.add(
                        egui::DragValue::new(&mut o.probe_interval)
                            .range(0.0..=10000.0)
                            .suffix(" ms"),
                    );
                    ui.end_row();
                    ui.label("Connections");
                    ui.checkbox(&mut o.graceful_close, "Close with FIN, as real clients do");
                    ui.end_row();
                    ui.label("Kilocore binary");
                    field(ui, &mut self.bench_binary, "the release build");
                    ui.end_row();
                    ui.label("Other server");
                    field(ui, &mut self.bench_cmd, "java -jar paper.jar nogui");
                    ui.end_row();
                    ui.label("Its folder");
                    field(ui, &mut self.bench_cwd, "working directory");
                    ui.end_row();
                });
        });
        if self.start_button(ui, "Run benchmark") {
            let mut o = self.bench.clone();
            o.binary = optional(&self.bench_binary).map(Into::into);
            o.cmd = optional(&self.bench_cmd);
            let counts: Vec<usize> = self
                .bench_players
                .split(',')
                .filter_map(|n| n.trim().parse().ok())
                .collect();
            if !counts.is_empty() {
                o.players = counts;
            }
            o.cwd = optional(&self.bench_cwd).map(Into::into);
            let root = self.root.clone();
            self.start(ui.ctx(), "Benchmark", move |ctx| {
                bench::run(&root, &o, ctx).map(Some)
            });
        }
        if !self.reports.is_empty() {
            ui.add_space(10.0);
            ui.label(RichText::new("Reports").strong());
            for path in self.reports.iter().take(8) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if ui.link(name).clicked() {
                    open(path);
                }
            }
        }
    }

    fn ping_tab(&mut self, ui: &mut egui::Ui) {
        title(
            ui,
            "Ping",
            "Ask a server for its status, as the multiplayer list does.",
        );
        ui.horizontal(|ui| {
            ui.label("Server");
            field(ui, &mut self.ping_host, "127.0.0.1");
            ui.add(egui::DragValue::new(&mut self.ping_port).range(1..=65535));
        });
        if self.start_button(ui, "Ping") {
            let (host, port) = (self.ping_host.trim().to_owned(), self.ping_port);
            self.start(ui.ctx(), "Ping", move |ctx| {
                bench::ping(&host, port, 777, ctx).map(|()| None)
            });
        }
    }

    fn datagen_tab(&mut self, ui: &mut egui::Ui) {
        title(
            ui,
            "Protocol data",
            "Generate packet IDs, registries and tags in src/net/versions from installed vanilla clients.",
        );
        egui::Grid::new("datagen")
            .num_columns(2)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                ui.label("Minecraft folder");
                if field(ui, &mut self.minecraft_dir, ".minecraft").changed() {
                    self.refresh_versions();
                }
                ui.end_row();
                ui.label("Java");
                field(ui, &mut self.java, "java");
                ui.end_row();
            });
        ui.add_space(6.0);
        if self.versions.is_empty() {
            ui.label("No installed versions in this folder.");
        }
        ui.horizontal_wrapped(|ui| {
            for (name, selected) in &mut self.versions {
                ui.checkbox(selected, name.as_str());
            }
        });
        let selected: Vec<String> = self
            .versions
            .iter()
            .filter(|v| v.1)
            .map(|v| v.0.clone())
            .collect();
        if self.start_button(ui, "Generate") {
            if selected.is_empty() {
                self.outcome = Some(("Protocol data: select a version".into(), false));
                return;
            }
            let mut o = datagen::Options::defaults(&self.root);
            o.minecraft_dir = self.minecraft_dir.trim().into();
            o.java = optional(&self.java).unwrap_or_else(|| "java".into()).into();
            self.start(ui.ctx(), "Protocol data", move |ctx| {
                for version in selected {
                    ctx.check()?;
                    o.version = version;
                    datagen::run(&o, &mut |l| ctx.log(l))?;
                }
                Ok(None)
            });
        }
    }

    fn icon_tab(&mut self, ui: &mut egui::Ui) {
        title(
            ui,
            "Server icon",
            "Write the placeholder server-icon.png. This replaces the current one.",
        );
        if self.start_button(ui, "Write icon") {
            let path = self.root.join("server-icon.png");
            self.start(ui.ctx(), "Server icon", move |_| {
                icon::write(&path)?;
                Ok(Some(path))
            });
        }
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(job) = &self.job {
                ui.spinner();
                ui.label(format!("{} is running", job.name));
                let stopping = job.cancel.load(Ordering::Relaxed);
                let label = if stopping { "Stopping" } else { "Stop" };
                if ui
                    .add_enabled(!stopping, egui::Button::new(label))
                    .clicked()
                {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            } else if let Some((text, ok)) = &self.outcome {
                ui.colored_label(if *ok { GOOD } else { BAD }, text);
            } else {
                ui.weak("Output appears here.");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.log.is_empty() && ui.button("Copy log").clicked() {
                    ui.ctx().copy_text(self.log.join("\n"));
                }
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        egui::Panel::left("tabs").exact_size(150.0).show(ui, |ui| {
            ui.add_space(10.0);
            ui.label(RichText::new("kilotools").size(20.0).strong().color(ACCENT));
            ui.add_space(12.0);
            for (tab, label) in [
                (Tab::Build, "Build"),
                (Tab::Bench, "Benchmark"),
                (Tab::Ping, "Ping"),
                (Tab::Datagen, "Protocol data"),
                (Tab::Icon, "Server icon"),
            ] {
                let text = RichText::new(label).size(14.0);
                ui.selectable_value(&mut self.tab, tab, text);
                ui.add_space(2.0);
            }
        });
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(280.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                self.status_line(ui);
                ui.separator();
                let height = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show_rows(ui, height, self.log.len(), |ui, rows| {
                        for line in &self.log[rows] {
                            let text = RichText::new(line).monospace();
                            ui.add(egui::Label::new(text).extend());
                        }
                    });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match self.tab {
                    Tab::Build => self.build_tab(ui),
                    Tab::Bench => self.bench_tab(ui),
                    Tab::Ping => self.ping_tab(ui),
                    Tab::Datagen => self.datagen_tab(ui),
                    Tab::Icon => self.icon_tab(ui),
                });
        });
    }

    /// Closing the window stops the job, so no server keeps running unseen.
    fn on_exit(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.thread.join();
        }
    }
}

fn title(ui: &mut egui::Ui, text: &str, about: &str) {
    ui.add_space(8.0);
    ui.heading(text);
    ui.weak(about);
    ui.add_space(10.0);
}

fn field(ui: &mut egui::Ui, value: &mut String, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(300.0),
    )
}

fn optional(s: &str) -> Option<String> {
    Some(s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Opens a file with the system's default program.
fn open(path: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(path).spawn();
}
