use crate::engine::{self, App, Asset, Release, State};
use crate::notifications::{self, ReleaseNotice};
use crate::tray::{Action, Tray};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq)]
struct Palette {
    dark: bool,
    bg: Color32,
    surface: Color32,
    tonal: Color32,
    accent: Color32,
    ink: Color32,
    on_accent: Color32,
}
impl Palette {
    fn system() -> Self {
        let key = windows_registry::CURRENT_USER;
        let dark = key
            .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_u32("AppsUseLightTheme"))
            .unwrap_or(0)
            == 0;
        let [_, r, g, b] = key
            .open(r"Software\Microsoft\Windows\DWM")
            .and_then(|key| key.get_u32("ColorizationColor"))
            .unwrap_or(0xff0078d4)
            .to_be_bytes();
        Self::from_accent(dark, Color32::from_rgb(r, g, b))
    }

    fn from_accent(dark: bool, color: Color32) -> Self {
        let mix = |base: Color32, weight: u16| {
            let channel = |a: u8, b: u8| {
                ((u16::from(a) * (100 - weight) + u16::from(b) * weight) / 100) as u8
            };
            Color32::from_rgb(
                channel(base.r(), color.r()),
                channel(base.g(), color.g()),
                channel(base.b(), color.b()),
            )
        };
        let neutral = |shade| Color32::from_gray(shade);
        if dark {
            Self {
                dark,
                bg: mix(neutral(23), 7),
                surface: mix(neutral(34), 10),
                tonal: mix(neutral(57), 18),
                accent: mix(Color32::WHITE, 35),
                ink: neutral(241),
                on_accent: neutral(20),
            }
        } else {
            Self {
                dark,
                bg: mix(Color32::WHITE, 3),
                surface: mix(Color32::WHITE, 7),
                tonal: mix(Color32::WHITE, 15),
                accent: mix(Color32::BLACK, 43),
                ink: neutral(28),
                on_accent: Color32::WHITE,
            }
        }
    }

    fn visuals(self) -> egui::Visuals {
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = self.bg;
        visuals.window_fill = self.surface;
        visuals.extreme_bg_color = self.bg;
        visuals.hyperlink_color = self.accent;
        visuals.override_text_color = Some(self.ink);
        visuals.selection.bg_fill = self.accent;
        visuals.selection.stroke = Stroke::new(1.0_f32, self.on_accent);
        for widget in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            widget.bg_fill = self.tonal;
            widget.weak_bg_fill = self.tonal;
            widget.fg_stroke = Stroke::new(1.0_f32, self.ink);
            widget.corner_radius = CornerRadius::same(16);
        }
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals
    }
}

#[derive(Clone)]
struct SourceLink {
    app: App,
    repo: String,
    installed_tag: String,
}

#[derive(Clone)]
struct ReleaseSelection {
    repo: String,
    release: Release,
    assets: Vec<Asset>,
    link: Option<SourceLink>,
}

enum Event {
    Found(ReleaseSelection),
    LocalPrepared(engine::LocalImport),
    Installed(State, App),
    Checked(
        State,
        Vec<(App, Release, Asset)>,
        Option<(Release, Asset)>,
        Vec<String>,
    ),
    Removed(String),
    Restart,
    Error(String),
}
#[derive(PartialEq)]
enum Page {
    Library,
    Updates,
    Settings,
}
pub struct Portico {
    state: State,
    page: Page,
    query: String,
    repo_input: String,
    selected: Option<ReleaseSelection>,
    source_link: Option<SourceLink>,
    selected_local: Option<(engine::LocalImport, String, usize)>,
    updates: Vec<(App, Release, Asset)>,
    own: Option<(Release, Asset)>,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
    busy: bool,
    notice: String,
    confirm_remove: Option<App>,
    tray: Option<Tray>,
    hidden: bool,
    hide_on_start: bool,
    exit_requested: bool,
    autostart: bool,
    palette: Palette,
    next_theme_check: std::time::Instant,
}
impl Portico {
    pub fn new(cc: &eframe::CreationContext<'_>, state: State, background: bool) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        let palette = Palette::system();
        style.visuals = palette.visuals();
        if let Some(font) = std::env::var_os("WINDIR").and_then(|root| {
            std::fs::read(
                std::path::PathBuf::from(root)
                    .join("Fonts")
                    .join("segoeui.ttf"),
            )
            .ok()
        }) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("Segoe UI".into(), egui::FontData::from_owned(font).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "Segoe UI".into());
            cc.egui_ctx.set_fonts(fonts);
        }
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(16.0, 10.0);
        style.spacing.interact_size.y = 40.0;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        cc.egui_ctx.set_style(style);
        let (sender, receiver) = mpsc::channel();
        let (tray, notice) = match Tray::new(cc) {
            Ok(tray) => (Some(tray), String::new()),
            Err(error) => (None, format!("Не удалось добавить значок в трей: {error}")),
        };
        let hide_on_start = background && tray.is_some();
        Self {
            state,
            page: Page::Library,
            query: String::new(),
            repo_input: String::new(),
            selected: None,
            source_link: None,
            selected_local: None,
            updates: Vec::new(),
            own: None,
            sender,
            receiver,
            busy: false,
            notice,
            confirm_remove: None,
            tray,
            hidden: false,
            hide_on_start,
            exit_requested: false,
            autostart: engine::startup_enabled().unwrap_or(false),
            palette,
            next_theme_check: std::time::Instant::now(),
        }
    }
    fn job(&mut self, job: impl FnOnce() -> engine::Result<Event> + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice.clear();
        let tx = self.sender.clone();
        let wake = self.tray.as_ref().map(|tray| tray.wake.clone());
        std::thread::spawn(move || {
            let event = job().unwrap_or_else(|e| Event::Error(e.to_string()));
            let _ = tx.send(event);
            if let Some(wake) = wake {
                wake.request();
            }
        });
    }
    fn persist(&mut self) {
        if let Err(e) = engine::save(&self.state) {
            self.notice = format!("Не удалось сохранить настройки: {e}");
        }
    }
    fn discover(&mut self, link: Option<SourceLink>) {
        let input = link
            .as_ref()
            .map_or(&self.repo_input, |link| &link.repo)
            .clone();
        self.selected = None;
        self.job(move || {
            let repo = engine::repo(&input)?;
            let rel = engine::release(&repo)?;
            let assets = engine::candidates(&rel);
            if assets.is_empty() {
                return Err("В релизе нет подходящих portable-пакетов Windows.".into());
            }
            Ok(Event::Found(ReleaseSelection {
                repo,
                release: rel,
                assets,
                link,
            }))
        });
    }
    fn browse_local(&mut self, frame: &eframe::Frame, folder: bool) {
        if self.busy || self.selected_local.is_some() {
            return;
        }
        match crate::picker::choose(frame, folder) {
            Ok(Some(path)) => {
                self.selected = None;
                self.job(move || Ok(Event::LocalPrepared(engine::prepare_local(&path)?)));
            }
            Ok(None) => {}
            Err(error) => self.notice = format!("Не удалось выбрать пакет: {error}"),
        }
    }
    fn install(&mut self, repo: String, rel: Release, asset: Asset, id: Option<&str>) {
        let mut state = self.state.clone();
        let existing = state.apps.iter().position(|app| match id {
            Some(id) => app.id() == id,
            None => app.local.is_none() && app.repo.eq_ignore_ascii_case(&repo),
        });
        if id.is_some() && existing.is_none() {
            return;
        }
        self.job(move || {
            let app = engine::install(&repo, &rel, &asset, &mut state, existing)?;
            Ok(Event::Installed(state, app))
        });
    }

    fn bind_source(&mut self, link: &SourceLink, repo: &str, asset: &Asset) {
        let id = link.app.id();
        match engine::link_local(&mut self.state, id, repo, &link.installed_tag, asset) {
            Ok(()) => {
                self.selected = None;
                self.updates.retain(|(app, _, _)| app.id() != id);
                self.state.notified_updates.remove(&id.to_ascii_lowercase());
                self.check();
            }
            Err(error) => self.notice = error.to_string(),
        }
    }
    fn check(&mut self) {
        let mut state = self.state.clone();
        self.job(move || {
            let mut updates = Vec::new();
            let mut errors = Vec::new();
            for index in 0..state.apps.len() {
                let app = &state.apps[index];
                if app.repo.is_empty() {
                    continue;
                }
                match engine::release(&app.repo) {
                    Ok(rel) if app.has_update(&rel) => match engine::matching(app, &rel) {
                        Ok(asset) if state.auto_update && app.automatic => {
                            let app = app.clone();
                            if let Err(e) =
                                engine::install(&app.repo, &rel, &asset, &mut state, Some(index))
                            {
                                errors.push(format!("{}: {e}", app.name()));
                                updates.push((app, rel, asset));
                            }
                        }
                        Ok(asset) => updates.push((app.clone(), rel, asset)),
                        Err(e) => errors.push(format!("{}: {e}", app.repo)),
                    },
                    Ok(_) => {}
                    Err(e) => errors.push(format!("{}: {e}", app.repo)),
                }
            }
            let own = match engine::self_release(&state.self_repo) {
                Ok(result) => result,
                Err(e) => {
                    errors.push(format!("Portico: {e}"));
                    None
                }
            };
            state.last_check = engine::now();
            Ok(Event::Checked(state, updates, own, errors))
        });
    }
    fn process_events(&mut self) {
        while let Ok(event) = self.receiver.try_recv() {
            self.busy = false;
            match event {
                Event::Found(selection) => {
                    self.source_link = None;
                    self.selected = Some(selection);
                }
                Event::LocalPrepared(import) => {
                    let name = import.executables[0]
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Portable-программа".into());
                    self.selected_local = Some((import, name, 0));
                }
                Event::Installed(state, app) => {
                    let updated = self.state.apps.iter().any(|previous| {
                        previous.id().eq_ignore_ascii_case(app.id()) && previous.tag != app.tag
                    });
                    if self.hidden && updated {
                        let _ = notifications::show(&[], &[app_release_notice(&app)]);
                    }
                    self.updates
                        .retain(|(a, _, _)| !a.id().eq_ignore_ascii_case(app.id()));
                    self.notice = if app.repo.is_empty() {
                        format!("Установлено {}", app.name())
                    } else {
                        format!("Установлено {} · {}", app.name(), app.tag)
                    };
                    self.state = state;
                    self.selected = None;
                    self.repo_input.clear();
                    self.page = Page::Library;
                }
                Event::Checked(mut state, updates, own, errors) => {
                    if self.hidden {
                        let installed: Vec<_> = state
                            .apps
                            .iter()
                            .zip(&self.state.apps)
                            .filter(|(new, old)| new.tag != old.tag)
                            .map(|(app, _)| app_release_notice(app))
                            .collect();
                        let mut pending: Vec<_> = updates
                            .iter()
                            .map(|(app, release, _)| {
                                (
                                    app.id().to_ascii_lowercase(),
                                    ReleaseNotice {
                                        name: app.name().into(),
                                        version: release.tag_name.clone(),
                                    },
                                )
                            })
                            .collect();
                        if let Some((release, _)) = &own {
                            pending.push((
                                "portico".into(),
                                ReleaseNotice {
                                    name: "Portico".into(),
                                    version: release.tag_name.clone(),
                                },
                            ));
                        }
                        pending.retain(|(key, notice)| {
                            state.notified_updates.get(key) != Some(&notice.version)
                        });
                        let (keys, found): (Vec<_>, Vec<_>) = pending.into_iter().unzip();
                        if notifications::show(&found, &installed).is_ok() {
                            for (key, notice) in keys.into_iter().zip(found) {
                                state.notified_updates.insert(key, notice.version);
                            }
                        }
                    }
                    self.state = state;
                    self.updates = updates;
                    self.own = own;
                    self.persist();
                    self.notice = if errors.is_empty() {
                        "Проверка обновлений завершена.".into()
                    } else {
                        errors.join("\n")
                    };
                    if self.state.auto_update && !self.exit_requested {
                        if let Some((_, asset)) = self.own.clone() {
                            let hidden = self.hidden;
                            self.job(move || {
                                engine::update_self(&asset, hidden)?;
                                Ok(Event::Restart)
                            });
                        }
                    }
                }
                Event::Removed(id) => {
                    self.state.notified_updates.remove(&id.to_ascii_lowercase());
                    self.state.apps.retain(|a| a.id() != id);
                    self.updates.retain(|(a, _, _)| a.id() != id);
                    self.persist();
                    self.notice = "Приложение удалено.".into();
                }
                Event::Restart => self.exit_requested = true,
                Event::Error(e) => self.notice = e,
            }
        }
    }

    fn window_lifecycle(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.hide_on_start) {
            self.hidden = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else if ctx.input(|input| {
            input.events.iter().rev().find_map(|event| match event {
                egui::Event::WindowFocused(focused) => Some(*focused),
                _ => None,
            }) == Some(true)
        }) {
            self.hidden = false;
        }
        while let Some(action) = self
            .tray
            .as_ref()
            .and_then(|tray| tray.actions.try_recv().ok())
        {
            match action {
                Action::Open => {
                    self.hidden = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Action::Check if !self.exit_requested => self.check(),
                Action::Check => {}
                Action::Exit => self.exit_requested = true,
            }
        }
        if ctx.input(|input| input.viewport().close_requested())
            && (!self.exit_requested || self.busy)
        {
            if self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.hidden = true;
            } else if self.busy {
                self.exit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
    }
}
fn primary(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(
            RichText::new(label)
                .color(ui.visuals().selection.stroke.color)
                .strong(),
        )
        .fill(ui.visuals().selection.bg_fill)
        .corner_radius(24),
    )
    .clicked()
}
fn frame(color: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(color)
        .corner_radius(22)
        .inner_margin(18)
}
fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(36.0).strong());
}
fn subdued(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(ui.visuals().weak_text_color()));
}
fn app_release_notice(app: &App) -> ReleaseNotice {
    ReleaseNotice {
        name: app.name().into(),
        version: app.tag.clone(),
    }
}

impl eframe::App for Portico {
    fn update(&mut self, ctx: &egui::Context, native_frame: &mut eframe::Frame) {
        self.window_lifecycle(ctx);
        self.process_events();
        if self.exit_requested && !self.busy {
            if !ctx.input(|input| input.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                // Eframe consumes Close on the next frame, even when the window is hidden.
                if let Some(tray) = &self.tray {
                    tray.wake.request();
                }
            }
            return;
        }
        if !self.busy
            && !self.exit_requested
            && (!self.state.apps.is_empty() || !self.state.self_repo.is_empty())
            && engine::now().saturating_sub(self.state.last_check) >= 6 * 3600
        {
            self.check();
        }
        ctx.request_repaint_after(if self.busy {
            Duration::from_millis(200)
        } else if self.hidden {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(3)
        });
        if self.hidden || self.exit_requested {
            return;
        }
        let now = std::time::Instant::now();
        if now >= self.next_theme_check {
            let palette = Palette::system();
            if self.palette != palette {
                self.palette = palette;
                ctx.set_visuals(palette.visuals());
            }
            self.next_theme_check = now + Duration::from_secs(3);
        }
        let Palette {
            bg,
            surface,
            tonal,
            accent,
            ..
        } = self.palette;
        egui::SidePanel::left("navigation")
            .exact_width(204.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(surface).inner_margin(16))
            .show(ctx, |ui| {
                ui.add_space(14.0);
                ui.label(RichText::new("Portico").size(26.0).strong().color(accent));
                subdued(ui, "Менеджер portable-программ");
                ui.add_space(30.0);
                for (page, label) in [
                    (Page::Library, "Библиотека"),
                    (Page::Updates, "Обновления"),
                    (Page::Settings, "Настройки"),
                ] {
                    if ui
                        .add_sized(
                            [172.0, 46.0],
                            egui::Button::new(RichText::new(label).size(16.0))
                                .fill(if self.page == page { tonal } else { surface })
                                .corner_radius(23),
                        )
                        .clicked()
                    {
                        self.page = page;
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    subdued(ui, format!("Portico {}", env!("CARGO_PKG_VERSION")));
                    if self.busy {
                        ui.spinner();
                        subdued(ui, "Выполняется…");
                    }
                });
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg).inner_margin(26)).show(ctx,|ui|{
            egui::ScrollArea::vertical().show(ui,|ui|{
                let width = ui.available_width().min(880.0);
                let inset = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(inset);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.set_width(width);
                match self.page {
                    Page::Library => {
                        ui.horizontal(|ui| {title(ui,"Библиотека"); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{if primary(ui,"Проверить обновления",!self.busy){self.check();}});});
                        subdued(ui,format!("Установлено приложений: {}",self.state.apps.len()));
                        ui.add_space(10.0);
                        frame(tonal).show(ui,|ui|{
                            ui.set_min_width(ui.available_width());
                            ui.label(RichText::new("Добавить приложение").size(22.0).strong());
                            subdued(ui,"Вставьте ссылку на репозиторий или релиз GitHub.");
                            ui.horizontal(|ui|{
                                let width=(ui.available_width()-128.0).max(160.0);
                                let entered=ui.add_sized([width,44.0],egui::TextEdit::singleline(&mut self.repo_input).hint_text("https://github.com/owner/repository")).lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter));
                                if primary(ui,"Найти релиз",!self.busy) || (entered && !self.busy) {self.discover(None);}
                            });
                            ui.horizontal_wrapped(|ui| {
                                let available = !self.busy && self.selected_local.is_none();
                                if ui.add_enabled(available, egui::Button::new("Выбрать EXE или ZIP…")).clicked() {
                                    self.browse_local(native_frame, false);
                                }
                                if ui.add_enabled(available, egui::Button::new("Выбрать папку…")).clicked() {
                                    self.browse_local(native_frame, true);
                                }
                            });
                        });
                        ui.add_space(14.0);
                        ui.add_sized([ui.available_width(), 40.0],egui::TextEdit::singleline(&mut self.query).hint_text("Поиск по библиотеке").margin(egui::Margin::symmetric(14, 8)));
                        let entries=self.state.apps.clone();
                        for app in entries {
                            let query = self.query.to_lowercase();
                            if !app.repo.to_lowercase().contains(&query) && !app.name().to_lowercase().contains(&query) {continue}
                            frame(surface).show(ui,|ui|{
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui|{
                                    let initial=app.name().chars().next().unwrap_or('?').to_uppercase().to_string();
                                    egui::Frame::new().fill(tonal).corner_radius(18).inner_margin(14).show(ui,|ui|{ui.label(RichText::new(initial).size(24.0).color(accent).strong());});
                                    ui.vertical(|ui|{
                                        ui.label(RichText::new(app.name()).size(19.0).strong());
                                        if app.repo.is_empty() {
                                            subdued(ui, format!("Локальный пакет · {}", app.asset));
                                        } else {
                                            let version = if app.tag.is_empty() { "Версия неизвестна" } else { &app.tag };
                                            subdued(ui,format!("{}  ·  {}",app.repo,version));
                                        }
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                                        ui.menu_button("Ещё",|ui|{
                                            if app.local.is_some() {
                                                let label = if app.repo.is_empty() { "Привязать GitHub…" } else { "Изменить источник GitHub…" };
                                                if ui.add_enabled(!self.busy, egui::Button::new(label)).clicked() {
                                                    self.notice.clear();
                                                    self.source_link = Some(SourceLink {
                                                        app: app.clone(),
                                                        repo: app.repo.clone(),
                                                        installed_tag: app.tag.clone(),
                                                    });
                                                    ui.close_menu();
                                                }
                                            }
                                            if ui.button("Открыть папку").clicked(){if let Err(e)=engine::open_folder(&app){self.notice=e.to_string();}ui.close_menu();}
                                            if ui.button("Удалить").clicked(){self.confirm_remove=Some(app.clone());ui.close_menu();}
                                        });
                                        if primary(ui,"Открыть",true){if let Err(e)=engine::launch(&app){self.notice=e.to_string();}}
                                    });
                                });
                                if !app.repo.is_empty() { ui.horizontal(|ui|{
                                    let mut automatic=app.automatic;
                                    if ui.add_enabled(!self.busy,egui::Checkbox::new(&mut automatic,"Обновлять автоматически")).changed(){
                                        if let Some(a)=self.state.apps.iter_mut().find(|a| a.id() == app.id()){a.automatic=automatic;}self.persist();
                                    }
                                    if self.updates.iter().any(|(a,_,_)| a.id() == app.id()){ui.label(RichText::new("Есть обновление").color(accent));}
                                }); }
                            });
                        }
                        if self.state.apps.is_empty() {
                            ui.add_space(30.0);
                            ui.vertical_centered(|ui|{ui.label(RichText::new("Библиотека пуста").size(22.0));subdued(ui,"Выберите локальный пакет или добавьте репозиторий GitHub.");});
                        }
                    }
                    Page::Updates=>{
                        title(ui,"Обновления");subdued(ui,"Новые версии приложений и Portico.");
                        if primary(ui,"Проверить сейчас",!self.busy){self.check();}
                        if let Some((rel,asset))=self.own.clone(){frame(tonal).show(ui,|ui|{ui.label(RichText::new(format!("Portico {}",rel.tag_name)).size(23.0));if primary(ui,"Обновить и перезапустить",!self.busy){self.job(move||{engine::update_self(&asset, false)?;Ok(Event::Restart)});}});}
                        for (app,rel,asset) in self.updates.clone(){frame(surface).show(ui,|ui|{
                            ui.label(RichText::new(app.name()).size(22.0).strong());
                            let version = if app.tag.is_empty() { "Версия неизвестна" } else { &app.tag };
                            subdued(ui,format!("{}  →  {}",version,rel.tag_name));
                            if primary(ui,"Установить обновление",!self.busy){self.install(app.repo.clone(),rel,asset,Some(app.id()));}
                        });}
                        if self.updates.is_empty() && self.own.is_none(){frame(surface).show(ui,|ui|{ui.label(RichText::new("Нет доступных обновлений").size(22.0).strong());subdued(ui,"Здесь появятся новые версии с GitHub.");});}
                    }
                    Page::Settings=>{
                        title(ui,"Настройки");subdued(ui,"Проверка релизов и параметры приложения.");
                        frame(surface).show(ui,|ui|{
                            ui.label(RichText::new("Автообновления").size(22.0).strong());
                            if ui.add_enabled(!self.busy,egui::Checkbox::new(&mut self.state.auto_update,"Устанавливать обновления автоматически")).changed(){self.persist();}
                            subdued(ui,"Portico проверяет релизы каждые шесть часов, в том числе в трее. Для каждой программы автообновление включается отдельно.");
                        });
                        frame(surface).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(RichText::new("Запуск Windows").size(22.0).strong());
                            let mut autostart = self.autostart;
                            if ui.checkbox(&mut autostart, "Запускать Portico при входе в Windows").changed() {
                                match engine::set_startup(autostart) {
                                    Ok(()) => self.autostart = autostart,
                                    Err(error) => self.notice = format!("Не удалось изменить автозапуск: {error}"),
                                }
                            }
                            subdued(ui, "При входе в Windows Portico запустится в трее.");
                        });
                        frame(surface).show(ui,|ui|{
                            ui.label(RichText::new("Источник обновлений Portico").size(22.0).strong());
                            subdued(ui,"Репозиторий GitHub, который публикует Portico.exe.");
                            let changed=ui.add_enabled(!self.busy,egui::TextEdit::singleline(&mut self.state.self_repo).desired_width(f32::INFINITY).hint_text("owner/repository")).changed();
                            if changed {self.persist();}
                            ui.label(format!("Текущая версия  {}",env!("CARGO_PKG_VERSION")));
                        });
                        frame(surface).show(ui,|ui|{ui.label(RichText::new("Папка установки").size(22.0).strong());subdued(ui,engine::base().display().to_string());});
                    }
                }
                if !self.notice.is_empty(){ui.add_space(10.0);frame(surface).show(ui,|ui|{ui.set_min_width(ui.available_width());ui.label(&self.notice);});}
                    });
                });
            });
        });
        if let Some(link) = &mut self.source_link {
            let response = egui::Modal::new(egui::Id::new("source_link")).show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 48.0).min(440.0));
                title(ui, "Источник обновлений GitHub");
                subdued(ui, link.app.name());
                ui.add_enabled_ui(!self.busy, |ui| {
                    let label = ui.label("Репозиторий или релиз GitHub");
                    ui.add(egui::TextEdit::singleline(&mut link.repo)
                        .hint_text("https://github.com/owner/repository")
                        .desired_width(f32::INFINITY)).labelled_by(label.id);
                    let label = ui.label("Тег установленной версии (если известен)");
                    ui.add(egui::TextEdit::singleline(&mut link.installed_tag)
                        .hint_text("v1.2.3")
                        .desired_width(f32::INFINITY)).labelled_by(label.id);
                    subdued(ui, "Если оставить тег пустым, Portico предложит или установит последний релиз при первой проверке.");
                });
                if self.busy {
                    ui.spinner();
                } else if !self.notice.is_empty() {
                    ui.label(&self.notice);
                }
                ui.horizontal(|ui| {
                    let cancel = ui.add_enabled(!self.busy, egui::Button::new("Отмена")).clicked();
                    let find = primary(ui, "Найти релиз", !self.busy && !link.repo.trim().is_empty());
                    (cancel, find)
                }).inner
            });
            if !self.busy && (response.inner.0 || response.should_close()) {
                self.source_link = None;
            } else if response.inner.1 {
                let link = link.clone();
                self.discover(Some(link));
            }
        }
        if let Some(ReleaseSelection {
            repo,
            release: rel,
            assets,
            link,
        }) = self.selected.clone()
        {
            let response = egui::Modal::new(egui::Id::new("release_package")).show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 48.0).min(560.0));
                title(ui, "Выбор файла релиза");
                subdued(ui, format!("{} · {}", repo, rel.tag_name));
                subdued(ui, "Выберите portable-архив ZIP или EXE для Windows.");
                if let Some(link) = &link {
                    subdued(ui, format!("Источник обновлений для {}", link.app.name()));
                    if !self.notice.is_empty() {
                        ui.label(&self.notice);
                    }
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (index, asset) in assets.into_iter().enumerate() {
                            frame(if index == 0 { tonal } else { surface }).show(ui, |ui| {
                                if index == 0 {
                                    subdued(ui, "Рекомендуемый пакет");
                                }
                                ui.label(&asset.name);
                                subdued(ui, format!("{:.1} МБ", asset.size as f64 / 1_000_000.0));
                                let action = if link.is_some() {
                                    "Привязать пакет"
                                } else {
                                    "Установить"
                                };
                                if primary(ui, action, !self.busy) {
                                    if let Some(link) = &link {
                                        self.bind_source(link, &repo, &asset);
                                    } else {
                                        self.install(repo.clone(), rel.clone(), asset, None);
                                    }
                                }
                            });
                        }
                    });
                ui.button("Отмена").clicked()
            });
            if response.inner || response.should_close() {
                self.selected = None;
            }
        }
        let mut confirm_local = false;
        let mut cancel_local = false;
        let mut local_open = true;
        if let Some((import, name, executable)) = &mut self.selected_local {
            egui::Window::new("Установить с компьютера")
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .open(&mut local_open)
                .collapsible(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    subdued(ui, &import.source);
                    ui.label("Название приложения");
                    ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    let valid_name = engine::valid_local_name(name.trim());
                    if !valid_name {
                        subdued(
                            ui,
                            "Введите название до 80 символов, подходящее для ярлыка Windows.",
                        );
                    }
                    ui.label("Файл для запуска");
                    egui::ScrollArea::vertical()
                        .max_height(210.0)
                        .show(ui, |ui| {
                            for (index, path) in import.executables.iter().enumerate() {
                                ui.radio_value(executable, index, path.to_string_lossy());
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            cancel_local = true;
                        }
                        confirm_local = primary(ui, "Установить", !self.busy && valid_name);
                    });
                });
        }
        if confirm_local {
            if let Some((import, name, executable)) = self.selected_local.take() {
                let mut state = self.state.clone();
                self.job(move || {
                    let app = engine::install_local(import, executable, name, &mut state)?;
                    Ok(Event::Installed(state, app))
                });
            }
        } else if cancel_local || !local_open {
            if let Some(selection) = self.selected_local.take() {
                std::thread::spawn(move || drop(selection));
            }
        }
        if let Some(app) = self.confirm_remove.clone() {
            egui::Window::new("Удалить приложение?")
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Удалить {} и все установленные версии?",
                        app.name()
                    ));
                    subdued(
                        ui,
                        "Файлы, которые приложение хранит в папке установки, будут удалены.",
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            self.confirm_remove = None;
                        }
                        if primary(ui, "Удалить", !self.busy) {
                            self.confirm_remove = None;
                            self.job(move || {
                                engine::remove(&app)?;
                                Ok(Event::Removed(app.id().to_owned()))
                            });
                        }
                    });
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_palettes_keep_primary_text_readable() {
        let luminance = |color: Color32| {
            let linear = |channel: u8| {
                let v = f64::from(channel) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
        };
        for dark in [false, true] {
            for color in [Color32::BLACK, Color32::WHITE, Color32::RED, Color32::BLUE] {
                let palette = Palette::from_accent(dark, color);
                for (text, background) in [
                    (palette.ink, palette.tonal),
                    (palette.on_accent, palette.accent),
                ] {
                    let a = luminance(text);
                    let b = luminance(background);
                    assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
                }
            }
        }
    }
}
