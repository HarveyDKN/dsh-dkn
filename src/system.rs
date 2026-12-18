//! Detección de la distribución y de las dependencias del sistema, generación de
//! comandos de instalación y apertura de esos comandos en una terminal.

use crate::app::NodeStatus;
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NVM_VERSION: &str = "v0.40.3";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Fedora,
    Debian,
    Arch,
    Suse,
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
pub struct Distro {
    pub id: String,
    pub name: String,
    pub version: String,
    pub family: Family,
    pub package_manager: Option<String>,
}

impl Distro {
    pub fn detect() -> Self {
        let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
        let mut id = String::new();
        let mut name = String::new();
        let mut pretty = String::new();
        let mut version = String::new();
        let mut like = String::new();
        for line in release.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches('"').to_string();
            match key {
                "ID" => id = value,
                "NAME" => name = value,
                "PRETTY_NAME" => pretty = value,
                "VERSION_ID" => version = value,
                "ID_LIKE" => like = value,
                _ => {}
            }
        }
        if pretty.is_empty() {
            pretty = format!("{} {}", name, version).trim().to_string();
        }
        if pretty.is_empty() {
            pretty = "Distribución desconocida".into();
        }
        let family = classify(&id, &like);
        let package_manager = package_manager_for(family).map(str::to_string);
        Self {
            id,
            name: pretty,
            version,
            family,
            package_manager,
        }
    }

    pub fn system_packages(&self) -> Option<[&'static str; 4]> {
        match self.family {
            Family::Fedora => Some(["webkit2gtk4.1", "git", "curl", "gcc-c++, make, python3"]),
            Family::Debian => Some([
                "libwebkit2gtk-4.1-0",
                "git",
                "curl",
                "build-essential, python3",
            ]),
            Family::Arch => Some(["webkit2gtk-4.1", "git", "curl", "base-devel, python"]),
            Family::Suse => Some([
                "libwebkit2gtk-4_1-0",
                "git",
                "curl",
                "gcc-c++, make, python3",
            ]),
            Family::Unknown => None,
        }
    }

    fn install_command(&self, packages: &[&str]) -> Option<String> {
        let manager = self.package_manager.as_deref()?;
        if find_bin(manager).is_none() {
            return None;
        }
        let joined = packages
            .iter()
            .flat_map(|packages| packages.split(','))
            .map(str::trim)
            .filter(|package| !package.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if joined.is_empty() {
            return None;
        }
        Some(match self.family {
            Family::Fedora => format!("sudo dnf install -y {joined}"),
            Family::Debian => {
                format!("sudo apt-get update && sudo apt-get install -y {joined}")
            }
            Family::Arch => format!("sudo pacman -Syu --needed --noconfirm {joined}"),
            Family::Suse => format!("sudo zypper --non-interactive install {joined}"),
            Family::Unknown => return None,
        })
    }

    pub fn package_command(&self, packages: &[&str]) -> Option<String> {
        self.install_command(packages)
    }

    pub fn system_command(&self) -> Option<String> {
        let packages = self.system_packages()?;
        self.install_command(&packages)
    }

    pub fn node_command(&self) -> Option<String> {
        if find_bin("curl").is_none() {
            return None;
        }
        Some(format!(
            "curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/{NVM_VERSION}/install.sh | bash\n\
             export NVM_DIR=\"$HOME/.nvm\"\n\
             . \"$NVM_DIR/nvm.sh\"\n\
             nvm install 24\n\
             nvm alias default 24\n\
             npm install -g pnpm"
        ))
    }

    pub fn pnpm_command(&self, node_path: Option<&Path>) -> String {
        let local = node_path
            .map(|path| {
                path.to_string_lossy()
                    .starts_with(&std::env::var("HOME").unwrap_or_default())
            })
            .unwrap_or(true);
        if local {
            "npm install -g pnpm".into()
        } else {
            "sudo npm install -g pnpm".into()
        }
    }
}

fn classify(id: &str, like: &str) -> Family {
    let all = format!("{id} {like}").to_lowercase();
    if all.contains("fedora")
        || all.contains("rhel")
        || all.contains("centos")
        || all.contains("rocky")
        || all.contains("almalinux")
    {
        Family::Fedora
    } else if all.contains("debian") || all.contains("ubuntu") {
        Family::Debian
    } else if all.contains("arch") || all.contains("manjaro") {
        Family::Arch
    } else if all.contains("suse") || all.contains("opensuse") {
        Family::Suse
    } else {
        Family::Unknown
    }
}

fn package_manager_for(family: Family) -> Option<&'static str> {
    match family {
        Family::Fedora => Some("dnf"),
        Family::Debian => Some("apt-get"),
        Family::Arch => Some("pacman"),
        Family::Suse => Some("zypper"),
        Family::Unknown => None,
    }
}

pub fn find_bin(name: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = directory.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    for directory in ["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        let candidate = Path::new(directory).join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn is_local_path(path: &Path) -> bool {
    path.to_string_lossy()
        .starts_with(&std::env::var("HOME").unwrap_or_default())
}

/// pnpm instalado en `PATH`, nvm, fnm, Volta o el almacén de pnpm.
pub fn find_pnpm(home: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            candidates.push(directory.join("pnpm"));
        }
    }
    for base in [
        home.join(".nvm/versions/node"),
        home.join(".local/share/fnm/node-versions"),
    ] {
        if let Ok(entries) = fs::read_dir(&base) {
            let mut versions: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
            versions.sort();
            versions.reverse();
            for version in versions {
                candidates.push(version.join("bin/pnpm"));
                candidates.push(version.join("installation/bin/pnpm"));
            }
        }
    }
    candidates.push(home.join(".volta/bin/pnpm"));
    candidates.push(home.join(".local/share/pnpm/pnpm"));
    candidates.push(home.join(".npm-global/bin/pnpm"));
    candidates.push(PathBuf::from("/usr/local/bin/pnpm"));
    candidates.push(PathBuf::from("/usr/bin/pnpm"));
    candidates.into_iter().find(|path| is_executable(path))
}

pub fn find_corepack(home: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            candidates.push(directory.join("corepack"));
        }
    }
    if let Ok(entries) = fs::read_dir(home.join(".nvm/versions/node")) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        versions.sort();
        versions.reverse();
        for version in versions {
            candidates.push(version.join("bin/corepack"));
        }
    }
    candidates.push(PathBuf::from("/usr/local/bin/corepack"));
    candidates.push(PathBuf::from("/usr/bin/corepack"));
    candidates.into_iter().find(|path| is_executable(path))
}

pub fn check_webkit() -> bool {
    let names = [
        "libwebkit2gtk-4.1.so.0",
        "libwebkit2gtk-4.1.so",
        "libwebkit2gtk-4.0.so.37",
    ];
    let directories = [
        "/usr/lib64",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib",
        "/usr/local/lib",
    ];
    for directory in directories {
        for name in names {
            if Path::new(directory).join(name).exists() {
                return true;
            }
        }
    }
    if let Ok(output) = Command::new("ldconfig")
        .arg("-p")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if String::from_utf8_lossy(&output.stdout).contains("libwebkit2gtk-4.1.so") {
            return true;
        }
    }
    false
}

fn build_tools_missing() -> Vec<&'static str> {
    ["cc", "make", "python3"]
        .into_iter()
        .filter(|tool| find_bin(tool).is_none())
        .collect()
}

#[derive(Clone, Serialize)]
pub struct Dependency {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub detail: String,
    pub command: Option<String>,
    pub sudo: bool,
}

#[derive(Clone, Serialize)]
pub struct SystemStatus {
    pub distro: String,
    pub distro_id: String,
    pub family: Family,
    pub package_manager: Option<String>,
    pub dependencies: Vec<Dependency>,
    pub system_command: Option<String>,
}

pub fn build(distro: &Distro, node: &NodeStatus, home: &Path, node_requirement: &str, package_manager: Option<&str>) -> SystemStatus {
    let webkit = check_webkit();
    let git = find_bin("git");
    let curl = find_bin("curl");
    let missing_tools = build_tools_missing();
    let pnpm = find_pnpm(home);
    let corepack = find_corepack(home);
    let pnpm_ok = pnpm.is_some() || corepack.is_some();

    let webkit_command = distro
        .system_packages()
        .and_then(|packages| distro.package_command(&[packages[0]]));
    let git_command = distro.package_command(&["git"]);
    let curl_command = distro.package_command(&["curl"]);
    let build_packages: Vec<&str> = match distro.family {
        Family::Debian => vec!["build-essential", "python3"],
        Family::Arch => vec!["base-devel", "python"],
        _ => vec!["gcc-c++", "make", "python3"],
    };
    let build_command = distro.package_command(&build_packages);

    let node_detail = node
        .version
        .as_ref()
        .map(|version| format!("{version} · {}", node.path.clone().unwrap_or_default()))
        .unwrap_or_else(|| node.message.clone());
    let pnpm_required = package_manager
        .and_then(|value| value.strip_prefix("pnpm@"))
        .map(|version| format!(" · release pide pnpm@{version}"))
        .unwrap_or_default();
    let pnpm_detail = match (&pnpm, &corepack) {
        (Some(path), _) => format!("{}{}", path.to_string_lossy(), pnpm_required),
        (None, Some(_)) => format!("Disponible mediante corepack{pnpm_required}"),
        (None, None) if !node.ok => "Se instalará junto con Node.js".into(),
        (None, None) => format!("No se encontró pnpm{pnpm_required}"),
    };

    let dependencies = vec![
        Dependency {
            id: "node".into(),
            label: format!("Node.js {node_requirement}"),
            ok: node.ok,
            detail: node_detail,
            command: if node.ok { None } else { distro.node_command() },
            sudo: false,
        },
        Dependency {
            id: "pnpm".into(),
            label: "pnpm".into(),
            ok: pnpm_ok,
            detail: pnpm_detail,
            command: if pnpm_ok {
                None
            } else if node.ok {
                Some(distro.pnpm_command(node.path.as_deref().map(Path::new)))
            } else {
                distro.node_command()
            },
            sudo: node
                .path
                .as_deref()
                .map(|path| !is_local_path(Path::new(path)))
                .unwrap_or(false),
        },
        Dependency {
            id: "webkit".into(),
            label: "WebKitGTK 4.1".into(),
            ok: webkit,
            detail: if webkit {
                "Motor de la ventana de DSH DKN".into()
            } else {
                "No se encontró libwebkit2gtk-4.1".into()
            },
            command: if webkit { None } else { webkit_command },
            sudo: true,
        },
        Dependency {
            id: "git".into(),
            label: "Git".into(),
            ok: git.is_some(),
            detail: git
                .as_ref()
                .map(|path| path.to_string_lossy().to_string())
                .unwrap_or_else(|| "No se encontró git".into()),
            command: if git.is_some() { None } else { git_command },
            sudo: true,
        },
        Dependency {
            id: "curl".into(),
            label: "curl".into(),
            ok: curl.is_some(),
            detail: curl
                .as_ref()
                .map(|path| path.to_string_lossy().to_string())
                .unwrap_or_else(|| "No se encontró curl".into()),
            command: if curl.is_some() { None } else { curl_command },
            sudo: true,
        },
        Dependency {
            id: "build".into(),
            label: "Herramientas de compilación".into(),
            ok: missing_tools.is_empty(),
            detail: if missing_tools.is_empty() {
                "gcc, make y python3 disponibles".into()
            } else {
                format!("Falta: {}", missing_tools.join(", "))
            },
            command: if missing_tools.is_empty() {
                None
            } else {
                build_command
            },
            sudo: true,
        },
    ];

    SystemStatus {
        distro: distro.name.clone(),
        distro_id: distro.id.clone(),
        family: distro.family,
        package_manager: distro.package_manager.clone(),
        dependencies,
        system_command: distro.system_command(),
    }
}

pub fn all_ok(status: &SystemStatus, ids: &[&str]) -> bool {
    ids.iter().all(|id| {
        status
            .dependencies
            .iter()
            .any(|dependency| dependency.id == *id && dependency.ok)
    })
}

#[derive(Clone, Copy)]
enum TerminalMode {
    DashDash,
    DashE,
    DashX,
    Direct,
    Wezterm,
    Xterm,
}

const TERMINALS: &[(&str, TerminalMode)] = &[
    ("ptyxis", TerminalMode::DashDash),
    ("gnome-terminal", TerminalMode::DashDash),
    ("kgx", TerminalMode::DashDash),
    ("konsole", TerminalMode::DashE),
    ("xfce4-terminal", TerminalMode::DashX),
    ("mate-terminal", TerminalMode::DashX),
    ("tilix", TerminalMode::DashE),
    ("terminator", TerminalMode::DashX),
    ("alacritty", TerminalMode::DashE),
    ("kitty", TerminalMode::Direct),
    ("foot", TerminalMode::Direct),
    ("wezterm", TerminalMode::Wezterm),
    ("xterm", TerminalMode::Xterm),
    ("urxvt", TerminalMode::Xterm),
    ("st", TerminalMode::DashE),
];

/// Abre una terminal con el comando indicado y deja la ventana abierta.
pub fn open_terminal(command: &str) -> Result<String, String> {
    let script_path = write_script(command)?;
    for (terminal, mode) in TERMINALS {
        let Some(program) = find_bin(terminal) else {
            continue;
        };
        let mut process = Command::new(&program);
        match mode {
            TerminalMode::DashDash => {
                process.arg("--").arg(&script_path);
            }
            TerminalMode::DashE => {
                process.arg("-e").arg(&script_path);
            }
            TerminalMode::DashX => {
                if *terminal == "xfce4-terminal" {
                    process.arg("--disable-server").arg("--hold");
                }
                process.arg("-x").arg(&script_path);
            }
            TerminalMode::Direct => {
                process.arg(&script_path);
            }
            TerminalMode::Wezterm => {
                process.arg("start").arg("--").arg(&script_path);
            }
            TerminalMode::Xterm => {
                process.arg("-hold").arg("-e").arg(&script_path);
            }
        }
        process
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // La terminal debe sobrevivir al cierre de DSH DKN.
        unsafe {
            process.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        match process.spawn() {
            Ok(_) => return Ok((*terminal).to_string()),
            Err(_) => continue,
        }
    }
    let _ = fs::remove_file(&script_path);
    Err("No se encontró un emulador de terminal compatible.".into())
}

fn write_script(command: &str) -> Result<PathBuf, String> {
    let directory = std::env::temp_dir();
    let nanosecond = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or(0);
    let script = format!(
        "#!/usr/bin/env bash\n\
         trap 'rm -f -- \"$0\"' EXIT\n\
         {command}\n\
         status=$?\n\
         printf '\\n[DSH DKN] Comando terminado con código %s.\\n' \"$status\"\n\
         printf 'Pulsa Enter para cerrar esta ventana…'\n\
         read -r _\n"
    );
    for attempt in 0..16 {
        let path = directory.join(format!(
            "dsh-dkn-{}-{nanosecond}-{attempt}.sh",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(script.as_bytes()).map_err(|error| {
                    format!(
                        "No se pudo escribir el script de la terminal en {}: {error}",
                        path.display()
                    )
                })?;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "No se pudo preparar el script de la terminal en {}: {error}",
                    path.display()
                ))
            }
        }
    }
    Err("No se pudo preparar el script de la terminal.".into())
}
