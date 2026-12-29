use crate::engine::{self, App, Asset, Release, State};
use eframe::egui::{self, Color32, RichText, Stroke, CornerRadius};
use std::{sync::mpsc::{self, Receiver, Sender}, time::Duration};

const INK: Color32 = Color32::from_rgb(230, 234, 224);
const MUTED: Color32 = Color32::from_rgb(166, 181, 169);
const BG: Color32 = Color32::from_rgb(18, 27, 23);
const SURFACE: Color32 = Color32::from_rgb(28, 39, 33);
const TONAL: Color32 = Color32::from_rgb(47, 66, 54);
const ACCENT: Color32 = Color32::from_rgb(178, 226, 186);

enum Event {
    Found(String, Release, Vec<Asset>),
    Installed(App),
    Checked(State, Vec<(App, Release, Asset)>, Option<(Release, Asset)>, Vec<String>),
    Removed(String),
    Restart,
    Error(String),
}
#[derive(PartialEq)] enum Page { Library, Updates, Settings }
pub struct Portico {
    state: State, page: Page, query: String, repo_input: String,
    selected: Option<(String, Release, Vec<Asset>)>,
    updates: Vec<(App, Release, Asset)>, own: Option<(Release, Asset)>,
    sender: Sender<Event>, receiver: Receiver<Event>, busy: bool,
    notice: String, confirm_remove: Option<App>, initial_check: bool,
}
impl Portico {
    pub fn new(cc: &eframe::CreationContext<'_>, state: State) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = SURFACE;
        style.visuals.override_text_color = Some(INK);
        style.visuals.widgets.inactive.bg_fill = TONAL;
        style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(63, 86, 72);
        style.visuals.widgets.active.bg_fill = ACCENT;
        style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, BG);
        style.visuals.selection.bg_fill = TONAL;
        style.visuals.widgets.inactive.corner_radius = CornerRadius::same(16);
        style.visuals.widgets.hovered.corner_radius = CornerRadius::same(16);
        style.visuals.widgets.active.corner_radius = CornerRadius::same(16);
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(16.0, 10.0);
        style.spacing.interact_size.y = 40.0;
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        cc.egui_ctx.set_style(style);
        let (sender,receiver)=mpsc::channel();
        Self { state, page:Page::Library, query:String::new(), repo_input:String::new(), selected:None, updates:Vec::new(), own:None, sender,receiver,busy:false,notice:String::new(),confirm_remove:None,initial_check:true }
    }
    fn job(&mut self, job: impl FnOnce() -> engine::Result<Event> + Send + 'static) {
        if self.busy { return; }
        self.busy=true;
        self.notice.clear();
        let tx=self.sender.clone();
        std::thread::spawn(move || { let event=job().unwrap_or_else(|e|Event::Error(e.to_string())); let _=tx.send(event); });
    }
    fn persist(&mut self) {
        if let Err(e)=engine::save(&self.state) { self.notice=format!("Could not save settings: {e}"); }
    }
    fn discover(&mut self) {
        let input=self.repo_input.clone();
        self.selected = None;
        self.job(move || {
            let repo=engine::repo(&input)?;
            let rel=engine::release(&repo)?;
            let assets=engine::candidates(&rel);
            if assets.is_empty() { return Err("No compatible portable Windows files found.".into()); }
            Ok(Event::Found(repo,rel,assets))
        });
    }
    fn install(&mut self, repo:String, rel:Release, asset:Asset) {
        let existing=self.state.apps.iter().find(|a|a.repo.eq_ignore_ascii_case(&repo)).cloned();
        self.job(move || Ok(Event::Installed(engine::install(&repo,&rel,&asset,existing.as_ref())?)));
    }
    fn check(&mut self) {
        let mut state=self.state.clone();
        self.job(move || {
            let mut updates=Vec::new();
            let mut errors=Vec::new();
            for app in &mut state.apps {
                match engine::release(&app.repo) {
                    Ok(rel) if rel.tag_name != app.tag => match engine::matching(app,&rel) {
                        Ok(asset) if state.auto_update && app.automatic => match engine::install(&app.repo,&rel,&asset,Some(app)) { Ok(updated)=>*app=updated,Err(e)=>{errors.push(format!("{}: {e}",app.repo)); updates.push((app.clone(),rel,asset));} },
                        Ok(asset)=>updates.push((app.clone(),rel,asset)),
                        Err(e)=>errors.push(format!("{}: {e}",app.repo)),
                    },
                    Ok(_)=>{},
                    Err(e)=>errors.push(format!("{}: {e}",app.repo)),
                }
            }
            let own=match engine::self_release(&state.self_repo) { Ok(result)=>result, Err(e)=>{errors.push(format!("Portico: {e}")); None} };
            state.last_check=engine::now();
            Ok(Event::Checked(state,updates,own,errors))
        });
    }
    fn process_events(&mut self, ctx:&egui::Context) {
        while let Ok(event)=self.receiver.try_recv() {
            self.busy=false;
            match event {
                Event::Found(repo,rel,assets)=>self.selected=Some((repo,rel,assets)),
                Event::Installed(app)=>{
                    self.updates.retain(|(a,_,_)| !a.repo.eq_ignore_ascii_case(&app.repo));
                    self.state.apps.retain(|a| !a.repo.eq_ignore_ascii_case(&app.repo));
                    self.notice=format!("Installed {} · {}",app.repo,app.tag);
                    self.state.apps.push(app); self.persist(); self.selected=None; self.repo_input.clear(); self.page=Page::Library;
                }
                Event::Checked(state,updates,own,errors)=>{
                    self.state=state; self.updates=updates; self.own=own; self.persist();
                    self.notice=if errors.is_empty() { "Release check complete.".into() } else { errors.join("\n") };
                    if self.state.auto_update {
                        if let Some((_,asset))=self.own.clone() { self.job(move || {engine::update_self(&asset)?; Ok(Event::Restart)}); }
                    }
                }
                Event::Removed(repo)=>{self.state.apps.retain(|a|a.repo!=repo); self.updates.retain(|(a,_,_)|a.repo!=repo);self.persist();self.notice="Application removed.".into();}
                Event::Restart=>ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Event::Error(e)=>self.notice=e,
            }
        }
    }
}
fn primary(ui:&mut egui::Ui,label:&str,enabled:bool)->bool {
    ui.add_enabled(enabled,egui::Button::new(RichText::new(label).color(BG).strong()).fill(ACCENT).corner_radius(24)).clicked()
}
fn frame(color:Color32)->egui::Frame { egui::Frame::new().fill(color).corner_radius(22).inner_margin(18) }
fn title(ui:&mut egui::Ui,text:&str) { ui.label(RichText::new(text).size(36.0).strong()); }
fn subdued(ui:&mut egui::Ui,text:impl Into<String>) { ui.label(RichText::new(text.into()).color(MUTED)); }
fn app_name(repo:&str)->&str { repo.split('/').last().unwrap_or(repo) }

impl eframe::App for Portico {
    fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame) {
        self.process_events(ctx);
        if self.busy && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.notice = "Finish the current operation before closing Portico.".into();
        }
        if self.initial_check || engine::now().saturating_sub(self.state.last_check)>6*3600 {
            self.initial_check=false;
            if !self.busy && (!self.state.apps.is_empty() || !self.state.self_repo.is_empty()) && engine::now().saturating_sub(self.state.last_check)>6*3600 { self.check(); }
        }
        ctx.request_repaint_after(if self.busy {Duration::from_millis(100)} else {Duration::from_secs(30)});
        egui::SidePanel::left("navigation").exact_width(204.0).resizable(false).frame(egui::Frame::new().fill(SURFACE).inner_margin(16)).show(ctx,|ui|{
            ui.add_space(14.0);
            ui.label(RichText::new("◈ Portico").size(26.0).strong().color(ACCENT));
            subdued(ui,"Portable app manager");
            ui.add_space(30.0);
            for (page,label) in [(Page::Library,"Library"),(Page::Updates,"Updates"),(Page::Settings,"Settings")] {
                if ui.add_sized([172.0,46.0],egui::Button::new(RichText::new(label).size(16.0)).fill(if self.page==page {TONAL} else {SURFACE}).corner_radius(23)).clicked() {self.page=page;}
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT),|ui|{
                subdued(ui,format!("Portico {}",env!("CARGO_PKG_VERSION")));
                if self.busy {ui.spinner();subdued(ui,"Working…");}
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(26)).show(ctx,|ui|{
            egui::ScrollArea::vertical().show(ui,|ui|{
                match self.page {
                    Page::Library => {
                        ui.horizontal(|ui| {title(ui,"Your library"); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{if primary(ui,"Check for updates",!self.busy){self.check();}});});
                        subdued(ui,format!("{} installed applications",self.state.apps.len()));
                        ui.add_space(10.0);
                        frame(TONAL).show(ui,|ui|{
                            ui.label(RichText::new("Add an application").size(22.0).strong());
                            subdued(ui,"Paste a GitHub repository or release link.");
                            ui.horizontal(|ui|{
                                let width=(ui.available_width()-130.0).max(200.0);
                                let entered=ui.add_sized([width,44.0],egui::TextEdit::singleline(&mut self.repo_input).hint_text("https://github.com/owner/repository")).lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter));
                                if primary(ui,"Find release",!self.busy) || entered {self.discover();}
                            });
                        });
                        ui.add_space(14.0);
                        ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search installed apps").desired_width(f32::INFINITY));
                        let entries=self.state.apps.clone();
                        for app in entries {
                            if !app.repo.to_lowercase().contains(&self.query.to_lowercase()) {continue}
                            frame(SURFACE).show(ui,|ui|{
                                ui.horizontal(|ui|{
                                    let initial=app_name(&app.repo).chars().next().unwrap_or('?').to_uppercase().to_string();
                                    egui::Frame::new().fill(TONAL).corner_radius(18).inner_margin(14).show(ui,|ui|{ui.label(RichText::new(initial).size(24.0).color(ACCENT).strong());});
                                    ui.vertical(|ui|{ui.label(RichText::new(app_name(&app.repo)).size(19.0).strong());subdued(ui,format!("{}  ·  {}",app.repo,app.tag));});
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                                        ui.menu_button("More",|ui|{
                                            if ui.button("Open folder").clicked(){if let Err(e)=engine::open_folder(&app){self.notice=e.to_string();}ui.close_menu();}
                                            if ui.button("Remove").clicked(){self.confirm_remove=Some(app.clone());ui.close_menu();}
                                        });
                                        if primary(ui,"Open",true){if let Err(e)=engine::launch(&app){self.notice=e.to_string();}}
                                    });
                                });
                                ui.horizontal(|ui|{
                                    let mut automatic=app.automatic;
                                    if ui.add_enabled(!self.busy,egui::Checkbox::new(&mut automatic,"Auto-update this app")).changed(){
                                        if let Some(a)=self.state.apps.iter_mut().find(|a|a.repo==app.repo){a.automatic=automatic;}self.persist();
                                    }
                                    if self.updates.iter().any(|(a,_,_)|a.repo==app.repo){ui.label(RichText::new("Update available").color(ACCENT));}
                                });
                            });
                        }
                        if self.state.apps.is_empty() {
                            ui.add_space(30.0);
                            ui.vertical_centered(|ui|{ui.label(RichText::new("No applications yet").size(22.0));subdued(ui,"Add your first repository to start tracking releases.");});
                        }
                    }
                    Page::Updates=>{
                        title(ui,"Updates");subdued(ui,"Manage new releases and keep Portico up to date.");
                        if primary(ui,"Check now",!self.busy){self.check();}
                        if let Some((rel,asset))=self.own.clone(){frame(TONAL).show(ui,|ui|{ui.label(RichText::new(format!("Portico {}",rel.tag_name)).size(23.0));if primary(ui,"Update and restart",!self.busy){self.job(move||{engine::update_self(&asset)?;Ok(Event::Restart)});}});}
                        for (app,rel,asset) in self.updates.clone(){frame(SURFACE).show(ui,|ui|{
                            ui.label(RichText::new(app_name(&app.repo)).size(22.0).strong());subdued(ui,format!("{}  →  {}",app.tag,rel.tag_name));
                            if primary(ui,"Install update",!self.busy){self.install(app.repo,rel,asset);}
                        });}
                        if self.updates.is_empty() && self.own.is_none(){frame(SURFACE).show(ui,|ui|{ui.label(RichText::new("No pending updates").size(22.0).strong());subdued(ui,"Check GitHub for the latest releases.");});}
                    }
                    Page::Settings=>{
                        title(ui,"Settings");subdued(ui,"Release monitoring and application preferences.");
                        frame(SURFACE).show(ui,|ui|{
                            ui.label(RichText::new("Automatic updates").size(22.0).strong());
                            if ui.add_enabled(!self.busy,egui::Checkbox::new(&mut self.state.auto_update,"Install updates automatically")).changed(){self.persist();}
                            subdued(ui,"Checks every six hours while Portico is open. Turn on auto-update for each app you want to update automatically.");
                        });
                        frame(SURFACE).show(ui,|ui|{
                            ui.label(RichText::new("Portico release source").size(22.0).strong());
                            subdued(ui,"Choose a trusted GitHub repository that publishes Portico.exe.");
                            let changed=ui.add_enabled(!self.busy,egui::TextEdit::singleline(&mut self.state.self_repo).desired_width(f32::INFINITY).hint_text("owner/repository")).changed();
                            if changed {self.persist();}
                            ui.label(format!("Current version  {}",env!("CARGO_PKG_VERSION")));
                        });
                        frame(SURFACE).show(ui,|ui|{ui.label(RichText::new("Installation directory").size(22.0).strong());subdued(ui,engine::base().display().to_string());});
                    }
                }
                if !self.notice.is_empty(){ui.add_space(10.0);frame(SURFACE).show(ui,|ui|{ui.label(&self.notice);});}
            });
        });
        if let Some((repo,rel,assets))=self.selected.clone(){
            let mut open=true;
            egui::Window::new("Choose release asset").open(&mut open).collapsible(false).resizable(true).default_width(560.0).show(ctx,|ui|{
                ui.label(RichText::new(format!("{} · {}",repo,rel.tag_name)).size(21.0).strong());
                subdued(ui,"Choose a portable Windows archive or executable.");
                egui::ScrollArea::vertical().max_height(320.0).show(ui,|ui|{
                    for (index, asset) in assets.into_iter().enumerate() {frame(if index == 0 {TONAL} else {SURFACE}).show(ui,|ui|{
                        if index == 0 { subdued(ui, "Suggested Windows package"); }
                        ui.label(&asset.name);subdued(ui,format!("{:.1} MB",asset.size as f64/1_000_000.0));
                        if primary(ui,"Install",!self.busy){self.install(repo.clone(),rel.clone(),asset);}
                    });}
                });
            });
            if !open {self.selected=None;}
        }
        if let Some(app)=self.confirm_remove.clone(){
            egui::Window::new("Remove application?").collapsible(false).resizable(false).show(ctx,|ui|{
                ui.label(format!("Remove {} and its installed versions?",app_name(&app.repo)));
                subdued(ui,"Files stored by the application inside its installation directory will be deleted.");
                ui.horizontal(|ui|{if ui.button("Cancel").clicked(){self.confirm_remove=None;}if primary(ui,"Remove",!self.busy){self.confirm_remove=None;self.job(move||{engine::remove(&app)?;Ok(Event::Removed(app.repo))});}});
            });
        }
    }
}
