//! The TUI's state machine: what is on screen, and how keys change it.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use citrus_core::output::Cancel;
use citrustool::deliver::Progress;
use citrustool::deliver::places::{PlacesEnv, find_azahar, find_sd_cards};
use citrustool::front::guide::{self, Target};
use citrustool::front::requests::{ExportElfRequest, SEND_CHOICES, SendRequest};
use citrustool::front::settings::{ModDestination, Settings};
use citrustool::front::setup;
use citrustool::ops::Outcome;
use ratatui::Frame;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use crate::browser::{Browser, Draw, EntryKind};
use crate::dialog::{Dialog, TextField};
use crate::worker::Job;
use citrustool::ops::NeedsConfirmation;

/// The smallest terminal the layout is drawn in.
pub const MIN_WIDTH: u16 = 40;
/// Tall enough for the help overlay.
pub const MIN_HEIGHT: u16 = HELP.len() as u16 + 2;

/// The keys, for the help overlay.
/// The width of the help's key column.
const HELP_KEYS_WIDTH: usize = 20;

pub const HELP: &[(&str, &str)] = &[
    ("Up/Down, PgUp/PgDn", "move or scroll"),
    ("Enter", "open the selected folder, or a project's files"),
    ("Right", "open the selected folder, also a project's"),
    ("i", "info of the selected title or project"),
    ("v", "verify the selected title"),
    ("x", "unpack the selected title, or decompress code"),
    ("n", "new project from the selected homebrew ELF"),
    ("b", "build the selected project (choose the target)"),
    ("m", "send the selected project's changes as a mod"),
    ("t", "send the selected or built CIA to the 3DS"),
    ("e", "ELF of a project, CIA or CXI (E replaces it)"),
    ("w", "text of the selected project: search, edit, export"),
    ("g", "textures of the selected project: PNG export, import"),
    ("s", "setup: keys, seeds, how to play"),
    ("k", "key details"),
    ("Esc", "back, or cancel the running action"),
    ("Ctrl-C", "cancel the running action, or quit"),
    ("?", "this help"),
    ("q", "quit"),
];

/// What the main area shows.
pub enum Screen {
    Browser,
    Report {
        title: String,
        outcome: std::result::Result<Outcome, String>,
        /// The report's lines, built once.
        lines: Vec<Line<'static>>,
        scroll: usize,
    },
    Running {
        what: String,
        started: Instant,
    },
    Dialog(Dialog),
    /// Setup: the guide, and a path being typed for one of its actions.
    Setup(Option<(SetupInput, TextField)>),
    /// A mod would replace files CitrusTool did not write: `y` runs `retry` replacing them.
    Confirm {
        text: String,
        retry: Dialog,
    },
    /// How the CIA goes to the 3DS: copied over FTP or installed with FBI.
    Send {
        cia: PathBuf,
        focus: usize,
    },
    /// A project's game text (CitrusTool-Text).
    Text(Box<crate::text::TextScreen>),
    /// A project's files with their kinds.
    Files(Box<crate::files::FilesScreen>),
    /// A project's textures (CitrusTool-Texture).
    Textures(Box<crate::texture::TextureScreen>),
}

/// What a path typed on the setup screen is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupInput {
    /// A console dump folder to derive the keys from.
    Dump,
    /// An Azahar or Citra key file to import.
    KeyFile,
    /// The 3DS's address on the network.
    Console,
    /// AzaharPlus's data folder.
    Azahar,
    /// The SD-card folder CIAs are copied to over FTP.
    CiaFolder,
    /// ftpd's port.
    Port,
    /// Where to export the key file.
    KeysExport,
}

impl Screen {
    /// A report of `outcome`, its lines built once.
    pub fn report(title: String, outcome: std::result::Result<Outcome, String>) -> Screen {
        let lines = crate::report::lines(&title, &outcome);
        Screen::Report {
            title,
            outcome,
            lines,
            scroll: 0,
        }
    }
}

/// A message in the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Info(String),
    Error(String),
}

pub struct App {
    /// The Files screen a text file was opened from: Esc on the Text screen returns to it.
    files_behind: Option<Box<crate::files::FilesScreen>>,
    pub browser: Browser,
    pub keys: Option<PathBuf>,
    pub screen: Screen,
    pub status: Option<Status>,
    pub help: bool,
    /// Run actions on the UI thread (tests and headless use).
    pub run_now: bool,
    /// Set by SIGINT, SIGTERM or SIGHUP: cancel the running action, then quit.
    pub terminate: Cancel,
    job: Option<Job>,
    quit: bool,
    /// After the running action succeeds, select this new entry in the browser.
    select_after: Option<PathBuf>,
    /// The running action is a build: its output and target, for the next step after it.
    building: Option<(PathBuf, Option<Target>)>,
    /// Use the default key file when no `keys` is given (the app; tests leave it off).
    pub default_keys: bool,
    /// The next setup action may replace an existing key file.
    replace_keys: bool,
    /// The format `e` in Setup exports the key file in.
    pub keys_format: citrustool::keys_cmd::ExportFormat,
    /// The report's visible height and line count at the last draw, for paging.
    view: std::cell::Cell<(usize, usize)>,
    /// The console, the AzaharPlus folder and the last mod destination.
    pub settings: Settings,
    /// Where the settings are kept (the app; tests set a temporary one or none).
    pub settings_file: Option<PathBuf>,
    /// The browsed folder last remembered in the settings (checked once per change).
    pub browsed: Option<PathBuf>,
    /// Where to look for AzaharPlus (the app; tests leave it off).
    pub places: Option<PlacesEnv>,
    /// Where SD cards get mounted.
    pub mount_roots: Vec<PathBuf>,
    /// The running action sends a mod: its dialog, to run again if the user agrees to replace.
    retry: Option<Dialog>,
    /// The report on show is of a CIA that was just built: `t` sends it.
    report_cia: Option<PathBuf>,
    /// Ctrl-C was pressed once with unsaved text edits; the next one quits.
    quit_anyway: bool,
}

impl App {
    pub fn new(dir: PathBuf, keys: Option<PathBuf>) -> App {
        App {
            browser: Browser::new(dir),
            keys,
            screen: Screen::Browser,
            status: None,
            help: false,
            run_now: false,
            terminate: Cancel::default(),
            job: None,
            quit: false,
            select_after: None,
            building: None,
            default_keys: false,
            replace_keys: false,
            keys_format: citrustool::keys_cmd::ExportFormat::Azahar,
            view: std::cell::Cell::new((0, 0)),
            settings: Settings::default(),
            settings_file: None,
            browsed: None,
            places: None,
            mount_roots: Vec::new(),
            retry: None,
            report_cia: None,
            quit_anyway: false,
            files_behind: None,
        }
    }

    /// AzaharPlus's user folder: the one in the settings, or the one found on this machine.
    pub fn azahar(&self) -> Option<PathBuf> {
        let chosen = self.settings.azahar_dir.as_deref();
        match &self.places {
            Some(env) => find_azahar(env, chosen),
            None => chosen
                .filter(|dir| dir.is_dir())
                .map(std::path::Path::to_path_buf),
        }
    }

    /// Writes the settings; a failure goes to the status line.
    fn save_settings(&mut self) {
        if let Some(file) = &self.settings_file
            && let Err(err) = self.settings.save(file)
        {
            self.status = Some(Status::Error(format!(
                "cannot remember the settings in {}: {err}",
                file.display()
            )));
        }
    }

    /// Why the open mod dialog cannot send now, if it cannot.
    fn mod_blocked(&self, dialog: &Dialog) -> Option<&'static str> {
        let request = dialog.mod_request()?;
        guide::destination_target(&request, &self.settings, self.azahar(), &self.browser.dir).err()
    }

    /// The CIA `t` sends: the one selected in the browser, or the one the report is about.
    fn sendable(&self) -> Option<PathBuf> {
        match &self.screen {
            Screen::Report { .. } => self.report_cia.clone(),
            Screen::Browser => self.browser.selected().and_then(|entry| {
                matches!(
                    entry.kind,
                    EntryKind::Title(citrus_core::detect::FileKind::Cia)
                )
                .then(|| entry.path.clone())
            }),
            _ => None,
        }
    }

    /// The key file a job (info, verify, unpack, build, ELF export) is given: only one the user
    /// gave. Without one the job reads the default key file if it is there, and else works on
    /// unencrypted titles only, as the CLI does without `--keys`. Setup keeps [`Self::key_file`].
    pub fn job_key_file(&self) -> Option<PathBuf> {
        self.keys.clone()
    }

    /// The key file in use: the one given, or the default one when the app allows it.
    pub fn key_file(&self) -> Option<PathBuf> {
        self.keys.clone().or_else(|| {
            self.default_keys
                .then(citrus_core::keys::default_key_file)
                .flatten()
        })
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }

    /// Starts `f` as the running action, titled `what`.
    pub fn start(
        &mut self,
        what: impl Into<String>,
        f: impl FnOnce(&Cancel) -> Result<Outcome> + Send + 'static,
    ) {
        self.start_with(what, None, f);
    }

    /// [`App::start`], showing the `progress` that `f` reports to.
    pub fn start_with(
        &mut self,
        what: impl Into<String>,
        progress: Option<Progress>,
        f: impl FnOnce(&Cancel) -> Result<Outcome> + Send + 'static,
    ) {
        let what = what.into();
        self.report_cia = None;
        let mut job = if self.run_now {
            Job::now(what.clone(), f)
        } else {
            Job::spawn(what.clone(), f)
        };
        if let Some(progress) = progress {
            job = job.with_progress(progress);
        }
        self.job = Some(job);
        self.screen = Screen::Running {
            what,
            started: Instant::now(),
        };
        self.tick();
    }

    /// Takes the result of a finished action; after a termination signal, cancels it and quits
    /// once it has ended.
    pub fn tick(&mut self) {
        self.browser.detect_pending_within(
            citrustool::front::listing::DETECT_PER_TICK,
            citrustool::front::listing::DETECT_TIME_PER_TICK,
        );
        if self.browsed.as_ref() != Some(&self.browser.dir) {
            self.browsed = Some(self.browser.dir.clone());
            self.settings
                .remember_folder(&self.browser.dir, self.settings_file.as_deref());
        }
        if self.terminate.is_cancelled() {
            match &self.job {
                Some(job) => job.cancel(),
                None => {
                    self.quit = true;
                    return;
                }
            }
        }
        let Some(job) = &self.job else { return };
        let Some((result, notes)) = job.poll() else {
            return;
        };
        let job = self.job.take().expect("checked above");
        let retry = self.retry.take();
        match result {
            Err(err) if retry.is_some() && err.downcast_ref::<NeedsConfirmation>().is_some() => {
                let text = err
                    .downcast_ref::<NeedsConfirmation>()
                    .map(|needs| needs.0.clone())
                    .unwrap_or_default();
                self.select_after = None;
                self.building = None;
                self.status = None;
                self.screen = Screen::Confirm {
                    text,
                    retry: retry.expect("checked above"),
                };
            }
            Err(err) if job.is_cancelled() && citrustool::is_cancelled(&err) => {
                self.select_after = None;
                self.building = None;
                self.screen = Screen::Browser;
                self.status = Some(Status::Info(format!("{}: cancelled", job.what)));
            }
            Err(err) => {
                self.select_after = None;
                self.building = None;
                self.status = Some(Status::Error(format!("{}: failed", job.what)));
                let mut text = notes.join("\n");
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&setup::for_front_ends(&err));
                self.screen = Screen::report(job.what, Err(text));
            }
            Ok(mut outcome) => {
                outcome.notes.splice(0..0, notes);
                self.status = None;
                self.reselect();
                let built = self.building.take();
                self.report_cia =
                    built
                        .as_ref()
                        .map(|(output, _)| output.clone())
                        .filter(|output| {
                            output
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("cia"))
                        });
                self.screen = Screen::report(job.what, Ok(outcome));
                if let (Some((output, target)), Screen::Report { lines, .. }) =
                    (built, &mut self.screen)
                {
                    let name = output
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let mut head = vec![Line::styled(
                        format!("Built {name}"),
                        crate::palette::status().ok.add_modifier(Modifier::BOLD),
                    )];
                    if let Some(target) = target {
                        head.push(Line::from(target.next_step().to_string()));
                    }
                    head.push(Line::from(""));
                    lines.splice(0..0, head);
                }
            }
        }
    }

    pub fn handle(&mut self, event: Event) {
        if let Event::Paste(text) = &event {
            // a paste only ever types into a dialog's text field; its newlines never run anything
            if self.job.is_none()
                && let Screen::Dialog(dialog) = &mut self.screen
            {
                dialog.paste(text);
            }
            if let Screen::Text(screen) = &mut self.screen {
                screen.paste(text);
            }
            return;
        }
        let Event::Key(key) = event else { return };
        if key.kind != KeyEventKind::Press {
            return;
        }
        let unsaved = matches!(&self.screen, Screen::Text(t) if t.has_unsaved());
        if !unsaved {
            // the warning covers the edits it was given for, not later ones
            self.quit_anyway = false;
        }
        if is_ctrl_c(&key) {
            match &self.job {
                Some(job) => job.cancel(),
                // unsaved text edits: the first Ctrl-C only says so
                None if unsaved && !self.quit_anyway => {
                    self.quit_anyway = true;
                    self.status = Some(Status::Error(
                        "unsaved text edits: w writes them; Ctrl-C again quits without them".into(),
                    ));
                }
                None => self.quit = true,
            }
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        if let Some(job) = &self.job {
            if key.code == KeyCode::Esc {
                job.cancel();
            }
            return;
        }
        if let Screen::Text(screen) = &mut self.screen {
            match screen.handle(key) {
                crate::text::Reply::Stay => {}
                crate::text::Reply::Status(status) => self.status = Some(status),
                crate::text::Reply::Help => self.help = true,
                crate::text::Reply::Close => {
                    self.screen = match self.files_behind.take() {
                        Some(files) => Screen::Files(files),
                        None => Screen::Browser,
                    };
                    self.status = None;
                }
            }
            return;
        }
        if let Screen::Textures(screen) = &mut self.screen {
            match screen.handle(key) {
                crate::texture::Reply::Stay => {}
                crate::texture::Reply::Status(status) => self.status = Some(status),
                crate::texture::Reply::Close => {
                    self.screen = match self.files_behind.take() {
                        Some(files) => Screen::Files(files),
                        None => Screen::Browser,
                    };
                    self.status = None;
                }
                crate::texture::Reply::Start(what, job) => {
                    self.files_behind = None;
                    self.start(what, job);
                }
            }
            return;
        }
        if let Screen::Files(screen) = &mut self.screen {
            match screen.handle(key) {
                crate::files::Reply::Stay => {}
                crate::files::Reply::Close => self.screen = Screen::Browser,
                crate::files::Reply::OpenTextures(path) => {
                    match crate::texture::TextureScreen::open_at(&screen.project, &path) {
                        Ok(textures) => {
                            let Screen::Files(files) = std::mem::replace(
                                &mut self.screen,
                                Screen::Textures(Box::new(textures)),
                            ) else {
                                unreachable!()
                            };
                            self.files_behind = Some(files);
                            self.status = None;
                        }
                        Err(err) => self.status = Some(Status::Error(err)),
                    }
                }
                crate::files::Reply::OpenText(path) => {
                    match crate::text::TextScreen::open_at(&screen.project, &path) {
                        Ok(text) => {
                            let Screen::Files(files) =
                                std::mem::replace(&mut self.screen, Screen::Text(Box::new(text)))
                            else {
                                unreachable!()
                            };
                            self.files_behind = Some(files);
                            self.status = None;
                        }
                        Err(err) => self.status = Some(Status::Error(err)),
                    }
                }
            }
            return;
        }
        if let Screen::Confirm { retry, .. } = &mut self.screen {
            match key.code {
                KeyCode::Char('y') => {
                    let dialog = retry.clone();
                    self.screen = Screen::Dialog(dialog);
                    self.run_dialog_with(true);
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.screen = Screen::Browser;
                    self.status = Some(Status::Info("nothing was replaced".into()));
                }
                _ => {}
            }
            return;
        }
        if let Screen::Send { cia, focus } = &mut self.screen {
            match key.code {
                KeyCode::Up | KeyCode::Down | KeyCode::Tab => *focus = 1 - *focus,
                KeyCode::Enter => {
                    let request = SendRequest::new(cia, SEND_CHOICES[*focus]);
                    match request.action(&self.settings) {
                        Ok((what, action)) => {
                            self.start_with(what, Some(request.progress.clone()), action)
                        }
                        Err(reason) => {
                            self.screen = Screen::Browser;
                            self.status = Some(Status::Error(reason.into()));
                        }
                    }
                }
                KeyCode::Esc => self.screen = Screen::Browser,
                _ => {}
            }
            return;
        }
        if let Screen::Dialog(dialog) = &mut self.screen {
            match key.code {
                KeyCode::Esc => self.screen = Screen::Browser,
                KeyCode::Enter => self.run_dialog(),
                _ => dialog.handle(key),
            }
            return;
        }
        if let Screen::Setup(input) = &mut self.screen {
            match (input.as_mut(), key.code) {
                (Some(_), KeyCode::Esc) => *input = None,
                (Some((SetupInput::Console, field)), KeyCode::Enter) => {
                    let address = field.value().trim().to_string();
                    self.settings.console = (!address.is_empty()).then_some(address);
                    *input = None;
                    self.save_settings();
                }
                (Some((SetupInput::Azahar, field)), KeyCode::Enter) => {
                    let folder = field.value().trim().to_string();
                    self.settings.azahar_dir = (!folder.is_empty()).then(|| folder.into());
                    *input = None;
                    self.save_settings();
                }
                (Some((SetupInput::CiaFolder, field)), KeyCode::Enter) => {
                    let folder = field.value().trim().to_string();
                    if !folder.is_empty() {
                        self.settings.cia_folder = folder;
                    }
                    *input = None;
                    self.save_settings();
                }
                (Some((SetupInput::Port, field)), KeyCode::Enter) => {
                    let text = field.value();
                    *input = None;
                    match text.trim().parse::<u16>() {
                        Ok(port) if port > 0 => {
                            self.settings.ftp_port = port;
                            self.save_settings();
                        }
                        _ => {
                            self.status = Some(Status::Error(format!(
                                "{} is not a port (1 to 65535)",
                                text.trim()
                            )));
                        }
                    }
                }
                (Some((SetupInput::KeysExport, _)), KeyCode::Tab) => {
                    use citrustool::keys_cmd::ExportFormat;
                    self.keys_format = match self.keys_format {
                        ExportFormat::Azahar => ExportFormat::Legacy,
                        ExportFormat::Legacy => ExportFormat::Azahar,
                    };
                }
                (Some((SetupInput::KeysExport, field)), KeyCode::Enter) => {
                    let mut request = citrustool::front::requests::KeysExportRequest::new(
                        &self.browser.dir.join(field.value().trim()),
                    );
                    request.format = self.keys_format;
                    // replacing is asked for once, with r, as for the key file itself
                    request.replace = std::mem::take(&mut self.replace_keys);
                    if request.output.exists() && !request.replace {
                        self.status = Some(Status::Error(format!(
                            "{} exists: press r to replace it, then e again",
                            request.output.display()
                        )));
                        *input = None;
                        return;
                    }
                    let (what, action) = request.action(self.key_file());
                    self.start(what, action);
                }
                (Some((what, field)), KeyCode::Enter) => {
                    let (what, path) = (*what, PathBuf::from(field.value().trim()));
                    self.run_setup(what, path);
                }
                (Some((_, field)), _) => crate::dialog::edit(field, key, &mut false),
                (None, KeyCode::Char('d')) => {
                    *input = Some((SetupInput::Dump, TextField::new("")));
                }
                (None, KeyCode::Char('m')) => {
                    *input = Some((SetupInput::KeyFile, TextField::new("")));
                }
                (None, KeyCode::Char('r')) => self.replace_keys = !self.replace_keys,
                (None, KeyCode::Char('c')) => {
                    let console = self.settings.console.clone().unwrap_or_default();
                    *input = Some((SetupInput::Console, TextField::new(&console)));
                }
                (None, KeyCode::Char('f')) => {
                    let folder = TextField::new(&self.settings.cia_folder);
                    *input = Some((SetupInput::CiaFolder, folder));
                }
                (None, KeyCode::Char('p')) => {
                    let port = TextField::new(&self.settings.ftp_port.to_string());
                    *input = Some((SetupInput::Port, port));
                }
                (None, KeyCode::Char('e')) => {
                    *input = Some((SetupInput::KeysExport, TextField::new("")));
                }
                (None, KeyCode::Char('a')) => {
                    let folder = self
                        .settings
                        .azahar_dir
                        .as_ref()
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_default();
                    *input = Some((SetupInput::Azahar, TextField::new(&folder)));
                }
                (None, KeyCode::Esc | KeyCode::Char('q')) => self.screen = Screen::Browser,
                (None, KeyCode::Char('?')) => self.help = true,
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('s') if matches!(self.screen, Screen::Browser) => {
                self.screen = Screen::Setup(None);
            }
            KeyCode::Char('q') if matches!(self.screen, Screen::Browser) => self.quit = true,
            KeyCode::Esc => self.back(),
            KeyCode::Char('t') if self.sendable().is_some() => {
                if self.settings.console.is_none() {
                    self.status = Some(Status::Error("Set the console address in Setup".into()));
                } else if let Some(cia) = self.sendable() {
                    self.screen = Screen::Send { cia, focus: 0 };
                }
            }
            KeyCode::Char('k') => {
                let keys = self.job_key_file();
                self.start("key status", move |_| {
                    citrustool::ops::keys_status(keys.as_deref())
                });
            }
            _ => self.handle_screen(key),
        }
    }

    /// `i`: the info report of the selected title, or the manifest of the selected project.
    fn info(&mut self) {
        let Some(entry) = self.browser.selected().cloned() else {
            return;
        };
        let keys = self.job_key_file();
        match entry.kind {
            EntryKind::Title(_) => self.start(format!("info {}", entry.name), move |_| {
                citrustool::ops::info(&entry.path, keys.as_deref())
            }),
            EntryKind::Project => self.start(format!("info {}", entry.name), move |_| {
                manifest_text(&entry.path)
            }),
            _ => {}
        }
    }

    /// `v`: the verify report of the selected title.
    fn verify(&mut self) {
        let Some(entry) = self.browser.selected().cloned() else {
            return;
        };
        if let EntryKind::Title(_) = entry.kind {
            let keys = self.job_key_file();
            self.start(format!("verify {}", entry.name), move |cancel| {
                citrustool::ops::verify(&entry.path, keys.as_deref(), cancel)
            });
        }
    }

    /// Enter in a dialog: start its action.
    fn run_dialog(&mut self) {
        self.run_dialog_with(false);
    }

    /// [`App::run_dialog`]; `confirmed` is the user's yes to replacing a mod on a device, the only
    /// way such a mod is replaced.
    fn run_dialog_with(&mut self, confirmed: bool) {
        let Screen::Dialog(dialog) = &self.screen else {
            return;
        };
        if let Some(mut request) = dialog.mod_request() {
            if request.destination != ModDestination::Folder {
                request.replace = confirmed;
            } else {
                request.replace |= confirmed;
            }
            let target = match guide::destination_target(
                &request,
                &self.settings,
                self.azahar(),
                &self.browser.dir,
            ) {
                Ok(target) => target,
                Err(reason) => {
                    self.status = Some(Status::Error(reason.into()));
                    return;
                }
            };
            self.retry = Some(dialog.clone());
            self.settings.mod_destination = Some(request.destination);
            self.save_settings();
            self.building = None;
            self.select_after = None;
            let (what, action) = request.mod_action(target);
            self.start_with(what, Some(request.progress.clone()), action);
            return;
        }
        let output = dialog.output_in(&self.browser.dir);
        self.building =
            matches!(dialog, Dialog::Build { .. }).then(|| (output.clone(), dialog.target()));
        self.select_after = Some(output);
        let (what, action) = dialog.action(self.job_key_file(), &self.browser.dir);
        self.start(what, action);
    }

    /// Runs a setup action on the typed `path` into the key file in use.
    fn run_setup(&mut self, what: SetupInput, path: PathBuf) {
        if !matches!(what, SetupInput::Dump | SetupInput::KeyFile) {
            return;
        }
        let Some(target) = self.key_file() else {
            self.status = Some(Status::Error("no key file to write to".into()));
            return;
        };
        // replacing is asked for once
        let force = std::mem::take(&mut self.replace_keys);
        match what {
            SetupInput::Dump => self.start("keys from the console dump", move |_| {
                setup::derive_from_dump(&path, &target, force)
            }),
            SetupInput::KeyFile => self.start("key import", move |_| {
                setup::import_key_file(&path, &target, force)
            }),
            _ => {}
        }
    }

    /// Lists the browser's folder again and selects what the last action wrote, if it is there.
    fn reselect(&mut self) {
        let Some(path) = self.select_after.take() else {
            let keep = self.browser.selected().map(|e| e.name.clone());
            self.browser.refresh_at(keep.as_deref());
            return;
        };
        if path.parent() == Some(self.browser.dir.as_path()) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let as_folder = format!("{name}/");
            let keep = self.browser.selected().map(|e| e.name.clone());
            self.browser.refresh_at(Some(&as_folder));
            if self.browser.selected().map(|e| e.name.as_str()) != Some(as_folder.as_str()) {
                self.browser.refresh_at(Some(&name));
                if self.browser.selected().map(|e| e.name.as_str()) != Some(name.as_str()) {
                    self.browser.refresh_at(keep.as_deref());
                }
            }
        }
    }

    fn back(&mut self) {
        match self.screen {
            Screen::Browser => {}
            _ => self.screen = Screen::Browser,
        }
    }

    fn handle_screen(&mut self, key: KeyEvent) {
        if let Screen::Browser = self.screen {
            self.browser.resolve_selected();
            match key.code {
                KeyCode::Down => self.browser.move_by(1),
                KeyCode::Up => self.browser.move_by(-1),
                KeyCode::PageDown => self.browser.move_by(10),
                KeyCode::PageUp => self.browser.move_by(-10),
                KeyCode::Home => self.browser.home(),
                KeyCode::End => self.browser.end(),
                KeyCode::Enter
                    if self
                        .browser
                        .selected()
                        .is_some_and(|entry| entry.kind == EntryKind::Project) =>
                {
                    // a project opens as its files, each with its kind; Right enters its folder
                    let project = self.browser.selected().map(|e| e.path.clone());
                    if let Some(project) = project {
                        match crate::files::FilesScreen::open(&project) {
                            Ok(screen) => {
                                self.status = None;
                                self.screen = Screen::Files(Box::new(screen));
                            }
                            Err(err) => self.status = Some(Status::Error(err)),
                        }
                    }
                }
                KeyCode::Enter | KeyCode::Right => {
                    self.status = match self.browser.enter() {
                        Ok(()) => None,
                        Err(message) => Some(Status::Error(message)),
                    }
                }
                KeyCode::Char('i') => self.info(),
                KeyCode::Char('v') => self.verify(),
                KeyCode::Char('x') => {
                    if let Some(entry) = self.browser.selected()
                        && entry.kind == EntryKind::Code
                    {
                        self.screen = Screen::Dialog(Dialog::decompress(&entry.path));
                    } else if let Some(entry) = self.browser.selected()
                        && let EntryKind::Title(kind) = entry.kind
                        && citrustool::front::listing::extractable(kind)
                    {
                        let keys_missing = self
                            .key_file()
                            .as_deref()
                            .and_then(setup::keys_ready)
                            .is_none();
                        let mut dialog = Dialog::extract(&entry.path);
                        dialog.set_keys_missing(keys_missing);
                        self.screen = Screen::Dialog(dialog);
                    }
                }
                KeyCode::Char(letter @ ('b' | 'm')) => {
                    if let Some(entry) = self.browser.selected()
                        && let EntryKind::Project = entry.kind
                    {
                        let destination =
                            self.settings
                                .mod_destination
                                .unwrap_or(if self.azahar().is_some() {
                                    ModDestination::Azahar
                                } else {
                                    ModDestination::Folder
                                });
                        let cards = find_sd_cards(&self.mount_roots);
                        match Dialog::build(&entry.path) {
                            Ok(dialog) => {
                                let dialog = dialog.with_destination(destination, &cards);
                                // m opens the same dialog on its mod target (as in the GUI)
                                let dialog = if letter == 'm' {
                                    dialog.as_mod()
                                } else {
                                    dialog
                                };
                                self.screen = Screen::Dialog(dialog);
                            }
                            Err(err) => self.status = Some(Status::Error(format!("{err:#}"))),
                        }
                    }
                }
                KeyCode::Char(letter @ ('e' | 'E')) => {
                    if let Some(entry) = self.browser.selected()
                        && elf_exportable(entry)
                    {
                        let request = ExportElfRequest::new(&entry.path);
                        // e never replaces an ELF; E does, once asked
                        let replace = letter == 'E';
                        if request.output.exists() && !replace {
                            self.status = Some(Status::Error(format!(
                                "{} exists; E replaces it",
                                request.output.display()
                            )));
                        } else {
                            let keys = self.job_key_file();
                            let (what, action) = request.action(keys, replace);
                            self.start(what, action);
                        }
                    }
                }
                KeyCode::Char('g') => {
                    if let Some(entry) = self.browser.selected()
                        && entry.kind == EntryKind::Project
                    {
                        match crate::texture::TextureScreen::open(&entry.path) {
                            Ok(screen) => {
                                self.status = None;
                                self.screen = Screen::Textures(Box::new(screen));
                            }
                            Err(err) => self.status = Some(Status::Error(err)),
                        }
                    }
                }
                KeyCode::Char('w') => {
                    if let Some(entry) = self.browser.selected()
                        && entry.kind == EntryKind::Project
                    {
                        match crate::text::TextScreen::open(&entry.path) {
                            Ok(screen) => {
                                self.status = None;
                                self.screen = Screen::Text(Box::new(screen));
                            }
                            Err(err) => self.status = Some(Status::Error(err)),
                        }
                    }
                }
                KeyCode::Char('n') => {
                    if let Some(entry) = self.browser.selected()
                        && entry.kind == EntryKind::Elf
                    {
                        self.screen = Screen::Dialog(Dialog::new_project(&entry.path));
                    }
                }
                _ => {}
            }
            return;
        }
        if let Screen::Report { scroll, .. } = &mut self.screen {
            let (height, total) = self.view.get();
            let last = total.saturating_sub(height);
            let page = height.saturating_sub(1).max(1);
            *scroll = match key.code {
                KeyCode::Down => scroll.saturating_add(1),
                KeyCode::Up => scroll.saturating_sub(1),
                KeyCode::PageDown => scroll.saturating_add(page),
                KeyCode::PageUp => scroll.saturating_sub(page),
                KeyCode::Home => 0,
                KeyCode::End => last,
                _ => *scroll,
            }
            .min(last);
        }
    }

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            frame.render_widget(
                Paragraph::new(format!(
                    "terminal too small (needs {MIN_WIDTH}x{MIN_HEIGHT})"
                )),
                area,
            );
            return;
        }
        let [main, status] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        match &self.screen {
            Screen::Browser => self.browser.draw(frame, main),
            Screen::Running { what, started } => {
                let progress = self
                    .job
                    .as_ref()
                    .and_then(|job| job.progress())
                    .map(|p| format!("\n{p}"))
                    .unwrap_or_default();
                let text = format!(
                    "{what} … {}s{progress}\n\nEsc cancels",
                    started.elapsed().as_secs()
                );
                frame.render_widget(
                    Paragraph::new(text).block(Block::bordered().title(" working ")),
                    main,
                );
            }
            Screen::Report {
                title,
                lines,
                scroll,
                ..
            } => crate::report::draw(frame, main, title, lines, *scroll, &self.view),
            Screen::Dialog(dialog) => {
                self.browser.draw(frame, main);
                dialog.draw(frame, main, self.mod_blocked(dialog));
            }
            Screen::Setup(input) => self.draw_setup(frame, main, input.as_ref()),
            Screen::Text(screen) => screen.draw(frame, main),
            Screen::Files(screen) => screen.draw(frame, main),
            Screen::Textures(screen) => screen.draw(frame, main),
            Screen::Confirm { text, .. } => {
                let lines = vec![
                    Line::from(text.clone()),
                    Line::from(""),
                    Line::from("y replace  n keep what is there"),
                ];
                frame.render_widget(
                    Paragraph::new(lines)
                        .wrap(ratatui::widgets::Wrap { trim: false })
                        .block(Block::bordered().title(" replace the mod? ")),
                    main,
                );
            }
            Screen::Send { cia, focus } => {
                let name = cia
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mut lines: Vec<Line> = SEND_CHOICES
                    .iter()
                    .enumerate()
                    .map(|(i, choice)| {
                        let line = Line::from(format!(
                            "{} {}",
                            if i == *focus { '>' } else { ' ' },
                            choice.label()
                        ));
                        if i == *focus {
                            line.style(Style::new().add_modifier(Modifier::BOLD))
                        } else {
                            line
                        }
                    })
                    .collect();
                lines.push(Line::from(""));
                lines.push(Line::from("Up/Down choose  Enter send  Esc cancel"));
                frame.render_widget(
                    Paragraph::new(lines).block(Block::bordered().title(format!(" send {name} "))),
                    main,
                );
            }
        }
        let line = match &self.status {
            Some(Status::Info(text)) => Line::from(text.clone()),
            Some(Status::Error(text)) => Line::styled(text.clone(), crate::palette::status().error),
            None => Line::from(self.footer()),
        };
        frame.render_widget(Paragraph::new(line), status);
        if self.help {
            draw_help(frame, area);
        }
    }
}

impl App {
    /// The footer as shown when no status line covers it.
    pub fn footer_text(&self) -> String {
        self.footer()
    }

    /// The keys of the screen on show: what the selection offers in the browser, the dialog's,
    /// the setup screen's or the report's.
    fn footer(&self) -> String {
        match &self.screen {
            Screen::Browser => {
                let jobs = match self.browser.selected().map(|e| &e.kind) {
                    Some(EntryKind::Title(citrus_core::detect::FileKind::Cia)) => {
                        if self.browser.selected().is_some_and(elf_exportable) {
                            "x unpack  e ELF  i info  v verify  t send to 3DS  "
                        } else {
                            "x unpack  i info  v verify  t send to 3DS  "
                        }
                    }
                    Some(EntryKind::Title(citrus_core::detect::FileKind::Ncch))
                        if self.browser.selected().is_some_and(elf_exportable) =>
                    {
                        "x unpack  e ELF  i info  v verify  "
                    }
                    Some(EntryKind::Title(kind))
                        if citrustool::front::listing::extractable(*kind) =>
                    {
                        "x unpack  i info  v verify  "
                    }
                    Some(EntryKind::Title(_)) => "i info  v verify  ",
                    Some(EntryKind::Elf) => "n new project  ",
                    Some(EntryKind::Code) => "x decompress  ",
                    Some(EntryKind::Project) => {
                        "b build  m mod  w text  e ELF  i info  Enter open  "
                    }
                    Some(EntryKind::Folder | EntryKind::Parent) => "Enter open  ",
                    _ => "",
                };
                format!("{jobs}s setup  k key details  ? help  q quit")
            }
            Screen::Dialog(Dialog::Extract { .. }) => {
                "Enter unpack  Tab next  Space toggle  Esc cancel".into()
            }
            Screen::Dialog(Dialog::Build { .. }) => {
                "Enter build  Tab next  Left/Right choose  Space toggle  Esc cancel".into()
            }
            Screen::Dialog(Dialog::New { .. }) => {
                "Enter create  Tab next  Left/Right logo  Space toggle  Esc cancel".into()
            }
            Screen::Dialog(Dialog::Decompress { .. }) => {
                "Enter decompress  Tab next  Space toggle  Esc cancel".into()
            }
            Screen::Setup(Some((SetupInput::KeysExport, _))) => {
                "Enter export  Tab format  Esc cancel".into()
            }
            Screen::Setup(Some(_)) => "Enter run  Esc cancel".into(),
            Screen::Setup(None) => {
                "d dump  m import  e export  c console  f folder  p port  a AzaharPlus  Esc back"
                    .into()
            }
            Screen::Report { .. } if self.report_cia.is_some() => {
                "t send to 3DS  Esc back  Up/Down PgUp/PgDn scroll  ? help".into()
            }
            Screen::Report { .. } => "Esc back  Up/Down PgUp/PgDn scroll  ? help".into(),
            Screen::Confirm { .. } => "y replace  n keep".into(),
            Screen::Send { .. } => "Enter send  Esc cancel".into(),
            Screen::Running { .. } => "Esc cancel".into(),
            Screen::Text(screen) => screen.footer(),
            Screen::Files(screen) => screen.footer(),
            Screen::Textures(screen) => screen.footer(),
        }
    }

    /// The setup screen: the guide, its two actions, and the path being typed.
    fn draw_setup(&self, frame: &mut Frame, area: Rect, input: Option<&(SetupInput, TextField)>) {
        let key_file = self.key_file();
        let shown = key_file
            .clone()
            .unwrap_or_else(|| PathBuf::from("keys.txt"));
        let keys = key_file.as_deref().and_then(setup::keys_ready);
        let seeds = key_file.as_deref().is_some_and(setup::seeddb_ready);
        let mut lines = Vec::new();
        let azahar = self.azahar();
        for section in guide::setup_sections(
            &shown,
            keys,
            seeds,
            &guide::TUI_ACTIONS,
            self.settings.console.as_deref(),
            azahar.as_deref(),
        ) {
            let mut head = vec![Span::styled(
                section.title,
                Style::new().add_modifier(Modifier::BOLD),
            )];
            if let Some(status) = section.status {
                let style = if ["Ready", "Set", "Found"]
                    .iter()
                    .any(|word| status.starts_with(word))
                {
                    crate::palette::status().ok
                } else {
                    crate::report::warn_style()
                };
                head.push(Span::raw("  "));
                head.push(Span::styled(status, style));
            }
            lines.push(Line::from(head));
            lines.extend(
                section
                    .lines
                    .into_iter()
                    .map(|l| Line::from(format!("  {l}"))),
            );
            if section.title == "Keys" {
                lines.push(Line::from(
                    "  d  use a console dump      m  import a key file",
                ));
                lines.push(Line::from(format!(
                    "  r  replace an existing key file or export [{}]",
                    if self.replace_keys { 'x' } else { ' ' }
                )));
                lines.push(Line::from(
                    "  e  export the key file for another emulator (Tab: Azahar or Citra)",
                ));
            }
            if section.title == "Console" {
                lines.push(Line::from("  c  set the console's address"));
                lines.push(Line::from(format!(
                    "  f  CIA folder on the SD card: {}      p  ftpd port: {}",
                    self.settings.cia_folder, self.settings.ftp_port
                )));
            }
            if section.title == "Emulator" {
                lines.push(Line::from("  a  set the AzaharPlus folder"));
            }
            lines.push(Line::from(""));
        }
        if let Some((what, field)) = input {
            let format = match self.keys_format {
                citrustool::keys_cmd::ExportFormat::Azahar => "Azahar",
                citrustool::keys_cmd::ExportFormat::Legacy => "Citra",
            };
            let label = match what {
                SetupInput::Dump => "Dump folder: ".to_string(),
                SetupInput::KeyFile => "Key file: ".to_string(),
                SetupInput::Console => "Console address: ".to_string(),
                SetupInput::Azahar => "AzaharPlus folder: ".to_string(),
                SetupInput::CiaFolder => "CIA folder: ".to_string(),
                SetupInput::Port => "ftpd port: ".to_string(),
                SetupInput::KeysExport => format!("Export the keys ({format}) to: "),
            };
            let width = usize::from(area.width).saturating_sub(4 + label.len());
            lines.push(Line::styled(
                format!("{label}{}", field.shown(width)),
                Style::new().add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::from("Enter run  Esc cancel"));
        }
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(ratatui::widgets::Wrap { trim: false })
                .block(Block::bordered().title(" Esc back · setup ")),
            area,
        );
    }
}

/// Whether `e` exports the code of `entry`: a project with code, a CIA or a CXI with code.
fn elf_exportable(entry: &crate::browser::Entry) -> bool {
    citrustool::front::listing::has_code(entry)
}

/// The largest manifest shown.
const MAX_MANIFEST: u64 = 1024 * 1024;

/// A project's `citrus.toml` as a report.
fn manifest_text(project: &std::path::Path) -> Result<Outcome> {
    use std::io::Read;
    let path = project.join(citrus_core::project::MANIFEST);
    let mut text = String::new();
    citrus_core::io::open_regular(&path)
        .and_then(|file| file.take(MAX_MANIFEST).read_to_string(&mut text))
        .map_err(|err| anyhow::anyhow!("cannot read {}: {err}", path.display()))?;
    Ok(Outcome {
        text,
        notes: Vec::new(),
        failure: None,
        summary: None,
    })
}

fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn draw_help(frame: &mut Frame, area: Rect) {
    // as wide as the longest line plus the border, but never wider than the terminal
    let longest = HELP
        .iter()
        .map(|(_, what)| HELP_KEYS_WIDTH + 1 + what.chars().count())
        .max()
        .unwrap_or(0);
    let width = (longest as u16 + 2).min(area.width);
    let height = (HELP.len() as u16 + 2).min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(keys, what)| Line::from(format!("{keys:<HELP_KEYS_WIDTH$} {what}")))
        .collect();
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" keys ")),
        popup,
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::time::Duration;

    pub(crate) fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    pub(crate) fn ctrl_c() -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
    }

    /// The screen as text, after drawing `app` at `width`×`height`.
    pub(crate) fn screen(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut text = String::new();
        for y in 0..height {
            for x in 0..width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    pub(crate) fn wait_until_done(app: &mut App) {
        for _ in 0..400 {
            app.tick();
            if !app.is_running() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the job did not end");
    }

    fn waiting_job(cancel: &Cancel) -> Result<Outcome> {
        while !cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(citrus_core::build::BuildError::Cancelled.into())
    }

    #[test]
    fn real_error_after_esc_is_shown() {
        let mut app = App::new(".".into(), None);
        app.start("failing", |cancel: &Cancel| {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(2));
            }
            anyhow::bail!("the output exists")
        });
        app.handle(key(KeyCode::Esc));
        wait_until_done(&mut app);
        match &app.screen {
            Screen::Report {
                outcome: Err(text), ..
            } => assert!(text.contains("the output exists")),
            _ => panic!("the error is not shown"),
        }
    }

    #[test]
    fn cancelled_job_clears_the_pending_selection() {
        let mut app = App::new(".".into(), None);
        app.select_after = Some("somewhere/new".into());
        app.start("waiting", waiting_job);
        app.handle(key(KeyCode::Esc));
        wait_until_done(&mut app);
        assert!(app.select_after.is_none());
    }

    #[test]
    fn q_quits_from_the_browser() {
        let mut app = App::new(".".into(), None);
        app.handle(key(KeyCode::Char('q')));
        assert!(app.should_quit());
    }

    #[test]
    fn esc_cancels_a_running_job() {
        let mut app = App::new(".".into(), None);
        app.start("waiting", waiting_job);
        assert!(app.is_running());
        app.handle(key(KeyCode::Esc));
        wait_until_done(&mut app);
        assert!(matches!(app.screen, Screen::Browser));
        assert_eq!(app.status, Some(Status::Info("waiting: cancelled".into())));
        assert!(!app.should_quit());
    }

    #[test]
    fn ctrl_c_cancels_then_quits() {
        let mut app = App::new(".".into(), None);
        app.start("waiting", waiting_job);
        app.handle(ctrl_c());
        wait_until_done(&mut app);
        assert!(!app.should_quit());
        app.handle(ctrl_c());
        assert!(app.should_quit());
    }

    #[test]
    fn worker_panic_becomes_an_error() {
        let mut app = App::new(".".into(), None);
        app.start("boom", |_| panic!("kaputt"));
        wait_until_done(&mut app);
        assert!(matches!(app.status, Some(Status::Error(_))));
        match &app.screen {
            Screen::Report {
                outcome: Err(text), ..
            } => assert!(text.contains("kaputt"), "{text}"),
            _ => panic!("no error report"),
        }
        assert!(!app.should_quit());
    }

    #[test]
    fn help_overlay_lists_the_keys() {
        let mut app = App::new(".".into(), None);
        app.handle(key(KeyCode::Char('?')));
        let text = screen(&app, 80, 24);
        for keys in ["q", "Esc", "Enter", "i ", "x ", "b ", "v ", "k ", "Ctrl-C"] {
            assert!(text.contains(keys), "{keys}\n{text}");
        }
        for (_, what) in HELP {
            assert!(text.contains(what), "{what}\n{text}");
        }
        app.handle(key(KeyCode::Char('x')));
        assert!(!app.help);
    }

    #[test]
    fn termination_cancels_then_quits() {
        let mut app = App::new(".".into(), None);
        app.start("waiting", waiting_job);
        app.terminate.cancel();
        wait_until_done(&mut app);
        app.tick();
        assert!(app.should_quit());
    }

    #[test]
    fn notes_of_an_action_reach_its_report() {
        for run_now in [true, false] {
            let mut app = App::new(".".into(), None);
            app.run_now = run_now;
            app.start("noting", |_| {
                citrustool::notes::note("note: from the action");
                Ok(Outcome {
                    text: "done".into(),
                    notes: Vec::new(),
                    failure: None,
                    summary: None,
                })
            });
            wait_until_done(&mut app);
            let text = screen(&app, 80, 24);
            assert!(
                text.contains("note: from the action") && text.contains("done"),
                "{text}"
            );
            app.handle(key(KeyCode::Esc));
            app.start("noting then failing", |_| {
                citrustool::notes::note("note: before the error");
                anyhow::bail!("broken")
            });
            wait_until_done(&mut app);
            let text = screen(&app, 80, 24);
            assert!(
                text.contains("note: before the error") && text.contains("broken"),
                "{text}"
            );
        }
    }

    #[test]
    fn info_status_is_not_a_warning_colour() {
        let mut app = App::new(".".into(), None);
        app.status = Some(Status::Info("just so you know".into()));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let cell = (0..80)
            .flat_map(|x| (0..24).map(move |y| (x, y)))
            .find(|&(x, y)| buffer[(x, y)].symbol() == "j")
            .map(|at| buffer[at].clone())
            .unwrap();
        assert_eq!(cell.fg, ratatui::style::Color::Reset);
    }

    #[test]
    fn the_browsed_folder_is_remembered() {
        let f = crate::browser::tests::fixture();
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        while app.browser.selected().unwrap().name != "sub/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Enter));
        app.tick();
        assert_eq!(app.settings.last_folder, Some(f.dir.path().join("sub")));
    }

    #[test]
    fn footer_follows_the_selection() {
        let f = crate::browser::tests::fixture();
        let at = |name: &str| {
            let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
            while app.browser.selected().unwrap().name != name {
                app.handle(key(KeyCode::Down));
            }
            screen(&app, 120, 24)
        };
        let title = at("game.cia");
        assert!(
            title.contains("x unpack") && title.contains("v verify"),
            "{title}"
        );
        let project = at("project/");
        assert!(
            project.contains("b build") && !project.contains("x unpack"),
            "{project}"
        );
        assert!(at("..").contains("s setup"));
    }

    #[test]
    fn setup_screen_shows_the_guide_and_imports_keys() {
        let f = crate::browser::tests::fixture();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("cfg/keys.txt");
        let mut app = App::new(f.dir.path().into(), Some(target.clone()));
        app.run_now = true;
        app.handle(key(KeyCode::Char('s')));
        let text = screen(&app, 140, 50);
        for part in [
            "Keys",
            "Seeds",
            "Playing",
            "d  use a console dump",
            "m  import a key file",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        app.handle(key(KeyCode::Char('m')));
        for c in f.keys.display().to_string().chars() {
            app.handle(key(KeyCode::Char(c)));
        }
        app.handle(key(KeyCode::Enter));
        assert!(target.exists(), "{}", screen(&app, 140, 50));
        assert!(screen(&app, 140, 50).contains("Imported"));
    }

    #[test]
    fn rows_name_titles_and_the_footer_follows_the_screen() {
        let f = crate::browser::tests::fixture();
        let mut app = App::new(f.dir.path().into(), Some(f.keys.clone()));
        app.run_now = true;
        let text = screen(&app, 120, 24);
        assert!(text.contains("Game · v2.3.0"), "{text}");
        assert!(text.contains("Project · Game · v2.3.0"), "{text}");
        assert!(!text.contains("x extract"), "one footer only\n{text}");
        while app.browser.selected().unwrap().name != "project/" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Char('b')));
        let text = screen(&app, 120, 24);
        let footer = text.lines().last().unwrap();
        assert!(
            footer.contains("Enter build") && footer.contains("Esc cancel"),
            "{footer}"
        );
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('s')));
        let footer = screen(&app, 120, 24).lines().last().unwrap().to_string();
        assert!(
            footer.contains("d dump") && footer.contains("Esc back"),
            "{footer}"
        );
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('i')));
        let footer = screen(&app, 120, 24).lines().last().unwrap().to_string();
        assert!(
            footer.contains("Esc back") && footer.contains("PgUp"),
            "{footer}"
        );
    }

    #[test]
    fn tui_setup_replaces_only_when_asked() {
        let f = crate::browser::tests::fixture();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("keys.txt");
        std::fs::copy(&f.keys, &target).unwrap();
        let mut app = App::new(f.dir.path().into(), Some(target));
        app.run_now = true;
        let import = |app: &mut App| {
            app.handle(key(KeyCode::Char('m')));
            for c in f.keys.display().to_string().chars() {
                app.handle(key(KeyCode::Char(c)));
            }
            app.handle(key(KeyCode::Enter));
        };
        app.handle(key(KeyCode::Char('s')));
        import(&mut app);
        let text = screen(&app, 140, 50);
        assert!(text.contains("already has a key file"), "{text}");
        assert!(!text.contains("--force"), "{text}");
        app.handle(key(KeyCode::Esc));
        app.handle(key(KeyCode::Char('s')));
        app.handle(key(KeyCode::Char('r')));
        assert!(screen(&app, 140, 50).contains("r  replace an existing key file or export [x]"));
        import(&mut app);
        assert!(screen(&app, 140, 50).contains("Imported"));
    }

    #[test]
    fn tui_unpack_warns_and_points_at_setup_without_keys() {
        let f = crate::browser::tests::fixture();
        let mut app = App::new(
            f.dir.path().into(),
            Some(f.dir.path().join("nope/keys.txt")),
        );
        app.run_now = true;
        while app.browser.selected().unwrap().name != "game.cia" {
            app.handle(key(KeyCode::Down));
        }
        app.handle(key(KeyCode::Char('x')));
        let text = screen(&app, 140, 40);
        assert!(
            text.contains("Encrypted titles need your console's keys"),
            "{text}"
        );
        app.handle(key(KeyCode::Enter));
        let text = screen(&app, 140, 40);
        assert!(text.contains("open Setup"), "{text}");
    }

    #[test]
    fn help_fits_the_smallest_terminal() {
        let mut app = App::new(".".into(), None);
        app.handle(key(KeyCode::Char('?')));
        let text = screen(&app, MIN_WIDTH, MIN_HEIGHT);
        assert!(
            text.contains("quit") && text.contains("this help"),
            "{text}"
        );
    }
}
