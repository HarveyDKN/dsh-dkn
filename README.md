# DSH DKN

**Autor:** [HarveyDKN](https://github.com/HarveyDKN) · **Licencia:** MIT (ver `LICENSE`).

Lanzador de escritorio e instalador para **DeepSeek Harness**, escrito en Rust y dibujado con WebKitGTK. En lugar de abrir una pestaña del navegador, DSH DKN abre DeepSeek Harness en una ventana propia —con su icono en el lanzador de aplicaciones de Fedora— y arranca el servidor local por ti.

Desde la versión **1.0.1** también puede preparar DeepSeek Harness desde cero, y desde **1.0.2** conserva de forma explícita las sesiones, los espacios de trabajo y la carpeta de datos de DSH: clona `https://github.com/deepseek-ai/deepseek-harness`, instala sus dependencias y lo compila. Si falta algo en el sistema, DSH DKN identifica tu distribución, te muestra el comando correcto y lo abre en una terminal para que introduzcas tu contraseña de `sudo`.

El AppImage se publica en [Releases](https://github.com/HarveyDKN/dsh-dkn/releases) (no se versiona en Git) y, en el equipo donde se compila, queda en `dist/`. Es a la vez **instalador y aplicación**:

- La primera vez muestra **Instalar DSH DKN**, **Instalar DeepSeek Harness** y la lista de dependencias del sistema.
- Si DSH DKN ya está instalado, muestra **Actualizar** (cuando la versión del AppImage es distinta), **Reinstalar** y **Desinstalar**.
- La app instalada abre un *splash* con **Iniciar DeepSeek Harness** y lo carga en un webview interno.

![Lanzador de DSH DKN](assets/screenshots/launcher.png)

*Captura recortada para no mostrar rutas locales del equipo.*

> Arriba: el lanzador instalado. La ballenita de DeepSeek en rojo y negro también está disponible como SVG vectorial en [`assets/dsh-dkn.svg`](assets/dsh-dkn.svg).

## Novedades 1.3.0

- Chequeo de la última release del agente DeepSeek Harness, incluidas pre-releases.
- Aviso de versión local/disponible y botón **Actualizar DeepSeek Harness**.
- Actualización del agente con `git fetch`/checkout, verificación de dependencias, `pnpm install`,
  build y verificación de artefactos; rollback al commit anterior si falla.
- Botón **Ver release** y `--check-dsh` sin interfaz.
- Botón **Abrir en el navegador** corregido mediante puente de cookie de sesión.

## Novedades 1.1.0

- Chequeo de la release de DSH DKN en GitHub al arrancar, cacheado 24 h.
- Aviso discreto de actualización, botón **Actualizar** y enlace **Ver release**.
- Actualización automática: descarga el AppImage, verifica SHA256, instala y reinicia.
- `--install`, `--check-launcher` y `--update-launcher` para operar sin abrir la ventana.

## Novedades 1.0.4

- Permisos de WebKitGTK limitados a los puertos de DSH DKN y del servidor DSH.
- El servidor DSH recibe `SIGTERM` si la app muere de golpe (`PR_SET_PDEATHSIG`).
- Medios y `getUserMedia` habilitados para voz/audio.
- Guardia de foco al recuperar la ventana (histórico del bug de Electron en el texto).
- Se documenta la compatibilidad de WebKitGTK en [`docs/COMPATIBILIDAD-WEBKITGTK.md`](docs/COMPATIBILIDAD-WEBKITGTK.md).
- No se tocan los datos de WebKitGTK (`localstorage`, `storage`, `hsts-storage.sqlite`, etc.):
  se retiró la idea de «limpiar restos de Electron» porque era un falso positivo.

## Uso rápido

Descarga `DSH-DKN-1.4.4-x86_64.AppImage` desde [Releases](https://github.com/HarveyDKN/dsh-dkn/releases), o compílalo con las instrucciones de más abajo.

```bash
chmod +x dist/DSH-DKN-1.4.4-x86_64.AppImage
./dist/DSH-DKN-1.4.4-x86_64.AppImage
```

![Instalador de DSH DKN](assets/screenshots/installer.png)

*Captura recortada para no mostrar rutas locales del equipo.*

### Si ya tienes DeepSeek Harness compilado

1. Pulsa **Detectar** o escribe la ruta del checkout (por ejemplo `~/deepseek-harness`).
2. Pulsa **Instalar DSH DKN**.
3. Abre **DSH DKN** desde el menú de aplicaciones y pulsa **Iniciar DeepSeek Harness**.

### Si no tienes DeepSeek Harness

1. En **DeepSeek Harness local**, escribe la carpeta de destino (por defecto `~/deepseek-harness`).
2. Pulsa **Instalar DeepSeek Harness**. El proceso:
   - Comprueba la distribución y las dependencias.
   - Si falta alguna dependencia del sistema, abre una **terminal con el comando `sudo`** correcto y espera a que termine.
   - Si falta Node.js o pnpm, abre una terminal con la instalación de nvm + Node 24.
   - Ejecuta `git clone https://github.com/deepseek-ai/deepseek-harness`.
   - Ejecuta `pnpm install` y `pnpm run build`.
   - Verifica `apps/cli/src/bin.ts`, `node_modules/tsx` y `apps/web/dist`, y guarda la ruta elegida.
3. Cuando termine, pulsa **Instalar DSH DKN** para añadirlo a tu lanzador.
4. Abre **DSH DKN** y pulsa **Iniciar DeepSeek Harness**.

![DeepSeek Harness dentro del webview](assets/screenshots/dsh-webview.png)

Durante la instalación de DSH se muestra el progreso y el registro en vivo, y hay un botón **Cancelar instalación**. El clonado y la compilación se ejecutan con tu usuario; **solo la instalación de paquetes del sistema pide `sudo` en la terminal**. DSH DKN no almacena tu contraseña.

## Distribuciones y dependencias

La sección **Sistema y dependencias** muestra la distribución detectada, el gestor de paquetes y cada dependencia con su estado. Si falta una:

- Muestra el comando exacto para tu distribución.
- Ofrece **Ejecutar comando en la terminal** (abre tu emulador de terminal con el comando) y **Copiar**.
- **Recomprobar** vuelve a detectar todo; la interfaz también se actualiza sola al volver a la ventana.

Sistemas reconocidos y comandos que genera:

| Familia | Gestor | Paquetes del sistema |
|---|---|---|
| Fedora / RHEL / Rocky / AlmaLinux | `dnf` | `webkit2gtk4.1 git curl gcc-c++ make python3` |
| Debian / Ubuntu / Mint / Pop!_OS | `apt-get` | `libwebkit2gtk-4.1-0 git curl build-essential python3` |
| Arch / Manjaro | `pacman` | `webkit2gtk-4.1 git curl base-devel python` |
| openSUSE / SLES | `zypper` | `libwebkit2gtk-4_1-0 git curl gcc-c++ make python3` |

Para Node.js se usa **nvm** (instalación local, sin `sudo`): nvm + Node 24 + `npm install -g pnpm`. DSH DKN busca Node y pnpm en `PATH`, `~/.nvm`, `~/.volta` y `fnm`.

Para compilar DeepSeek Harness se respeta el `packageManager` del proyecto (`pnpm@11.28.5`) mediante **corepack**, y se usa un almacén propio en `~/.cache/dsh-dkn/pnpm-store` para no depender de la configuración global de pnpm.

### Requisitos

| Requisito | Detalle |
|---|---|
| WebKitGTK 4.1 | Motor de la ventana; el AppImage no lo incluye |
| FUSE 2 | `sudo dnf install fuse fuse-libs` para montar AppImages |
| Node.js ≥ 24.9 | Lo detecta o lo instala el flujo de DSH |
| pnpm | Se instala junto con Node si falta |
| Git, curl, compilador y make | Necesarios para clonar y compilar DSH |
| ~5 GB libres | Checkout (400 MB), `node_modules` y almacén de pnpm |
| 10–15 minutos | Primera instalación de DSH (según red y CPU) |

La ballenita es una adaptación del emblema de DeepSeek para esta herramienta personal. DSH DKN no es un producto oficial de DeepSeek.

> **Nota sobre WebKitGTK:** es el motor con el que DSH DKN dibuja su propia ventana. Si no está instalado, el AppImage no puede abrir la interfaz para ofrecer el botón de instalación; instálalo primero con el comando de tu distribución (`sudo dnf install webkit2gtk4.1`, `sudo apt install libwebkit2gtk-4.1-0`, etc.).

## Dónde se instala

DSH DKN (sin `sudo`):

```
~/.local/share/dsh-dkn/dsh-dkn              ejecutable instalado (copia del AppImage)
~/.local/share/dsh-dkn/install.json         versión y ruta de la compilación de DSH
~/.local/share/applications/dsh-dkn.desktop entrada del lanzador de aplicaciones
~/.local/share/icons/hicolor/.../dsh-dkn.*  icono (SVG y PNG 256 px)
~/.config/dsh-dkn/config.json               preferencias (ruta de DSH)
~/.local/state/dsh-dkn/logs/dsh-web.log     registro del servidor de DeepSeek Harness
~/.local/state/dsh-dkn/logs/dsh-install.log registro del clonado y la compilación
~/.cache/dsh-dkn/pnpm-store                almacén de pnpm para compilar DSH
~/.dsh                                      datos de DSH por defecto (sesiones, espacios, credenciales)
```

DeepSeek Harness se instala en la carpeta que elijas (por defecto `~/deepseek-harness`). Puedes cambiar la ruta en cualquier momento y pulsar **Detectar**.

## Sesiones, espacios de trabajo y datos de DSH

DSH DKN usa **el mismo `DSH_HOME` que DeepSeek Harness**, así que las sesiones, los espacios de trabajo y las credenciales anteriores aparecen al iniciar la app. Por defecto es `~/.dsh`, y DSH DKN lo pasa siempre de forma explícita al servidor (no depende de desde dónde se lance la app).

Precedencia al resolver la carpeta:

1. La carpeta guardada en `~/.config/dsh-dkn/config.json` (`dsh_home`), si la elegiste en la interfaz.
2. La variable de entorno `DSH_HOME`.
3. `~/.dsh`.

En el instalador, la tarjeta **Sesiones y espacios de trabajo** muestra la carpeta, permite cambiarla y abrirla. DSH DKN crea la carpeta con permisos privados (`0700`), como corresponde a un directorio con credenciales y sesiones. Nunca se borra: cambiar de carpeta solo cambia dónde se guardan los datos nuevos; cerrar, actualizar o desinstalar DSH DKN no toca ese contenido.

DSH DKN también guarda un **puerto estable** (`dsh_port`) para el servidor Web. La primera vez usa el 3080 si está libre o, si no, uno libre, y lo reutiliza en los siguientes inicios. Así el webview conserva su origen, su almacenamiento local y la última vista, mientras las sesiones y espacios siguen viviendo en `DSH_HOME`. Si ese puerto se ocupa, se elige otro y las sesiones permanecen intactas.

## Cómo funciona

```
┌──────────────────────────── DSH DKN (Rust) ────────────────────────────┐
│  GTK3 + WebKitGTK 4.1 (ventana nativa con barra de título e icono)     │
│                                                                        │
│  Servidor HTTP local 127.0.0.1:<aleatorio>  ──►  UI HTML/CSS           │
│  (token por sesión, Host validado, CSP)          · splash / instalador │
│                                                                        │
│  Detección: distribución, gestor de paquetes, Node, pnpm, git,        │
│             WebKitGTK, curl y herramientas de compilación              │
│                                                                        │
│  Instalar DSH:   terminal con sudo si faltan paquetes del sistema      │
│                  → git clone → pnpm install → pnpm run build           │
│                                                                        │
│  Iniciar DSH:    node --import tsx/esm apps/cli/src/bin.ts web         │
│                  --no-open --port N (cwd = checkout)                    │
│                  se lee la URL con token y se carga en el webview      │
└────────────────────────────────────────────────────────────────────────┘
```

- **Sin Electron.** GTK3 + el WebKitGTK del sistema.
- **Instalador real.** Copia el ejecutable, escribe el `.desktop`, instala iconos y refresca las cachés del escritorio.
- **Dependencias guiadas.** Comandos específicos por distribución, apertura en terminal y comprobación periódica.
- **Proceso controlado.** El servidor de DSH y la compilación corren en grupos de procesos propios y se detienen al cerrar DSH DKN o al cancelar.
- **Seguridad.** Interfaz local con token por sesión, validación de `Host`, CSP estricta y comandos generados en el servidor (la UI nunca envía comandos arbitrarios).

## Compilar desde el código

```bash
sudo dnf install rust cargo webkit2gtk4.1-devel gtk3-devel squashfs-tools curl
cd Aplicación_DSH_DKN
cargo build --release
./scripts/package-appimage.sh
```

El AppImage se genera en `dist/`; `dist/SHA256SUMS` permite comprobar la descarga con `sha256sum -c`. Si compilas en un entorno sin los paquetes `-devel` y con un *sysroot* local de RPM, exporta antes `PKG_CONFIG_SYSROOT_DIR`, `PKG_CONFIG_LIBDIR` y `CARGO_HOME`/`CARGO_TARGET_DIR` (así se construyó el binario entregado).

### Otros comandos útiles

```bash
cargo run --release -- --launcher        # lanzador sin instalar
cargo run --release -- --installer       # instalador sin instalar
cargo run --release -- --serve-only      # sirve la UI y no abre ventana
cargo run --release -- --selftest        # hasta 22 comprobaciones en un directorio temporal
./dist/DSH-DKN-1.4.4-x86_64.AppImage --appimage-extract-and-run   # si no quieres FUSE
```

## Estructura

```
Aplicación_DSH_DKN/
├── Cargo.toml
├── Cargo.lock
├── src/
│   ├── main.rs        ventana GTK, barra de título, webview y capturas de depuración
│   ├── app.rs         rutas XDG, detección, instalación y arranque de DSH
│   ├── system.rs      distribución, dependencias, comandos y apertura de terminal
│   ├── dsh_install.rs clonado, pnpm install, compilación y registro de DSH
│   ├── server.rs      servidor HTTP local + API autenticada
│   └── selftest.rs    comprobaciones sin ventana (incluye flujo simulado)
├── assets/
│   ├── ui.html        interfaz (HTML + CSS + JS sin dependencias)
│   ├── dsh-dkn.svg    logotipo de la ballenita en rojo y negro
│   ├── dsh-dkn-*.png  iconos para el lanzador y la ventana
│   └── screenshots/   capturas reales de la app
├── packaging/         AppRun y .desktop del AppImage
├── scripts/            empaquetado del AppImage
└── dist/               AppImage resultante y su SHA-256
```

## Solución de problemas

- **Compatibilidad con WebKitGTK**: consulta [`docs/COMPATIBILIDAD-WEBKITGTK.md`](docs/COMPATIBILIDAD-WEBKITGTK.md).
- **Faltan dependencias**: usa los botones de la sección **Sistema y dependencias**; los comandos con `sudo` se ejecutan en una terminal. Después pulsa **Recomprobar**.
- **No se abre ninguna terminal**: instala un emulador compatible (`ptyxis`, `gnome-terminal`, `konsole`, `xfce4-terminal`, `alacritty`, `kitty`, `foot`, `wezterm`, `xterm`…) o copia el comando con el botón **Copiar**.
- **La instalación de DSH falla**: revisa el registro de la propia ventana o `~/.local/state/dsh-dkn/logs/dsh-install.log`; los errores de red, permisos o compilación aparecen ahí.
- **Node instalado pero no aparece**: pulsa **Recomprobar**; DSH DKN vuelve a buscar en `~/.nvm`, `~/.volta` y `fnm`.
- **No veo mis sesiones o espacios anteriores**: comprueba en **Sesiones y espacios de trabajo** que la carpeta es la misma que usaba tu DSH (por defecto `~/.dsh`). Cámbiala, pulsa **Usar esta carpeta** y vuelve a iniciar DSH.
- **El puerto cambia entre inicios**: solo ocurre si el puerto guardado está ocupado; DSH elige otro libre y lo guarda. Las sesiones y espacios no se pierden.
- **No arranca el servidor**: revisa `~/.local/state/dsh-dkn/logs/dsh-web.log` o el botón **Ver** del registro.
- **El AppImage no se abre**: instala `fuse` y `fuse-libs`, o ejecútalo con `--appimage-extract-and-run`.
- **No aparece el icono en el menú**: cierra y vuelve a abrir el menú de actividades; el instalador ejecuta `update-desktop-database` y `gtk-update-icon-cache` cuando están disponibles.

## Autor y licencia

- Autor: [HarveyDKN](https://github.com/HarveyDKN)
- Licencia: MIT; texto completo en [LICENSE](LICENSE).
- DSH DKN no es un producto oficial de DeepSeek.
