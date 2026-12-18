//! Clonado, instalación de dependencias y compilación de DeepSeek Harness.
//!
//! El trabajo pesado corre en un hilo aparte, deja un registro en vivo y puede
//! detenerse desde la interfaz. Si faltan dependencias del sistema, se abre una
//! terminal con el comando de la distribución para que el usuario introduzca su
//! contraseña de sudo; el hilo espera a que aparezcan y continúa solo.

use crate::app::{validate_dsh_root, App, Config};
use crate::system::{self, SystemStatus};
use serde::Serialize;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const DSH_REPO: &str = "https://github.com/deepseek-ai/deepseek-harness";
const DEPENDENCY_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Idle,
    Checking,
    WaitingDependencies,
    Cloning,
    Installing,
    Building,
    Ready,
    Failed,
    Cancelled,
    NeedsDependencies,
}

impl Phase {
    pub fn running(self) -> bool {
        matches!(
            self,
            Phase::Checking
                | Phase::WaitingDependencies
                | Phase::Cloning
                | Phase::Installing
                | Phase::Building
        )
    }
}

#[derive(Default)]
pub struct InstallState {
    pub phase: Option<Phase>,
    pub destination: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub pgid: Option<i32>,
    pub update: bool,
    pub blocked: bool,
}

impl InstallState {
    pub fn phase(&self) -> Phase {
        self.phase.unwrap_or(Phase::Idle)
    }
}

#[derive(Serialize)]
pub struct InstallView {
    pub phase: Phase,
    pub destination: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub log: String,
    pub update: bool,
    pub blocked: bool,
}

pub fn view(app: &App) -> InstallView {
    let (phase, destination, message, error, update, blocked) = app
        .install
        .lock()
        .map(|state| {
            (
                state.phase(),
                state.destination.clone(),
                state.message.clone(),
                state.error.clone(),
                state.update,
                state.blocked,
            )
        })
        .unwrap_or((Phase::Idle, None, None, None, false, false));
    InstallView {
        phase,
        destination,
        message,
        error,
        log: app.install_log_tail(80),
        update,
        blocked,
    }
}

impl App {
    pub fn start_dsh_install(self: &Arc<Self>, destination: Option<String>) -> Result<(), String> {
        let cfg = self.config();
        let destination = resolve_destination(
            &self.paths.home,
            destination.as_deref(),
            cfg.dsh_root.as_deref(),
        )?;
        if validate_dsh_root(&destination).is_ok() {
            self.set_dsh_root(&destination);
            let mut state = self.install.lock().map_err(|_| "Estado bloqueado")?;
            state.phase = Some(Phase::Ready);
            state.destination = Some(destination.to_string_lossy().to_string());
            state.message = Some("Ya existe una compilación local de DeepSeek Harness.".into());
            state.error = None;
            return Ok(());
        }
        if destination.exists() {
            let empty = fs::read_dir(&destination)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
            if !empty && !is_dsh_checkout(&destination) {
                return Err(format!(
                    "La carpeta {} ya existe y no parece un checkout de DeepSeek Harness. Elige otra ruta.",
                    destination.display()
                ));
            }
        }
        {
            let mut state = self.install.lock().map_err(|_| "Estado bloqueado")?;
            if state.phase().running() {
                return Err("Ya hay una instalación de DeepSeek Harness en curso.".into());
            }
            state.phase = Some(Phase::Checking);
            state.destination = Some(destination.to_string_lossy().to_string());
            state.message = Some("Comprobando dependencias…".into());
            state.error = None;
            state.pgid = None;
            state.update = false;
            state.blocked = false;
        }
        if let Some(parent) = self.paths.install_log_file.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("No se pudo crear el registro de instalación: {error}"))?;
        }
        let _ = File::create(&self.paths.install_log_file);
        self.install_cancel.store(false, Ordering::SeqCst);

        let app = self.clone();
        thread::spawn(move || run(app, destination));
        Ok(())
    }

    pub fn cancel_dsh_install(&self) {
        self.install_cancel.store(true, Ordering::SeqCst);
        if let Ok(state) = self.install.lock() {
            if let Some(pgid) = state.pgid {
                unsafe {
                    libc::kill(-pgid, libc::SIGTERM);
                }
            }
        }
        if let Ok(mut state) = self.install.lock() {
            if state.phase().running() {
                state.message = Some("Cancelando la instalación…".into());
            }
        }
    }
}

fn resolve_destination(
    home: &Path,
    requested: Option<&str>,
    configured: Option<&str>,
) -> Result<PathBuf, String> {
    let raw = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| configured.map(str::to_string))
        .unwrap_or_else(|| home.join("deepseek-harness").to_string_lossy().to_string());
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else if raw == "~" {
        home.to_path_buf()
    } else {
        PathBuf::from(&raw)
    };
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .map_err(|error| format!("No se pudo resolver la ruta: {error}"))?
            .join(expanded)
    };
    if absolute == Path::new("/") || absolute == home {
        return Err("Elige una carpeta para el repositorio, no tu home ni la raíz.".into());
    }
    if absolute.is_file() {
        return Err(format!(
            "{} es un archivo, no una carpeta.",
            absolute.display()
        ));
    }
    Ok(absolute)
}

fn run(app: Arc<App>, destination: PathBuf) {
    let result = run_inner(&app, &destination);
    let cancelled = app.install_cancel.load(Ordering::SeqCst);
    let phase = match (&result, cancelled) {
        (Ok(_), _) => Phase::Ready,
        (Err(_), true) => Phase::Cancelled,
        (Err(_), false) => Phase::Failed,
    };
    if let Ok(mut state) = app.install.lock() {
        state.phase = Some(phase);
        state.pgid = None;
        match &result {
            Ok(message) => {
                state.message = Some(message.clone());
                state.error = None;
            }
            Err(error) => {
                state.error = Some(error.clone());
                state.message = Some(match phase {
                    Phase::Cancelled => "Instalación cancelada.".into(),
                    _ => "No se pudo instalar DeepSeek Harness.".into(),
                });
            }
        }
    }
}

pub fn run_update(app: Arc<App>, root: PathBuf, tag: String) {
    let result = update_inner(&app, &root, &tag);
    let cancelled = app.install_cancel.load(Ordering::SeqCst);
    let blocked = app.install.lock().map(|state| state.blocked).unwrap_or(false);
    let phase = match (&result, cancelled) {
        (Ok(_), _) if blocked => Phase::NeedsDependencies,
        (Ok(_), _) => Phase::Ready,
        (Err(_), true) => Phase::Cancelled,
        (Err(_), false) if blocked => Phase::NeedsDependencies,
        (Err(_), false) => Phase::Failed,
    };
    if let Ok(mut state) = app.install.lock() {
        state.phase = Some(phase);
        state.pgid = None;
        state.update = true;
        state.blocked = blocked;
        match &result {
            Ok(message) => {
                state.message = Some(message.clone());
                state.error = None;
            }
            Err(error) if blocked => {
                state.message = Some(error.clone());
                state.error = None;
            }
            Err(error) => {
                state.error = Some(error.clone());
                state.message = Some("No se pudo actualizar DeepSeek Harness.".into());
            }
        }
    }
}

fn update_inner(app: &Arc<App>, root: &Path, tag: &str) -> Result<String, String> {
    let log = Arc::new(Log::open(&app.paths.install_log_file)?);
    log.line("DSH DKN · actualización de DeepSeek Harness");
    log.line(format!("Objetivo: {tag}"));
    if app.install_cancel.load(Ordering::SeqCst) {
        return Err("Actualización cancelada.".into());
    }
    let git = system::find_bin("git").ok_or_else(|| "No se encontró git.".to_string())?;
    let status = Command::new(&git)
        .args(["-C", &root.to_string_lossy(), "status", "--porcelain"])
        .output()
        .map_err(|e| format!("No se pudo revisar el checkout: {e}"))?;
    if !status.stdout.is_empty() {
        return Err("El checkout de DeepSeek Harness tiene cambios locales; no se actualizó.".into());
    }
    let old = Command::new(&git)
        .args(["-C", &root.to_string_lossy(), "rev-parse", "HEAD"])
        .output()
        .map_err(|e| format!("No se pudo leer el commit actual: {e}"))?;
    let old_commit = String::from_utf8_lossy(&old.stdout).trim().to_string();
    if old_commit.is_empty() {
        return Err("No se pudo identificar el commit actual.".into());
    }
    let result = update_checkout_and_build(app, &log, &git, root, &root.to_string_lossy(), tag);
    if result.is_err() {
        log.line(format!("Restaurando el commit anterior {old_commit}…"));
        let _ = Command::new(&git)
            .args(["-C", &root.to_string_lossy(), "checkout", &old_commit])
            .status();
    }
    result
}

fn update_checkout_and_build(
    app: &Arc<App>, log: &Arc<Log>, git: &Path, root: &Path, root_raw: &str, tag: &str,
) -> Result<String, String> {
    let path_env = path_env(app);
    run_step(app, log, git, &["-C".into(), root_raw.into(), "fetch".into(), "--tags".into(), "origin".into()], root, &path_env, "git fetch")?;
    run_step(app, log, git, &["-C".into(), root_raw.into(), "checkout".into(), tag.into()], root, &path_env, "git checkout")?;
    let store_dir = app.paths.pnpm_store_dir.to_string_lossy().to_string();
    set_phase(app, Phase::Installing, "Instalando dependencias con pnpm…", log);
    run_pnpm(app, root, &["install", "--store-dir", &store_dir], "pnpm install", log)?;
    set_phase(app, Phase::Building, "Compilando DeepSeek Harness…", log);
    run_pnpm(app, root, &["run", "build"], "pnpm run build", log)?;
    validate_dsh_root(root)?;
    if !root.join("node_modules/tsx/package.json").is_file() {
        return Err("La compilación terminó pero falta node_modules/tsx.".into());
    }
    if !root.join("apps/web/dist/index.html").is_file() {
        return Err("La compilación terminó pero falta apps/web/dist.".into());
    }
    app.set_dsh_root(root);
    let status = app.system_status(true);
    let missing: Vec<String> = status
        .dependencies
        .iter()
        .filter(|dependency| !dependency.ok)
        .map(|dependency| dependency.label.clone())
        .collect();
    if !missing.is_empty() {
        let message = format!(
            "DeepSeek Harness {tag} ya está compilado, pero faltan dependencias: {}. Actualízalas en el instalador.",
            missing.join(", ")
        );
        if let Ok(mut state) = app.install.lock() {
            state.blocked = true;
            state.message = Some(message.clone());
        }
        log.line(&message);
        return Ok(message);
    }
    if let Ok(mut state) = app.install.lock() {
        state.blocked = false;
    }
    let message = format!("DeepSeek Harness actualizado a {tag}. Reinicia el servidor para usar la nueva versión.");
    log.line(&message);
    Ok(message)
}

fn run_inner(app: &Arc<App>, destination: &Path) -> Result<String, String> {
    let log = Arc::new(Log::open(&app.paths.install_log_file)?);
    log.line("DSH DKN · instalación de DeepSeek Harness");
    ensure_dependencies(app, &log)?;
    if app.install_cancel.load(Ordering::SeqCst) {
        return Err("Instalación cancelada.".into());
    }

    if is_dsh_checkout(destination) {
        log.line(format!(
            "Se reutiliza el checkout existente en {}.",
            destination.display()
        ));
    } else {
        set_phase(
            app,
            Phase::Cloning,
            "Clonando el repositorio de DeepSeek Harness…",
            &log,
        );
        clone_repository(app, destination, &log)?;
    }

    set_phase(
        app,
        Phase::Installing,
        "Instalando dependencias con pnpm…",
        &log,
    );
    if let Some(parent) = app.paths.pnpm_store_dir.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let store_dir = app.paths.pnpm_store_dir.to_string_lossy().to_string();
    run_pnpm(
        app,
        destination,
        &["install", "--store-dir", &store_dir],
        "pnpm install",
        &log,
    )?;

    set_phase(app, Phase::Building, "Compilando DeepSeek Harness…", &log);
    run_pnpm(app, destination, &["run", "build"], "pnpm run build", &log)?;

    validate_dsh_root(destination)?;
    if !destination.join("node_modules/tsx/package.json").is_file() {
        return Err(
            "La compilación terminó pero falta node_modules/tsx. Revisa el registro de la instalación."
                .into(),
        );
    }
    if !destination.join("apps/web/dist/index.html").is_file() {
        return Err(
            "La compilación terminó pero falta apps/web/dist. Revisa el registro de la instalación."
                .into(),
        );
    }
    app.set_dsh_root(destination);
    let message = format!(
        "DeepSeek Harness está listo en {}. Ya puedes instalar DSH DKN o iniciarlo.",
        destination.display()
    );
    log.line(&message);
    Ok(message)
}

fn ensure_dependencies(app: &Arc<App>, log: &Arc<Log>) -> Result<(), String> {
    let started = Instant::now();
    let mut system_terminal = false;
    let mut node_terminal = false;
    loop {
        if app.install_cancel.load(Ordering::SeqCst) {
            return Err("Instalación cancelada.".into());
        }
        let status = app.system_status(true);
        if !system::all_ok(&status, &["webkit", "git", "curl", "build"]) {
            if started.elapsed() > DEPENDENCY_TIMEOUT {
                return Err(
                    "Se agotó la espera para las dependencias del sistema. Instálalas y vuelve a intentarlo."
                        .into(),
                );
            }
            let Some(command) = status.system_command.clone() else {
                return Err(missing_hint(&status));
            };
            if !system_terminal {
                let terminal = system::open_terminal(&command).map_err(|error| {
                    format!("No se pudo abrir la terminal para instalar las dependencias del sistema. {error}")
                })?;
                log.line(format!(
                    "Abriendo {terminal} para instalar las dependencias del sistema (se pedirá sudo)."
                ));
                set_phase(
                    app,
                    Phase::WaitingDependencies,
                    "Esperando a que termines la instalación de dependencias en la terminal (sudo)…",
                    log,
                );
                system_terminal = true;
            }
            thread::sleep(POLL);
            continue;
        }

        if !system::all_ok(&status, &["node", "pnpm"]) {
            if started.elapsed() > DEPENDENCY_TIMEOUT {
                return Err(
                    "Se agotó la espera para Node.js/pnpm. Instálalos y vuelve a intentarlo."
                        .into(),
                );
            }
            let command = status
                .dependencies
                .iter()
                .find(|dependency| dependency.id == "node")
                .and_then(|dependency| dependency.command.clone())
                .or_else(|| {
                    status
                        .dependencies
                        .iter()
                        .find(|dependency| dependency.id == "pnpm")
                        .and_then(|dependency| dependency.command.clone())
                })
                .ok_or_else(|| {
                    "Node.js y pnpm son necesarios para compilar DeepSeek Harness. Revisa los requisitos del instalador."
                        .to_string()
                })?;
            if !node_terminal {
                let terminal = system::open_terminal(&command).map_err(|error| {
                    format!("No se pudo abrir la terminal para instalar las dependencias del sistema. {error}")
                })?;
                log.line(format!(
                    "Abriendo {terminal} para instalar Node.js 24 y pnpm."
                ));
                set_phase(
                    app,
                    Phase::WaitingDependencies,
                    "Esperando a que termines la instalación de Node.js y pnpm en la terminal…",
                    log,
                );
                node_terminal = true;
            }
            thread::sleep(POLL);
            continue;
        }
        return Ok(());
    }
}

fn clone_repository(app: &Arc<App>, destination: &Path, log: &Arc<Log>) -> Result<(), String> {
    let parent = destination
        .parent()
        .ok_or_else(|| "La ruta de instalación no tiene una carpeta padre.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("No se pudo crear {}: {error}", parent.display()))?;
    let git = system::find_bin("git").ok_or_else(|| "No se encontró git.".to_string())?;
    if destination.exists() {
        let empty = fs::read_dir(destination)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(format!(
                "La carpeta {} no está vacía.",
                destination.display()
            ));
        }
    }
    let arguments = vec![
        "clone".to_string(),
        DSH_REPO.to_string(),
        destination.to_string_lossy().to_string(),
    ];
    run_step(
        app,
        log,
        &git,
        &arguments,
        parent,
        &path_env(app),
        "git clone",
    )
}

fn run_pnpm(
    app: &Arc<App>,
    destination: &Path,
    args: &[&str],
    label: &str,
    log: &Arc<Log>,
) -> Result<(), String> {
    let cfg = app.config();
    let (program, mut arguments) = project_pnpm(app, destination, &cfg).ok_or_else(|| {
        "No se encontró pnpm. Instálalo desde la sección de requisitos.".to_string()
    })?;
    log.line(format!(
        "Gestor de paquetes: {} {}",
        program.display(),
        arguments.join(" ")
    ));
    arguments.extend(args.iter().map(|argument| argument.to_string()));
    run_step(
        app,
        log,
        &program,
        &arguments,
        destination,
        &path_env(app),
        label,
    )
}

fn declares_pnpm(project: &Path) -> bool {
    fs::read_to_string(project.join("package.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| {
            value
                .get("packageManager")
                .and_then(|manager| manager.as_str())
                .map(|manager| manager.starts_with("pnpm@"))
        })
        .unwrap_or(false)
}

fn is_dsh_checkout(path: &Path) -> bool {
    path.join("package.json").is_file() && path.join("apps/cli/src/bin.ts").is_file()
}

/// Prefiere corepack (respeta `packageManager` del proyecto) y luego la copia
/// local de pnpm; si no, el pnpm detectado en el sistema.
fn project_pnpm(app: &App, project: &Path, cfg: &Config) -> Option<(PathBuf, Vec<String>)> {
    if declares_pnpm(project) {
        if let Some(corepack) = system::find_corepack(&app.paths.home) {
            return Some((corepack, vec!["pnpm".to_string()]));
        }
    }
    let local = project.join("node_modules/.bin/pnpm");
    if local.is_file() {
        return Some((local, Vec::new()));
    }
    app.pnpm_command(cfg)
}

fn path_env(app: &App) -> String {
    let cfg = app.config();
    let mut value = String::new();
    if let Some(node) = app.find_node(&cfg).path {
        if let Some(parent) = Path::new(&node).parent() {
            value.push_str(&parent.to_string_lossy());
        }
    }
    if let Some(existing) = std::env::var_os("PATH") {
        if !value.is_empty() {
            value.push(':');
        }
        value.push_str(&existing.to_string_lossy());
    }
    value
}

fn run_step(
    app: &Arc<App>,
    log: &Arc<Log>,
    program: &Path,
    arguments: &[String],
    directory: &Path,
    path_env: &str,
    label: &str,
) -> Result<(), String> {
    if app.install_cancel.load(Ordering::SeqCst) {
        return Err("Instalación cancelada.".into());
    }
    log.line(format!(
        "\n$ {} {}\n",
        program.display(),
        arguments.join(" ")
    ));
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .env("PATH", path_env)
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .env("CI", "1")
        .env("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| format!("No se pudo ejecutar {label}: {error}"))?;
    let pgid = child.id() as i32;
    if let Ok(mut state) = app.install.lock() {
        state.pgid = Some(pgid);
    }
    let stdout = drain(child.stdout.take(), log.clone());
    let stderr = drain(child.stderr.take(), log.clone());
    let status = child.wait();
    if let Ok(mut state) = app.install.lock() {
        state.pgid = None;
    }
    if let Some(handle) = stdout {
        let _ = handle.join();
    }
    if let Some(handle) = stderr {
        let _ = handle.join();
    }
    if app.install_cancel.load(Ordering::SeqCst) {
        return Err("Instalación cancelada.".into());
    }
    let status = status.map_err(|error| format!("{label} falló: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "{label} terminó con código {}. Revisa el registro de la instalación.",
            status.code().unwrap_or(-1)
        ))
    }
}

fn drain(
    stream: Option<impl Read + Send + 'static>,
    log: Arc<Log>,
) -> Option<thread::JoinHandle<()>> {
    stream.map(|stream| {
        thread::spawn(move || {
            let reader = BufReader::new(stream);
            for line in reader.lines().map_while(Result::ok) {
                log.line(line);
            }
        })
    })
}

fn set_phase(app: &App, phase: Phase, message: &str, log: &Arc<Log>) {
    if let Ok(mut state) = app.install.lock() {
        state.phase = Some(phase);
        state.message = Some(message.to_string());
    }
    log.line(format!("\n== {message} =="));
}

fn missing_hint(status: &SystemStatus) -> String {
    let missing = status
        .dependencies
        .iter()
        .filter(|dependency| !dependency.ok)
        .map(|dependency| format!("- {}: {}", dependency.label, dependency.detail))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "No se detectó un gestor de paquetes compatible para instalar las dependencias:\n{missing}"
    )
}

struct Log {
    file: Mutex<File>,
}

impl Log {
    fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("No se pudo crear el registro: {error}"))?;
        }
        let file = File::create(path)
            .map_err(|error| format!("No se pudo crear {}: {error}", path.display()))?;
        Ok(Self {
            file: Mutex::new(file),
        })
    }

    fn line(&self, text: impl AsRef<str>) {
        let clean = crate::app::strip_ansi(text.as_ref());
        if let Ok(mut file) = self.file.lock() {
            let _ = writeln!(file, "{clean}");
            let _ = file.flush();
        }
    }
}
