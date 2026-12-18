# Changelog

## [1.4.6] - 2026-12-17

- La verificacion de dependencias usa exclusivamente el package.json del DeepSeek Harness compilado localmente; no la release remota pendiente.
- La release nueva solo se comprueba despues de descargarla, compilarla y validar la compilacion.

## [1.4.5] - 2026-12-17

- El intento de actualizacion bloquea "Iniciar/Abrir DeepSeek" si faltan dependencias de la version objetivo.
- La seccion de dependencias ya no muestra comandos ni botones de copiar; el launcher abre la terminal para instalar.
- Un solo boton "Actualizar todo" cuando falta mas de una dependencia.
- Muestra el requisito de pnpm de la release objetivo cuando esta disponible.

## [1.4.4] - 2026-12-17

- La seccion de dependencias lee `engines.node` y `packageManager` de la release objetivo de DeepSeek Harness en lugar de usar una lista fija para Node/pnpm.
- Muestra el requisito real de Node antes de actualizar; con la release 0.3.0-rc.4, Node 24.22.2 aparece como incompatible (`^24.22.3 || >=26.13.1`).

## [1.4.3] - 2026-12-17

- Las tarjetas del lanzador (actualización, compilación, Node.js y sesiones) ahora abren el instalador en la sección correspondiente.

## [1.4.2] - 2026-12-17

- Release de prueba de detección de actualizaciones.

## [1.4.1] - 2026-12-17

- El chequeo de release del lanzador y del agente DSH consulta GitHub al arrancar; ya no se queda 24 h con una versión vieja en caché.

## [1.4.0] - 2026-12-17

- "Abrir en el navegador" ahora inicia DeepSeek Harness si estaba apagado, espera la URL y abre el navegador.
- El botón de la barra de título usa el mismo flujo.

## [1.3.0] - 2026-12-17

- Chequeo de la última release de DeepSeek Harness (incluye pre-releases) y aviso en el instalador.
- Actualización del agente: git fetch/checkout de la release, verificación de dependencias, pnpm install, build y verificación de artefactos; rollback al commit anterior si falla.
- Comandos `--check-dsh` y botones Ver release / Actualizar.

## [1.2.0] - 2026-12-17

- Corregido "Abrir en el navegador": puente local que copia la cookie de sesión del webview y redirige a DSH sin reiniciar el servidor.
- Preparación para actualizar el agente DSH desde el lanzador.

## [1.1.0] - 2026-12-17

- Chequeo en segundo plano de la release del lanzador en GitHub.
- Aviso discreto de versión disponible, con `Ver release` y `Actualizar`.
- Autoactualización: descarga el AppImage, verifica SHA256, ejecuta `--install` y reinicia.
- Nueva opción `--install` sin interfaz para instalar/actualizar el ejecutable.
- `--check-launcher` y `--update-launcher` para diagnóstico sin abrir ventana.

## [1.0.4] - 2026-12-16

- Permisos de WebKitGTK limitados a los puertos de DSH DKN y de DSH.
- `PR_SET_PDEATHSIG` para el servidor DSH.
- Medios y `getUserMedia` habilitados; guardia de foco al recuperar la ventana.
- Documentación de compatibilidad con WebKitGTK y retirada de la limpieza errónea de datos
  de WebKitGTK.

## [1.0.3] - 2026-11-20

- Carpeta de datos de DSH privada y separada por `DSH_HOME`.

## [1.0.2] - 2026-11-20

- Conserva sesiones, espacios de trabajo y puerto estable de DSH.

## [1.0.1] - 2026-11-20

- Lanzador, instalador y preparación de DeepSeek Harness.
