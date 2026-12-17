# Changelog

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
