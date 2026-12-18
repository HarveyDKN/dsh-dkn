//! DSH DKN: lanzador de escritorio e instalador de DeepSeek Harness.

mod app;
mod dsh_install;
mod selftest;
mod server;
mod system;

use app::{App, Mode, APP_NAME, APP_SLUG, BUNDLED_VERSION, ICON_PNG};
use gtk::prelude::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use webkit2gtk::{
    CookieManagerExt, DownloadExt, PermissionRequestExt, SettingsExt, WebContextExt, WebView,
    WebViewExt,
};

const HEADER_CSS: &str = r#"
headerbar {
    background: #0b0b10;
    border-bottom: 1px solid rgba(255, 45, 45, 0.16);
    box-shadow: none;
    min-height: 48px;
    padding: 0 10px;
}
headerbar button {
    background: transparent;
    border: 1px solid transparent;
    color: #e9e9ef;
    border-radius: 9px;
    padding: 4px 6px;
}
headerbar button:hover {
    background: rgba(255, 45, 45, 0.13);
    border-color: rgba(255, 45, 45, 0.34);
}
headerbar button:active {
    background: rgba(255, 45, 45, 0.22);
}
headerbar label { color: #f4f4f7; }
"#;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("{APP_NAME} {BUNDLED_VERSION}");
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(selftest::run());
    }
    if args.iter().any(|a| a == "--install") {
        let app = App::new(Mode::Installer);
        match app.install(None) {
            Ok(message) => println!("{message}"),
            Err(error) => { eprintln!("{error}"); std::process::exit(1); }
        }
        return;
    }
    if args.iter().any(|a| a == "--check-dsh") {
        let app = App::new(Mode::Installer);
        app.check_dsh_agent_update();
        println!("{}", serde_json::to_string_pretty(&app.status()).unwrap_or_default());
        return;
    }
    if args.iter().any(|a| a == "--check-launcher") {
        let app = App::new(Mode::Installer);
        app.check_launcher_update();
        println!("{}", serde_json::to_string_pretty(&app.status()).unwrap_or_default());
        return;
    }
    if args.iter().any(|a| a == "--update-launcher") {
        let app = App::new(Mode::Installer);
        app.check_launcher_update();
        match app.update_launcher() {
            Ok(message) => println!("{message}"),
            Err(error) => { eprintln!("{error}"); std::process::exit(1); }
        }
        return;
    }

    let screenshot = parse_screenshot(&args);
    let open_url = parse_option(&args, "--open-url");
    let mode = detect_mode(&args);
    let app = App::new(mode);
    app.start_launcher_check();
    app.start_dsh_agent_check();
    let port = match server::start(app.clone()) {
        Ok(port) => port,
        Err(error) => {
            eprintln!("DSH DKN no pudo abrir su interfaz local: {error}");
            std::process::exit(1);
        }
    };
    app.set_ui_port(port);

    if args.iter().any(|a| a == "--serve-only") {
        println!("{}", app.launcher_url());
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    if let Err(error) = run_gui(app.clone(), screenshot, open_url) {
        eprintln!("DSH DKN no pudo iniciar su ventana: {error}");
        std::process::exit(1);
    }
    app.exiting.store(true, Ordering::SeqCst);
    app.shutdown();
}

fn detect_mode(args: &[String]) -> Mode {
    if args.iter().any(|a| a == "--installer") {
        return Mode::Installer;
    }
    if args.iter().any(|a| a == "--launcher") {
        return Mode::Launcher;
    }
    if std::env::var_os("APPIMAGE").is_some() {
        return Mode::Installer;
    }
    let paths = app::Paths::detect();
    let exe = std::env::current_exe().ok();
    let same = exe
        .and_then(|exe| std::fs::canonicalize(exe).ok())
        .map(|exe| {
            std::fs::canonicalize(&paths.binary)
                .map(|installed| installed == exe)
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if same {
        Mode::Launcher
    } else {
        Mode::Installer
    }
}

fn parse_screenshot(args: &[String]) -> Option<std::path::PathBuf> {
    for (index, arg) in args.iter().enumerate() {
        if arg == "--screenshot" {
            return args.get(index + 1).map(std::path::PathBuf::from);
        }
        if let Some(path) = arg.strip_prefix("--screenshot=") {
            return Some(std::path::PathBuf::from(path));
        }
    }
    None
}

fn parse_option(args: &[String], name: &str) -> Option<String> {
    for (index, arg) in args.iter().enumerate() {
        if arg == name {
            return args.get(index + 1).cloned();
        }
        if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
            return Some(value.to_string());
        }
    }
    None
}

fn run_gui(
    app: Arc<App>,
    screenshot: Option<std::path::PathBuf>,
    open_url: Option<String>,
) -> Result<(), String> {
    gtk::glib::set_prgname(Some(APP_SLUG));
    gtk::glib::set_application_name(APP_NAME);
    gtk::init().map_err(|error| format!("GTK no pudo inicializarse: {error}"))?;
    load_css();

    let gtk_app = gtk::Application::builder()
        .application_id(app.mode.app_id())
        .build();
    let activate_app = app.clone();
    let activate_url = open_url.clone();
    gtk_app.connect_activate(move |application| {
        build_window(
            application,
            activate_app.clone(),
            screenshot.clone(),
            activate_url.clone(),
        );
    });
    let shutdown_app = app.clone();
    gtk_app.connect_shutdown(move |_| {
        shutdown_app.exiting.store(true, Ordering::SeqCst);
        shutdown_app.shutdown();
    });
    let _ = gtk_app.run_with_args(&[APP_SLUG]);
    Ok(())
}

fn capture_browser_cookie(webview: &WebView, app: Arc<App>) {
    let view = webview.clone();
    gtk::glib::timeout_add_seconds_local(1, move || {
        if app.browser_cookie().is_some() {
            return gtk::glib::ControlFlow::Break;
        }
        let Some(url) = app.launch_url() else {
            return gtk::glib::ControlFlow::Continue;
        };
        let base = url.split('?').next().unwrap_or(&url).to_string();
        let Some(context) = view.context() else {
            return gtk::glib::ControlFlow::Break;
        };
        let Some(manager) = context.cookie_manager() else {
            return gtk::glib::ControlFlow::Break;
        };
        let app_for_cookie = app.clone();
        manager.cookies(&base, None::<&gtk::gio::Cancellable>, move |result| {
            if let Ok(cookies) = result {
                for mut cookie in cookies {
                    let name = cookie.name().map(|value| value.to_string()).unwrap_or_default();
                    if name.starts_with("dsh-auth-") {
                        if let Some(value) = cookie.value() {
                            app_for_cookie.set_browser_cookie(&name, &value);
                            break;
                        }
                    }
                }
            }
        });
        gtk::glib::ControlFlow::Continue
    });
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    let _ = provider.load_from_data(HEADER_CSS.as_bytes());
    if let Some(screen) = gtk::gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }
}

fn build_window(
    gtk_app: &gtk::Application,
    app: Arc<App>,
    screenshot: Option<std::path::PathBuf>,
    open_url: Option<String>,
) {
    let window = gtk::ApplicationWindow::builder()
        .application(gtk_app)
        .title(app.mode.window_title())
        .default_width(1240)
        .default_height(840)
        .build();
    if let Some(pixbuf) = icon_pixbuf(96) {
        window.set_icon(Some(&pixbuf));
    }

    let webview = WebView::new();
    webview.set_background_color(&gtk::gdk::RGBA::new(0.027, 0.027, 0.039, 1.0));
    if let Some(wsettings) = <WebView as WebViewExt>::settings(&webview) {
        wsettings.set_enable_developer_extras(true);
        wsettings.set_enable_webgl(true);
        // Medios y WebRTC para voz/audio dentro de DSH.
        wsettings.set_enable_media(true);
        wsettings.set_enable_media_stream(true);
        wsettings.set_enable_webrtc(true);
    }
    wire_webview(&webview, app.clone());
    wire_focus_guard(&window, &webview);

    let header = build_header(&app, &webview);
    window.set_titlebar(Some(&header));
    window.add(&webview);
    window.show_all();

    let initial = open_url.unwrap_or_else(|| {
        if app.mode == Mode::Installer {
            app.installer_url()
        } else {
            app.launcher_url()
        }
    });
    webview.load_uri(&initial);
    capture_browser_cookie(&webview, app.clone());

    if let Some(path) = screenshot {
        schedule_snapshot(&webview, path);
    }

    let closing = app.clone();
    window.connect_destroy(move |_| {
        closing.exiting.store(true, Ordering::SeqCst);
        closing.shutdown();
    });
}

/// Guarda una captura de la interfaz y cierra la ventana (uso de verificación).
fn schedule_snapshot(webview: &WebView, path: std::path::PathBuf) {
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    webview.connect_load_changed(move |view, event| {
        if event != webkit2gtk::LoadEvent::Finished
            || fired.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let view = view.clone();
        let path = path.clone();
        if std::env::var_os("DSH_DKN_DISMISS_WELCOME").is_some() {
            let script = "(() => {\n                const labels = ['continuar', 'continue', 'entendido', 'got it', 'aceptar', 'de acuerdo', 'ok'];\n                const button = Array.from(document.querySelectorAll('button')).find((candidate) =>\n                    labels.includes((candidate.textContent || '').trim().toLowerCase()));\n                if (button) { button.click(); return 'clicked'; }\n                return 'none';\n            })()";
            view.evaluate_javascript(
                script,
                None,
                None,
                None::<&gtk::gio::Cancellable>,
                |_| {},
            );
        }
        let delay = std::env::var("DSH_DKN_SCREENSHOT_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(2800);
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
            let closer = view.clone();
            let region = if std::env::var_os("DSH_DKN_FULL_SNAPSHOT").is_some() {
                webkit2gtk::SnapshotRegion::FullDocument
            } else {
                webkit2gtk::SnapshotRegion::Visible
            };
            view.snapshot(
                region,
                webkit2gtk::SnapshotOptions::NONE,
                None::<&gtk::gio::Cancellable>,
                move |result| {
                    match result {
                        Ok(surface) => {
                            let mut buffer = Vec::new();
                            match surface.write_to_png(&mut buffer) {
                                Ok(()) => match std::fs::write(&path, buffer) {
                                    Ok(()) => println!("Captura guardada en {}", path.display()),
                                    Err(error) => eprintln!("No se pudo escribir la captura: {error}"),
                                },
                                Err(error) => eprintln!("No se pudo codificar la captura: {error}"),
                            }
                        }
                        Err(error) => eprintln!("No se pudo capturar la interfaz: {error}"),
                    }
                    if let Some(window) = closer
                        .toplevel()
                        .and_then(|widget| widget.downcast::<gtk::Window>().ok())
                    {
                        window.close();
                    }
                },
            );
        });
    });
}

fn build_header(app: &Arc<App>, webview: &WebView) -> gtk::HeaderBar {
    let header = gtk::HeaderBar::new();
    header.set_show_close_button(true);
    header.set_has_subtitle(false);

    let title_box = gtk::Box::new(gtk::Orientation::Horizontal, 9);
    if let Some(pixbuf) = icon_pixbuf(22) {
        title_box.add(&gtk::Image::from_pixbuf(Some(&pixbuf)));
    }
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.set_valign(gtk::Align::Center);
    let title = gtk::Label::new(None);
    title.set_markup("<b>DSH DKN</b>");
    title.set_xalign(0.0);
    let subtitle = gtk::Label::new(None);
    subtitle.set_markup("<span size='small' alpha='55%'>DeepSeek Harness</span>");
    subtitle.set_xalign(0.0);
    titles.add(&title);
    titles.add(&subtitle);
    title_box.add(&titles);
    title_box.show_all();
    header.set_custom_title(Some(&title_box));

    let home = icon_button("go-home", "Inicio");
    let home_app = app.clone();
    let home_view = webview.clone();
    home.connect_clicked(move |_| {
        home_view.load_uri(&home_app.launcher_url());
    });
    header.pack_start(&home);

    let installer = icon_button("system-software-install", "Instalador y actualizaciones");
    let installer_app = app.clone();
    let installer_view = webview.clone();
    installer.connect_clicked(move |_| {
        installer_view.load_uri(&installer_app.installer_url());
    });
    header.pack_end(&installer);

    let reload = icon_button("view-refresh", "Recargar");
    let reload_view = webview.clone();
    reload.connect_clicked(move |_| reload_view.reload());
    header.pack_end(&reload);

    let browser = icon_button("web-browser", "Abrir en el navegador");
    let browser_app = app.clone();
    browser.connect_clicked(move |_| {
        let _ = browser_app.open_in_browser_or_start();
    });
    header.pack_end(&browser);

    let header_browser = browser.clone();
    let header_app = app.clone();
    gtk::glib::timeout_add_seconds_local(2, move || {
        let blocked = header_app.open_blocked_cached();
        header_browser.set_sensitive(!blocked);
        header_browser.set_tooltip_text(Some(if blocked {
            "Dependencias pendientes: actualiza en el instalador"
        } else {
            "Abrir en el navegador"
        }));
        gtk::glib::ControlFlow::Continue
    });

    header
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    let image = gtk::Image::from_icon_name(Some(icon), gtk::IconSize::Button);
    button.set_image(Some(&image));
    button.set_tooltip_text(Some(tooltip));
    button
}

/// Al recuperar el foco de la ventana (por ejemplo, tras desbloquear la sesión),
/// se reafirma el foco del campo activo para evitar un cursor de text-input stale.
/// Es una guardia defensiva heredada del antiguo fallo de Electron; en WebKitGTK
/// no se ha reproducido, pero el coste de dejarla es mínimo.
fn wire_focus_guard(window: &gtk::ApplicationWindow, webview: &WebView) {
    let view = webview.clone();
    window.connect_focus_in_event(move |_, _| {
        let view = view.clone();
        let _ = view.grab_focus();
        let script = r#"(function () {
            if (!document.hasFocus()) return;
            var el = document.activeElement;
            if (!el) return;
            var editable = el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable;
            if (!editable) return;
            var start = null, end = null;
            try {
                if (typeof el.selectionStart === 'number') {
                    start = el.selectionStart;
                    end = el.selectionEnd;
                }
            } catch (e) {}
            try {
                el.blur();
                el.focus();
                if (start !== null && end !== null && typeof el.setSelectionRange === 'function') {
                    el.setSelectionRange(start, end);
                }
            } catch (e) {}
        })();"#;
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(50), move || {
            view.evaluate_javascript(
                script,
                None,
                None,
                None::<&gtk::gio::Cancellable>,
                |_| {},
            );
        });
        gtk::glib::Propagation::Proceed
    });
}

fn wire_webview(webview: &WebView, app: Arc<App>) {
    // La ventana sólo concede permisos a los dos orígenes locales que sirven
    // DSH DKN y DeepSeek Harness, nunca a cualquier otro puerto de localhost.
    let view = webview.clone();
    webview.connect_permission_request(move |_, request| {
        let allowed = view
            .uri()
            .map(|uri| app.allows_local_page(&uri))
            .unwrap_or(false);
        if allowed {
            request.allow();
        } else {
            request.deny();
        }
        true
    });

    if let Some(context) = webview.context() {
        context.connect_download_started(|_, download| {
            let download = download.clone();
            download.connect_decide_destination(move |download, suggested| {
                let directory = downloads_directory();
                let _ = std::fs::create_dir_all(&directory);
                let destination = unique_download_path(&directory, suggested);
                download.set_destination(&destination.to_string_lossy());
                true
            });
        });
    }
}

fn downloads_directory() -> std::path::PathBuf {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() {
        downloads
    } else {
        home
    }
}

fn unique_download_path(directory: &std::path::Path, suggested: &str) -> std::path::PathBuf {
    let name = suggested
        .rsplit('/')
        .next()
        .unwrap_or("descarga")
        .trim()
        .to_string();
    let name = if name.is_empty() {
        "descarga".to_string()
    } else {
        name
    };
    let candidate = directory.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let path = std::path::Path::new(&name);
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "descarga".into());
    let extension = path
        .extension()
        .map(|value| format!(".{}", value.to_string_lossy()))
        .unwrap_or_default();
    for index in 1..1000 {
        let candidate = directory.join(format!("{stem} ({index}){extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    candidate
}

fn icon_pixbuf(size: i32) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    loader.write(ICON_PNG).ok()?;
    loader.close().ok()?;
    let pixbuf = loader.pixbuf()?;
    pixbuf.scale_simple(size, size, gtk::gdk_pixbuf::InterpType::Bilinear)
}

fn print_help() {
    println!(
        "{APP_NAME} {BUNDLED_VERSION}\n\
         Lanzador de escritorio e instalador de DeepSeek Harness.\n\n\
         Uso:\n\
           dsh-dkn                 Inicia la ventana (lanzador o instalador según el contexto).\n\
           dsh-dkn --launcher      Abre el lanzador de DeepSeek Harness.\n\
           dsh-dkn --installer     Abre el instalador (instalar, actualizar o desinstalar).\n\
           dsh-dkn --serve-only    Sirve la interfaz local sin abrir ventana (depuración).\n\
           dsh-dkn --screenshot P  Guarda una captura de la interfaz en P y sale (depuración).\n\
           dsh-dkn --open-url URL  Abre una URL local en la ventana (depuración).\n\
           dsh-dkn --selftest      Comprueba instalación y API en un directorio temporal.\n\
           dsh-dkn --version       Muestra la versión.\n\
           dsh-dkn --help          Muestra esta ayuda."
    );
}
