//! Servidor HTTP local que sirve la interfaz de DSH DKN y su API.
//!
//! Escucha sólo en 127.0.0.1, exige un token aleatorio por petición y valida la
//! cabecera `Host` para evitar peticiones de otros orígenes (DNS rebinding).

use crate::app::{sanitize_log, App, BUNDLED_VERSION, ICON_SVG, UI_HTML};
use crate::system;
use serde_json::{json, Value};
use std::io::Read;
use std::sync::Arc;
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server};

pub fn start(app: Arc<App>) -> std::io::Result<u16> {
    let server = Server::http(("127.0.0.1", 0)).map_err(std::io::Error::other)?;
    let port = server
        .server_addr()
        .to_ip()
        .map(|addr| addr.port())
        .unwrap_or(0);
    thread::spawn(move || {
        for request in server.incoming_requests() {
            let _ = handle(&app, request);
        }
    });
    Ok(port)
}

fn handle(app: &Arc<App>, mut req: Request) -> std::io::Result<()> {
    let url = req.url().to_string();
    let mut parts = url.splitn(2, '?');
    let path = parts.next().unwrap_or("/").to_string();
    let query = parts.next().unwrap_or("").to_string();

    if !host_allowed(&req, app.ui_port()) {
        return send_text(req, 403, "Origen no permitido.");
    }
    let is_get = *req.method() == Method::Get;
    let is_post = *req.method() == Method::Post;
    if is_get && path == "/logo.svg" {
        return send_response(req, 200, "image/svg+xml", ICON_SVG.as_bytes().to_vec());
    }

    if !token_ok(&req, &query, &app.token) {
        return send_text(req, 401, "Se requiere el token de esta sesión de DSH DKN.");
    }

    if is_get && path == "/browser-login" {
        let Some((name, value)) = app.browser_cookie() else {
            return send_text(req, 400, "Abre DeepSeek Harness primero para obtener una sesión.");
        };
        let Some(target) = app.launch_url() else {
            return send_text(req, 400, "DeepSeek Harness no está iniciado.");
        };
        let clean = target.split('?').next().unwrap_or(&target);
        let mut response = Response::from_data(Vec::new()).with_status_code(303);
        response.add_header(make_header("Location", clean));
        response.add_header(make_header(
            "Set-Cookie",
            &format!("{name}={value}; Path=/; Max-Age=86400; HttpOnly; SameSite=Strict"),
        ));
        response.add_header(make_header("Cache-Control", "no-store"));
        return req.respond(response);
    }

    if is_get && (path == "/" || path == "/index.html") {
        let requested =
            query_param(&query, "view").unwrap_or_else(|| app.mode.as_str().to_string());
        let view = if requested == "installer" {
            "installer"
        } else {
            "launcher"
        };
        let html = UI_HTML
            .replace("__TOKEN__", &app.token)
            .replace("__VERSION__", BUNDLED_VERSION)
            .replace("__INITIAL_VIEW__", view);
        return send_response(req, 200, "text/html; charset=utf-8", html.into_bytes());
    }

    if is_get && path == "/api/status" {
        return send_json(req, 200, &sanitized_status(app));
    }

    if is_get && path == "/api/update" {
        return send_json(req, 200, &sanitized_status(app));
    }

    if is_get && path == "/api/log" {
        let lines = query_param(&query, "tail")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(80)
            .min(400);
        let log = sanitize_log(&app.log_tail(lines), &app.token);
        return send_json(req, 200, &json!({ "log": log }));
    }

    if is_post && path == "/api/install" {
        let body = read_json(&mut req);
        let root = body
            .get("dsh_root")
            .and_then(Value::as_str)
            .map(str::to_string);
        return match app.install(root.as_deref()) {
            Ok(message) => api_ok(req, app, message),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/update-dsh" {
        return match app.start_dsh_update() {
            Ok(()) => api_ok(req, app, "Actualizando DeepSeek Harness…".into()),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/check-dsh" {
        app.check_dsh_agent_update();
        return api_ok(req, app, "Versión de DeepSeek Harness comprobada.".into());
    }

    if is_post && path == "/api/open-dsh-release" {
        app.open_dsh_release();
        return api_ok(req, app, "Release abierta.".into());
    }

    if is_post && path == "/api/update-launcher" {
        return match app.update_launcher() {
            Ok(message) => api_ok(req, app, message),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/open-release" {
        app.open_release();
        return api_ok(req, app, "Release abierta.".into());
    }

    if is_post && path == "/api/uninstall" {
        return match app.uninstall() {
            Ok(message) => api_ok(req, app, message),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/launch" {
        let body = read_json(&mut req);
        let root = body
            .get("dsh_root")
            .and_then(Value::as_str)
            .map(str::to_string);
        return match app.start_launch(root) {
            Ok(()) => api_ok(req, app, "DeepSeek Harness se está iniciando.".into()),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/refresh" {
        app.invalidate_detection();
        return api_ok(
            req,
            app,
            "Dependencias y rutas comprobadas de nuevo.".into(),
        );
    }

    if is_post && path == "/api/run-dependency" {
        let body = read_json(&mut req);
        let id = body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let status = app.system_status(true);
        let (command, label) = if id == "all" {
            let missing: Vec<_> = status
                .dependencies
                .iter()
                .filter(|dependency| !dependency.ok)
                .collect();
            if missing.is_empty() {
                return api_ok(req, app, "Todas las dependencias están listas.".into());
            }
            let mut commands: Vec<String> = Vec::new();
            let system_missing = missing
                .iter()
                .any(|dependency| ["webkit", "git", "curl", "build"].contains(&dependency.id.as_str()));
            if system_missing {
                if let Some(command) = status.system_command.clone() {
                    commands.push(command);
                }
            }
            for dependency in &missing {
                if ["webkit", "git", "curl", "build"].contains(&dependency.id.as_str()) {
                    continue;
                }
                if let Some(command) = dependency.command.clone() {
                    if !commands.contains(&command) {
                        commands.push(command);
                    }
                }
            }
            (
                if commands.is_empty() { None } else { Some(commands.join("\n\n")) },
                "dependencias pendientes".to_string(),
            )
        } else if id == "system-all" {
            (
                status.system_command.clone(),
                "dependencias del sistema".to_string(),
            )
        } else {
            match status
                .dependencies
                .iter()
                .find(|dependency| dependency.id == id)
            {
                Some(dependency) if dependency.ok => {
                    return api_ok(
                        req,
                        app,
                        format!("{} ya está disponible.", dependency.label),
                    )
                }
                Some(dependency) => (dependency.command.clone(), dependency.label.clone()),
                None => return api_error(req, 400, "Dependencia desconocida.".into()),
            }
        };
        let Some(command) = command else {
            return api_error(
                req,
                400,
                format!(
                    "No hay un comando automático disponible para {label}. Revisa la sección de requisitos."
                ),
            );
        };
        return match system::open_terminal(&command) {
            Ok(terminal) => api_ok(
                req,
                app,
                format!(
                    "El launcher abrió {terminal} para instalar {label}. Cuando termine, el estado se actualiza solo."
                ),
            ),
            Err(error) => api_error(
                req,
                400,
                format!("No se pudo abrir la terminal para instalar {label}: {error}"),
            ),
        };
    }

    if is_post && path == "/api/set-dsh-home" {
        let body = read_json(&mut req);
        let path = body
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        return match app.set_dsh_home(&path) {
            Ok(saved) => api_ok(
                req,
                app,
                format!(
                    "Carpeta de datos de DSH guardada en {}. Se aplicará al próximo inicio; si había un servidor abierto, se detuvo.",
                    saved.display()
                ),
            ),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/open-dsh-home" {
        let dsh_home = app.resolve_dsh_home();
        if let Err(error) = app.ensure_dsh_home(&dsh_home) {
            return api_error(req, 400, error);
        }
        return match app.open_path(&dsh_home) {
            Ok(()) => api_ok(req, app, format!("Abriendo {}…", dsh_home.display())),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/install-dsh" {
        let body = read_json(&mut req);
        let destination = body
            .get("destination")
            .and_then(Value::as_str)
            .map(str::to_string);
        return match app.start_dsh_install(destination) {
            Ok(()) => api_ok(
                req,
                app,
                "Preparando la instalación de DeepSeek Harness…".into(),
            ),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/cancel-dsh-install" {
        app.cancel_dsh_install();
        return api_ok(
            req,
            app,
            "Cancelando la instalación de DeepSeek Harness…".into(),
        );
    }

    if is_post && path == "/api/stop" {
        app.stop_launch();
        return api_ok(req, app, "Servidor de DeepSeek Harness detenido.".into());
    }

    if is_post && path == "/api/detect" {
        let cfg = app.config();
        let roots = app.refresh_roots(&cfg);
        return send_json(
            req,
            200,
            &json!({ "ok": true, "roots": roots, "status": app.status() }),
        );
    }

    if is_post && path == "/api/validate" {
        let body = read_json(&mut req);
        let root = body.get("dsh_root").and_then(Value::as_str).unwrap_or("");
        return match app.validate_root(root) {
            Ok(()) => send_json(
                req,
                200,
                &json!({ "ok": true, "valid": true, "message": "Compilación local válida." }),
            ),
            Err(error) => send_json(
                req,
                200,
                &json!({ "ok": true, "valid": false, "message": error }),
            ),
        };
    }

    if is_post && path == "/api/open-browser" {
        return match app.open_in_browser_or_start() {
            Ok(()) => api_ok(req, app, "Iniciando DeepSeek Harness y abriendo el navegador…".into()),
            Err(error) => api_error(req, 400, error),
        };
    }

    if is_post && path == "/api/open-app" {
        return match app.open_installed_app() {
            Ok(()) => api_ok(req, app, "Abriendo DSH DKN…".into()),
            Err(error) => api_error(req, 400, error),
        };
    }

    send_text(req, 404, "No encontrado.")
}

fn host_allowed(req: &Request, port: u16) -> bool {
    let Some(host) = header_value(req, "Host") else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

fn token_ok(req: &Request, query: &str, token: &str) -> bool {
    if let Some(value) = header_value(req, "X-DKN-Token") {
        if value == token {
            return true;
        }
    }
    query_param(query, "t").as_deref() == Some(token)
}

fn header_value(req: &Request, name: &str) -> Option<String> {
    req.headers().iter().find_map(|header| {
        if header.field.as_str().as_str().eq_ignore_ascii_case(name) {
            Some(header.value.as_str().to_string())
        } else {
            None
        }
    })
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        if name == key {
            Some(percent_decode(value))
        } else {
            None
        }
    })
}

fn percent_decode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte as char);
                    i += 3;
                    continue;
                }
                out.push('%');
                i += 1;
            }
            b'+' => {
                out.push(' ');
                i += 1;
            }
            byte => {
                out.push(byte as char);
                i += 1;
            }
        }
    }
    out
}

fn read_json(req: &mut Request) -> Value {
    let mut raw = String::new();
    let _ = req.as_reader().take(64 * 1024).read_to_string(&mut raw);
    serde_json::from_str(&raw).unwrap_or(Value::Null)
}

fn sanitized_status(app: &App) -> crate::app::Status {
    let mut status = app.status();
    status.launch.log = sanitize_log(&status.launch.log, &app.token);
    status
}

fn api_ok(req: Request, app: &App, message: String) -> std::io::Result<()> {
    send_json(
        req,
        200,
        &json!({ "ok": true, "message": message, "status": sanitized_status(app) }),
    )
}

fn api_error(req: Request, code: u16, message: String) -> std::io::Result<()> {
    send_json(req, code, &json!({ "ok": false, "message": message }))
}

fn make_header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("cabeceras estáticas válidas")
}

fn send_json(req: Request, code: u16, value: &impl serde::Serialize) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{\"ok\":false}".to_vec());
    send_response(req, code, "application/json; charset=utf-8", body)
}

fn send_text(req: Request, code: u16, text: &str) -> std::io::Result<()> {
    send_response(
        req,
        code,
        "text/plain; charset=utf-8",
        text.as_bytes().to_vec(),
    )
}

fn send_response(
    req: Request,
    code: u16,
    content_type: &str,
    body: Vec<u8>,
) -> std::io::Result<()> {
    let mut response = Response::from_data(body).with_status_code(code);
    response.add_header(make_header("Content-Type", content_type));
    response.add_header(make_header("Cache-Control", "no-store"));
    response.add_header(make_header("X-Content-Type-Options", "nosniff"));
    response.add_header(make_header("Referrer-Policy", "no-referrer"));
    if content_type.starts_with("text/html") {
        response.add_header(make_header(
            "Content-Security-Policy",
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
             script-src 'self' 'unsafe-inline'; connect-src 'self'; base-uri 'none'; form-action 'none'",
        ));
    }
    req.respond(response)
}
