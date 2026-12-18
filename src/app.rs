//! Estado de DSH DKN: rutas XDG, detección del entorno, instalación y lanzamiento.
//!
//! La instalación copia este ejecutable, el icono y una entrada de escritorio a
//! los directorios del usuario. El lanzamiento arranca la compilación local de
//! DeepSeek Harness como proceso hijo y extrae del registro la URL con token que
//! el servidor Web imprime al arrancar.

use crate::dsh_install::{self, InstallState};
use crate::system::{self, Distro, SystemStatus};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "DSH DKN";
pub const APP_SLUG: &str = "dsh-dkn";
pub const BUNDLED_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Versión mínima de Node.js que exige el motor de DeepSeek Harness.
pub const ICON_SVG: &str = include_str!("../assets/dsh-dkn.svg");
pub const ICON_PNG: &[u8] = include_bytes!("../assets/dsh-dkn-256.png");
pub const UI_HTML: &str = include_str!("../assets/ui.html");

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Installer,
    Launcher,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Installer => "installer",
            Mode::Launcher => "launcher",
        }
    }

    pub fn window_title(self) -> &'static str {
        match self {
            Mode::Installer => "Instalador de DSH DKN",
            Mode::Launcher => "DSH DKN",
        }
    }

    pub fn app_id(self) -> &'static str {
        match self {
            Mode::Installer => "dev.dkn.DshDkn.Installer",
            Mode::Launcher => "dev.dkn.DshDkn.Launcher",
        }
    }
}

#[derive(Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub app_dir: PathBuf,
    pub binary: PathBuf,
    pub manifest: PathBuf,
    pub config_file: PathBuf,
    pub log_file: PathBuf,
    pub install_log_file: PathBuf,
    pub pnpm_store_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub desktop_file: PathBuf,
    pub icon_scalable: PathBuf,
    pub icon_png: PathBuf,
}

impl Paths {
    pub fn detect() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let xdg = |var: &str, fallback: &str| -> PathBuf {
            std::env::var_os(var)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(fallback))
        };
        let data_dir = xdg("XDG_DATA_HOME", ".local/share");
        let config_dir = xdg("XDG_CONFIG_HOME", ".config");
        let state_dir = xdg("XDG_STATE_HOME", ".local/state");
        let cache_dir = xdg("XDG_CACHE_HOME", ".cache");
        let app_dir = data_dir.join(APP_SLUG);
        let icon_dir = data_dir.join("icons/hicolor");
        Self {
            home,
            data_dir: data_dir.clone(),
            app_dir: app_dir.clone(),
            binary: app_dir.join(APP_SLUG),
            manifest: app_dir.join("install.json"),
            config_file: config_dir.join(APP_SLUG).join("config.json"),
            log_file: state_dir.join(APP_SLUG).join("logs/dsh-web.log"),
            install_log_file: state_dir.join(APP_SLUG).join("logs/dsh-install.log"),
            pnpm_store_dir: cache_dir.join(APP_SLUG).join("pnpm-store"),
            cache_dir: cache_dir.join(APP_SLUG),
            desktop_file: data_dir
                .join("applications")
                .join(format!("{APP_SLUG}.desktop")),
            icon_scalable: icon_dir
                .join("scalable/apps")
                .join(format!("{APP_SLUG}.svg")),
            icon_png: icon_dir
                .join("256x256/apps")
                .join(format!("{APP_SLUG}.png")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub dsh_root: Option<String>,
    #[serde(default)]
    pub node_bin: Option<String>,
    #[serde(default)]
    pub pnpm_bin: Option<String>,
    /// Ruta de datos de DSH (sesiones, espacios de trabajo y credenciales).
    #[serde(default)]
    pub dsh_home: Option<String>,
    /// Puerto estable del servidor Web para conservar el origen del webview.
    #[serde(default)]
    pub dsh_port: Option<u16>,
}

impl Config {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub installed_at: u64,
    pub dsh_root: String,
    pub payload: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Starting,
    Ready,
    Failed,
    Stopped,
}

#[derive(Default)]
pub struct LaunchState {
    pub phase: Option<Phase>,
    pub url: Option<String>,
    pub error: Option<String>,
    pub port: Option<u16>,
    pub command: Option<String>,
    pub child: Option<Child>,
}

impl LaunchState {
    pub fn phase(&self) -> Phase {
        self.phase.unwrap_or(Phase::Idle)
    }
}

pub struct App {
    pub paths: Paths,
    pub mode: Mode,
    pub token: String,
    ui_port: AtomicU16,
    config: Mutex<Config>,
    launch: Mutex<LaunchState>,
    node_cache: Mutex<Option<NodeStatus>>,
    roots_cache: Mutex<Option<Vec<String>>>,
    system_cache: Mutex<Option<(Instant, SystemStatus)>>,
    pub install: Mutex<InstallState>,
    pub install_cancel: AtomicBool,
    pub open_blocked: AtomicBool,
    pub distro: Distro,
    pub exiting: AtomicBool,
    launcher: Mutex<LauncherState>,
    browser_cookie: Mutex<Option<BrowserCookie>>,
    dsh_agent: Mutex<DshAgentState>,
}

#[derive(Clone, Default)]
struct DshAgentState {
    latest: Option<String>,
    tag: Option<String>,
    release_url: Option<String>,
    node_requirement: Option<String>,
    package_manager: Option<String>,
    checking: bool,
    checked: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct DshAgentCache {
    checked_at: u64,
    version: String,
    tag: String,
    release_url: String,
    #[serde(default)]
    node_requirement: Option<String>,
    #[serde(default)]
    package_manager: Option<String>,
}

#[derive(Clone, Default)]
struct BrowserCookie {
    name: String,
    value: String,
}

#[derive(Clone, Default)]
struct LauncherState {
    latest: Option<String>,
    release_url: Option<String>,
    asset_url: Option<String>,
    asset_name: Option<String>,
    sha_url: Option<String>,
    checking: bool,
    checked: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct LauncherCache {
    checked_at: u64,
    version: String,
    release_url: String,
    asset_url: Option<String>,
    asset_name: Option<String>,
    sha_url: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct NodeStatus {
    pub path: Option<String>,
    pub version: Option<String>,
    pub ok: bool,
    pub message: String,
}

#[derive(Serialize)]
pub struct LaunchStatus {
    pub phase: Phase,
    pub url: Option<String>,
    pub error: Option<String>,
    pub command: Option<String>,
    pub log: String,
}

#[derive(Serialize)]
pub struct PathsStatus {
    pub app_dir: String,
    pub binary: String,
    pub config: String,
    pub log: String,
    pub desktop: String,
    pub icon: String,
}

#[derive(Serialize)]
pub struct Status {
    pub mode: String,
    pub bundled_version: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub installed_at: Option<u64>,
    pub update_available: bool,
    pub appimage: bool,
    pub dsh_root: Option<String>,
    pub dsh_roots: Vec<String>,
    pub dsh_root_valid: bool,
    pub has_tsx: bool,
    pub has_web_dist: bool,
    pub node: NodeStatus,
    pub dsh_home: String,
    pub dsh_home_display: String,
    pub dsh_home_exists: bool,
    pub dsh_home_writable: bool,
    pub dsh_port: Option<u16>,
    pub system: SystemStatus,
    pub dsh_install: dsh_install::InstallView,
    pub launch: LaunchStatus,
    pub paths: PathsStatus,
    pub desktop_installed: bool,
    pub launcher_latest: Option<String>,
    pub launcher_update_available: bool,
    pub launcher_release_url: Option<String>,
    pub launcher_asset_url: Option<String>,
    pub launcher_sha_url: Option<String>,
    pub launcher_asset_name: Option<String>,
    pub launcher_checking: bool,
    pub launcher_checked: bool,
    pub dsh_agent_version: Option<String>,
    pub dsh_agent_latest: Option<String>,
    pub dsh_agent_release_url: Option<String>,
    pub dsh_agent_update_available: bool,
    pub dsh_agent_checking: bool,
    pub dsh_agent_checked: bool,
    pub dsh_open_blocked: bool,
    pub dsh_open_block_reason: Option<String>,
    pub ui_port: u16,
}

fn s(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

impl App {
    pub fn new(mode: Mode) -> Arc<Self> {
        let paths = Paths::detect();
        let config = Config::load(&paths.config_file);
        Arc::new(Self {
            paths,
            mode,
            token: random_token(),
            ui_port: AtomicU16::new(0),
            config: Mutex::new(config),
            launch: Mutex::new(LaunchState::default()),
            node_cache: Mutex::new(None),
            roots_cache: Mutex::new(None),
            system_cache: Mutex::new(None),
            install: Mutex::new(InstallState::default()),
            install_cancel: AtomicBool::new(false),
            open_blocked: AtomicBool::new(false),
            distro: Distro::detect(),
            exiting: AtomicBool::new(false),
            launcher: Mutex::new(LauncherState::default()),
            browser_cookie: Mutex::new(None),
            dsh_agent: Mutex::new(DshAgentState::default()),
        })
    }

    pub fn set_ui_port(&self, port: u16) {
        self.ui_port.store(port, Ordering::SeqCst);
    }

    pub fn ui_port(&self) -> u16 {
        self.ui_port.load(Ordering::SeqCst)
    }

    /// Solo se permiten permisos de WebKit en el servidor de la propia app y en el
    /// servidor actual de DeepSeek Harness, nunca en cualquier otro `localhost`.
    pub fn allows_local_page(&self, uri: &str) -> bool {
        let Some(rest) = uri
            .strip_prefix("http://127.0.0.1:")
            .or_else(|| uri.strip_prefix("http://localhost:"))
        else {
            return false;
        };
        let Some(port) = rest
            .split(['/', '?', '#'])
            .next()
            .and_then(|value| value.parse::<u16>().ok())
        else {
            return false;
        };
        if port == self.ui_port() {
            return true;
        }
        self.launch
            .lock()
            .ok()
            .and_then(|state| state.port)
            .map(|launch_port| launch_port == port)
            .unwrap_or(false)
    }

    pub fn launcher_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}/?t={}&view=launcher",
            self.ui_port(),
            self.token
        )
    }

    pub fn installer_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}/?t={}&view=installer",
            self.ui_port(),
            self.token
        )
    }

    pub fn config(&self) -> Config {
        self.config.lock().map(|c| c.clone()).unwrap_or_default()
    }

    pub fn installed_manifest(&self) -> Option<Manifest> {
        let raw = fs::read_to_string(&self.paths.manifest).ok()?;
        serde_json::from_str::<Manifest>(&raw).ok()
    }

    pub fn is_installed(&self) -> bool {
        self.paths.binary.is_file() && self.installed_manifest().is_some()
    }

    fn log_file(&self) -> &Path {
        &self.paths.log_file
    }

    pub fn log_tail(&self, max_lines: usize) -> String {
        tail_file(&self.paths.log_file, max_lines)
    }

    fn cached_node(&self, cfg: &Config) -> NodeStatus {
        if let Ok(guard) = self.node_cache.lock() {
            if let Some(node) = guard.as_ref() {
                return node.clone();
            }
        }
        let node = self.find_node(cfg);
        if let Ok(mut guard) = self.node_cache.lock() {
            *guard = Some(node.clone());
        }
        node
    }

    fn cached_roots(&self, cfg: &Config) -> Vec<String> {
        if let Ok(guard) = self.roots_cache.lock() {
            if let Some(roots) = guard.as_ref() {
                return roots.clone();
            }
        }
        self.refresh_roots(cfg)
    }

    /// Invalida las detecciones cacheadas (Node, compilaciones locales y sistema).
    pub fn invalidate_detection(&self) {
        if let Ok(mut guard) = self.node_cache.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.roots_cache.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.system_cache.lock() {
            *guard = None;
        }
    }

    pub fn set_dsh_root(&self, root: &Path) {
        if let Ok(mut config) = self.config.lock() {
            config.dsh_root = Some(s(root));
            let _ = config.save(&self.paths.config_file);
        }
        self.invalidate_detection();
    }

    /// Informe de dependencias del sistema, cacheado durante unos segundos.
    pub fn system_status(&self, fresh: bool) -> SystemStatus {
        if !fresh {
            if let Ok(guard) = self.system_cache.lock() {
                if let Some((at, status)) = guard.as_ref() {
                    if at.elapsed() < Duration::from_secs(4) {
                        return status.clone();
                    }
                }
            }
        }
        let cfg = self.config();
        // La detección de Node se refresca junto al informe para que una
        // instalación reciente aparezca sin reiniciar DSH DKN.
        let node = self.find_node(&cfg);
        if let Ok(mut guard) = self.node_cache.lock() {
            *guard = Some(node.clone());
        }
        let requirement = self
            .target_node_requirement()
            .unwrap_or_else(|| ">=24.9.0".to_string());
        let package_manager = self.target_package_manager();
        let status = system::build(
            &self.distro,
            &node,
            &self.paths.home,
            &requirement,
            package_manager.as_deref(),
        );
        if let Ok(mut guard) = self.system_cache.lock() {
            *guard = Some((Instant::now(), status.clone()));
        }
        status
    }

    /// Vuelve a barrer el sistema en busca de compilaciones locales y guarda el resultado.
    pub fn refresh_roots(&self, cfg: &Config) -> Vec<String> {
        let roots = self.detect_roots(cfg);
        if let Ok(mut guard) = self.roots_cache.lock() {
            *guard = Some(roots.clone());
        }
        roots
    }

    pub fn status(&self) -> Status {
        let cfg = self.config();
        let dsh_home = self.resolve_dsh_home();
        let dsh_home_exists = dsh_home.is_dir();
        let dsh_home_writable = path_writable(&dsh_home);
        let dsh_home_display = display_home(&dsh_home, &self.paths.home);
        let manifest = self.installed_manifest();
        let installed = self.is_installed();
        let installed_version = manifest.as_ref().map(|m| m.version.clone());
        let launcher = self.launcher.lock().map(|l| l.clone()).unwrap_or_default();
        let launcher_update_available = launcher
            .latest
            .as_deref()
            .map(|latest| version_gt(latest, installed_version.as_deref().unwrap_or(BUNDLED_VERSION)))
            .unwrap_or(false);
        let dsh_agent = self.dsh_agent.lock().map(|a| a.clone()).unwrap_or_default();
        let dsh_agent_version = self.current_dsh_version();
        let dsh_agent_update_available = dsh_agent
            .latest
            .as_deref()
            .and_then(|latest| dsh_agent_version.as_deref().map(|current| version_gt(latest, current)))
            .unwrap_or(false);
        let roots = self.cached_roots(&cfg);
        let root = cfg
            .dsh_root
            .clone()
            .filter(|r| Path::new(r).is_dir())
            .or_else(|| roots.first().cloned());
        let root_path = root.as_ref().map(PathBuf::from);
        let root_valid = root_path
            .as_ref()
            .map(|p| validate_dsh_root(p).is_ok())
            .unwrap_or(false);
        let has_tsx = root_path
            .as_ref()
            .map(|p| p.join("node_modules/tsx/package.json").is_file())
            .unwrap_or(false);
        let has_web_dist = root_path
            .as_ref()
            .map(|p| p.join("apps/web/dist/index.html").is_file())
            .unwrap_or(false);
        let launch = self.launch.lock().map(|l| l.phase()).unwrap_or(Phase::Idle);
        let (url, error, command) = self
            .launch
            .lock()
            .map(|l| (l.url.clone(), l.error.clone(), l.command.clone()))
            .unwrap_or((None, None, None));
        let system = self.system_status(false);
        let node = self.cached_node(&cfg);
        let dsh_open_block_reason = self.open_block_reason();
        let dsh_open_blocked = dsh_open_block_reason.is_some();
        Status {
            mode: self.mode.as_str().to_string(),
            bundled_version: BUNDLED_VERSION.to_string(),
            installed,
            installed_version,
            installed_at: manifest.as_ref().map(|m| m.installed_at),
            update_available: manifest
                .as_ref()
                .map(|m| m.version != BUNDLED_VERSION)
                .unwrap_or(false),
            appimage: std::env::var_os("APPIMAGE").is_some(),
            dsh_root: root,
            dsh_roots: roots,
            dsh_root_valid: root_valid,
            has_tsx,
            has_web_dist,
            node,
            dsh_home: s(&dsh_home),
            dsh_home_display,
            dsh_home_exists,
            dsh_home_writable,
            dsh_port: cfg.dsh_port,
            system,
            dsh_install: dsh_install::view(self),
            launch: LaunchStatus {
                phase: launch,
                url,
                error,
                command,
                log: self.log_tail(40),
            },
            paths: PathsStatus {
                app_dir: s(&self.paths.app_dir),
                binary: s(&self.paths.binary),
                config: s(&self.paths.config_file),
                log: s(&self.paths.log_file),
                desktop: s(&self.paths.desktop_file),
                icon: s(&self.paths.icon_scalable),
            },
            desktop_installed: self.paths.desktop_file.is_file(),
            launcher_latest: launcher.latest,
            launcher_update_available,
            launcher_release_url: launcher.release_url,
            launcher_asset_url: launcher.asset_url,
            launcher_sha_url: launcher.sha_url,
            launcher_asset_name: launcher.asset_name,
            launcher_checking: launcher.checking,
            launcher_checked: launcher.checked,
            dsh_agent_version,
            dsh_agent_latest: dsh_agent.latest,
            dsh_agent_release_url: dsh_agent.release_url,
            dsh_agent_update_available,
            dsh_agent_checking: dsh_agent.checking,
            dsh_agent_checked: dsh_agent.checked,
            dsh_open_blocked,
            dsh_open_block_reason,
            ui_port: self.ui_port(),
        }
    }

    pub fn detect_roots(&self, cfg: &Config) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let mut push = |p: PathBuf| {
            if validate_dsh_root(&p).is_ok() {
                let canonical = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                if seen.insert(canonical) {
                    out.push(s(&p));
                }
            }
        };
        if let Some(env_root) = std::env::var_os("DSH_DKN_ROOT") {
            push(PathBuf::from(env_root));
        }
        if let Some(root) = &cfg.dsh_root {
            push(PathBuf::from(root));
        }
        if let Ok(cwd) = std::env::current_dir() {
            push(cwd.clone());
            push(cwd.join("deepseek-harness"));
        }
        for base in [
            self.paths.home.join("deepseek-harness"),
            self.paths.home.join("dev/deepseek-harness"),
            self.paths.home.join("projects/deepseek-harness"),
            self.paths.home.join("src/deepseek-harness"),
            self.paths.home.join("git/deepseek-harness"),
            self.paths.home.join("code/deepseek-harness"),
        ] {
            push(base);
        }
        // Barrido superficial del home: directorios cuyo nombre sugiere el checkout.
        if let Ok(entries) = fs::read_dir(&self.paths.home) {
            for entry in entries.flatten().take(400) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name.contains("deepseek") || name.contains("harness") {
                    push(path.clone());
                }
                if let Ok(children) = fs::read_dir(&path) {
                    for child in children.flatten().take(80) {
                        let child_name = child.file_name().to_string_lossy().to_lowercase();
                        if child_name.contains("deepseek") || child_name.contains("harness") {
                            push(child.path());
                        }
                    }
                }
            }
        }
        out
    }

    fn node_candidates(&self, cfg: &Config) -> Vec<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(bin) = &cfg.node_bin {
            candidates.push(PathBuf::from(bin));
        }
        if let Some(path_env) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_env) {
                candidates.push(dir.join("node"));
            }
        }
        let nvm = self.paths.home.join(".nvm/versions/node");
        if let Ok(entries) = fs::read_dir(nvm) {
            let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            versions.sort();
            for dir in versions {
                candidates.push(dir.join("bin/node"));
            }
        }
        let fnm = self.paths.home.join(".local/share/fnm/node-versions");
        if let Ok(entries) = fs::read_dir(fnm) {
            for entry in entries.flatten() {
                candidates.push(entry.path().join("installation/bin/node"));
            }
        }
        candidates.push(self.paths.home.join(".volta/bin/node"));
        candidates.push(PathBuf::from("/usr/local/bin/node"));
        candidates.push(PathBuf::from("/usr/bin/node"));

        let mut unique: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            let resolved = fs::canonicalize(&candidate).unwrap_or(candidate);
            if resolved.is_file() && !unique.iter().any(|u| u == &resolved) {
                unique.push(resolved);
            }
        }
        unique
    }

    pub fn open_block_reason(&self) -> Option<String> {
        let blocked = self.install.lock().map(|state| state.blocked).unwrap_or(false);
        if !blocked {
            self.open_blocked.store(false, Ordering::SeqCst);
            return None;
        }
        let status = self.system_status(true);
        let missing: Vec<String> = status
            .dependencies
            .iter()
            .filter(|dependency| !dependency.ok)
            .map(|dependency| dependency.label.clone())
            .collect();
        if missing.is_empty() {
            self.open_blocked.store(false, Ordering::SeqCst);
            if let Ok(mut state) = self.install.lock() {
                state.blocked = false;
                if state.phase() == dsh_install::Phase::NeedsDependencies {
                    state.phase = Some(dsh_install::Phase::Idle);
                    state.message = Some(
                        "Dependencias actualizadas. Pulsa «Actualizar DeepSeek Harness» de nuevo."
                            .into(),
                    );
                }
            }
            None
        } else {
            self.open_blocked.store(true, Ordering::SeqCst);
            Some(format!("Faltan dependencias: {}", missing.join(", ")))
        }
    }

    pub fn open_blocked_cached(&self) -> bool {
        self.open_blocked.load(Ordering::SeqCst)
    }

    pub fn target_package_manager(&self) -> Option<String> {
        self.dsh_agent
            .lock()
            .ok()
            .and_then(|state| state.package_manager.clone())
    }

    pub fn target_node_requirement(&self) -> Option<String> {
        self.dsh_agent
            .lock()
            .ok()
            .and_then(|state| state.node_requirement.clone())
            .or_else(|| self.current_dsh_node_requirement())
    }

    fn current_dsh_node_requirement(&self) -> Option<String> {
        let root = self.current_dsh_root()?;
        let raw = fs::read_to_string(root.join("package.json")).ok()?;
        let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
        value.get("engines")?.get("node")?.as_str().map(str::to_string)
    }

    pub fn find_node(&self, cfg: &Config) -> NodeStatus {
        let mut best: Option<(u32, u32, u32, PathBuf, String)> = None;
        for candidate in self.node_candidates(cfg) {
            let Ok(output) = Command::new(&candidate)
                .arg("-v")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
            else {
                continue;
            };
            let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let Some(parsed) = parse_version(&version) else {
                continue;
            };
            let better = best
                .as_ref()
                .map(|(a, b, c, _, _)| (parsed.0, parsed.1, parsed.2) > (*a, *b, *c))
                .unwrap_or(true);
            if better {
                best = Some((parsed.0, parsed.1, parsed.2, candidate, version));
            }
        }
        let requirement = self
            .target_node_requirement()
            .unwrap_or_else(|| ">=24.9.0".to_string());
        match best {
            Some((_major, _minor, _patch, path, version)) => {
                let ok = node_satisfies(&version, &requirement);
                let message = if ok {
                    format!("Node.js {version} cumple {requirement}.")
                } else {
                    format!(
                        "Node.js {version} no cumple el requisito {requirement} de DeepSeek Harness."
                    )
                };
                NodeStatus {
                    path: Some(s(&path)),
                    version: Some(version),
                    ok,
                    message,
                }
            }
            None => NodeStatus {
                path: None,
                version: None,
                ok: false,
                message: format!("No se encontró Node.js. DeepSeek Harness requiere {requirement}."),
            },
        }
    }

    pub fn find_pnpm(&self, cfg: &Config) -> Option<PathBuf> {
        if let Some(bin) = &cfg.pnpm_bin {
            let candidate = PathBuf::from(bin);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        system::find_pnpm(&self.paths.home)
    }

    /// Programa y argumentos previos para ejecutar pnpm (o corepack pnpm).
    pub fn pnpm_command(&self, cfg: &Config) -> Option<(PathBuf, Vec<String>)> {
        if let Some(pnpm) = self.find_pnpm(cfg) {
            return Some((pnpm, Vec::new()));
        }
        system::find_corepack(&self.paths.home).map(|corepack| (corepack, vec!["pnpm".to_string()]))
    }

    pub fn install_log_tail(&self, max_lines: usize) -> String {
        tail_file(&self.paths.install_log_file, max_lines)
    }

    pub fn shutdown(&self) {
        self.stop_launch();
        self.cancel_dsh_install();
    }

    pub fn install(&self, root: Option<&str>) -> Result<String, String> {
        let cfg = self.config();
        let root = root
            .map(str::to_string)
            .or(cfg.dsh_root.clone())
            .ok_or_else(|| {
                "Elige la carpeta de tu compilación local de DeepSeek Harness.".to_string()
            })?;
        let root_path = PathBuf::from(&root);
        validate_dsh_root(&root_path)?;
        let root_abs = fs::canonicalize(&root_path).unwrap_or(root_path);

        fs::create_dir_all(&self.paths.app_dir)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.paths.app_dir.display()))?;

        let exe = std::env::current_exe()
            .map_err(|e| format!("No se pudo localizar el ejecutable actual: {e}"))?;
        let same = fs::canonicalize(&exe).ok() == fs::canonicalize(&self.paths.binary).ok();
        if !same {
            let tmp = self.paths.app_dir.join(".dsh-dkn.new");
            fs::copy(&exe, &tmp)
                .map_err(|e| format!("No se pudo copiar el ejecutable a {}: {e}", tmp.display()))?;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("No se pudo marcar el ejecutable como ejecutable: {e}"))?;
            fs::rename(&tmp, &self.paths.binary)
                .map_err(|e| format!("No se pudo instalar el ejecutable: {e}"))?;
        }

        for (path, bytes) in [
            (&self.paths.icon_scalable, ICON_SVG.as_bytes().to_vec()),
            (&self.paths.icon_png, ICON_PNG.to_vec()),
        ] {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
            }
            fs::write(path, bytes)
                .map_err(|e| format!("No se pudo escribir {}: {e}", path.display()))?;
        }

        if let Some(parent) = self.paths.desktop_file.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
        }
        fs::write(&self.paths.desktop_file, self.desktop_entry())
            .map_err(|e| format!("No se pudo escribir la entrada de escritorio: {e}"))?;

        let manifest = Manifest {
            version: BUNDLED_VERSION.to_string(),
            installed_at: now_unix(),
            dsh_root: s(&root_abs),
            payload: if std::env::var_os("APPIMAGE").is_some() {
                "appimage".into()
            } else {
                "local".into()
            },
        };
        let manifest_json = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".into());
        fs::write(&self.paths.manifest, manifest_json)
            .map_err(|e| format!("No se pudo escribir el manifiesto de instalación: {e}"))?;

        {
            let mut config = self
                .config
                .lock()
                .map_err(|_| "Estado bloqueado".to_string())?;
            config.dsh_root = Some(s(&root_abs));
            let _ = config.save(&self.paths.config_file);
        }
        if let Ok(mut guard) = self.roots_cache.lock() {
            *guard = None;
        }

        refresh_desktop_caches(&self.paths);
        Ok(format!(
            "DSH DKN {BUNDLED_VERSION} instalado. Ya aparece en tu lanzador de aplicaciones."
        ))
    }

    fn current_dsh_root(&self) -> Option<PathBuf> {
        let cfg = self.config();
        cfg.dsh_root
            .clone()
            .filter(|r| Path::new(r).is_dir())
            .or_else(|| self.cached_roots(&cfg).into_iter().next())
            .map(PathBuf::from)
    }

    fn current_dsh_version(&self) -> Option<String> {
        let root = self.current_dsh_root()?;
        let raw = fs::read_to_string(root.join("package.json")).ok()?;
        let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
        value.get("version").and_then(|v| v.as_str()).map(str::to_string)
    }

    pub fn start_dsh_agent_check(self: &Arc<Self>) {
        let app = self.clone();
        thread::spawn(move || loop {
            app.check_dsh_agent_update();
            thread::sleep(Duration::from_secs(600));
        });
    }

    pub fn check_dsh_agent_update(&self) {
        if let Ok(mut state) = self.dsh_agent.lock() {
            state.checking = true;
        }
        let cache_path = self.paths.cache_dir.join("dsh-agent-update.json");
        match fetch_dsh_agent_release() {
            Ok(cache) => {
                let _ = fs::create_dir_all(&self.paths.cache_dir);
                if let Ok(raw) = serde_json::to_string_pretty(&cache) {
                    let _ = fs::write(&cache_path, raw);
                }
                self.apply_dsh_agent_cache(&cache);
            }
            Err(_) => {
                if let Ok(mut state) = self.dsh_agent.lock() {
                    state.checking = false;
                    state.checked = true;
                }
            }
        }
    }

    fn apply_dsh_agent_cache(&self, cache: &DshAgentCache) {
        if let Ok(mut state) = self.dsh_agent.lock() {
            state.latest = Some(cache.version.clone());
            state.tag = Some(cache.tag.clone());
            state.release_url = Some(cache.release_url.clone());
            state.node_requirement = cache.node_requirement.clone();
            state.package_manager = cache.package_manager.clone();
            state.checking = false;
            state.checked = true;
        }
    }

    pub fn open_dsh_release(&self) {
        if let Ok(state) = self.dsh_agent.lock() {
            if let Some(url) = &state.release_url {
                let _ = Command::new("xdg-open").arg(url).spawn();
            }
        }
    }

    pub fn start_dsh_update(self: &Arc<Self>) -> Result<(), String> {
        let root = self.current_dsh_root().ok_or_else(|| "No hay una compilación local de DeepSeek Harness.".to_string())?;
        validate_dsh_root(&root)?;
        let tag = self.dsh_agent.lock().ok().and_then(|state| state.tag.clone())
            .ok_or_else(|| "No hay una versión nueva de DeepSeek Harness.".to_string())?;
        {
            let mut state = self.install.lock().map_err(|_| "Estado bloqueado")?;
            if state.phase().running() {
                return Err("Ya hay una operación de DeepSeek Harness en curso.".into());
            }
            state.phase = Some(dsh_install::Phase::Checking);
            state.destination = Some(root.to_string_lossy().to_string());
            state.message = Some("Preparando la actualización de DeepSeek Harness…".into());
            state.error = None;
            state.pgid = None;
            state.update = true;
        }
        if let Some(parent) = self.paths.install_log_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::File::create(&self.paths.install_log_file);
        self.install_cancel.store(false, Ordering::SeqCst);
        let app = self.clone();
        thread::spawn(move || dsh_install::run_update(app, root, tag));
        Ok(())
    }

    pub fn start_launcher_check(self: &Arc<Self>) {
        let app = self.clone();
        thread::spawn(move || loop {
            app.check_launcher_update();
            thread::sleep(Duration::from_secs(600));
        });
    }

    pub fn check_launcher_update(&self) {
        if let Ok(mut launcher) = self.launcher.lock() {
            launcher.checking = true;
        }
        let cache_path = self.paths.cache_dir.join("launcher-update.json");
        match fetch_dsh_release() {
            Ok(cache) => {
                let _ = fs::create_dir_all(&self.paths.cache_dir);
                if let Ok(raw) = serde_json::to_string_pretty(&cache) {
                    let _ = fs::write(&cache_path, raw);
                }
                self.apply_launcher_cache(&cache);
            }
            Err(_error) => {
                if let Ok(mut launcher) = self.launcher.lock() {
                    launcher.checking = false;
                    launcher.checked = true;
                }
            }
        }
    }

    fn apply_launcher_cache(&self, cache: &LauncherCache) {
        if let Ok(mut launcher) = self.launcher.lock() {
            launcher.latest = Some(cache.version.clone());
            launcher.release_url = Some(cache.release_url.clone());
            launcher.asset_url = cache.asset_url.clone();
            launcher.asset_name = cache.asset_name.clone();
            launcher.sha_url = cache.sha_url.clone();
            launcher.checking = false;
            launcher.checked = true;
        }
    }

    pub fn update_launcher(&self) -> Result<String, String> {
        let launcher = self.launcher.lock().map(|l| l.clone()).unwrap_or_default();
        let version = launcher.latest.ok_or_else(|| "No hay una versión nueva de DSH DKN.".to_string())?;
        let installed = self
            .installed_manifest()
            .map(|m| m.version)
            .unwrap_or_else(|| BUNDLED_VERSION.to_string());
        if !version_gt(&version, &installed) {
            return Err("DSH DKN ya está al día.".to_string());
        }
        let asset_url = launcher.asset_url.ok_or_else(|| "La release no adjunta el AppImage.".to_string())?;
        let sha_url = launcher.sha_url.ok_or_else(|| "La release no adjunta SHA256SUMS.".to_string())?;
        let asset_name = launcher.asset_name.ok_or_else(|| "La release no indica el nombre del AppImage.".to_string())?;
        let directory = self.paths.cache_dir.join("update").join(version.replace('/', "_"));
        fs::create_dir_all(&directory).map_err(|e| format!("No se pudo crear la descarga: {e}"))?;
        let asset_path = directory.join(&asset_name);
        let sha_path = directory.join("SHA256SUMS");
        download_file(&asset_url, &asset_path)?;
        download_file(&sha_url, &sha_path)?;
        let expected = expected_hash(&sha_path, &asset_name)?;
        let actual = file_hash(&asset_path)?;
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err(format!("SHA256 inválido: esperado {expected}, obtenido {actual}."));
        }
        let _ = fs::set_permissions(&asset_path, fs::Permissions::from_mode(0o755));
        let output = Command::new(&asset_path)
            .arg("--install")
            .env("APPIMAGE_EXTRACT_AND_RUN", "1")
            .output()
            .map_err(|e| format!("No se pudo ejecutar el nuevo AppImage: {e}"))?;
        if !output.status.success() {
            return Err(format!("El nuevo AppImage no pudo instalarse: {}", tail(&String::from_utf8_lossy(&output.stderr))));
        }
        let installed_now = self.installed_manifest().map(|m| m.version).unwrap_or_default();
        if installed_now != version {
            return Err(format!("La instalación quedó en v{installed_now}, no en v{version}."));
        }
        if std::env::var_os("DSH_DKN_NO_RESTART").is_none() {
            self.stop_launch();
            let exe = self.paths.binary.display().to_string().replace('\'', "'\\''");
            let _ = Command::new("sh")
                .arg("-c")
                .arg(format!("sleep 2; exec '{exe}' --launcher"))
                .spawn();
            std::process::exit(0);
        }
        Ok(format!("DSH DKN actualizado a v{version}."))
    }

    pub fn open_release(&self) {
        if let Ok(launcher) = self.launcher.lock() {
            if let Some(url) = &launcher.release_url {
                let _ = Command::new("xdg-open").arg(url).spawn();
            }
        }
    }

    pub fn uninstall(&self) -> Result<String, String> {
        self.stop_launch();
        let mut removed = 0usize;
        for path in [
            self.paths.desktop_file.clone(),
            self.paths.icon_scalable.clone(),
            self.paths.icon_png.clone(),
        ] {
            if path.exists() {
                fs::remove_file(&path)
                    .map_err(|e| format!("No se pudo borrar {}: {e}", path.display()))?;
                removed += 1;
            }
        }
        if self.paths.app_dir.exists() {
            fs::remove_dir_all(&self.paths.app_dir)
                .map_err(|e| format!("No se pudo borrar {}: {e}", self.paths.app_dir.display()))?;
            removed += 1;
        }
        refresh_desktop_caches(&self.paths);
        if removed == 0 {
            Ok("DSH DKN no estaba instalado en este equipo.".into())
        } else {
            Ok("DSH DKN se desinstaló. Tu configuración y registros se conservaron.".into())
        }
    }

    fn desktop_entry(&self) -> String {
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Version=1.0\n\
             Name={APP_NAME}\n\
             GenericName=Lanzador de DeepSeek Harness\n\
             Comment=Abre tu compilación local de DeepSeek Harness en una ventana propia\n\
             Exec={} --launcher\n\
             TryExec={}\n\
             Icon={APP_SLUG}\n\
             Terminal=false\n\
             Categories=Development;\n\
             Keywords=deepseek;harness;dsh;ia;ai;\n\
             StartupNotify=true\n\
             StartupWMClass={APP_SLUG}\n",
            quote_exec(&self.paths.binary),
            quote_exec(&self.paths.binary)
        )
    }

    pub fn validate_root(&self, root: &str) -> Result<(), String> {
        validate_dsh_root(Path::new(root))
    }

    pub fn start_launch(self: &Arc<Self>, root: Option<String>) -> Result<(), String> {
        if let Some(reason) = self.open_block_reason() {
            return Err(format!(
                "No se puede abrir DeepSeek Harness: {reason}. Actualiza las dependencias en el instalador."
            ));
        }
        let cfg = self.config();
        let root = root
            .filter(|r| !r.trim().is_empty())
            .or(cfg.dsh_root.clone())
            .or_else(|| self.cached_roots(&cfg).into_iter().next())
            .ok_or_else(|| {
                "No se encontró una compilación local de DeepSeek Harness. Indícala en el instalador."
                    .to_string()
            })?;
        let root_path = PathBuf::from(&root);
        validate_dsh_root(&root_path)?;
        if let Ok(mut config) = self.config.lock() {
            if config.dsh_root.as_deref() != Some(root.as_str()) {
                config.dsh_root = Some(root.clone());
                let _ = config.save(&self.paths.config_file);
            }
        }
        if let Ok(mut guard) = self.roots_cache.lock() {
            *guard = None;
        }

        {
            let mut state = self.launch.lock().map_err(|_| "Estado bloqueado")?;
            if state.phase() == Phase::Starting {
                return Err("DeepSeek Harness ya se está iniciando.".into());
            }
            if state.phase() == Phase::Ready && state.url.is_some() {
                return Ok(());
            }
            if let Some(child) = state.child.take() {
                terminate(child);
            }
            state.phase = Some(Phase::Starting);
            state.url = None;
            state.error = None;
            state.command = None;
            state.port = None;
        }

        let result = self.spawn_dsh(&cfg, &root_path);
        if let Err(error) = &result {
            if let Ok(mut state) = self.launch.lock() {
                state.phase = Some(Phase::Failed);
                state.error = Some(error.clone());
            }
        }
        result
    }

    /// Ruta de datos de DSH, con la misma precedencia que DSH: configuración
    /// explícita de DSH DKN, variable `DSH_HOME` y, por defecto, `~/.dsh`.
    pub fn resolve_dsh_home(&self) -> PathBuf {
        let cfg = self.config();
        if let Some(raw) = cfg
            .dsh_home
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return absolute_home_path(raw, &self.paths.home);
        }
        if let Some(raw) = std::env::var_os("DSH_HOME").filter(|value| !value.is_empty()) {
            return absolute_home_path(&raw.to_string_lossy(), &self.paths.home);
        }
        self.paths.home.join(".dsh")
    }

    pub fn ensure_dsh_home(&self, path: &Path) -> Result<(), String> {
        let existed = path.exists();
        fs::create_dir_all(path).map_err(|error| {
            format!(
                "No se pudo crear la carpeta de datos de DSH {}: {error}",
                path.display()
            )
        })?;
        // DSH guarda credenciales y sesiones aquí; el directorio debe ser privado.
        let needs_private_mode = !existed
            || fs::metadata(path)
                .map(|meta| meta.permissions().mode() & 0o077 != 0)
                .unwrap_or(false);
        if needs_private_mode {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        }
        let probe = path.join(format!(".dsh-dkn-write-{}", std::process::id()));
        File::create(&probe).map_err(|error| {
            format!(
                "La carpeta de datos de DSH {} no se puede escribir: {error}",
                path.display()
            )
        })?;
        let _ = fs::remove_file(&probe);
        Ok(())
    }

    /// Cambia la carpeta de datos de DSH para los próximos arranques.
    pub fn set_dsh_home(&self, raw: &str) -> Result<PathBuf, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("Indica una carpeta para los datos de DSH.".into());
        }
        let path = absolute_home_path(raw, &self.paths.home);
        if path == Path::new("/") || path == self.paths.home {
            return Err("Elige una carpeta dedicada, no tu home ni la raíz.".into());
        }
        self.ensure_dsh_home(&path)?;
        let previous = self.resolve_dsh_home();
        let changed = previous != path;
        if let Ok(mut config) = self.config.lock() {
            config.dsh_home = Some(s(&path));
            let _ = config.save(&self.paths.config_file);
        }
        if changed {
            self.stop_launch();
        }
        Ok(path)
    }

    fn choose_dsh_port(&self, cfg: &Config) -> Result<u16, String> {
        if let Some(port) = cfg.dsh_port {
            if port_available(port) {
                return Ok(port);
            }
        }
        let candidate = if cfg.dsh_port.is_none() && port_available(3080) {
            3080
        } else {
            free_port()?
        };
        if let Ok(mut config) = self.config.lock() {
            config.dsh_port = Some(candidate);
            let _ = config.save(&self.paths.config_file);
        }
        Ok(candidate)
    }

    pub fn open_path(&self, path: &Path) -> Result<(), String> {
        Command::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("No se pudo abrir {}: {error}", path.display()))
    }

    fn spawn_dsh(self: &Arc<Self>, cfg: &Config, root: &Path) -> Result<(), String> {
        let node = self.find_node(cfg);
        if !node.ok {
            return Err(node.message);
        }
        let node_path = node.path.clone().unwrap_or_default();
        let dsh_home = self.resolve_dsh_home();
        self.ensure_dsh_home(&dsh_home)?;
        let port = self.choose_dsh_port(cfg)?;
        let uses_tsx = root.join("node_modules/tsx/package.json").is_file();

        let pnpm = if uses_tsx {
            None
        } else {
            self.pnpm_command(cfg)
        };
        let (program, args): (PathBuf, Vec<String>) = if uses_tsx {
            (
                PathBuf::from(&node_path),
                vec![
                    "--import".into(),
                    "tsx/esm".into(),
                    "apps/cli/src/bin.ts".into(),
                    "web".into(),
                    "--no-open".into(),
                    "--port".into(),
                    port.to_string(),
                ],
            )
        } else if let Some((pnpm, prefix)) = pnpm {
            let mut args = prefix;
            args.extend([
                "dsh".to_string(),
                "web".to_string(),
                "--no-open".to_string(),
                "--port".to_string(),
                port.to_string(),
            ]);
            (pnpm, args)
        } else {
            return Err(
                "Falta `node_modules/tsx` en la compilación local y no se encontró pnpm. Ejecuta `pnpm install` en la carpeta del proyecto."
                    .to_string(),
            );
        };

        let mut command = Command::new(&program);
        command.args(&args);

        let node_dir = Path::new(&node_path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut path_env = node_dir.to_string_lossy().to_string();
        if let Some(existing) = std::env::var_os("PATH") {
            path_env.push(':');
            path_env.push_str(&existing.to_string_lossy());
        }

        command
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PATH", path_env)
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", "0")
            .env("CLICOLOR", "0")
            .env("DSH_DKN_LAUNCHER", "1")
            .env("DSH_HOME", &dsh_home);

        let display = format!(
            "{} {}",
            program
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| program.to_string_lossy().to_string()),
            args.join(" ")
        );

        if let Some(parent) = self.paths.log_file.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!("No se pudo crear el registro en {}: {e}", parent.display())
            })?;
        }
        let log = File::create(&self.paths.log_file)
            .map_err(|e| format!("No se pudo crear {}: {e}", self.paths.log_file.display()))?;
        let log = Arc::new(Mutex::new(log));
        if let Ok(mut file) = log.lock() {
            let _ = writeln!(file, "$ {display}");
            let _ = writeln!(file, "DSH_HOME={}", dsh_home.display());
            let _ = writeln!(file, "DSH_PORT={port}");
            let _ = file.flush();
        }

        // Si DSH DKN muere de golpe, el hijo directo (normalmente Node) recibe
        // SIGTERM. Si el padre ya no existe cuando el hijo arranca, se corta ahí.
        let parent_pid = std::process::id() as libc::pid_t;
        unsafe {
            command.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                if libc::getppid() != parent_pid {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        command.process_group(0);
        let mut child = command
            .spawn()
            .map_err(|e| format!("No se pudo iniciar DeepSeek Harness: {e}"))?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        {
            let mut state = self.launch.lock().map_err(|_| "Estado bloqueado")?;
            state.child = Some(child);
            state.port = Some(port);
            state.command = Some(display);
        }

        if let Some(stdout) = stdout {
            pump_log(self.clone(), stdout, log.clone());
        }
        if let Some(stderr) = stderr {
            pump_log(self.clone(), stderr, log.clone());
        }
        monitor_child(self.clone());
        Ok(())
    }

    pub fn stop_launch(&self) {
        let Ok(mut state) = self.launch.lock() else {
            return;
        };
        if let Some(child) = state.child.take() {
            terminate(child);
        }
        if matches!(state.phase(), Phase::Starting | Phase::Ready) {
            state.phase = Some(Phase::Stopped);
        }
        state.url = None;
    }

    pub fn set_browser_cookie(&self, name: &str, value: &str) {
        if let Ok(mut cookie) = self.browser_cookie.lock() {
            *cookie = Some(BrowserCookie { name: name.to_string(), value: value.to_string() });
        }
    }

    pub fn browser_cookie(&self) -> Option<(String, String)> {
        self.browser_cookie
            .lock()
            .ok()
            .and_then(|cookie| cookie.as_ref().map(|c| (c.name.clone(), c.value.clone())))
    }

    pub fn launch_url(&self) -> Option<String> {
        self.launch.lock().ok().and_then(|state| state.url.clone())
    }

    fn refresh_browser_cookie_from_launch(&self) -> bool {
        let Some(url) = self.launch_url() else {
            return false;
        };
        let output = Command::new("curl")
            .args(["-sS", "-D", "-", "-o", "/dev/null", "--max-time", "5", "--"])
            .arg(&url)
            .output();
        let Ok(output) = output else {
            return false;
        };
        let headers = String::from_utf8_lossy(&output.stdout);
        for line in headers.lines() {
            if !line.to_ascii_lowercase().starts_with("set-cookie:") {
                continue;
            }
            let raw = line.split_once(':').map(|(_, value)| value.trim()).unwrap_or("");
            let pair = raw.split(';').next().unwrap_or("");
            if let Some((name, value)) = pair.split_once('=') {
                if name.starts_with("dsh-auth-") {
                    self.set_browser_cookie(name, value);
                    return true;
                }
            }
        }
        false
    }

    fn browser_login_url(&self) -> String {
        format!("http://127.0.0.1:{}/browser-login?t={}", self.ui_port(), self.token)
    }

    pub fn launch_error(&self) -> Option<String> {
        self.launch.lock().ok().and_then(|state| {
            if state.phase() == Phase::Failed { state.error.clone() } else { None }
        })
    }

    pub fn open_in_browser_or_start(self: &Arc<Self>) -> Result<(), String> {
        if let Some(reason) = self.open_block_reason() {
            return Err(format!(
                "No se puede abrir DeepSeek Harness: {reason}. Actualiza las dependencias en el instalador."
            ));
        }
        if let Some(url) = self.launch_url() {
            return self.open_in_browser(&url);
        }
        match self.start_launch(None) {
            Ok(()) => {}
            Err(error) if error.contains("ya se está iniciando") => {}
            Err(error) => return Err(error),
        }
        let app = self.clone();
        thread::spawn(move || {
            for _ in 0..240 {
                if let Some(url) = app.launch_url() {
                    let _ = app.open_in_browser(&url);
                    return;
                }
                if app.launch_error().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(250));
            }
        });
        Ok(())
    }

    pub fn open_in_browser(&self, url: &str) -> Result<(), String> {
        // El token de lanzamiento de DSH es del proceso que lo imprimió. Si el
        // webview ya tiene sesión, o el enlace actual permite canjear una cookie,
        // abrimos un puente local que copia esa cookie al navegador y redirige a
        // DSH sin reiniciar el servidor.
        if self.browser_cookie().is_none() {
            self.refresh_browser_cookie_from_launch();
        }
        let target = if self.launch_url().is_some() && self.browser_cookie().is_some() {
            self.browser_login_url()
        } else {
            url.to_string()
        };
        Command::new("xdg-open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("No se pudo abrir el navegador: {e}"))
    }

    pub fn open_installed_app(&self) -> Result<(), String> {
        if !self.paths.binary.is_file() {
            return Err("DSH DKN todavía no está instalado.".into());
        }
        let mut command = Command::new(&self.paths.binary);
        command
            .arg("--launcher")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Sesión propia para que DSH DKN sobreviva al cierre del instalador.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        command
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("No se pudo abrir DSH DKN: {e}"))
    }
}

pub fn validate_dsh_root(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!(
            "La ruta no existe o no es una carpeta: {}",
            path.display()
        ));
    }
    if !path.join("package.json").is_file() {
        return Err(format!(
            "{} no parece la raíz de DeepSeek Harness: falta package.json.",
            path.display()
        ));
    }
    if !path.join("apps/cli/src/bin.ts").is_file() {
        return Err(format!(
            "{} no contiene apps/cli/src/bin.ts, la entrada de la compilación local de DSH.",
            path.display()
        ));
    }
    if !path.join("node_modules").is_dir() {
        return Err(format!(
            "{} no tiene node_modules. Ejecuta `pnpm install` dentro de esa carpeta.",
            path.display()
        ));
    }
    Ok(())
}

fn absolute_home_path(raw: &str, home: &Path) -> PathBuf {
    let expanded = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    };
    if expanded.is_absolute() {
        expanded
    } else {
        home.join(expanded)
    }
}

fn display_home(path: &Path, home: &Path) -> String {
    if let Ok(rest) = path.strip_prefix(home) {
        if rest.as_os_str().is_empty() {
            return "~".into();
        }
        return format!("~/{}", rest.to_string_lossy());
    }
    path.to_string_lossy().to_string()
}

fn path_writable(path: &Path) -> bool {
    let candidate = if path.exists() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    fs::metadata(candidate)
        .map(|meta| meta.is_dir() && meta.permissions().mode() & 0o200 != 0)
        .unwrap_or(false)
}

fn port_available(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn tail_file(path: &Path, max_lines: usize) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let window = 256 * 1024;
    if length > window {
        let _ = file.seek(SeekFrom::Start(length - window));
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let raw = String::from_utf8_lossy(&bytes).to_string();
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let trimmed = text.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts
        .next()
        .unwrap_or("0")
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("0")
        .parse()
        .unwrap_or(0);
    Some((major, minor, patch))
}

fn version_gt(left: &str, right: &str) -> bool {
    let parse = |version: &str| -> Vec<u64> {
        version.split(['.', '-', '+']).map(|part| part.parse::<u64>().unwrap_or(0)).collect()
    };
    let mut a = parse(left);
    let mut b = parse(right);
    let length = a.len().max(b.len());
    a.resize(length, 0);
    b.resize(length, 0);
    a > b
}

fn download_file(url: &str, destination: &Path) -> Result<(), String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "5", "--max-time", "300", "-o"])
        .arg(destination)
        .arg(url)
        .output()
        .map_err(|e| format!("No se pudo descargar la actualización: {e}"))?;
    if !output.status.success() {
        return Err(format!("No se pudo descargar la actualización: {}", tail(&String::from_utf8_lossy(&output.stderr))));
    }
    Ok(())
}

fn expected_hash(path: &Path, asset_name: &str) -> Result<String, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("No se pudo leer SHA256SUMS: {e}"))?;
    text.lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let hash = fields.next()?;
            let name = fields.next()?;
            (name == asset_name).then(|| hash.to_string())
        })
        .ok_or_else(|| format!("SHA256SUMS no contiene a {asset_name}."))
}

fn file_hash(path: &Path) -> Result<String, String> {
    let output = Command::new("sha256sum").arg(path).output().map_err(|e| format!("No se pudo calcular el SHA256: {e}"))?;
    if !output.status.success() {
        return Err("sha256sum falló.".into());
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .map(str::to_string)
        .ok_or_else(|| "sha256sum no devolvió un hash.".into())
}

fn fetch_package_manifest(tag: &str) -> Result<serde_json::Value, String> {
    let url = format!(
        "https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/{tag}/package.json"
    );
    let output = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "4", "--max-time", "10"])
        .arg(url)
        .output()
        .map_err(|e| format!("curl falló: {e}"))?;
    if !output.status.success() {
        return Err("No se pudo leer package.json de la release".into());
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("package.json inválido: {e}"))
}

fn node_satisfies(version: &str, requirement: &str) -> bool {
    let Ok(version) = semver::Version::parse(version.trim_start_matches('v')) else {
        return false;
    };
    requirement.split("||").any(|part| {
        semver::VersionReq::parse(part.trim())
            .map(|req| req.matches(&version))
            .unwrap_or(false)
    })
}

fn fetch_dsh_agent_release() -> Result<DshAgentCache, String> {
    let output = Command::new("curl")
        .args([
            "-fsSL", "--connect-timeout", "4", "--max-time", "10",
            "-H", "User-Agent: DSH-DKN",
            "-H", "Accept: application/vnd.github+json",
            "https://api.github.com/repos/deepseek-ai/deepseek-harness/releases?per_page=1",
        ])
        .output()
        .map_err(|e| format!("curl falló: {e}"))?;
    if !output.status.success() {
        return Err(format!("HTTP falló: {}", tail(&String::from_utf8_lossy(&output.stderr))));
    }
    let values: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Respuesta de GitHub inválida: {e}"))?;
    let release = values.as_array().and_then(|items| items.first()).ok_or("DSH no tiene releases")?;
    let tag = release.get("tag_name").and_then(|v| v.as_str()).ok_or("release sin tag")?;
    let release_url = release.get("html_url").and_then(|v| v.as_str()).ok_or("release sin URL")?.to_string();
    let version = tag.trim_start_matches("dsh-v").to_string();
    let mut node_requirement = None;
    let mut package_manager = None;
    if let Ok(package) = fetch_package_manifest(tag) {
        node_requirement = package.get("engines").and_then(|v| v.get("node")).and_then(|v| v.as_str()).map(str::to_string);
        package_manager = package.get("packageManager").and_then(|v| v.as_str()).map(str::to_string);
    }
    Ok(DshAgentCache {
        checked_at: now_unix(),
        version,
        tag: tag.to_string(),
        release_url,
        node_requirement,
        package_manager,
    })
}

fn fetch_dsh_release() -> Result<LauncherCache, String> {
    let output = Command::new("curl")
        .args([
            "-fsSL", "--connect-timeout", "4", "--max-time", "10",
            "-H", "User-Agent: DSH-DKN",
            "-H", "Accept: application/vnd.github+json",
            "https://api.github.com/repos/HarveyDKN/dsh-dkn/releases/latest",
        ])
        .output()
        .map_err(|e| format!("curl falló: {e}"))?;
    if !output.status.success() {
        return Err(format!("HTTP falló: {}", tail(&String::from_utf8_lossy(&output.stderr))));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Respuesta de GitHub inválida: {e}"))?;
    let tag = value.get("tag_name").and_then(|v| v.as_str()).ok_or("release sin tag")?;
    let release_url = value.get("html_url").and_then(|v| v.as_str()).ok_or("release sin URL")?.to_string();
    let assets = value.get("assets").and_then(|v| v.as_array()).ok_or("release sin assets")?;
    let mut asset_url = None;
    let mut asset_name = None;
    let mut sha_url = None;
    for asset in assets {
        let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let url = asset.get("browser_download_url").and_then(|v| v.as_str()).unwrap_or("");
        if name.ends_with("-x86_64.AppImage") {
            asset_url = Some(url.to_string());
            asset_name = Some(name.to_string());
        } else if name == "SHA256SUMS" {
            sha_url = Some(url.to_string());
        }
    }
    Ok(LauncherCache {
        checked_at: now_unix(),
        version: tag.trim_start_matches('v').to_string(),
        release_url,
        asset_url,
        asset_name,
        sha_url,
    })
}

fn tail(text: &str) -> String {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).last().unwrap_or("sin detalle").chars().take(240).collect()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_token() -> String {
    let mut bytes = [0u8; 24];
    if let Ok(mut file) = File::open("/dev/urandom") {
        let _ = file.read_exact(&mut bytes);
    } else {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mixed = nanos ^ (pid << 64) ^ 0x9e37_79b9_7f4a_7c15;
        bytes[..16].copy_from_slice(&mixed.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn quote_exec(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw
        .chars()
        .any(|c| matches!(c, ' ' | '"' | '\'' | '\\' | '$' | '`'))
    {
        format!(
            "\"{}\"",
            raw.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('`', "\\`")
        )
    } else {
        raw.to_string()
    }
}

fn free_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("No se pudo reservar un puerto local: {e}"))?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|e| format!("No se pudo leer el puerto reservado: {e}"))
}

/// Detiene el servidor y todo su árbol (pnpm, node) mediante su grupo de procesos.
fn terminate(mut child: Child) {
    let pid = child.id() as i32;
    unsafe {
        libc::kill(-pid, libc::SIGTERM);
    }
    thread::spawn(move || {
        for _ in 0..40 {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(_) => return,
            }
        }
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = child.wait();
    });
}

fn pump_log(app: Arc<App>, stream: impl Read + Send + 'static, log: Arc<Mutex<File>>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let clean = strip_ansi(line.trim_end_matches(['\r', '\n']));
                    if let Ok(mut file) = log.lock() {
                        let _ = writeln!(file, "{clean}");
                        let _ = file.flush();
                    }
                    if let Some(url) = extract_dsh_url(&clean) {
                        if let Ok(mut state) = app.launch.lock() {
                            if state.phase() == Phase::Starting {
                                state.phase = Some(Phase::Ready);
                                state.port = url_port(&url);
                                state.url = Some(url);
                            }
                        }
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn monitor_child(app: Arc<App>) {
    thread::spawn(move || {
        let start = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(250));
            if app.exiting.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut state) = app.launch.lock() else {
                return;
            };
            let Some(child) = state.child.as_mut() else {
                return;
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    state.child = None;
                    if state.phase() == Phase::Starting {
                        state.phase = Some(Phase::Failed);
                        state.error = Some(format!(
                            "El servidor de DeepSeek Harness terminó antes de estar listo (código {}). Revisa el registro.",
                            status.code().unwrap_or(-1)
                        ));
                    } else if state.phase() == Phase::Ready {
                        state.phase = Some(Phase::Stopped);
                        state.url = None;
                    }
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    state.phase = Some(Phase::Failed);
                    state.error = Some(format!("No se pudo vigilar el servidor: {error}"));
                    return;
                }
            }
            if state.phase() == Phase::Starting && start.elapsed() > Duration::from_secs(240) {
                state.phase = Some(Phase::Failed);
                state.error = Some(
                    "DeepSeek Harness tardó más de 4 minutos en arrancar. Revisa el registro."
                        .into(),
                );
                if let Some(child) = state.child.take() {
                    terminate(child);
                }
                return;
            }
        }
    });
}

pub fn extract_dsh_url(line: &str) -> Option<String> {
    let start = line
        .find("http://127.0.0.1:")
        .or_else(|| line.find("http://localhost:"))?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '>')
        .unwrap_or(rest.len());
    let url = &rest[..end];
    if url.contains("token=") {
        Some(url.to_string())
    } else {
        None
    }
}

fn url_port(url: &str) -> Option<u16> {
    let host = url.split("://").nth(1)?.split('/').next()?;
    host.rsplit(':').next()?.parse().ok()
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn refresh_desktop_caches(paths: &Paths) {
    let applications = paths.data_dir.join("applications");
    let _ = Command::new("update-desktop-database")
        .arg(&applications)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("gtk-update-icon-cache")
        .arg("-f")
        .arg("-t")
        .arg(paths.data_dir.join("icons/hicolor"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Logs de arranque disponibles en la interfaz sin exponer el token de sesión.
pub fn sanitize_log(text: &str, token: &str) -> String {
    text.replace(token, "••••••")
}
