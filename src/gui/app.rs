//! Screens and state for the desktop app.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Key, Layout, Margin, Modifiers,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, pos2, vec2,
};

use pablock::envparse::parse_env;
use pablock::error::Error as VaultError;
use pablock::model::{Project, ProjectSummary};
use pablock::project::{clone_repo, 
    Detected, FileStatus, SyncState, detect_project, find_root, restore_to_dir, save_dir_to_vault,
    sync_status,
};
use pablock::vault::{ProjectPatch, Vault, default_vault_path, vault_exists};

use super::chrome;
use super::icons::{self, Icon};
use super::prefs::{Prefs, ThemePref};
use super::project_icon::{self, IconCache};
use super::theme::{self, Palette, R_MD, R_SM};
use super::widgets::{self as w, Button, Input, Size, Tone};

const CLIPBOARD_CLEAR_SECS: u64 = 30;
const POLL_EVERY: Duration = Duration::from_secs(2);

// ======================================================================= state

pub struct PablockApp {
    sh: Shared,
    state: State,
}

struct Shared {
    vault_path: PathBuf,
    prefs: Prefs,
    toasts: Vec<Toast>,
    clip: Option<(String, Instant)>,
    lock_now: bool,
}

enum State {
    Setup(AuthForm),
    Locked(AuthForm),
    Unlocked(Box<Session>),
}

#[derive(Default)]
struct AuthForm {
    pw: String,
    pw2: String,
    error: Option<String>,
    job: Option<Receiver<Result<Vault, String>>>,
}

struct Toast {
    tone: Tone,
    text: String,
    born: Instant,
}

struct Session {
    vault: Vault,
    selected: Option<String>,
    editor: Option<Editor>,
    view: usize, // 0 = variables, 1 = raw
    tab: usize,  // 0 = files, 1 = settings
    search: String,
    revealed: HashSet<String>,
    reveal_all: bool,
    status: Option<StatusCache>,
    modal: Option<Modal>,
    pending_nav: Option<Nav>,
    last_activity: Instant,
    last_poll: Instant,
    draft: Option<Draft>,
    icons: IconCache,
    icon_tried: HashSet<String>,
}

struct Editor {
    project: String,
    path: String,
    text: String,
    original: String,
}

impl Editor {
    fn dirty(&self) -> bool {
        self.text != self.original
    }
}

struct StatusCache {
    project: String,
    dir: Option<PathBuf>,
    files: Vec<FileStatus>,
    at: Instant,
}

/// Editable copy of project settings (Settings tab).
struct Draft {
    project: String,
    name: String,
    notes: String,
    new_remote: String,
}

#[derive(Clone, Copy)]
enum IconAction {
    Choose,
    Detect,
    Remove,
}

#[derive(Clone)]
enum Nav {
    Project(Option<String>),
    File(String),
}

enum Modal {
    Import(ImportState),
    Restore(RestoreState),
    Clone(CloneState),
    NewProject { name: String },
    NewFile { path: String, error: Option<String> },
    RenameFile { from: String, to: String, error: Option<String> },
    DeleteProject { confirm: String },
    DeleteFile { path: String },
    History { path: String, sel: usize },
    Settings(SettingsState),
    Unsaved,
}

struct ImportState {
    detected: Detected,
    target: Option<String>,
    name: String,
    files: Vec<(String, SyncState, bool)>,
}

struct RestoreState {
    project: String,
    dir: Option<PathBuf>,
    files: Vec<(String, SyncState, bool)>,
    overwrite: bool,
}

struct CloneState {
    project: String,
    remote: String,
    dest: Option<PathBuf>,
    error: Option<String>,
    job: Option<Receiver<Result<(), String>>>,
}

#[derive(Default)]
struct SettingsState {
    current: String,
    next: String,
    confirm: String,
    error: Option<String>,
}

// ======================================================================= app

impl PablockApp {
    pub fn new(ctx: &egui::Context) -> Self {
        let prefs = Prefs::load();
        ctx.set_theme(prefs.egui_pref());
        let vault_path = default_vault_path();
        let state = if vault_exists(&vault_path) {
            State::Locked(AuthForm::default())
        } else {
            State::Setup(AuthForm::default())
        };
        Self { sh: Shared { vault_path, prefs, toasts: Vec::new(), clip: None, lock_now: false }, state }
    }

    fn lock(&mut self, ctx: &egui::Context, reason: Option<&str>) {
        // Dropping the Session drops the Vault, whose key is zeroized on drop.
        self.state = State::Locked(AuthForm::default());
        ctx.memory_mut(|m| m.data.clear());
        if let Some(r) = reason {
            self.sh.toast(Tone::Gray, r);
        }
    }
}

impl Shared {
    fn toast(&mut self, tone: Tone, text: impl Into<String>) {
        self.toasts.push(Toast { tone, text: text.into(), born: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn copy(&mut self, ctx: &egui::Context, label: &str, value: &str) {
        ctx.copy_text(value.to_owned());
        self.clip = Some((value.to_owned(), Instant::now()));
        self.toast(Tone::Gray, format!("Copied {label} · clears in {CLIPBOARD_CLEAR_SECS}s"));
    }

    fn tick_clipboard(&mut self, ctx: &egui::Context) {
        let Some((value, at)) = &self.clip else { return };
        if at.elapsed() < Duration::from_secs(CLIPBOARD_CLEAR_SECS) {
            return;
        }
        // Only clear if the clipboard still holds what we put there.
        let still_ours = arboard::Clipboard::new()
            .and_then(|mut c| c.get_text())
            .map(|t| &t == value)
            .unwrap_or(true);
        if still_ours {
            ctx.copy_text(String::new());
            if let Ok(mut c) = arboard::Clipboard::new() {
                let _ = c.clear();
            }
        }
        self.clip = None;
    }
}

impl eframe::App for PablockApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = theme::palette(&ctx);
        self.sh.tick_clipboard(&ctx);

        // Global shortcut: lock
        if matches!(self.state, State::Unlocked(_))
            && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L))
        {
            self.sh.lock_now = true;
        }

        match &mut self.state {
            State::Setup(form) => {
                if let Some(v) = auth_screen(ui, p, form, true, &self.sh.vault_path) {
                    self.state = State::Unlocked(Box::new(Session::new(v)));
                    self.sh.toast(Tone::Green, "Vault created");
                }
            }
            State::Locked(form) => {
                if let Some(v) = auth_screen(ui, p, form, false, &self.sh.vault_path) {
                    self.state = State::Unlocked(Box::new(Session::new(v)));
                }
            }
            State::Unlocked(s) => {
                let auto_lock = s.tick(&ctx, &mut self.sh);
                s.ui(ui, p, &mut self.sh);
                if auto_lock {
                    self.sh.lock_now = true;
                }
            }
        }

        if self.sh.lock_now {
            self.sh.lock_now = false;
            let reason = matches!(self.state, State::Unlocked(_)).then_some("Vault locked");
            self.lock(&ctx, reason);
        }

        toasts_ui(&ctx, p, &mut self.sh);
        chrome::window_frame(&ctx, p);
        ctx.request_repaint_after(Duration::from_millis(1000));
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

// ======================================================================= auth

fn auth_screen(ui: &mut Ui, p: &Palette, form: &mut AuthForm, creating: bool, vault_path: &Path) -> Option<Vault> {
    // finished background job?
    if let Some(rx) = &form.job {
        match rx.try_recv() {
            Ok(Ok(v)) => {
                form.job = None;
                form.pw.clear();
                form.pw2.clear();
                return Some(v);
            }
            Ok(Err(e)) => {
                form.job = None;
                form.error = Some(e);
                form.pw.clear();
                form.pw2.clear();
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => form.job = None,
        }
    }
    let busy = form.job.is_some();

    egui::CentralPanel::default()
        .frame(Frame::new().fill(p.bg200))
        .show(ui, |ui| {
            // subtle grid backdrop
            let full = ui.max_rect();
            let step = 32.0;
            let grid = Color32::from_rgba_unmultiplied(p.gray1000.r(), p.gray1000.g(), p.gray1000.b(), if p.dark { 7 } else { 9 });
            let mut x = full.left() + (full.width() % step) / 2.0;
            while x < full.right() {
                ui.painter().line_segment([pos2(x, full.top()), pos2(x, full.bottom())], Stroke::new(1.0, grid));
                x += step;
            }
            let mut y = full.top() + (full.height() % step) / 2.0;
            while y < full.bottom() {
                ui.painter().line_segment([pos2(full.left(), y), pos2(full.right(), y)], Stroke::new(1.0, grid));
                y += step;
            }

            chrome::bare_title_bar(ui, p);

            let card_w = 400.0;
            let card_h = if creating { 470.0 } else { 340.0 };
            let card = Rect::from_center_size(full.center(), vec2(card_w, card_h));
            ui.scope_builder(UiBuilder::new().max_rect(card), |ui| {
                Frame::new()
                    .fill(p.bg100)
                    .stroke(Stroke::new(1.0, p.gray400))
                    .corner_radius(CornerRadius::same(R_MD))
                    .shadow(ui.visuals().window_shadow)
                    .inner_margin(Margin::same(32))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 64.0);
                        let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                        super::brand::paint_logo(ui.ctx(), ui.painter(), r, p);
                        ui.add_space(12.0);
                        let title = if creating { "Create your vault" } else { "Unlock pablock" };
                        w::text(ui, title, theme::semibold(24.0), p.gray1000);
                        let sub = if creating {
                            "Choose a master password. It encrypts every .env file you store — there is no way to recover it."
                        } else {
                            "Enter your master password to decrypt your vault."
                        };
                        ui.add(egui::Label::new(RichText::new(sub).font(theme::sans(14.0)).color(p.gray900)).wrap());
                        ui.add_space(16.0);

                        let mut submit = false;
                        label(ui, p, "Master password");
                        let r1 = Input::new("auth-pw", &mut form.pw)
                            .password(true)
                            .size(Size::Medium)
                            .hint(if creating { "At least 8 characters" } else { "Password" })
                            .error(form.error.is_some())
                            .autofocus(true)
                            .enabled(!busy)
                            .show(ui);
                        if r1.response.changed() {
                            form.error = None;
                        }
                        submit |= r1.submitted && !creating;
                        if creating {
                            ui.add_space(4.0);
                            strength_meter(ui, p, &form.pw);
                            ui.add_space(8.0);
                            label(ui, p, "Confirm password");
                            let r2 = Input::new("auth-pw2", &mut form.pw2)
                                .password(true)
                                .size(Size::Medium)
                                .hint("Repeat password")
                                .enabled(!busy)
                                .show(ui);
                            if r1.submitted {
                                r2.response.request_focus();
                            }
                            submit |= r2.submitted;
                        }
                        if let Some(e) = &form.error {
                            ui.add_space(2.0);
                            w::text(ui, e, theme::sans(13.0), p.red900);
                        }
                        ui.add_space(12.0);
                        let label_txt = if creating { "Create vault" } else { "Unlock" };
                        let clicked = Button::new(label_txt).size(Size::Medium).full(ui).loading(busy).show(ui).clicked();
                        if (clicked || submit) && !busy {
                            start_auth(form, creating, vault_path, ui.ctx());
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            w::text_trunc(ui, &vault_path.display().to_string(), theme::mono(11.0), p.gray700);
                        });
                    });
            });
        });
    None
}

fn start_auth(form: &mut AuthForm, creating: bool, path: &Path, ctx: &egui::Context) {
    if creating {
        if form.pw.chars().count() < 8 {
            form.error = Some("Use at least 8 characters.".into());
            return;
        }
        if form.pw != form.pw2 {
            form.error = Some("Passwords don't match.".into());
            return;
        }
    } else if form.pw.is_empty() {
        form.error = Some("Enter your password.".into());
        return;
    }
    let (tx, rx) = mpsc::channel();
    let pw = zeroize::Zeroizing::new(form.pw.clone());
    let path = path.to_path_buf();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let res = if creating { Vault::create(&path, &pw) } else { Vault::open(&path, &pw) };
        let _ = tx.send(res.map_err(|e| match e {
            VaultError::BadPassword => "Wrong password.".to_string(),
            other => other.to_string(),
        }));
        ctx.request_repaint();
    });
    form.job = Some(rx);
}

fn strength_meter(ui: &mut Ui, p: &Palette, pw: &str) {
    let n = pw.chars().count();
    let classes = [
        pw.chars().any(|c| c.is_lowercase()),
        pw.chars().any(|c| c.is_uppercase()),
        pw.chars().any(|c| c.is_ascii_digit()),
        pw.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    let score = if n == 0 {
        0
    } else if n < 8 {
        1
    } else if n < 12 || classes < 3 {
        2
    } else if n < 16 {
        3
    } else {
        4
    };
    let (label_txt, col) = match score {
        0 => ("", p.gray400),
        1 => ("Too short", p.red700),
        2 => ("Fair", p.amber700),
        3 => ("Good", p.green700),
        _ => ("Strong", p.green700),
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let seg_w = (rect.width() - 80.0 - 3.0 * 4.0) / 4.0;
    for i in 0..4 {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (seg_w + 4.0), rect.center().y - 2.0), vec2(seg_w, 4.0));
        ui.painter().rect_filled(r, CornerRadius::same(2), if i < score { col } else { p.gray200 });
    }
    ui.painter().text(pos2(rect.right(), rect.center().y), Align2::RIGHT_CENTER, label_txt, theme::sans(12.0), p.gray900);
}

fn label(ui: &mut Ui, p: &Palette, s: &str) {
    w::text(ui, s, theme::sans(13.0), p.gray900);
}

// ======================================================================= session

impl Session {
    fn new(vault: Vault) -> Self {
        let selected = vault.summaries().first().map(|s| s.id.clone());
        let mut s = Self {
            vault,
            selected: None,
            editor: None,
            view: 0,
            tab: 0,
            search: String::new(),
            revealed: HashSet::new(),
            reveal_all: false,
            status: None,
            modal: None,
            pending_nav: None,
            last_activity: Instant::now(),
            last_poll: Instant::now(),
            draft: None,
            icons: IconCache::default(),
            icon_tried: HashSet::new(),
        };
        s.select_project(selected);
        s
    }

    fn project(&self) -> Option<&Project> {
        self.selected.as_deref().and_then(|id| self.vault.project(id))
    }

    /// Returns true when the session should auto-lock.
    fn tick(&mut self, ctx: &egui::Context, sh: &mut Shared) -> bool {
        // a running clone must not be cut off by auto-lock
        if matches!(&self.modal, Some(Modal::Clone(c)) if c.job.is_some()) {
            self.last_activity = Instant::now();
        }
        let active = ctx.input(|i| !i.events.is_empty() || i.pointer.delta() != egui::Vec2::ZERO);
        if active {
            self.last_activity = Instant::now();
        }
        let mins = self.vault.settings().auto_lock_minutes;
        if mins > 0 && self.last_activity.elapsed() > Duration::from_secs(mins as u64 * 60) {
            return true;
        }
        if self.last_poll.elapsed() >= POLL_EVERY {
            self.last_poll = Instant::now();
            match self.vault.reload_if_changed() {
                Ok(true) => self.after_external_change(),
                Ok(false) => {}
                Err(VaultError::BadPassword) => {
                    sh.toast(Tone::Amber, "Vault password was changed elsewhere");
                    return true;
                }
                Err(e) => sh.toast(Tone::Red, format!("Couldn't reload vault: {e}")),
            }
            self.refresh_status(false);
            self.autodetect_icons(sh);
        }
        false
    }

    /// Projects saved before icons existed (or whose repo gained a favicon) pick up
    /// their icon from a known local folder. Each project is checked once per session.
    fn autodetect_icons(&mut self, sh: &mut Shared) {
        let mut found: Vec<(String, pablock::model::ProjectIcon)> = Vec::new();
        for proj in &self.vault.data.projects {
            if proj.icon_locked || !self.icon_tried.insert(proj.id.clone()) {
                continue;
            }
            if let Some(dir) = proj.paths.iter().map(PathBuf::from).find(|d| d.is_dir())
                && let Some(icon) = pablock::project::find_icon(&dir)
                && proj.icon.as_ref() != Some(&icon)
            {
                found.push((proj.id.clone(), icon));
            }
        }
        if !found.is_empty() {
            self.mutate(sh, |v| {
                for (id, icon) in found {
                    if let Some(p) = v.project_mut(&id) {
                        p.icon = Some(icon);
                    }
                }
                Ok(())
            });
        }
    }

    fn after_external_change(&mut self) {
        if let Some(id) = &self.selected
            && self.vault.project(id).is_none()
        {
            let first = self.vault.summaries().first().map(|s| s.id.clone());
            self.select_project(first);
            return;
        }
        // refresh a clean editor from the vault
        if let Some(ed) = &mut self.editor
            && !ed.dirty()
        {
            let content = self
                .vault
                .project(&ed.project)
                .and_then(|p| p.files.iter().find(|f| f.path == ed.path))
                .map(|f| f.content.clone());
            match content {
                Some(c) => {
                    ed.text = c.clone();
                    ed.original = c;
                }
                None => self.editor = None,
            }
        }
        self.refresh_status(true);
    }

    fn select_project(&mut self, id: Option<String>) {
        self.selected = id;
        self.revealed.clear();
        self.reveal_all = false;
        self.draft = None;
        self.editor = None;
        if let Some(p) = self.project()
            && let Some(f) = p.files.first() {
                let path = f.path.clone();
                self.open_file(&path);
            }
        self.refresh_status(true);
    }

    fn open_file(&mut self, path: &str) {
        let Some(p) = self.project() else { return };
        let Some(f) = p.files.iter().find(|f| f.path == path) else { return };
        self.editor = Some(Editor {
            project: p.id.clone(),
            path: f.path.clone(),
            text: f.content.clone(),
            original: f.content.clone(),
        });
        self.revealed.clear();
    }

    fn navigate(&mut self, nav: Nav) {
        if self.editor.as_ref().is_some_and(|e| e.dirty()) {
            self.pending_nav = Some(nav);
            self.modal = Some(Modal::Unsaved);
            return;
        }
        self.apply_nav(nav);
    }

    fn apply_nav(&mut self, nav: Nav) {
        match nav {
            Nav::Project(id) => {
                self.tab = 0;
                self.select_project(id)
            }
            Nav::File(path) => self.open_file(&path),
        }
    }

    fn refresh_status(&mut self, force: bool) {
        let Some(p) = self.project() else {
            self.status = None;
            return;
        };
        if !force
            && let Some(s) = &self.status
            && s.project == p.id
            && s.at.elapsed() < Duration::from_secs(3)
        {
            return;
        }
        let dir = p.paths.iter().map(PathBuf::from).find(|d| d.is_dir());
        let files = dir.as_deref().map(|d| sync_status(Some(p), d)).unwrap_or_default();
        self.status = Some(StatusCache { project: p.id.clone(), dir, files, at: Instant::now() });
    }

    fn file_state(&self, path: &str) -> Option<SyncState> {
        self.status.as_ref()?.files.iter().find(|f| f.path == path).map(|f| f.state)
    }

    /// Reload-if-changed → mutate → save. Keeps CLI and GUI from clobbering each other.
    fn mutate<T>(&mut self, sh: &mut Shared, f: impl FnOnce(&mut Vault) -> Result<T, VaultError>) -> Option<T> {
        match self.vault.reload_if_changed() {
            Ok(true) => self.after_external_change(),
            Ok(false) => {}
            Err(VaultError::BadPassword) => {
                sh.lock_now = true;
                return None;
            }
            Err(e) => {
                sh.toast(Tone::Red, e.to_string());
                return None;
            }
        }
        let out = match f(&mut self.vault) {
            Ok(v) => v,
            Err(e) => {
                sh.toast(Tone::Red, e.to_string());
                return None;
            }
        };
        if let Err(e) = self.vault.save() {
            sh.toast(Tone::Red, format!("Couldn't save vault: {e}"));
            let _ = self.vault.reload_if_changed();
            return None;
        }
        self.refresh_status(true);
        Some(out)
    }

    fn save_editor(&mut self, sh: &mut Shared) {
        let Some(ed) = &self.editor else { return };
        if !ed.dirty() {
            return;
        }
        let (id, path, text) = (ed.project.clone(), ed.path.clone(), ed.text.clone());
        if self.mutate(sh, |v| v.set_file(&id, &path, &text)).is_some() {
            if let Some(ed) = &mut self.editor {
                ed.original = text;
            }
            sh.toast(Tone::Green, format!("Saved {path}"));
        }
    }

    // ------------------------------------------------------------------- layout

    fn ui(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared) {
        let ctx = ui.ctx().clone();
        if self.modal.is_none() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
                self.save_editor(sh);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
                ctx.memory_mut(|m| m.request_focus(Id::unique("search")));
            }
        }

        egui::Panel::left("sidebar")
            .exact_size(272.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.bg200).inner_margin(Margin::ZERO))
            .show(ui, |ui| self.sidebar(ui, p, sh));

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg100).inner_margin(Margin::ZERO))
            .show(ui, |ui| {
                // separator between sidebar and content
                let r = ui.max_rect();
                ui.painter().line_segment([r.left_top(), r.left_bottom()], Stroke::new(1.0, p.gray400));
                // title bar: drag area + window buttons (no breadcrumb — the hierarchy is flat)
                let bar = Rect::from_min_size(r.min, vec2(r.width(), chrome::TITLEBAR_H));
                chrome::drag_region(ui, Rect::from_min_max(bar.min, pos2(bar.right() - chrome::BUTTONS_W, bar.bottom())), "main");
                chrome::window_buttons(ui, bar, p);
                let content = Rect::from_min_max(pos2(r.left(), bar.bottom() - 20.0), r.max);
                ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
                    if self.project().is_some() {
                        self.project_view(ui, p, sh);
                    } else {
                        self.empty_view(ui, p, sh);
                    }
                });
            });

        self.modals(&ctx, p, sh);
    }

    // ------------------------------------------------------------------- sidebar

    fn sidebar(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared) {
        let full = ui.max_rect();
        let footer_h = 56.0;
        let body = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - footer_h));
        let footer = Rect::from_min_max(pos2(full.left(), full.bottom() - footer_h), full.max);

        ui.scope_builder(UiBuilder::new().max_rect(body.shrink2(vec2(12.0, 0.0))), |ui| {
            // brand row
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), chrome::TITLEBAR_H), Sense::hover());
            chrome::drag_region(ui, row.expand2(vec2(12.0, 0.0)), "sidebar");
            let logo = Rect::from_center_size(pos2(row.left() + 15.0, row.center().y), vec2(26.0, 26.0));
            super::brand::paint_logo(ui.ctx(), ui.painter(), logo, p);
            ui.painter().text(pos2(logo.right() + 10.0, row.center().y), Align2::LEFT_CENTER, "pablock", theme::semibold(16.0), p.gray1000);
            let lock_rect = Rect::from_center_size(pos2(row.right() - 16.0, row.center().y), vec2(32.0, 32.0));
            if ui.put(lock_rect, |ui: &mut Ui| Button::icon_only(Icon::Lock).tooltip("Lock vault  (Ctrl+L)").show(ui)).clicked() {
                sh.lock_now = true;
            }

            Input::new("search", &mut self.search).prefix(Icon::Search).hint("Search projects…").show(ui);
            ui.add_space(14.0);

            // section header
            let summaries = self.vault.summaries();
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                w::text(ui, "Projects", theme::medium(12.0), p.gray900);
                w::text(ui, &summaries.len().to_string(), theme::sans(12.0), p.gray700);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let add = Button::icon_only(Icon::Plus).size(Size::Small).tooltip("New project").show(ui);
                    egui::Popup::menu(&add)
                        .width(220.0)
                        .frame(menu_frame(p))
                        .show(|ui| {
                            if w::menu_item(ui, Icon::Folder, "Import from folder…", false).clicked() {
                                ui.close();
                                self.start_import(sh, None);
                            }
                            if w::menu_item(ui, Icon::Plus, "Empty project", false).clicked() {
                                ui.close();
                                self.modal = Some(Modal::NewProject { name: String::new() });
                            }
                        });
                });
            });
            ui.add_space(4.0);

            let q = self.search.trim().to_lowercase();
            let list: Vec<&ProjectSummary> = summaries
                .iter()
                .filter(|s| {
                    q.is_empty()
                        || s.name.to_lowercase().contains(&q)
                        || s.remotes.iter().any(|r| r.to_lowercase().contains(&q))
                })
                .collect();

            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if list.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        let msg = if summaries.is_empty() { "No projects yet" } else { "No matches" };
                        w::text(ui, msg, theme::sans(13.0), p.gray700);
                    });
                }
                let mut nav = None;
                for s in list {
                    let selected = self.selected.as_deref() == Some(&s.id);
                    let (rect, resp) = w::row(ui, ("proj", &s.id), 52.0, selected);
                    let left = rect.left() + 12.0;
                    // avatar
                    let av = Rect::from_center_size(pos2(left + 12.0, rect.center().y), vec2(24.0, 24.0));
                    let icon = self.vault.project(&s.id).and_then(|pr| pr.icon.as_ref());
                    let tex = self.icons.get(ui.ctx(), &s.id, icon);
                    project_icon::avatar(ui.painter(), av, &s.name, tex, p);
                    let tx = av.right() + 10.0;
                    let max_w = rect.right() - tx - 36.0;
                    let name = elide(ui, &s.name, theme::medium(14.0), max_w);
                    ui.painter().text(pos2(tx, rect.top() + 17.0), Align2::LEFT_CENTER, name, theme::medium(14.0), p.gray1000);
                    let sub = s.remotes.first().cloned().unwrap_or_else(|| {
                        s.paths.first().map(|x| short_path(x)).unwrap_or_else(|| "no source".into())
                    });
                    let sub = elide(ui, &sub, theme::sans(12.0), max_w);
                    ui.painter().text(pos2(tx, rect.top() + 35.0), Align2::LEFT_CENTER, sub, theme::sans(12.0), p.gray900);
                    // file count pill
                    let n = s.file_count.to_string();
                    let g = ui.painter().layout_no_wrap(n, theme::medium(11.0), p.gray900);
                    let pill = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(g.size().x + 12.0, 18.0));
                    ui.painter().rect_filled(pill, CornerRadius::same(9), if selected { p.bg100 } else { p.gray100 });
                    ui.painter().galley(pill.center() - g.size() / 2.0, g, p.gray900);
                    if resp.clicked() && !selected {
                        nav = Some(Nav::Project(Some(s.id.clone())));
                    }
                }
                if let Some(n) = nav {
                    self.navigate(n);
                }
            });
        });

        // footer
        ui.painter().line_segment([footer.left_top(), footer.right_top()], Stroke::new(1.0, p.gray400));
        ui.scope_builder(UiBuilder::new().max_rect(footer.shrink2(vec2(12.0, 12.0))), |ui| {
            ui.horizontal_centered(|ui| {
                let mut idx = match sh.prefs.theme {
                    ThemePref::System => 0,
                    ThemePref::Light => 1,
                    ThemePref::Dark => 2,
                };
                if w::segmented(ui, "theme", &[("", Some(Icon::Monitor)), ("", Some(Icon::Sun)), ("", Some(Icon::Moon))], &mut idx) {
                    sh.prefs.theme = [ThemePref::System, ThemePref::Light, ThemePref::Dark][idx];
                    sh.prefs.save();
                    ui.ctx().set_theme(sh.prefs.egui_pref());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::new("Settings").icon(Icon::Settings).secondary().show(ui).clicked() {
                        self.modal = Some(Modal::Settings(SettingsState::default()));
                    }
                });
            });
        });
    }

    // ------------------------------------------------------------------- empty

    fn empty_view(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared) {
        let r = ui.max_rect();
        let box_r = Rect::from_center_size(r.center(), vec2(440.0, 300.0));
        ui.scope_builder(UiBuilder::new().max_rect(box_r).layout(Layout::top_down(Align::Center)), |ui| {
            let (ir, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
            ui.painter().rect_filled(ir, CornerRadius::same(R_MD), p.gray100);
            ui.painter().rect_stroke(ir, CornerRadius::same(R_MD), Stroke::new(1.0, p.gray400), StrokeKind::Inside);
            icons::paint(ui.painter(), ir.shrink(14.0), Icon::Key, p.gray1000);
            ui.add_space(16.0);
            w::text(ui, "Keep your .env files safe", theme::semibold(20.0), p.gray1000);
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new("Import a project folder to encrypt its .env files. Delete the repo whenever you like — clone it again and restore them in one click.")
                        .font(theme::sans(14.0))
                        .color(p.gray900),
                )
                .wrap()
                .halign(Align::Center),
            );
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                let total = 170.0 + 140.0 + 8.0;
                ui.add_space((ui.available_width() - total) / 2.0);
                if Button::new("Import from folder").icon(Icon::Folder).width(170.0).show(ui).clicked() {
                    self.start_import(sh, None);
                }
                if Button::new("Empty project").secondary().width(140.0).show(ui).clicked() {
                    self.modal = Some(Modal::NewProject { name: String::new() });
                }
            });
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                let g = ui.painter().layout_no_wrap("or run  pablock save  inside a project".into(), theme::mono(12.0), p.gray700);
                ui.add_space((ui.available_width() - g.size().x) / 2.0);
                w::text(ui, "or run  pablock save  inside a project", theme::mono(12.0), p.gray700);
            });
        });
    }

    // ------------------------------------------------------------------- project

    fn project_view(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared) {
        let Some(proj) = self.project().cloned() else { return };
        let full = ui.max_rect().shrink2(vec2(32.0, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(full), |ui| {
            ui.add_space(4.0);
            // ---- header
            ui.horizontal(|ui| {
                let ir = ui.vertical(|ui| {
                    ui.add_space(19.0);
                    ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover()).0
                }).inner;
                let tex = self.icons.get(ui.ctx(), &proj.id, proj.icon.as_ref());
                project_icon::avatar(ui.painter(), ir, &proj.name, tex, p);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        w::text(ui, &proj.name, theme::semibold(24.0), p.gray1000);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let clonable = !proj.remotes.is_empty() && self.status.as_ref().is_some_and(|s| s.dir.is_none());
                        let more = Button::icon_only(Icon::More).secondary().show(ui);
                        egui::Popup::menu(&more).width(220.0).frame(menu_frame(p)).show(|ui| {
                            if w::menu_item(ui, Icon::Settings, "Project settings", false).clicked() {
                                ui.close();
                                self.tab = 1;
                            }
                            if let Some(d) = self.status.as_ref().and_then(|s| s.dir.clone())
                                && w::menu_item(ui, Icon::Folder, "Open folder", false).clicked()
                            {
                                ui.close();
                                open_in_file_manager(&d);
                            }
                            if clonable && w::menu_item(ui, Icon::Upload, "Save from folder", false).clicked() {
                                ui.close();
                                self.save_from_folder(sh, &proj);
                            }
                            w::separator(ui);
                            if w::menu_item(ui, Icon::Trash, "Delete project", true).clicked() {
                                ui.close();
                                self.modal = Some(Modal::DeleteProject { confirm: String::new() });
                            }
                        });
                        if clonable {
                            if Button::new("Clone").icon(Icon::Git).show(ui).on_hover_text("git clone the repository and write the stored files into it").clicked() {
                                self.start_clone(&proj);
                            }
                            if Button::new("Restore").icon(Icon::Download).secondary().show(ui).on_hover_text("Write the stored files into a project folder").clicked() {
                                self.start_restore(&proj);
                            }
                        } else {
                            if Button::new("Restore").icon(Icon::Download).show(ui).on_hover_text("Write the stored files into a project folder").clicked() {
                                self.start_restore(&proj);
                            }
                            if Button::new("Save from folder")
                                .icon(Icon::Upload)
                                .secondary()
                                .show(ui)
                                .on_hover_text("Read .env files from a folder into the vault")
                                .clicked()
                            {
                                self.save_from_folder(sh, &proj);
                            }
                        }
                    });
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if let Some(r) = proj.remotes.first() {
                            w::badge_icon(ui, Some(Icon::Git), r, Tone::Gray);
                        }
                        match self.status.as_ref().and_then(|s| s.dir.clone()) {
                            Some(d) => {
                                let resp = w::badge_icon(ui, Some(Icon::Folder), &short_path(&d.display().to_string()), Tone::Blue)
                                    .on_hover_text(format!("{}\nClick to open", d.display()))
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if resp.interact(Sense::click()).clicked() {
                                    open_in_file_manager(&d);
                                }
                            }
                            None => {
                                w::badge_icon(ui, Some(Icon::Folder), "not on disk", Tone::Amber)
                                    .on_hover_text("None of this project's known folders exist. Use Restore to write the files to a fresh clone.");
                            }
                        }
                        w::text(ui, &format!("Updated {}", ago(proj.updated_at)), theme::sans(13.0), p.gray900);
                    });
                });
            });
            ui.add_space(12.0);
            let before = self.tab;
            let mut tab = self.tab;
            w::segmented(ui, "ptabs", &[("Files", None), ("Settings", None)], &mut tab);
            self.tab = tab;
            if before != self.tab {
                self.draft = None;
            }
            ui.add_space(16.0);
            match self.tab {
                0 => self.files_tab(ui, p, sh, &proj),
                _ => self.settings_tab(ui, p, sh, &proj),
            }
        });
    }

    fn files_tab(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared, proj: &Project) {
        let avail = ui.available_rect_before_wrap();
        let avail = Rect::from_min_max(avail.min, pos2(avail.right(), avail.bottom() - 32.0));
        ui.allocate_rect(avail, Sense::hover());
        let list_w = 260.0;
        let list_r = Rect::from_min_size(avail.min, vec2(list_w, avail.height()));
        let edit_r = Rect::from_min_max(pos2(list_r.right() + 16.0, avail.top()), avail.max);

        // ---- file list
        ui.scope_builder(UiBuilder::new().max_rect(list_r), |ui| {
            surface(ui, p, |ui| {
                ui.set_min_height(list_r.height() - 2.0);
                ui.horizontal(|ui| {
                    w::text(ui, "Files", theme::medium(13.0), p.gray900);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::icon_only(Icon::Plus).tooltip("Add file").show(ui).clicked() {
                            self.modal = Some(Modal::NewFile { path: ".env".into(), error: None });
                        }
                    });
                });
                ui.add_space(2.0);
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut nav = None;
                    for f in &proj.files {
                        let selected = self.editor.as_ref().is_some_and(|e| e.path == f.path);
                        let (rect, resp) = w::row(ui, ("file", &f.path), 48.0, selected);
                        icons::paint(ui.painter(), icons::small_rect(pos2(rect.left() + 18.0, rect.top() + 16.0), 15.0), Icon::File, p.gray900);
                        let name = elide(ui, &f.path, theme::mono(13.0), rect.width() - 44.0);
                        ui.painter().text(pos2(rect.left() + 34.0, rect.top() + 16.0), Align2::LEFT_CENTER, name, theme::mono(13.0), p.gray1000);
                        let (dot, st) = state_style(p, self.file_state(&f.path), self.status.as_ref().is_some_and(|s| s.dir.is_some()));
                        ui.painter().circle_filled(pos2(rect.left() + 38.0, rect.top() + 34.0), 3.0, dot);
                        let vars = parse_env(&f.content).len();
                        ui.painter().text(
                            pos2(rect.left() + 46.0, rect.top() + 34.0),
                            Align2::LEFT_CENTER,
                            format!("{st} · {vars} vars"),
                            theme::sans(12.0),
                            p.gray900,
                        );
                        if resp.clicked() && !selected {
                            nav = Some(Nav::File(f.path.clone()));
                        }
                    }
                    if proj.files.is_empty() {
                        ui.add_space(12.0);
                        w::text(ui, "No files stored yet.", theme::sans(13.0), p.gray700);
                    }

                    // files on disk that are not in the vault
                    let untracked: Vec<String> = self
                        .status
                        .as_ref()
                        .map(|s| s.files.iter().filter(|f| f.state == SyncState::Untracked).map(|f| f.path.clone()).collect())
                        .unwrap_or_default();
                    if !untracked.is_empty() {
                        ui.add_space(12.0);
                        w::text(ui, "On disk, not in vault", theme::medium(12.0), p.gray900);
                        ui.add_space(2.0);
                        for path in untracked {
                            ui.horizontal(|ui| {
                                let (dr, _) = ui.allocate_exact_size(vec2(18.0, 32.0), Sense::hover());
                                ui.painter().circle_filled(dr.center(), 3.0, p.blue700);
                                let maxw = ui.available_width() - 64.0;
                                let n = elide(ui, &path, theme::mono(12.0), maxw);
                                let (tr, _) = ui.allocate_exact_size(vec2(maxw, 32.0), Sense::hover());
                                ui.painter().text(tr.left_center(), Align2::LEFT_CENTER, n, theme::mono(12.0), p.gray1000);
                                if Button::new("Add").secondary().show(ui).clicked() {
                                    let dir = self.status.as_ref().and_then(|s| s.dir.clone());
                                    if let Some(dir) = dir {
                                        let id = proj.id.clone();
                                        let only = vec![path.clone()];
                                        if self.mutate(sh, |v| save_dir_to_vault(v, &dir, Some(&id), Some(&only))).is_some() {
                                            sh.toast(Tone::Green, format!("Stored {path}"));
                                        }
                                    }
                                }
                            });
                        }
                    }
                    if let Some(n) = nav {
                        self.navigate(n);
                    }
                });
            });
        });

        // ---- editor
        ui.scope_builder(UiBuilder::new().max_rect(edit_r), |ui| {
            surface(ui, p, |ui| {
                ui.set_min_height(edit_r.height() - 2.0);
                if self.editor.is_some() {
                    self.editor_ui(ui, p, sh, proj);
                } else {
                    ui.add_space(edit_r.height() / 2.0 - 40.0);
                    ui.vertical_centered(|ui| {
                        w::text(ui, "Select a file", theme::medium(14.0), p.gray1000);
                        w::text(ui, "or add one with +", theme::sans(13.0), p.gray900);
                    });
                }
            });
        });
    }

    fn editor_ui(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared, proj: &Project) {
        let ctx = ui.ctx().clone();
        let (path, dirty) = {
            let ed = self.editor.as_ref().unwrap();
            (ed.path.clone(), ed.dirty())
        };
        let stored = proj.files.iter().find(|f| f.path == path);
        let history_len = stored.map(|f| f.history.len()).unwrap_or(0);
        let disk_differs = dirty && stored.is_some_and(|f| f.content != self.editor.as_ref().unwrap().original);

        // toolbar
        ui.horizontal(|ui| {
            let (ir, _) = ui.allocate_exact_size(vec2(16.0, 32.0), Sense::hover());
            icons::paint(ui.painter(), ir, Icon::File, p.gray900);
            w::text(ui, &path, theme::mono(14.0), p.gray1000);
            if dirty {
                w::badge(ui, "Unsaved", Tone::Amber);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = Button::icon_only(Icon::More).show(ui);
                egui::Popup::menu(&more).width(200.0).frame(menu_frame(p)).show(|ui| {
                    if w::menu_item(ui, Icon::Edit, "Rename", false).clicked() {
                        ui.close();
                        self.modal = Some(Modal::RenameFile { from: path.clone(), to: path.clone(), error: None });
                    }
                    if w::menu_item(ui, Icon::Copy, "Copy file contents", false).clicked() {
                        ui.close();
                        let text = self.editor.as_ref().map(|e| e.text.clone()).unwrap_or_default();
                        sh.copy(&ctx, &path, &text);
                    }
                    w::separator(ui);
                    if w::menu_item(ui, Icon::Trash, "Delete file", true).clicked() {
                        ui.close();
                        self.modal = Some(Modal::DeleteFile { path: path.clone() });
                    }
                });
                if Button::icon_only(Icon::History)
                    .enabled(history_len > 0)
                    .tooltip(if history_len > 0 { "Version history" } else { "No previous versions" })
                    .show(ui)
                    .clicked()
                {
                    self.modal = Some(Modal::History { path: path.clone(), sel: 0 });
                }
                ui.add_space(4.0);
                w::segmented(ui, "view", &[("Variables", None), ("Raw", None)], &mut self.view);
            });
        });
        ui.add_space(8.0);
        if disk_differs {
            w::note(ui, Tone::Amber, Icon::Warning, "This file changed in the vault while you were editing (e.g. from the CLI). Saving will overwrite that change.");
            ui.add_space(8.0);
        }

        let footer_h = if dirty { 52.0 } else { 0.0 };
        let body_h = (ui.available_height() - footer_h).max(80.0);
        let (body_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), body_h), Sense::hover());
        ui.scope_builder(UiBuilder::new().max_rect(body_r), |ui| {
            if self.view == 0 {
                self.variables_view(ui, p, sh);
            } else {
                self.raw_view(ui, p);
            }
        });

        if dirty {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                w::text(ui, "Ctrl+S to save", theme::sans(12.0), p.gray700);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::new("Save changes").show(ui).clicked() {
                        self.save_editor(sh);
                    }
                    if Button::new("Discard").secondary().show(ui).clicked()
                        && let Some(ed) = &mut self.editor
                    {
                        ed.text = ed.original.clone();
                    }
                });
            });
        }
    }

    fn variables_view(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared) {
        let ctx = ui.ctx().clone();
        let text = self.editor.as_ref().map(|e| e.text.clone()).unwrap_or_default();
        let vars = parse_env(&text);
        // header
        let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        ui.painter().rect_filled(hr, CornerRadius::same(R_SM), if p.dark { p.gray100 } else { p.bg200 });
        let key_w = (hr.width() * 0.38).clamp(140.0, 320.0);
        ui.painter().text(pos2(hr.left() + 12.0, hr.center().y), Align2::LEFT_CENTER, "Key", theme::medium(12.0), p.gray900);
        ui.painter().text(pos2(hr.left() + 12.0 + key_w, hr.center().y), Align2::LEFT_CENTER, "Value", theme::medium(12.0), p.gray900);
        let tog = Rect::from_min_size(pos2(hr.right() - 120.0, hr.top()), vec2(112.0, 32.0));
        ui.scope_builder(UiBuilder::new().max_rect(tog), |ui| {
            ui.horizontal_centered(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    w::toggle(ui, &mut self.reveal_all);
                    w::text(ui, "Reveal all", theme::sans(12.0), p.gray900);
                });
            });
        });

        if vars.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                w::text(ui, "No variables", theme::medium(14.0), p.gray1000);
                w::text(ui, "Switch to Raw to edit this file.", theme::sans(13.0), p.gray900);
            });
            return;
        }

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, (k, v)) in vars.iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
                let hovered = ui.rect_contains_pointer(r);
                if hovered {
                    ui.painter().rect_filled(r, CornerRadius::same(R_SM), p.alpha100);
                }
                if i + 1 < vars.len() {
                    ui.painter().line_segment([r.left_bottom() + vec2(12.0, 0.0), r.right_bottom() - vec2(12.0, 0.0)], Stroke::new(1.0, p.gray200));
                }
                let kname = elide(ui, k, theme::mono(13.0), key_w - 20.0);
                ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, kname, theme::mono(13.0), p.gray1000);

                let shown = self.reveal_all || self.revealed.contains(k);
                let val_x = r.left() + 12.0 + key_w;
                let val_w = r.right() - 84.0 - val_x;
                if v.is_empty() {
                    ui.painter().text(pos2(val_x, r.center().y), Align2::LEFT_CENTER, "empty", theme::sans(13.0), p.gray700);
                } else if shown {
                    let one_line = v.replace('\n', "⏎");
                    let t = elide(ui, &one_line, theme::mono(13.0), val_w);
                    ui.painter().text(pos2(val_x, r.center().y), Align2::LEFT_CENTER, t, theme::mono(13.0), p.gray1000);
                } else {
                    // masked: fixed-width dots so length isn't leaked
                    let pill = Rect::from_min_size(pos2(val_x - 4.0, r.center().y - 11.0), vec2(112.0, 22.0));
                    ui.painter().rect_filled(pill, CornerRadius::same(4), p.gray100);
                    for d in 0..10 {
                        ui.painter().circle_filled(pos2(val_x + 6.0 + d as f32 * 10.0, r.center().y), 2.6, p.gray700);
                    }
                }

                let eye = Rect::from_center_size(pos2(r.right() - 56.0, r.center().y), vec2(28.0, 28.0));
                let copy = Rect::from_center_size(pos2(r.right() - 22.0, r.center().y), vec2(28.0, 28.0));
                let eye_r = ui.interact(eye, Id::unique(("eye", i, k)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if shown { "Hide" } else { "Reveal" });
                let copy_r = ui.interact(copy, Id::unique(("copy", i, k)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Copy value");
                for (rr, resp, ic) in [(eye, &eye_r, if shown { Icon::EyeOff } else { Icon::Eye }), (copy, &copy_r, Icon::Copy)] {
                    if resp.hovered() {
                        ui.painter().rect_filled(rr, CornerRadius::same(R_SM), p.alpha200);
                    }
                    let col = if resp.hovered() || hovered { p.gray1000 } else { p.gray700 };
                    icons::paint(ui.painter(), rr.shrink(7.0), ic, col);
                }
                if eye_r.clicked()
                    && !self.revealed.remove(k) {
                        self.revealed.insert(k.clone());
                    }
                if copy_r.clicked() {
                    sh.copy(&ctx, k, v);
                }
            }
        });
    }

    fn raw_view(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(ed) = &mut self.editor else { return };
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, CornerRadius::same(R_SM), p.bg200);
        ui.painter().rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, p.gray400), StrokeKind::Inside);
        let inner = rect.shrink(1.0);
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let gutter = 44.0;
                let lines = ed.text.split('\n').count().max(1);
                let width = (ui.available_width() - gutter).max(300.0);
                let (gutter_r, _) = ui.allocate_exact_size(vec2(gutter, 0.0), Sense::hover());
                let out = TextEdit::multiline(&mut ed.text)
                    .id(Id::unique("raw-editor"))
                    .font(theme::mono(13.0))
                    .text_color(p.gray1000)
                    .frame(Frame::NONE)
                    .margin(Margin { left: 0, right: 12, top: 12, bottom: 12 })
                    .desired_width(width)
                    .desired_rows(lines.max(12))
                    .lock_focus(true)
                    .code_editor()
                    .show(ui);
                // line numbers, aligned to the laid-out rows of the editor
                let painter = ui.painter();
                let mut n = 1;
                let mut new_line = true;
                for row in &out.galley.rows {
                    if new_line {
                        let y = out.galley_pos.y + row.rect().center().y;
                        painter.text(pos2(gutter_r.left() + gutter - 14.0, y), Align2::RIGHT_CENTER, n.to_string(), theme::mono(12.0), p.gray700);
                        n += 1;
                    }
                    new_line = row.ends_with_newline;
                }
                });
            });
        });
    }

    fn settings_tab(&mut self, ui: &mut Ui, p: &Palette, sh: &mut Shared, proj: &Project) {
        if self.draft.as_ref().is_none_or(|d| d.project != proj.id) {
            self.draft = Some(Draft { project: proj.id.clone(), name: proj.name.clone(), notes: proj.notes.clone(), new_remote: String::new() });
        }
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(720.0);
            let d = self.draft.as_mut().unwrap();

            // General
            let mut save_general = false;
            w::card(ui, |ui| {
                w::text(ui, "Project name", theme::semibold(16.0), p.gray1000);
                w::text(ui, "Shown in the sidebar and used by the CLI (pablock show <name>).", theme::sans(13.0), p.gray900);
                ui.add_space(8.0);
                Input::new("set-name", &mut d.name).width(320.0).show(ui);
                ui.add_space(12.0);
                w::text(ui, "Notes", theme::semibold(16.0), p.gray1000);
                w::text(ui, "Where these values come from, who owns them, rotation dates…", theme::sans(13.0), p.gray900);
                ui.add_space(8.0);
                Frame::new()
                    .stroke(Stroke::new(1.0, p.alpha400))
                    .corner_radius(CornerRadius::same(R_SM))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.add(TextEdit::multiline(&mut d.notes).frame(Frame::NONE).desired_rows(3).desired_width(f32::INFINITY).font(theme::sans(14.0)));
                    });
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let changed = d.name.trim() != proj.name || d.notes != proj.notes;
                    save_general = Button::new("Save").enabled(changed && !d.name.trim().is_empty()).show(ui).clicked();
                });
            });
            if save_general {
                let patch = ProjectPatch { name: Some(d.name.trim().to_owned()), notes: Some(d.notes.clone()), ..Default::default() };
                let id = proj.id.clone();
                if self.mutate(sh, |v| v.update_project(&id, patch)).is_some() {
                    sh.toast(Tone::Green, "Project updated");
                }
            }
            ui.add_space(16.0);

            // Remotes
            let d = self.draft.as_mut().unwrap();
            let mut new_remotes: Option<Vec<String>> = None;
            w::card(ui, |ui| {
                w::text(ui, "Git remotes", theme::semibold(16.0), p.gray1000);
                w::text(ui, "A fresh clone with one of these remotes is matched to this project automatically.", theme::sans(13.0), p.gray900);
                ui.add_space(8.0);
                for (i, r) in proj.remotes.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(vec2(16.0, 32.0), Sense::hover());
                        icons::paint(ui.painter(), ir, Icon::Git, p.gray900);
                        w::text(ui, r, theme::mono(13.0), p.gray1000);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::icon_only(Icon::X).tooltip("Remove").show(ui).clicked() {
                                let mut v = proj.remotes.clone();
                                v.remove(i);
                                new_remotes = Some(v);
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let r = Input::new("new-remote", &mut d.new_remote).mono().hint("github.com/org/repo or a clone URL").width(360.0).show(ui);
                    ui.add_space(8.0);
                    let add = Button::new("Add").secondary().enabled(!d.new_remote.trim().is_empty()).show(ui).clicked();
                    if (add || r.submitted) && !d.new_remote.trim().is_empty() {
                        let mut v = proj.remotes.clone();
                        let norm = pablock::project::normalize_remote(d.new_remote.trim());
                        if !v.contains(&norm) {
                            v.push(norm);
                        }
                        d.new_remote.clear();
                        new_remotes = Some(v);
                    }
                });
            });
            if let Some(v) = new_remotes {
                let id = proj.id.clone();
                self.mutate(sh, |vault| vault.update_project(&id, ProjectPatch { remotes: Some(v), ..Default::default() }));
            }
            ui.add_space(16.0);

            // Paths
            let mut new_paths: Option<Vec<String>> = None;
            w::card(ui, |ui| {
                w::text(ui, "Local folders", theme::semibold(16.0), p.gray1000);
                w::text(ui, "Folders this project was saved from or restored to (most recent first).", theme::sans(13.0), p.gray900);
                ui.add_space(8.0);
                if proj.paths.is_empty() {
                    w::text(ui, "None yet.", theme::sans(13.0), p.gray700);
                }
                for (i, path) in proj.paths.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let exists = Path::new(path).is_dir();
                        let (dr, _) = ui.allocate_exact_size(vec2(10.0, 32.0), Sense::hover());
                        ui.painter().circle_filled(dr.center(), 3.5, if exists { p.green700 } else { p.gray500 });
                        w::text(ui, path, theme::mono(13.0), if exists { p.gray1000 } else { p.gray700 });
                        if !exists {
                            w::badge(ui, "missing", Tone::Gray);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::icon_only(Icon::X).tooltip("Forget").show(ui).clicked() {
                                let mut v = proj.paths.clone();
                                v.remove(i);
                                new_paths = Some(v);
                            }
                            if exists && Button::icon_only(Icon::Folder).tooltip("Open").show(ui).clicked() {
                                open_in_file_manager(Path::new(path));
                            }
                        });
                    });
                }
            });
            if let Some(v) = new_paths {
                let id = proj.id.clone();
                self.mutate(sh, |vault| vault.update_project(&id, ProjectPatch { paths: Some(v), ..Default::default() }));
            }
            ui.add_space(16.0);

            // Icon
            let mut icon_action: Option<IconAction> = None;
            w::card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                    let tex = self.icons.get(ui.ctx(), &proj.id, proj.icon.as_ref());
                    project_icon::avatar(ui.painter(), ir, &proj.name, tex, p);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        w::text(ui, "Icon", theme::semibold(16.0), p.gray1000);
                        let src = match (&proj.icon, proj.icon_locked) {
                            (Some(i), _) if i.source == "custom" => "Custom image".to_string(),
                            (Some(i), _) => format!("Detected from {}", i.source),
                            (None, true) => "Removed — using initials".to_string(),
                            (None, false) => "None found — add a favicon to the repo or choose an image".to_string(),
                        };
                        w::text(ui, &src, theme::sans(13.0), p.gray900);
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if Button::new("Choose image…").icon(Icon::Folder).secondary().show(ui).clicked() {
                        icon_action = Some(IconAction::Choose);
                    }
                    let has_dir = proj.paths.iter().any(|d| Path::new(d).is_dir());
                    if Button::new("Detect from repo")
                        .secondary()
                        .enabled(has_dir)
                        .tooltip(if has_dir { "Look for favicon / logo files in the project folder" } else { "Project folder not on disk" })
                        .show(ui)
                        .clicked()
                    {
                        icon_action = Some(IconAction::Detect);
                    }
                    if proj.icon.is_some() && Button::new("Remove").tertiary().show(ui).clicked() {
                        icon_action = Some(IconAction::Remove);
                    }
                });
            });
            if let Some(action) = icon_action {
                self.icon_action(sh, proj, action);
            }
            ui.add_space(16.0);

            // Danger zone
            Frame::new()
                .fill(p.bg100)
                .stroke(Stroke::new(1.0, p.red300))
                .corner_radius(CornerRadius::same(R_MD))
                .inner_margin(Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            w::text(ui, "Delete project", theme::semibold(16.0), p.gray1000);
                            w::text(ui, "Removes the project and all its stored files from the vault.", theme::sans(13.0), p.gray900);
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::new("Delete").error().show(ui).clicked() {
                                self.modal = Some(Modal::DeleteProject { confirm: String::new() });
                            }
                        });
                    });
                });
            ui.add_space(24.0);
        });
    }

    // ------------------------------------------------------------------- flows

    fn icon_action(&mut self, sh: &mut Shared, proj: &Project, action: IconAction) {
        let id = proj.id.clone();
        match action {
            IconAction::Choose => {
                let mut dlg = rfd::FileDialog::new()
                    .set_title("Choose a project icon")
                    .add_filter("Images", &["png", "svg", "ico", "jpg", "jpeg", "webp", "gif", "bmp"]);
                if let Some(d) = proj.paths.iter().map(PathBuf::from).find(|d| d.is_dir()) {
                    dlg = dlg.set_directory(d);
                }
                let Some(file) = dlg.pick_file() else { return };
                let icon = match pablock::project::load_icon_file(&file, "custom") {
                    Ok(i) => i,
                    Err(e) => {
                        sh.toast(Tone::Red, e.to_string());
                        return;
                    }
                };
                if project_icon::decode(&icon).is_none() {
                    sh.toast(Tone::Red, "Couldn't read that image");
                    return;
                }
                if self
                    .mutate(sh, |v| {
                        let p = v.project_mut(&id).ok_or_else(|| VaultError::NotFound(id.clone()))?;
                        p.icon = Some(icon);
                        p.icon_locked = true;
                        Ok(())
                    })
                    .is_some()
                {
                    sh.toast(Tone::Green, "Icon updated");
                }
            }
            IconAction::Detect => {
                let dir = proj.paths.iter().map(PathBuf::from).find(|d| d.is_dir());
                let found = dir.as_deref().and_then(pablock::project::find_icon);
                let msg = match &found {
                    Some(i) => format!("Using {}", i.source),
                    None => "No favicon or logo found in the project folder".to_string(),
                };
                let ok = found.is_some();
                self.mutate(sh, |v| {
                    let p = v.project_mut(&id).ok_or_else(|| VaultError::NotFound(id.clone()))?;
                    p.icon_locked = false;
                    if found.is_some() {
                        p.icon = found;
                    }
                    Ok(())
                });
                sh.toast(if ok { Tone::Green } else { Tone::Gray }, msg);
            }
            IconAction::Remove => {
                self.mutate(sh, |v| {
                    let p = v.project_mut(&id).ok_or_else(|| VaultError::NotFound(id.clone()))?;
                    p.icon = None;
                    p.icon_locked = true;
                    Ok(())
                });
            }
        }
    }

    /// Open the import dialog. `preset`: (dir, project id) for "Save from folder".
    fn start_import(&mut self, sh: &mut Shared, preset: Option<(PathBuf, String)>) {
        let (dir, target_hint) = match preset {
            Some((d, id)) => (d, Some(id)),
            None => {
                let start = self.project().and_then(|p| p.paths.first().cloned()).map(PathBuf::from);
                let mut dlg = rfd::FileDialog::new().set_title("Choose a project folder");
                if let Some(s) = start.and_then(|s| s.parent().map(Path::to_path_buf)) {
                    dlg = dlg.set_directory(s);
                }
                match dlg.pick_folder() {
                    Some(d) => (d, None),
                    None => return,
                }
            }
        };
        self.open_import(sh, &dir, target_hint);
    }

    fn open_import(&mut self, sh: &mut Shared, dir: &Path, target_hint: Option<String>) {
        let detected = match detect_project(dir) {
            Ok(d) => d,
            Err(e) => {
                sh.toast(Tone::Red, format!("Couldn't read folder: {e}"));
                return;
            }
        };
        let target = target_hint.or_else(|| self.vault.find_project_for_dir(&detected.root));
        let proj = target.as_deref().and_then(|id| self.vault.project(id));
        let files = sync_status(proj, &detected.root)
            .into_iter()
            .filter(|f| f.state != SyncState::MissingLocal)
            .map(|f| {
                let checked = f.state != SyncState::Synced;
                (f.path, f.state, checked)
            })
            .collect();
        let name = proj.map(|p| p.name.clone()).unwrap_or_else(|| detected.name.clone());
        self.modal = Some(Modal::Import(ImportState { detected, target, name, files }));
    }

    fn save_from_folder(&mut self, sh: &mut Shared, proj: &Project) {
        let dir = self.status.as_ref().and_then(|s| s.dir.clone());
        self.start_import(sh, dir.map(|d| (d, proj.id.clone())));
    }

    fn start_clone(&mut self, proj: &Project) {
        let Some(remote) = proj.remotes.first().cloned() else { return };
        // back to where it used to live
        let dest = proj.paths.iter().map(PathBuf::from).find(|d| d.is_absolute());
        self.modal = Some(Modal::Clone(CloneState { project: proj.id.clone(), remote, dest, error: None, job: None }));
    }

    fn start_restore(&mut self, proj: &Project) {
        let dir = proj.paths.iter().map(PathBuf::from).find(|d| d.is_dir());
        let mut st = RestoreState { project: proj.id.clone(), dir: None, files: vec![], overwrite: false };
        if let Some(d) = dir {
            set_restore_dir(&mut st, proj, d);
        }
        self.modal = Some(Modal::Restore(st));
    }

    // ------------------------------------------------------------------- modals

    fn modals(&mut self, ctx: &egui::Context, p: &Palette, sh: &mut Shared) {
        let Some(mut modal) = self.modal.take() else { return };
        let mut keep = true;
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));

        match &mut modal {
            Modal::NewProject { name } => {
                let mut create = false;
                let r = modal_shell(ctx, p, "new-project", "New project", Some("Create an empty project and add files by hand."), 440.0, |ui, footer| { if !footer {
                    label(ui, p, "Name");
                    let r = Input::new("np-name", name).hint("my-app").autofocus(true).show(ui);
                    create |= r.submitted;
                
 false } else { 
                    create |= Button::new("Create").enabled(!name.trim().is_empty()).show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if create && !name.trim().is_empty() {
                    let n = name.trim().to_owned();
                    if let Some(id) = self.mutate(sh, |v| v.create_project(&n)) {
                        self.selected = None;
                        self.select_project(Some(id));
                        self.modal = Some(Modal::NewFile { path: ".env".into(), error: None });
                        return;
                    }
                }
                keep = !(r || esc);
            }

            Modal::NewFile { path, error } => {
                let mut create = false;
                let r = modal_shell(ctx, p, "new-file", "Add file", Some("Path relative to the project root, e.g. .env.local or apps/web/.env"), 440.0, |ui, footer| { if !footer {
                    label(ui, p, "File path");
                    let r = Input::new("nf-path", path).mono().autofocus(true).error(error.is_some()).show(ui);
                    if let Some(e) = error {
                        w::text(ui, e, theme::sans(13.0), p.red900);
                    }
                    create |= r.submitted;
                
 false } else { 
                    create |= Button::new("Add file").enabled(!path.trim().is_empty()).show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if create {
                    let fp = path.trim().to_owned();
                    let id = self.selected.clone().unwrap_or_default();
                    if self.project().is_some_and(|p| p.files.iter().any(|f| f.path == fp)) {
                        *error = Some("A file with this path already exists.".into());
                    } else if self.mutate(sh, |v| v.set_file(&id, &fp, "")).is_some() {
                        self.open_file(&fp);
                        self.view = 1;
                        keep = false;
                    }
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::RenameFile { from, to, error } => {
                let mut go = false;
                let r = modal_shell(ctx, p, "rename-file", "Rename file", None, 440.0, |ui, footer| { if !footer {
                    label(ui, p, "New path");
                    let r = Input::new("rn-path", to).mono().autofocus(true).error(error.is_some()).show(ui);
                    if let Some(e) = error {
                        w::text(ui, e, theme::sans(13.0), p.red900);
                    }
                    go |= r.submitted;
                
 false } else { 
                    go |= Button::new("Rename").enabled(!to.trim().is_empty() && to.trim() != from).show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if go && to.trim() != from {
                    let (id, f, t) = (self.selected.clone().unwrap_or_default(), from.clone(), to.trim().to_owned());
                    if self.mutate(sh, |v| v.rename_file(&id, &f, &t)).is_some() {
                        self.open_file(&t);
                        keep = false;
                    } else {
                        *error = Some("Couldn't rename — check the path.".into());
                    }
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::DeleteFile { path } => {
                let mut go = false;
                let r = modal_shell(ctx, p, "del-file", "Delete file", None, 440.0, |ui, footer| { if !footer {
                    ui.add(egui::Label::new(RichText::new(format!("{path} and its version history will be removed from the vault. Files on disk are not touched.")).color(p.gray900)).wrap());
                
 false } else { 
                    go = Button::new("Delete").error().show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if go {
                    let (id, fp) = (self.selected.clone().unwrap_or_default(), path.clone());
                    if self.mutate(sh, |v| v.delete_file(&id, &fp)).is_some() {
                        self.editor = None;
                        let first = self.project().and_then(|p| p.files.first().map(|f| f.path.clone()));
                        if let Some(f) = first {
                            self.open_file(&f);
                        }
                        sh.toast(Tone::Gray, format!("Deleted {fp}"));
                    }
                    keep = false;
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::DeleteProject { confirm } => {
                let name = self.project().map(|p| p.name.clone()).unwrap_or_default();
                let mut go = false;
                let r = modal_shell(ctx, p, "del-proj", "Delete project", None, 460.0, |ui, footer| { if !footer {
                    w::note(ui, Tone::Red, Icon::Warning, "This permanently removes every stored file and its history from the vault.");
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        w::text(ui, "Type", theme::sans(14.0), p.gray900);
                        w::text(ui, &name, theme::mono(14.0), p.gray1000);
                        w::text(ui, "to confirm.", theme::sans(14.0), p.gray900);
                    });
                    let r = Input::new("dp-confirm", confirm).mono().autofocus(true).show(ui);
                    go |= r.submitted && confirm.trim() == name;
                
 false } else { 
                    go |= Button::new("Delete project").error().enabled(confirm.trim() == name).show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if go {
                    let id = self.selected.clone().unwrap_or_default();
                    if self.mutate(sh, |v| v.delete_project(&id)).is_some() {
                        sh.toast(Tone::Gray, format!("Deleted {name}"));
                        let first = self.vault.summaries().first().map(|s| s.id.clone());
                        self.select_project(first);
                    }
                    keep = false;
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::History { path, sel } => {
                let versions: Vec<(DateTime<Utc>, String)> = self
                    .project()
                    .and_then(|p| p.files.iter().find(|f| &f.path == path))
                    .map(|f| f.history.iter().map(|v| (v.saved_at, v.content.clone())).collect())
                    .unwrap_or_default();
                let current = self.project().and_then(|p| p.files.iter().find(|f| &f.path == path)).map(|f| f.content.clone()).unwrap_or_default();
                let mut restore = false;
                let r = modal_shell(ctx, p, "history", "Version history", Some(path.as_str()), 760.0, |ui, footer| { if !footer {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(200.0);
                            ScrollArea::vertical().id_salt("hist-list").max_height(360.0).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for (i, (at, _)) in versions.iter().enumerate() {
                                    let (rect, resp) = w::row(ui, ("ver", i), 44.0, *sel == i);
                                    ui.painter().text(pos2(rect.left() + 12.0, rect.top() + 14.0), Align2::LEFT_CENTER, ago(*at), theme::medium(13.0), p.gray1000);
                                    ui.painter().text(pos2(rect.left() + 12.0, rect.top() + 31.0), Align2::LEFT_CENTER, at.with_timezone(&chrono::Local).format("%d %b %Y, %H:%M").to_string(), theme::sans(12.0), p.gray900);
                                    if resp.clicked() {
                                        *sel = i;
                                    }
                                }
                            });
                        });
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            if let Some((_, content)) = versions.get(*sel) {
                                diff_summary(ui, p, content, &current);
                                ui.add_space(6.0);
                                Frame::new().fill(p.bg200).stroke(Stroke::new(1.0, p.gray400)).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin::same(12)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ScrollArea::both().id_salt("hist-body").max_height(300.0).show(ui, |ui| {
                                        let masked = mask_env(content);
                                        ui.add(egui::Label::new(RichText::new(masked).font(theme::mono(12.0)).color(p.gray1000)).extend());
                                    });
                                });
                            }
                        });
                    });
                
 false } else { 
                    restore = Button::new("Restore this version").enabled(!versions.is_empty()).show(ui).clicked();
                    Button::new("Close").secondary().show(ui).clicked()
                 } });
                if restore {
                    let (id, fp, idx) = (self.selected.clone().unwrap_or_default(), path.clone(), *sel);
                    if self.mutate(sh, |v| v.restore_version(&id, &fp, idx)).is_some() {
                        self.open_file(&fp);
                        sh.toast(Tone::Green, "Version restored — the previous content is in history");
                    }
                    keep = false;
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::Import(st) => {
                let mut go = false;
                let mut repick = false;
                let target_name = st.target.as_deref().and_then(|id| self.vault.project(id)).map(|p| p.name.clone());
                let n_checked = st.files.iter().filter(|f| f.2).count();
                let r = modal_shell(ctx, p, "import", "Save from folder", Some("Encrypt this folder's .env files into the vault."), 560.0, |ui, footer| { if !footer {
                    // folder row
                    Frame::new().fill(p.bg200).stroke(Stroke::new(1.0, p.gray400)).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(vec2(16.0, 36.0), Sense::hover());
                            icons::paint(ui.painter(), ir, Icon::Folder, p.gray900);
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                w::text_trunc(ui, &st.detected.root.display().to_string(), theme::mono(13.0), p.gray1000);
                                match &st.detected.remote {
                                    Some(r) => w::text(ui, r, theme::sans(12.0), p.gray900),
                                    None => w::text(ui, "no git remote", theme::sans(12.0), p.gray700),
                                };
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                repick = Button::new("Change").secondary().show(ui).clicked();
                            });
                        });
                    });
                    ui.add_space(8.0);
                    match &target_name {
                        Some(n) => w::note(ui, Tone::Blue, Icon::Check, &format!("Matched existing project “{n}”. Selected files will be updated (old values go to history).")),
                        None => {
                            label(ui, p, "New project name");
                            Input::new("imp-name", &mut st.name).show(ui);
                        }
                    }
                    ui.add_space(8.0);
                    label(ui, p, &format!("Files found ({})", st.files.len()));
                    if st.files.is_empty() {
                        w::note(ui, Tone::Gray, Icon::File, "No .env files found in this folder (templates like .env.example are ignored).");
                    }
                    ScrollArea::vertical().id_salt("imp-files").max_height(220.0).show(ui, |ui| {
                        for (path, state, checked) in st.files.iter_mut() {
                            ui.horizontal(|ui| {
                                w::checkbox(ui, checked, "");
                                w::text(ui, path, theme::mono(13.0), p.gray1000);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (t, tone) = match state {
                                        SyncState::Synced => ("in vault", Tone::Green),
                                        SyncState::Modified => ("changed", Tone::Amber),
                                        SyncState::Untracked => ("new", Tone::Blue),
                                        SyncState::MissingLocal => ("missing", Tone::Gray),
                                    };
                                    w::badge(ui, t, tone);
                                });
                            });
                        }
                    });
                
 false } else { 
                    let label_txt = if n_checked == 1 { "Save 1 file".to_string() } else { format!("Save {n_checked} files") };
                    go = Button::new(&label_txt).icon(Icon::Upload).enabled(n_checked > 0 && (st.target.is_some() || !st.name.trim().is_empty())).show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if repick {
                    if let Some(d) = rfd::FileDialog::new().set_directory(&st.detected.root).pick_folder() {
                        self.open_import(sh, &d, None);
                        return;
                    }
                } else if go {
                    let only: Vec<String> = st.files.iter().filter(|f| f.2).map(|f| f.0.clone()).collect();
                    let root = st.detected.root.clone();
                    let target = st.target.clone();
                    let new_name = st.name.trim().to_owned();
                    let res = self.mutate(sh, |v| {
                        let id = save_dir_to_vault(v, &root, target.as_deref(), Some(&only))?;
                        if target.is_none() && !new_name.is_empty() {
                            v.update_project(&id, ProjectPatch { name: Some(new_name.clone()), ..Default::default() })?;
                        }
                        Ok(id)
                    });
                    if let Some(id) = res {
                        sh.toast(Tone::Green, format!("Saved {} file{} to the vault", only.len(), if only.len() == 1 { "" } else { "s" }));
                        self.editor = None;
                        self.select_project(Some(id));
                    }
                    keep = false;
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::Restore(st) => {
                let Some(proj) = self.vault.project(&st.project).cloned() else {
                    return;
                };
                let mut go = false;
                let mut pick = false;
                let n_checked = st.files.iter().filter(|f| f.2).count();
                let r = modal_shell(ctx, p, "restore", "Restore files", Some("Write the stored .env files into a project folder."), 560.0, |ui, footer| { if !footer {
                    Frame::new().fill(p.bg200).stroke(Stroke::new(1.0, p.gray400)).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(vec2(16.0, 32.0), Sense::hover());
                            icons::paint(ui.painter(), ir, Icon::Folder, p.gray900);
                            ui.add_space(4.0);
                            match &st.dir {
                                Some(d) => w::text_trunc(ui, &d.display().to_string(), theme::mono(13.0), p.gray1000),
                                None => w::text(ui, "No folder selected", theme::sans(13.0), p.gray700),
                            };
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                pick = Button::new(if st.dir.is_some() { "Change" } else { "Choose folder…" }).secondary().show(ui).clicked();
                            });
                        });
                    });
                    if st.dir.is_some() {
                        ui.add_space(8.0);
                        label(ui, p, "Files");
                        ScrollArea::vertical().id_salt("rs-files").max_height(240.0).show(ui, |ui| {
                            for (path, state, checked) in st.files.iter_mut() {
                                ui.horizontal(|ui| {
                                    w::checkbox(ui, checked, "");
                                    w::text(ui, path, theme::mono(13.0), p.gray1000);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let (t, tone) = match state {
                                            SyncState::Synced => ("identical", Tone::Green),
                                            SyncState::Modified => ("differs on disk", Tone::Amber),
                                            SyncState::MissingLocal => ("will be created", Tone::Blue),
                                            SyncState::Untracked => ("", Tone::Gray),
                                        };
                                        w::badge(ui, t, tone);
                                    });
                                });
                            }
                        });
                        if st.files.iter().any(|f| f.1 == SyncState::Modified && f.2) {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                w::toggle(ui, &mut st.overwrite);
                                w::text(ui, "Overwrite files that differ on disk", theme::sans(14.0), p.gray1000);
                            });
                        }
                    }
                
 false } else { 
                    go = Button::new("Restore").icon(Icon::Download).enabled(st.dir.is_some() && n_checked > 0).show(ui).clicked();
                    Button::new("Cancel").secondary().show(ui).clicked()
                 } });
                if pick {
                    let mut dlg = rfd::FileDialog::new().set_title("Choose the project folder to restore into");
                    if let Some(d) = &st.dir {
                        dlg = dlg.set_directory(d);
                    }
                    if let Some(d) = dlg.pick_folder() {
                        set_restore_dir(st, &proj, find_root(&d));
                    }
                } else if go {
                    let dir = st.dir.clone().unwrap();
                    let only: Vec<String> = st.files.iter().filter(|f| f.2).map(|f| f.0.clone()).collect();
                    let (id, ow) = (st.project.clone(), st.overwrite);
                    if let Some(rep) = self.mutate(sh, |v| restore_to_dir(v, &id, &dir, ow, Some(&only))) {
                        let mut msg = format!("Wrote {} file{}", rep.written.len(), if rep.written.len() == 1 { "" } else { "s" });
                        if !rep.unchanged.is_empty() {
                            msg += &format!(", {} unchanged", rep.unchanged.len());
                        }
                        if !rep.skipped.is_empty() {
                            msg += &format!(", skipped {} that differ", rep.skipped.len());
                        }
                        sh.toast(if rep.skipped.is_empty() { Tone::Green } else { Tone::Amber }, msg);
                    }
                    keep = false;
                } else {
                    keep = !(r || esc);
                }
            }

            Modal::Clone(st) => {
                let done = st.job.as_ref().and_then(|rx| match rx.try_recv() {
                    Ok(r) => Some(r),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err("Clone stopped unexpectedly.".into())),
                });
                let finished = match done {
                    Some(Ok(())) => {
                        st.job = None;
                        true
                    }
                    Some(Err(e)) => {
                        st.job = None;
                        st.error = Some(e);
                        false
                    }
                    None => false,
                };
                let busy = st.job.is_some();
                let mut go = false;
                let mut pick = false;
                let r = modal_shell(ctx, p, "clone", "Clone repository", Some("Clone the project and write the stored .env files into it."), 560.0, |ui, footer| { if !footer {
                    label(ui, p, "Repository");
                    w::text_trunc(ui, &st.remote, theme::mono(13.0), p.gray1000);
                    ui.add_space(8.0);
                    label(ui, p, "Folder");
                    ui.horizontal(|ui| {
                        match &st.dest {
                            Some(d) => w::text(ui, &short_path(&d.display().to_string()), theme::mono(13.0), p.gray1000),
                            None => w::text(ui, "No folder selected", theme::sans(13.0), p.gray700),
                        };
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            pick = Button::new("Change").secondary().enabled(!busy).show(ui).clicked();
                        });
                    });
                    if busy {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(14.0));
                            w::text(ui, "Cloning…", theme::sans(13.0), p.gray900);
                        });
                    }
                    if let Some(e) = &st.error {
                        ui.add(egui::Label::new(RichText::new(e).font(theme::sans(13.0)).color(p.red900)).wrap());
                    }
                false } else {
                    go = Button::new("Clone").icon(Icon::Git).enabled(st.dest.is_some() && !busy).show(ui).clicked();
                    Button::new("Cancel").secondary().enabled(!busy).show(ui).clicked()
                 } });
                if finished {
                    let (id, dir) = (st.project.clone(), st.dest.clone().unwrap_or_default());
                    // the vault copy wins over anything committed in the repository
                    match self.mutate(sh, |v| restore_to_dir(v, &id, &dir, true, None)) {
                        Some(rep) => sh.toast(Tone::Green, format!("Cloned and restored {} file(s)", rep.written.len() + rep.unchanged.len())),
                        None => sh.toast(Tone::Amber, "Cloned, but the files weren't restored. Use Restore."),
                    }
                    keep = false;
                } else if pick {
                    // the repository goes into a new folder inside the chosen one
                    if let Some(parent) = rfd::FileDialog::new().set_title("Choose where to clone the project").pick_folder() {
                        let name = st.dest.as_ref().and_then(|d| d.file_name().map(|n| n.to_os_string()))
                            .unwrap_or_else(|| st.remote.rsplit('/').next().unwrap_or("project").into());
                        st.dest = Some(parent.join(name));
                        st.error = None;
                    }
                } else if go {
                    let (tx, rx) = mpsc::channel();
                    let (remote, dest, ctx) = (st.remote.clone(), st.dest.clone().unwrap(), ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(clone_repo(&remote, &dest).map_err(|e| e.to_string()));
                        ctx.request_repaint();
                    });
                    st.job = Some(rx);
                    st.error = None;
                } else if !busy {
                    keep = !(r || esc);
                }
            }

            Modal::Settings(st) => {
                let mut minutes = self.vault.settings().auto_lock_minutes;
                let mut change_pw = false;
                let r = modal_shell(ctx, p, "settings", "Settings", None, 520.0, |ui, footer| { if !footer {
                    w::text(ui, "Auto-lock", theme::semibold(16.0), p.gray1000);
                    w::text(ui, "Lock the vault after a period of inactivity.", theme::sans(13.0), p.gray900);
                    ui.add_space(6.0);
                    let opts = [(1u32, "1 min"), (5, "5 min"), (10, "10 min"), (30, "30 min"), (0, "Never")];
                    let mut idx = opts.iter().position(|o| o.0 == minutes).unwrap_or(2);
                    let labels: Vec<(&str, Option<Icon>)> = opts.iter().map(|o| (o.1, None)).collect();
                    if w::segmented(ui, "autolock", &labels, &mut idx) {
                        minutes = opts[idx].0;
                    }
                    ui.add_space(16.0);
                    w::separator(ui);
                    ui.add_space(16.0);
                    w::text(ui, "Change master password", theme::semibold(16.0), p.gray1000);
                    ui.add_space(6.0);
                    label(ui, p, "Current password");
                    Input::new("cp-cur", &mut st.current).password(true).show(ui);
                    label(ui, p, "New password");
                    Input::new("cp-new", &mut st.next).password(true).show(ui);
                    strength_meter(ui, p, &st.next);
                    label(ui, p, "Confirm new password");
                    let r = Input::new("cp-conf", &mut st.confirm).password(true).show(ui);
                    if let Some(e) = &st.error {
                        w::text(ui, e, theme::sans(13.0), p.red900);
                    }
                    ui.add_space(4.0);
                    change_pw = Button::new("Update password").secondary().enabled(!st.current.is_empty() && !st.next.is_empty()).show(ui).clicked() || r.submitted;
                    ui.add_space(16.0);
                    w::separator(ui);
                    ui.add_space(16.0);
                    w::text(ui, "Vault file", theme::semibold(16.0), p.gray1000);
                    ui.horizontal(|ui| {
                        w::text_trunc(ui, &sh.vault_path.display().to_string(), theme::mono(12.0), p.gray900);
                    });
                    ui.add_space(4.0);
                    if Button::new("Show in folder").icon(Icon::Folder).secondary().show(ui).clicked()
                        && let Some(dir) = sh.vault_path.parent()
                    {
                        open_in_file_manager(dir);
                    }
                    ui.add_space(4.0);
                    w::text(ui, "Back this file up anywhere — it's useless without your password. A previous copy is kept as vault.pablock.bak.", theme::sans(12.0), p.gray700);
                
 false } else { Button::new("Done").show(ui).clicked() } });

                if minutes != self.vault.settings().auto_lock_minutes {
                    self.mutate(sh, |v| {
                        v.set_auto_lock(minutes);
                        Ok(())
                    });
                }
                if change_pw {
                    if st.next.chars().count() < 8 {
                        st.error = Some("Use at least 8 characters.".into());
                    } else if st.next != st.confirm {
                        st.error = Some("New passwords don't match.".into());
                    } else {
                        // verify current password by opening the vault file with it
                        match Vault::open(self.vault.path(), &st.current) {
                            Err(VaultError::BadPassword) => st.error = Some("Current password is wrong.".into()),
                            Err(e) => st.error = Some(e.to_string()),
                            Ok(_) => {
                                let next = st.next.clone();
                                if self.mutate(sh, |v| v.change_password(&next)).is_some() {
                                    sh.toast(Tone::Green, "Master password changed");
                                    *st = SettingsState::default();
                                }
                            }
                        }
                    }
                }
                keep = !(r || esc);
            }

            Modal::Unsaved => {
                let mut save = false;
                let mut discard = false;
                let r = modal_shell(ctx, p, "unsaved", "Unsaved changes", None, 420.0, |ui, footer| { if !footer {
                    let path = self.editor.as_ref().map(|e| e.path.clone()).unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(format!("You have unsaved changes in {path}.")).color(p.gray900)).wrap());
                
 false } else { 
                    save = Button::new("Save").show(ui).clicked();
                    discard = Button::new("Discard").secondary().show(ui).clicked();
                    Button::new("Cancel").tertiary().show(ui).clicked()
                 } });
                if save || discard {
                    if save {
                        self.save_editor(sh);
                    }
                    if let Some(ed) = &mut self.editor {
                        ed.text = ed.original.clone();
                    }
                    if let Some(nav) = self.pending_nav.take() {
                        self.apply_nav(nav);
                    }
                    keep = false;
                } else if r || esc {
                    self.pending_nav = None;
                    keep = false;
                }
            }
        }

        if keep && self.modal.is_none() {
            self.modal = Some(modal);
        }
    }
}

fn set_restore_dir(st: &mut RestoreState, proj: &Project, dir: PathBuf) {
    st.files = sync_status(Some(proj), &dir)
        .into_iter()
        .filter(|f| f.state != SyncState::Untracked)
        .map(|f| {
            let checked = f.state != SyncState::Synced;
            (f.path, f.state, checked)
        })
        .collect();
    st.dir = Some(dir);
}

// ======================================================================= pieces

/// Geist modal: header (title + subtitle), body, footer bar with right-aligned actions.
/// `footer` adds buttons right-to-left and returns true if the dismiss button was clicked.
/// Returns true when the modal should close (dismiss clicked or backdrop clicked).
fn modal_shell(
    ctx: &egui::Context,
    p: &Palette,
    id: &str,
    title: &str,
    subtitle: Option<&str>,
    width: f32,
    mut content: impl FnMut(&mut Ui, bool) -> bool,
) -> bool {
    let mut dismissed = false;
    let resp = egui::Modal::new(Id::unique(("modal", id)))
        .backdrop_color(p.overlay)
        .frame(
            Frame::new()
                .fill(p.bg100)
                .stroke(Stroke::new(1.0, p.alpha400))
                .corner_radius(CornerRadius::same(R_MD))
                .shadow(ctx.global_style().visuals.window_shadow)
                .inner_margin(Margin::ZERO),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            Frame::new().inner_margin(Margin { left: 24, right: 24, top: 24, bottom: 20 }).show(ui, |ui| {
                ui.set_width(width - 48.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                w::text(ui, title, theme::semibold(20.0), p.gray1000);
                if let Some(s) = subtitle {
                    ui.add(egui::Label::new(RichText::new(s).font(theme::sans(14.0)).color(p.gray900)).wrap());
                }
                ui.add_space(10.0);
                content(ui, false);
            });
            let fr = Frame::new()
                .fill(p.bg200)
                .corner_radius(CornerRadius { nw: 0, ne: 0, sw: R_MD, se: R_MD })
                .inner_margin(Margin::symmetric(24, 14));
            let top = ui.cursor().top();
            ui.painter().line_segment([pos2(ui.min_rect().left(), top), pos2(ui.min_rect().right(), top)], Stroke::new(1.0, p.gray400));
            fr.show(ui, |ui| {
                ui.set_width(width - 48.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    dismissed = content(ui, true);
                });
            });
        });
    dismissed || resp.should_close()
}

fn menu_frame(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.bg100)
        .stroke(Stroke::new(1.0, p.alpha400))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin::same(4))
        .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 22 }) })
}

fn surface(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(p.bg100)
        .stroke(Stroke::new(1.0, p.gray400))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
}

fn toasts_ui(ctx: &egui::Context, p: &Palette, sh: &mut Shared) {
    sh.toasts.retain(|t| t.born.elapsed() < Duration::from_millis(4200));
    if sh.toasts.is_empty() {
        return;
    }
    ctx.request_repaint_after(Duration::from_millis(250));
    egui::Area::new(Id::unique("toasts"))
        .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for t in &sh.toasts {
                let age = t.born.elapsed().as_secs_f32();
                let alpha = (age / 0.15).min(1.0).min(((4.2 - age) / 0.3).clamp(0.0, 1.0));
                ui.scope(|ui| {
                    ui.set_opacity(alpha);
                    Frame::new()
                        .fill(p.bg100)
                        .stroke(Stroke::new(1.0, p.alpha400))
                        .corner_radius(CornerRadius::same(R_MD))
                        .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 25 }) })
                        .inner_margin(Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.horizontal(|ui| {
                                let (_, fg) = w::tone_colors(p, t.tone);
                                let ic = match t.tone {
                                    Tone::Green => Icon::Check,
                                    Tone::Red | Tone::Amber => Icon::Warning,
                                    _ => Icon::Check,
                                };
                                let col = if t.tone == Tone::Gray { p.gray1000 } else { fg };
                                let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                                icons::paint(ui.painter(), r, ic, col);
                                ui.add(egui::Label::new(RichText::new(&t.text).font(theme::sans(14.0)).color(p.gray1000)).wrap());
                            });
                        });
                });
            }
        });
}

fn state_style(p: &Palette, st: Option<SyncState>, has_dir: bool) -> (Color32, &'static str) {
    if !has_dir {
        return (p.gray500, "Stored");
    }
    match st {
        Some(SyncState::Synced) => (p.green700, "In sync"),
        Some(SyncState::Modified) => (p.amber700, "Differs on disk"),
        Some(SyncState::MissingLocal) => (p.blue700, "Not on disk"),
        Some(SyncState::Untracked) | None => (p.gray500, "Stored"),
    }
}


fn elide(ui: &Ui, s: &str, font: egui::FontId, max_w: f32) -> String {
    let width = |t: &str| ui.painter().layout_no_wrap(t.to_owned(), font.clone(), Color32::WHITE).size().x;
    if width(s) <= max_w {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let t: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&t) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

fn short_path(p: &str) -> String {
    if let Some(home) = dirs::home_dir()
        && let Some(rest) = p.strip_prefix(&*home.to_string_lossy())
    {
        return format!("~{rest}");
    }
    p.to_owned()
}

fn ago(t: DateTime<Utc>) -> String {
    let s = (Utc::now() - t).num_seconds().max(0);
    match s {
        0..=44 => "just now".into(),
        45..=3599 => format!("{}m ago", (s / 60).max(1)),
        3600..=86_399 => format!("{}h ago", s / 3600),
        86_400..=2_591_999 => format!("{}d ago", s / 86_400),
        _ => t.with_timezone(&chrono::Local).format("%d %b %Y").to_string(),
    }
}

/// Replace values with bullets so history previews don't spill secrets on screen.
fn mask_env(text: &str) -> String {
    text.lines()
        .map(|l| {
            let t = l.trim_start();
            if t.is_empty() || t.starts_with('#') {
                return l.to_owned();
            }
            match l.find('=') {
                Some(i) => format!("{}=••••••••", &l[..i]),
                None => l.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn diff_summary(ui: &mut Ui, p: &Palette, old: &str, current: &str) {
    let a: std::collections::HashMap<String, String> = parse_env(old).into_iter().collect();
    let b: std::collections::HashMap<String, String> = parse_env(current).into_iter().collect();
    let added = b.keys().filter(|k| !a.contains_key(*k)).count();
    let removed = a.keys().filter(|k| !b.contains_key(*k)).count();
    let changed = a.iter().filter(|(k, v)| b.get(*k).is_some_and(|bv| bv != *v)).count();
    ui.horizontal(|ui| {
        w::text(ui, "Compared to current:", theme::sans(13.0), p.gray900);
        if added + removed + changed == 0 {
            w::badge(ui, "identical", Tone::Gray);
        }
        if changed > 0 {
            w::badge(ui, &format!("{changed} changed"), Tone::Amber);
        }
        if added > 0 {
            w::badge(ui, &format!("{added} added since"), Tone::Green);
        }
        if removed > 0 {
            w::badge(ui, &format!("{removed} removed since"), Tone::Red);
        }
    });
}

fn open_in_file_manager(dir: &Path) {
    #[cfg(target_os = "linux")]
    let cmd = "xdg-open";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    let _ = std::process::Command::new(cmd)
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

// ======================================================================= test hooks

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TestScreen {
    Setup,
    Locked,
    Main,
    Raw,
    Restore,
    Clone,
    ProjectSettings,
    History,
    Import,
    Empty,
}

#[cfg(test)]
impl PablockApp {
    pub fn for_test(ctx: &egui::Context, vault: Option<Vault>, screen: TestScreen) -> Self {
        let mut app = Self::new(ctx);
        app.state = match screen {
            TestScreen::Setup => State::Setup(AuthForm::default()),
            TestScreen::Locked => State::Locked(AuthForm::default()),
            _ => {
                let mut s = Session::new(vault.expect("vault"));
                if let Some(id) = s.vault.find("acme-web").map(|p| p.id.clone()) {
                    s.select_project(Some(id));
                }
                match screen {
                    TestScreen::Raw => s.view = 1,
                    TestScreen::ProjectSettings => s.tab = 1,
                    TestScreen::Restore => {
                        let p = s.project().cloned().unwrap();
                        s.start_restore(&p);
                    }
                    TestScreen::Clone => {
                        let p = s.vault.find("billing-service").unwrap().clone();
                        s.select_project(Some(p.id.clone()));
                        s.start_clone(&p);
                    }
                    TestScreen::History => s.modal = Some(Modal::History { path: ".env".into(), sel: 0 }),
                    TestScreen::Import => {
                        let dir = PathBuf::from(s.project().unwrap().paths[0].clone());
                        s.open_import(&mut app.sh, &dir, None);
                    }
                    _ => {}
                }
                State::Unlocked(Box::new(s))
            }
        };
        app
    }
}
