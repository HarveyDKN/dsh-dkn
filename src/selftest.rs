//! Autocomprobación sin ventana: instala, consulta, actualiza y desinstala en un
//! directorio temporal, ejercita la API HTTP con y sin token, comprueba la
//! detección del sistema y simula la instalación de DeepSeek Harness con
//! `git`/`pnpm` falsos para no tocar la red ni el sistema real.

use crate::app::{extract_dsh_url, strip_ansi, validate_dsh_root, App, Mode};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn run() -> i32 {
    let root = std::env::temp_dir().join(format!("dsh-dkn-selftest-{}", std::process::id()));
    let data = root.join("data");
    let config = root.join("config");
    let state = root.join("state");
    let cache = root.join("cache");
    let home = root.join("home");
    let project = root.join("deepseek-harness");
    let fake_bin = root.join("bin");
    let destination = root.join("cloned-dsh");
    let terminal_log = root.join("terminal.log");
    let original_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let original_path = std::env::var_os("PATH").unwrap_or_default();

    for dir in [&data, &config, &state, &cache, &home, &project, &fake_bin] {
        if let Err(error) = fs::create_dir_all(dir) {
            eprintln!("No se pudo preparar {}: {error}", dir.display());
            return 1;
        }
    }
    if let Err(error) = prepare_fake_tools(&home, &fake_bin, original_home.as_path(), &terminal_log)
    {
        eprintln!("No se pudo preparar el entorno simulado: {error}");
        return 1;
    }

    std::env::set_var("XDG_DATA_HOME", &data);
    std::env::set_var("XDG_CONFIG_HOME", &config);
    std::env::set_var("XDG_STATE_HOME", &state);
    std::env::set_var("XDG_CACHE_HOME", &cache);
    std::env::set_var("HOME", &home);
    std::env::set_var("DSH_HOME", home.join(".dsh"));
    std::env::set_var("DSH_FAKE_TERMINAL_LOG", &terminal_log);
    let mut path = fake_bin.to_string_lossy().to_string();
    if !original_path.is_empty() {
        path.push(':');
        path.push_str(&original_path.to_string_lossy());
    }
    std::env::set_var("PATH", path);
    std::env::remove_var("APPIMAGE");
    // La detección también mira el directorio actual y `./deepseek-harness`.
    let _ = std::env::set_current_dir(&root);

    let mut checks: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("[{}] {name}: {detail}", if ok { "ok" } else { "fallo" });
        checks.push((name.to_string(), ok, detail));
    };

    check(
        "version",
        crate::app::BUNDLED_VERSION == "1.4.5",
        format!("DSH DKN {}", crate::app::BUNDLED_VERSION),
    );

    // Compilación local falsa con la estructura mínima que valida la app.
    let fixtures = [
        ("package.json", "{\"name\":\"fake-dsh\"}"),
        ("apps/cli/src/bin.ts", "// entrada simulada\n"),
        ("node_modules/tsx/package.json", "{\"name\":\"tsx\"}"),
        (
            "apps/web/dist/index.html",
            "<!doctype html><title>fake</title>",
        ),
    ];
    let mut fixtures_ok = true;
    for (relative, contents) in fixtures {
        let path = project.join(relative);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::write(&path, contents).is_err() {
            fixtures_ok = false;
        }
    }
    check(
        "fixtures",
        fixtures_ok,
        format!("compilación local simulada en {}", project.display()),
    );

    let app = App::new(Mode::Installer);
    let port = match crate::server::start(app.clone()) {
        Ok(port) => port,
        Err(error) => {
            eprintln!("No se pudo iniciar el servidor de prueba: {error}");
            return 1;
        }
    };
    app.set_ui_port(port);
    let token = app.token.clone();

    let ui_origin = format!("http://127.0.0.1:{port}/");
    let allowed = app.allows_local_page(&ui_origin)
        && app.allows_local_page(&format!("http://localhost:{port}/"))
        && !app.allows_local_page("http://127.0.0.1:1/")
        && !app.allows_local_page("https://example.com/");
    check(
        "permisos-webview",
        allowed,
        format!("solo el puerto de la app {port}; otros orígenes se rechazan"),
    );

    // Página y token.
    match http(port, "GET", "/", None, None) {
        Ok((401, _)) => check("http-sin-token", true, "401 sin token".into()),
        Ok((code, _)) => check("http-sin-token", false, format!("código {code}")),
        Err(error) => check("http-sin-token", false, error),
    }
    match http(port, "GET", "/", Some(&token), None) {
        Ok((200, body)) => check(
            "http-pagina",
            body.contains("DSH DKN") && body.contains(&token),
            "interfaz servida con token".into(),
        ),
        Ok((code, _)) => check("http-pagina", false, format!("código {code}")),
        Err(error) => check("http-pagina", false, error),
    }
    match http(port, "GET", "/api/status", Some(&token), None) {
        Ok((200, body)) => {
            let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let valid = value["dsh_root_valid"].as_bool().unwrap_or(false);
            check(
                "status-detecta-dsh",
                valid,
                format!("raíz detectada: {:?}", value["dsh_root"]),
            );
        }
        Ok((code, _)) => check("status-detecta-dsh", false, format!("código {code}")),
        Err(error) => check("status-detecta-dsh", false, error),
    }

    let mut status_value = Value::Null;
    match http(port, "GET", "/api/status", Some(&token), None) {
        Ok((200, body)) => status_value = serde_json::from_str(&body).unwrap_or(Value::Null),
        _ => {}
    }

    let default_home = home.join(".dsh");
    let reported_home = status_value["dsh_home"].as_str().unwrap_or_default();
    check(
        "dsh-home-por-defecto",
        reported_home == default_home.to_string_lossy(),
        format!("DSH_HOME: {reported_home}"),
    );

    let custom_home = root.join("datos-dsh");
    let home_body = format!("{{\"path\":\"{}\"}}", custom_home.display());
    match http(
        port,
        "POST",
        "/api/set-dsh-home",
        Some(&token),
        Some(&home_body),
    ) {
        Ok((200, _)) => {
            let marker = custom_home.join("sesiones-de-prueba.txt");
            let marker_ok = fs::write(&marker, "sesiones y espacios\n").is_ok();
            let state = http(port, "GET", "/api/status", Some(&token), None)
                .ok()
                .and_then(|(_, body)| serde_json::from_str::<Value>(&body).ok())
                .unwrap_or(Value::Null);
            let saved = state["dsh_home"].as_str().unwrap_or_default();
            check(
                "dsh-home-configurable",
                saved == custom_home.to_string_lossy()
                    && custom_home.is_dir()
                    && marker_ok
                    && marker.exists(),
                format!("DSH_HOME guardado: {saved}"),
            );
            check(
                "dsh-home-no-borra-datos",
                marker.exists(),
                "el marcador de sesiones sigue en la carpeta de datos".into(),
            );
            let private = fs::metadata(&custom_home)
                .map(|meta| meta.permissions().mode() & 0o077 == 0)
                .unwrap_or(false);
            check(
                "dsh-home-privado",
                private,
                "la carpeta de datos se crea con permisos 0700".into(),
            );
        }
        Ok((code, body)) => check(
            "dsh-home-configurable",
            false,
            format!("código {code}: {body}"),
        ),
        Err(error) => check("dsh-home-configurable", false, error),
    }
    let distro = status_value["system"]["distro"]
        .as_str()
        .unwrap_or_default();
    let dependencies = status_value["system"]["dependencies"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    check(
        "sistema-detectado",
        !distro.is_empty() && dependencies.len() >= 6,
        format!("{distro} · {} dependencias", dependencies.len()),
    );
    let system_command = status_value["system"]["system_command"]
        .as_str()
        .map(str::to_string);
    check(
        "comando-sistema",
        system_command.is_some(),
        system_command
            .clone()
            .unwrap_or_else(|| "sin gestor de paquetes compatible".into()),
    );

    // Terminal simulada: el comando combinado debe abrirse con su script.
    let run_body = "{\"id\":\"system-all\"}";
    match http(
        port,
        "POST",
        "/api/run-dependency",
        Some(&token),
        Some(run_body),
    ) {
        Ok((200, _)) => {
            std::thread::sleep(Duration::from_millis(500));
            let terminal_called = fs::read_to_string(&terminal_log)
                .map(|text| text.contains(".sh"))
                .unwrap_or(false);
            check(
                "terminal-dependencias",
                terminal_called,
                "terminal simulada invocada con el script".into(),
            );
            if let Ok(text) = fs::read_to_string(&terminal_log) {
                if let Some(script) = text.lines().filter(|line| line.ends_with(".sh")).last() {
                    let _ = fs::remove_file(script);
                }
            }
        }
        Ok((code, body)) => check(
            "terminal-dependencias",
            false,
            format!("código {code}: {body}"),
        ),
        Err(error) => check("terminal-dependencias", false, error),
    }

    // Instalación simulada de DeepSeek Harness (git/pnpm falsos, sin red).
    let deps_ready = ["node", "pnpm", "webkit", "git", "curl", "build"]
        .iter()
        .all(|id| {
            dependencies.iter().any(|dependency| {
                dependency["id"].as_str() == Some(*id) && dependency["ok"].as_bool() == Some(true)
            })
        });
    if deps_ready {
        let body = format!("{{\"destination\":\"{}\"}}", destination.display());
        let started = http(port, "POST", "/api/install-dsh", Some(&token), Some(&body))
            .map(|(code, _)| code == 200)
            .unwrap_or(false);
        let mut phase = String::new();
        let mut install_error = String::new();
        let deadline = Instant::now() + Duration::from_secs(25);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(400));
            if let Ok((200, body)) = http(port, "GET", "/api/status", Some(&token), None) {
                let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                phase = value["dsh_install"]["phase"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                install_error = value["dsh_install"]["error"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if phase == "ready" || phase == "failed" || phase == "cancelled" {
                    break;
                }
            }
        }
        let valid = validate_dsh_root(&destination).is_ok();
        check(
            "instalar-dsh-flow",
            started && phase == "ready" && valid,
            format!("iniciado={started} fase={phase} válida={valid} error={install_error}"),
        );
        match app.status() {
            status if status.dsh_root_valid => check(
                "instalar-dsh-config",
                status.dsh_root.as_deref() == destination.to_str(),
                format!("raíz configurada: {:?}", status.dsh_root),
            ),
            status => check(
                "instalar-dsh-config",
                false,
                format!("raíz no válida: {:?}", status.dsh_root),
            ),
        }
    } else {
        check(
            "instalar-dsh-flow",
            true,
            "omitido: faltan dependencias del sistema en este entorno".into(),
        );
    }

    let install_body = format!("{{\"dsh_root\":\"{}\"}}", project.display());
    match http(
        port,
        "POST",
        "/api/install",
        Some(&token),
        Some(&install_body),
    ) {
        Ok((200, _)) => check("instalar", true, "instalación completada".into()),
        Ok((code, body)) => check("instalar", false, format!("código {code}: {body}")),
        Err(error) => check("instalar", false, error),
    }

    let manifest = app.paths.manifest.is_file();
    let binary = app.paths.binary.is_file();
    let desktop = app.paths.desktop_file.is_file();
    let icon_svg = app.paths.icon_scalable.is_file();
    let icon_png = app.paths.icon_png.is_file();
    check(
        "archivos-instalados",
        manifest && binary && desktop && icon_svg && icon_png,
        format!(
            "manifiesto={manifest} binario={binary} escritorio={desktop} icono_svg={icon_svg} icono_png={icon_png}"
        ),
    );
    match fs::read_to_string(&app.paths.desktop_file) {
        Ok(text) => check(
            "entrada-escritorio",
            text.contains("Exec=") && text.contains("--launcher") && text.contains("Icon=dsh-dkn"),
            "Exec/Icon presentes".into(),
        ),
        Err(error) => check("entrada-escritorio", false, error.to_string()),
    }

    match app.status() {
        status if status.installed => check(
            "status-instalado",
            status.installed_version.as_deref() == Some(crate::app::BUNDLED_VERSION),
            format!("versión {:?}", status.installed_version),
        ),
        status => check(
            "status-instalado",
            false,
            format!("instalado={}", status.installed),
        ),
    }

    match http(port, "POST", "/api/refresh", Some(&token), Some("{}")) {
        Ok((200, _)) => check("recomprobar", true, "detecciones actualizadas".into()),
        Ok((code, _)) => check("recomprobar", false, format!("código {code}")),
        Err(error) => check("recomprobar", false, error),
    }

    // Desinstalación.
    match http(port, "POST", "/api/uninstall", Some(&token), Some("{}")) {
        Ok((200, _)) => check("desinstalar", true, "desinstalación completada".into()),
        Ok((code, body)) => check("desinstalar", false, format!("código {code}: {body}")),
        Err(error) => check("desinstalar", false, error),
    }
    check(
        "archivos-eliminados",
        !app.paths.binary.exists()
            && !app.paths.manifest.exists()
            && !app.paths.desktop_file.exists()
            && !app.paths.icon_scalable.exists(),
        "binario, manifiesto, entrada e icono eliminados".into(),
    );

    // Utilidades de registro.
    let sample = "\u{1b}[32mdsh web:\u{1b}[0m http://127.0.0.1:4321/?token=abcd";
    let clean = strip_ansi(sample);
    check(
        "parseo-url",
        extract_dsh_url(&clean).as_deref() == Some("http://127.0.0.1:4321/?token=abcd"),
        "URL y token extraídos del registro".into(),
    );

    let failed = checks.iter().filter(|(_, ok, _)| !ok).count();
    let ok = failed == 0;
    println!(
        "{}",
        serde_json::json!({
            "ok": ok,
            "checks": checks.iter().map(|(name, ok, detail)| serde_json::json!({
                "name": name, "ok": ok, "detail": detail
            })).collect::<Vec<_>>(),
            "temp": root.display().to_string(),
        })
    );

    let _ = fs::remove_dir_all(&root);
    if ok {
        0
    } else {
        1
    }
}

fn prepare_fake_tools(
    home: &Path,
    fake_bin: &Path,
    original_home: &Path,
    terminal_log: &Path,
) -> std::io::Result<()> {
    // Reutiliza nvm/volta/fnm reales sin tocar los datos del usuario.
    for (name, target) in [
        (".nvm", original_home.join(".nvm")),
        (".volta", original_home.join(".volta")),
        (".local/share/fnm", original_home.join(".local/share/fnm")),
    ] {
        if target.exists() {
            let link = home.join(name);
            if let Some(parent) = link.parent() {
                fs::create_dir_all(parent)?;
            }
            let _ = std::os::unix::fs::symlink(&target, &link);
        }
    }

    // git/pnpm simulados: crean una compilación válida y no salen a la red.
    let git = fake_bin.join("git");
    fs::write(
        &git,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"clone\" ]; then\n\
               dest=\"$3\"\n\
               mkdir -p \"$dest/apps/cli/src\" \"$dest/apps/web/dist\" \"$dest/node_modules/tsx\"\n\
               printf '%s\\n' '{{\"name\":\"fake-dsh\"}}' > \"$dest/package.json\"\n\
               printf '%s\\n' '// stub' > \"$dest/apps/cli/src/bin.ts\"\n\
               printf '%s\\n' '<!doctype html><title>stub</title>' > \"$dest/apps/web/dist/index.html\"\n\
               printf '%s\\n' '{{\"name\":\"tsx\"}}' > \"$dest/node_modules/tsx/package.json\"\n\
             fi\n\
             exit 0\n"
        ),
    )?;
    let pnpm = fake_bin.join("pnpm");
    fs::write(&pnpm, "#!/bin/sh\necho \"pnpm $*\"\nexit 0\n")?;
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(&pnpm, fs::Permissions::from_mode(0o755))?;

    // Terminales simuladas: registran la invocación y no ejecutan el comando.
    let terminal = fake_bin.join("terminal");
    fs::write(
        &terminal,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"{}\"\nexit 0\n",
            terminal_log.display()
        ),
    )?;
    fs::set_permissions(&terminal, fs::Permissions::from_mode(0o755))?;
    for name in [
        "ptyxis",
        "gnome-terminal",
        "kgx",
        "konsole",
        "xfce4-terminal",
        "mate-terminal",
        "tilix",
        "terminator",
        "alacritty",
        "kitty",
        "foot",
        "wezterm",
        "xterm",
        "urxvt",
        "st",
    ] {
        fs::copy(&terminal, fake_bin.join(name))?;
    }
    Ok(())
}

fn http(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
        .map_err(|error| format!("conexión: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|error| format!("timeout: {error}"))?;
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("X-DKN-Token: {token}\r\n"));
    }
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("escritura: {error}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| format!("lectura: {error}"))?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    Ok((code, body))
}
