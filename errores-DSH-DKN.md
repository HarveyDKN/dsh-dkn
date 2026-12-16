# Errores de DSH-DKN

Incidencias detectadas en **DSH DKN**.

> **Nota de revisión (16/12/2026):** la app actual es **Rust + GTK3 + WebKitGTK 4.1**, versión 1.0.4.
> El reporte de abajo corresponde a una versión anterior con Electron; se conserva como histórico.

## Estado tras 1.0.4

| # | Hallazgo | Estado |
|---|---|---|
| 1 | Texto invertido tras desbloquear (Electron) | **Cerrado como histórico**: no se reproduce en WebKitGTK. 1.0.4 añade una guardia de foco que reafirma el campo activo al recuperar la ventana |
| 2 | «Restos de Electron» | **Falso positivo**: `hsts-storage.sqlite`, `deviceidhashsalts`, `mediakeys`, `localstorage` y `storage` son datos de WebKitGTK. No se borran; se retiró la limpieza que se había planteado |
| 3 | Compatibilidad WebKitGTK | **Matriz documentada**: [`docs/COMPATIBILIDAD-WEBKITGTK.md`](docs/COMPATIBILIDAD-WEBKITGTK.md). APIs verificadas; pruebas interactivas de dispositivo pendientes |
| 4 | Servidor DSH huérfano | **Corregido**: el hijo directo recibe `SIGTERM` con `PR_SET_PDEATHSIG` si la app muere |
| 5 | Permisos del webview | **Corregido**: solo los puertos de DSH DKN y del servidor DSH; probado en selftest |
| 6 | Repo anidado | **Corregido**: submódulo del workspace |

Documento pensado para el agente que mantiene la aplicación.

Entorno de referencia donde se detectó el reporte original:

| Dato | Valor |
|---|---|
| Compositor | niri 26.04 (Wayland) |
| Shell | Noctalia 5.4.1 (protocolo `session-lock`) |
| App | DSH-DKN (`dsh-dkn`), proceso `~/.local/share/dsh-dkn/dsh-dkn --launcher` |
| Motor | Electron (`ELECTRON_OZONE_PLATFORM_HINT=auto`) — **reporte histórico** |
| Entorno | `WAYLAND_DISPLAY=wayland-1`, `DISPLAY=:0`, `XDG_SESSION_TYPE=wayland` |
| Fecha | 2026-12-08 |

---

## [CERRADO — histórico] 1. El texto se escribe al revés tras desbloquear la sesión

> El fallo original era de Electron. En WebKitGTK no se ha reproducido; 1.0.4 incorpora una
> guardia de foco defensiva. Queda recomendada una prueba manual de bloquear/desbloquear.

### Síntoma

Tras bloquear la pantalla y volver a entrar, al escribir en un campo de texto de la app los
caracteres aparecen **en orden inverso**:

```
Se escribe:  H o l a
Se ve:       a l o H   →   "aloH"
```

Solo ocurre hasta que el usuario **hace clic manualmente** sobre el campo. Después de ese clic,
la escritura vuelve a ser normal.

### Pasos para reproducir

1. Abrir DSH-DKN y enfocar el campo de texto del chat.
2. Escribir algo y comprobar que va bien.
3. Bloquear la sesión (`Mod+Escape` con Noctalia, o desde el menú de sesión).
4. Desbloquear con la contraseña.
5. **Sin hacer clic** en el campo, escribir de nuevo.

Resultado: el texto sale invertido. Al hacer clic en el campo, se corrige.

### Comportamiento esperado

Que el campo mantenga el cursor en la posición real y la escritura siga el orden normal al
recuperar el foco, sin necesidad de un clic.

### Análisis

- Cada carácter se inserta **al principio** del contenido, no al final. Eso indica que el cliente
  cree que el cursor está en la **posición 0** (`H` → `H`; `o` se inserta antes → `oH`; `l` → `loH`…).
- Los logs de niri y de Noctalia muestran el bloqueo y desbloqueo **sin errores**: no hay
  problemas de teclado, foco ni *seat* del lado del compositor.
- El patrón es compatible con una desincronización del **text-input** de Chromium/Electron
  (`zwp_text_input_v3`) al recuperar el foco después de que la superficie de bloqueo haya tenido
  el teclado: el cliente conserva un estado de cursor *stale* y aplica las inserciones a un
  offset antiguo.

### Hipótesis a probar

1. **XWayland en lugar de Wayland nativo**: lanzar la app con `--ozone-platform=x11` (o quitar
   `ELECTRON_OZONE_PLATFORM_HINT=auto` del entorno) y repetir el bloqueo/desbloqueo.
2. **IME**: probar con `--enable-wayland-ime` y con `--disable-features=...` relacionado con
   text-input, comparando resultados.
3. **Versión de Electron/Chromium**: comprobar si el fallo existe en versiones más recientes o si
   está corregido; revisar el changelog de `zwp_text_input_v3` en Chromium.
4. **Aislar el componente**: reproducir en otra app Electron del sistema y en una app GTK (control).
   Si solo pasa en DSH-DKN, revisar el manejo de foco del `<webview>`/`BrowserView` del lanzador.

### Workaround actual

Hacer clic en el campo de texto después de desbloquear. Cualquier solución que fuerce un
`focus()`/`click` en el campo al recuperar el foco de la ventana evitaría el problema.

### Notas para el agente

- El bug **no es del compositor ni de la shell**: se descartaron ambos con logs limpios.
- Es reproducible de forma intermitente: en algunas pruebas no ocurrió, lo que sugiere una
  condición de carrera al recuperar el foco.
- Si se corrige, actualizar este documento con la causa real y la versión donde quedó arreglado.

---

## Plantilla para nuevas incidencias

```
## [ABIERTO|CERRADO] N. Título corto

### Síntoma
### Pasos para reproducir
### Comportamiento esperado
### Análisis / evidencia
### Hipótesis
### Workaround
```
