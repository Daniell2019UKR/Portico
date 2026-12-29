#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod engine;
mod notifications;
mod picker;
mod tray;
mod ui;

fn main() {
    if let Err(error) = start() {
        engine::message(&format!("Portico: {error}"));
    }
}

fn start() -> engine::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--remove-app") => {
            return engine::remove_registered(args.get(2).ok_or("Не указан репозиторий")?)
        }
        Some("--uninstall") => return engine::uninstall_manager(),
        Some("--replace-self") => return engine::replace_self(&args),
        _ => {}
    }
    let exe = std::env::current_exe()?;
    if args.iter().any(|arg| arg == "--install")
        || exe
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("Portico-Setup"))
    {
        return engine::install_manager();
    }
    let background = args.iter().any(|arg| arg == "--background");
    let _lock = match engine::lock() {
        Ok(lock) => lock,
        Err(_) if tray::show_existing(!background) => return Ok(()),
        Err(error) => return Err(error),
    };
    if args.get(1).is_some_and(|arg| arg == "--updated") {
        engine::register_manager(&exe)?;
        if background {
            let _ = notifications::show(
                &[],
                &[notifications::ReleaseNotice {
                    name: "Portico".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                }],
            );
        }
    }
    let state = engine::load()?;
    let options = eframe::NativeOptions {
        viewport: egui()
            .with_inner_size([1100.0, 730.0])
            .with_min_inner_size([800.0, 540.0])
            .with_visible(!background),
        ..Default::default()
    };
    eframe::run_native(
        "Portico",
        options,
        Box::new(move |cc| Ok(Box::new(ui::Portico::new(cc, state, background)))),
    )
    .map_err(|e| e.to_string().into())
}
fn egui() -> eframe::egui::ViewportBuilder {
    eframe::egui::ViewportBuilder::default()
}
