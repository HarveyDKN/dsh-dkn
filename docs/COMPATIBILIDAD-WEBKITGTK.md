# Compatibilidad WebKitGTK — 16/12/2026

App **1.0.4**, WebKitGTK 2.54.3 en Fedora 44, Wayland. Prueba de la página local de
diagnóstico: se cargó en el binario 1.0.4 y reportó las APIs disponibles y los permisos.

## Matriz

| Función | Comprobación | Estado |
|---|---|---|
| Contexto seguro | `window.isSecureContext` | ✅ |
| File API / `input[type=file]` | API y objeto presentes | ✅ API; selector nativo pendiente de prueba manual |
| Portapapeles | `navigator.clipboard.writeText` existe | ✅ API; escritura real pendiente |
| Notificaciones | `Notification` existe | ✅ API; permiso desde origen ajeno denegado (correcto); notificación real desde DSH pendiente |
| Micrófono / MediaDevices | `navigator.mediaDevices.getUserMedia` existe | ✅ API; captura real pendiente |
| WebRTC | `RTCPeerConnection` | ❌ no expuesto por este WebKitGTK (probado también con `enable-webrtc`) |
| Arrastrar y soltar | `ondrop` en elemento | ✅ API; archivos reales pendientes |
| Descargas | `download` en enlace y manejador de descarga de la app | ✅ API; descarga real pendiente |
| localStorage | escritura/lectura | ✅ |
| Foco | `document.hasFocus()` | ✅ |

La app activa `enable-media`, `enable-media-stream` y `enable-webrtc` en WebKitSettings.
`RTCPeerConnection` sigue sin aparecer; la grabación de voz por `MediaRecorder`/`getUserMedia`
puede funcionar, pero falta una prueba con micrófono real.

## Permisos

1.0.4 concede permisos solo a `http://127.0.0.1:<puerto>` o `http://localhost:<puerto>` si el
puerto es el del servidor de DSH DKN o el del servidor de DSH. En la prueba, una página en otro
puerto recibió **`notificationPermission: "denied"`**. El selftest cubre la misma regla sin
ventana.

## Datos que NO se deben borrar

`hsts-storage.sqlite`, `deviceidhashsalts`, `mediakeys`, `localstorage` y `storage` son datos de
WebKitGTK; no son restos de Electron. La app no los toca. `localstorage` escribe activamente
`http_127.0.0.1_3080.localstorage` y `storage` guarda los datos de sitio.

## Pruebas interactivas pendientes

- Bloquear/desbloquear la sesión y escribir sin clic (verificación de la guardia de foco).
- Elegir un archivo en el `<input type=file>` de DSH.
- Copiar/pegar en el chat.
- Notificación desde el propio DSH (origen permitido).
- Micrófono real con la función de voz de DSH.
- Arrastrar un archivo y descargar un archivo.
- Atajos de teclado del chat.
