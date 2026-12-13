// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live OS Installer: one window for Mac and Windows that does what docs/INSTALL.md has the player
//! paste into a terminal. It finds the MPC (Developer mode on), fetches the latest signed release
//! (or takes a package file dropped on the window), copies it in, runs its install.sh, and starts
//! or stops Live OS. After that, Live OS updates itself from Settings (docs/updates.md).
//!
//! The window only shows; a worker thread holds the SSH connection and does the work, one job
//! at a time, and reports back over a channel.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod package;
mod ssh;
mod steps;

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui;
use steps::Unit;
use update::feed::Manifest;

const DEFAULT_HOST: &str = "mpc-key-37.local";
/// Live OS's amber (crates/ui/ui/theme.slint), for the button that does the next step.
const AMBER: egui::Color32 = egui::Color32::from_rgb(0xff, 0x6a, 0x13);

fn style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
    ctx.style_mut(|s| {
        use egui::{FontId, TextStyle};
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(26.0));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.visuals.selection.bg_fill = AMBER;
    });
}

/// A step: a numbered card, dimmed until it can be used.
fn step(ui: &mut egui::Ui, n: u8, title: &str, done: bool, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).corner_radius(8.0).inner_margin(14.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let mark = if done { "✔".to_string() } else { n.to_string() };
            ui.label(egui::RichText::new(mark).strong().size(16.0).color(if done { egui::Color32::from_rgb(0x4c, 0xd9, 0x7b) } else { AMBER }));
            ui.label(egui::RichText::new(title).strong().size(17.0));
        });
        ui.add_space(4.0);
        body(ui);
    });
    ui.add_space(8.0);
}

/// The button that does the next step: amber.
fn primary(ui: &mut egui::Ui, enabled: bool, text: &str) -> bool {
    let b = egui::Button::new(egui::RichText::new(text).strong().color(if enabled { egui::Color32::BLACK } else { egui::Color32::GRAY })).fill(if enabled { AMBER } else { ui.visuals().widgets.inactive.bg_fill });
    ui.add_enabled(enabled, b).clicked()
}

enum Job {
    Connect { host: String, password: Option<String> },
    Install(Source),
    Start,
    Stop,
    Uninstall { all: bool },
}

#[derive(Clone)]
enum Source {
    Latest(Manifest),
    File(PathBuf),
}

enum News {
    Log(String),
    NeedPassword,
    Connected(Unit),
    Latest(Result<Manifest, String>),
    Progress(u8),
    Done(Result<String, String>),
}

fn worker(jobs: Receiver<Job>, news: Sender<News>, ctx: egui::Context) {
    let say = |n: News| {
        let _ = news.send(n);
        ctx.request_repaint();
    };
    let mut conn: Option<ssh::Ssh> = None;
    for job in jobs {
        let mut log = |l: &str| say(News::Log(l.to_string()));
        let result = match job {
            Job::Connect { host, password } => {
                conn = None;
                log(&format!("Connecting to {host}…"));
                match ssh::Ssh::connect(&host, password.as_deref()) {
                    Ok(mut s) => match steps::probe(&mut s) {
                        Ok(u) => {
                            say(News::Connected(u.clone()));
                            conn = Some(s);
                            say(News::Latest(package::latest()));
                            Ok(format!("Connected: {}", if u.model.is_empty() { "an MPC".into() } else { u.model }))
                        }
                        Err(e) => Err(e),
                    },
                    Err(ssh::ConnectError::NeedPassword) => {
                        say(News::NeedPassword);
                        Err("The MPC asks for a password.".into())
                    }
                    Err(ssh::ConnectError::Other(e)) => Err(e),
                }
            }
            job => match conn.as_mut() {
                None => Err("Not connected.".into()),
                Some(s) => {
                    let r = match job {
                        Job::Install(src) => {
                            let pkg = match src {
                                Source::Latest(m) => {
                                    log(&format!("Downloading Live OS {}…", m.version));
                                    package::download(&m, &mut |p| say(News::Progress(p))).map(|d| (m.file.clone(), d))
                                }
                                Source::File(p) => package::from_file(&p),
                            };
                            match pkg {
                                Ok((file, data)) => steps::install(s, &file, &data, &mut log).map(|()| "Installed. Press Start Live OS to run it.".to_string()),
                                Err(e) => Err(e),
                            }
                        }
                        Job::Start => steps::start(s, &mut log).map(|()| "Live OS is starting on the MPC: its screen goes dark for a few seconds.".to_string()),
                        Job::Stop => steps::stop(s, &mut log).map(|()| "The MPC app is back.".to_string()),
                        Job::Uninstall { all } => steps::uninstall(s, all, &mut log).map(|()| "Live OS is removed.".to_string()),
                        Job::Connect { .. } => unreachable!(),
                    };
                    if let Ok(u) = steps::probe(s) {
                        say(News::Connected(u));
                    }
                    r
                }
            },
        };
        say(News::Done(result));
    }
}

struct App {
    jobs: Sender<Job>,
    news: Receiver<News>,
    host: String,
    last_host: String,
    password: String,
    ask_password: bool,
    unit: Option<Unit>,
    latest: Option<Result<Manifest, String>>,
    file: Option<PathBuf>,
    busy: bool,
    progress: Option<u8>,
    status: Result<String, String>,
    log: Vec<String>,
    confirm_remove: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> App {
        let (jobs, rx) = channel();
        let (tx, news) = channel();
        let ctx = cc.egui_ctx.clone();
        style(&ctx);
        std::thread::spawn(move || worker(rx, tx, ctx));
        let mut app = App {
            jobs,
            news,
            host: DEFAULT_HOST.into(),
            last_host: DEFAULT_HOST.into(),
            password: String::new(),
            ask_password: false,
            unit: None,
            latest: None,
            file: None,
            busy: false,
            progress: None,
            status: Ok(String::new()),
            log: Vec::new(),
            confirm_remove: false,
        };
        // Screenshots for the docs: a unit that is connected, with a release found.
        if std::env::var("LIVEOS_INSTALLER_DEMO").is_ok() {
            app.unit = Some(Unit { model: "Akai Professional MPC Key 37 G2".into(), installed: "0.1.0".into(), running: false });
            app.latest = Some(Ok(Manifest { format: 1, version: "0.2.0".into(), file: "live-os-0.2.0-aarch64.tar.gz".into(), url: String::new(), sha256: String::new(), size: 1, notes: String::new() }));
            app.log = vec!["Connecting to mpc-key-37.local…".into(), "Connected: Akai Professional MPC Key 37 G2".into()];
            app.status = Ok("Connected: Akai Professional MPC Key 37 G2".into());
        }
        app
    }

    fn send(&mut self, job: Job) {
        self.busy = true;
        self.progress = None;
        self.status = Ok("Working…".into());
        let _ = self.jobs.send(job);
    }

    fn take_news(&mut self) {
        while let Ok(n) = self.news.try_recv() {
            match n {
                News::Log(l) => self.log.push(l),
                News::NeedPassword => self.ask_password = true,
                News::Connected(u) => self.unit = Some(u),
                News::Latest(l) => self.latest = Some(l),
                News::Progress(p) => self.progress = Some(p),
                News::Done(r) => {
                    self.busy = false;
                    self.progress = None;
                    match &r {
                        Ok(m) => self.log.push(m.clone()),
                        Err(e) => self.log.push(format!("Error: {e}")),
                    }
                    self.status = r;
                }
            }
        }
    }

    fn source(&self) -> Option<Source> {
        match (&self.file, &self.latest) {
            (Some(f), _) => Some(Source::File(f.clone())),
            (None, Some(Ok(m))) => Some(Source::Latest(m.clone())),
            _ => None,
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.take_news();
        // A package file dropped on the window.
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            match package::check_file(&p) {
                Ok(_) => self.file = Some(p),
                Err(e) => self.status = Err(e),
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::central_panel(&ctx.style()).inner_margin(20.0)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("LIVE OS").strong().size(13.0).color(AMBER));
                ui.label(egui::RichText::new(format!("INSTALLER {}", env!("CARGO_PKG_VERSION"))).size(13.0).weak());
            });
            ui.heading("Put Live OS on your MPC");
            ui.label("Made for the MPC Key 37 G2; other Gen 2 models are untested. Restart the MPC at any time and the normal MPC app is back.");
            ui.add_space(12.0);

            let connected = self.unit.is_some();
            let installed = self.unit.as_ref().is_some_and(|u| !u.installed.is_empty());
            step(ui, 1, "Connect to the MPC", connected, |ui| {
                ui.label("On the MPC: Menu > Preferences > Enhancements, turn on Enable Enhancements and Developer Panel. Then hold SHIFT, press MENU and choose Developer. Your computer must be on the same Wi-Fi.");
                ui.horizontal(|ui| {
                    ui.label("MPC address");
                    if ui.add_enabled(!self.busy, egui::TextEdit::singleline(&mut self.host).desired_width(190.0)).changed() {
                        self.ask_password = false;
                        self.password.clear();
                    }
                    if self.ask_password {
                        ui.label("Password");
                        ui.add_enabled(!self.busy, egui::TextEdit::singleline(&mut self.password).password(true).desired_width(110.0));
                    }
                    let go = if connected { "Connect again" } else { "Connect" };
                    let clicked = if connected { ui.add_enabled(!self.busy, egui::Button::new(go)).clicked() } else { primary(ui, !self.busy && !self.host.trim().is_empty(), go) };
                    if clicked {
                        let host = self.host.trim().to_string();
                        if host != self.last_host {
                            self.ask_password = false;
                            self.password.clear();
                            self.last_host = host.clone();
                        }
                        let password = self.ask_password.then(|| self.password.clone());
                        self.unit = None;
                        self.latest = None;
                        self.send(Job::Connect { host, password });
                    }
                });
                match &self.unit {
                    Some(u) => {
                        let what = u.describe();
                        ui.label(egui::RichText::new(format!("{}  ·  {what}", if u.model.is_empty() { "MPC" } else { &u.model })).strong());
                    }
                    None => {
                        ui.small("Can't find mpc-key-37.local? Type the MPC's IP address (Menu > Preferences > Wi-Fi).");
                    }
                }
            });

            ui.add_enabled_ui(connected, |ui| {
                let latest = match self.source() {
                    Some(Source::Latest(m)) => Some(m.version),
                    _ => None,
                };
                let label = steps::install_label(self.unit.as_ref().map(|u| u.installed.as_str()), latest.as_deref());
                let up_to_date = matches!((self.unit.as_ref(), &self.latest), (Some(u), Some(Ok(m))) if u.installed == m.version) && self.file.is_none();
                step(ui, 2, "Install", up_to_date, |ui| {
                    let mut use_latest = false;
                    match (&self.file, &self.latest) {
                        (Some(f), _) => {
                            ui.horizontal(|ui| {
                                ui.label(format!("Package: {}", f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                                use_latest = ui.small_button("Use the latest release").clicked();
                            });
                        }
                        (None, Some(Ok(m))) => {
                            ui.label(format!("Latest release: Live OS {}. Its signature is checked before it installs.", m.version));
                        }
                        (None, Some(Err(e))) => {
                            ui.colored_label(ui.visuals().warn_fg_color, format!("No release found: {e}"));
                        }
                        (None, None) => {
                            ui.label(if connected { "Looking for the latest release…" } else { "Connect first." });
                        }
                    }
                    if use_latest {
                        self.file = None;
                    }
                    ui.horizontal(|ui| {
                        if primary(ui, !self.busy && self.source().is_some() && !up_to_date, &label) {
                            if let Some(src) = self.source() {
                                self.send(Job::Install(src));
                            }
                        }
                        ui.small("or drop a package file (live-os-<version>-aarch64.tar.gz) on this window");
                    });
                    if connected {
                        ui.small("After this, Live OS updates itself: Settings > UPDATES on the MPC.");
                    }
                });

                step(ui, 3, "Play", self.unit.as_ref().is_some_and(|u| u.running), |ui| {
                    ui.label("Save your projects first: starting Live OS closes the MPC app.");
                    ui.small("To get back to the MPC app at any time: hold SHIFT + MENU for 2 seconds on the MPC, or restart it.");
                    ui.horizontal(|ui| {
                        if primary(ui, !self.busy && installed, "Start Live OS") {
                            self.send(Job::Start);
                        }
                        if ui.add_enabled(!self.busy && installed, egui::Button::new("Back to the MPC app")).clicked() {
                            self.send(Job::Stop);
                        }
                    });
                    ui.collapsing("Remove Live OS", |ui| {
                        ui.label("Removes Live OS from the MPC. Your sounds and presets stay unless you remove everything.");
                        ui.horizontal(|ui| {
                            if !self.confirm_remove {
                                if ui.add_enabled(!self.busy && installed, egui::Button::new("Remove…")).clicked() {
                                    self.confirm_remove = true;
                                }
                            } else {
                                if ui.add_enabled(!self.busy && installed, egui::Button::new("Remove Live OS, keep my sounds")).clicked() {
                                    self.confirm_remove = false;
                                    self.send(Job::Uninstall { all: false });
                                }
                                if ui.add_enabled(!self.busy && installed, egui::Button::new("Remove everything")).clicked() {
                                    self.confirm_remove = false;
                                    self.send(Job::Uninstall { all: true });
                                }
                                if ui.button("Cancel").clicked() {
                                    self.confirm_remove = false;
                                }
                            }
                        });
                    });
                });
            });

            ui.horizontal(|ui| {
                if self.busy {
                    ui.spinner();
                }
                if let Some(p) = self.progress {
                    ui.add(egui::ProgressBar::new(p as f32 / 100.0).desired_width(200.0).show_percentage().fill(AMBER));
                }
                match &self.status {
                    Ok(m) => ui.label(m.as_str()),
                    Err(e) => ui.colored_label(ui.visuals().error_fg_color, e.as_str()),
                };
            });
            ui.collapsing("Details", |ui| {
                egui::ScrollArea::vertical().stick_to_bottom(true).max_height(160.0).show(ui, |ui| {
                    for l in &self.log {
                        ui.monospace(l);
                    }
                });
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([700.0, 760.0]).with_title("Live OS Installer").with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("Live OS Installer", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
