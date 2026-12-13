# Rustle

Terminal para macOS escrita 100% en Rust: minimalista, rápida, liviana y totalmente personalizable, con una experiencia de usuario inspirada en Warp.

> **Estado: en desarrollo temprano (fase 0).** Todavía no hay una versión utilizable.

## Qué será Rustle

- **Bloques de comandos:** cada comando y su salida forman un bloque que puedes seleccionar, copiar y revisar. Los que fallan se marcan en rojo.
- **Editor de comandos propio** en cada panel: resaltado de sintaxis, subrayado rojo en comandos que no existen e intellisense (comandos, alias, rutas, subcomandos y flags) que puedes activar o desactivar por terminal.
- **Paneles divididos** dentro de cada sesión.
- **Sidebar con herramientas:**
  - **Sessions:** terminales abiertas e historial de sesiones, con borrado completo y verificable del almacenamiento.
  - **Jobs:** conjuntos de comandos que se ejecutan con play, pausa y stop, con variables, programación e historial de ejecuciones.
  - **Control:** conexiones SSH guardadas, con contraseñas y passphrases protegidas en el Llavero de macOS.
  - **Alias:** gestión visual de tus alias.
- **Renderizado por GPU** sincronizado con la frecuencia de tu monitor, y 0 % de CPU en reposo.
- **Temas** oscuro y claro, con importación de temas de Warp.
- Interfaz en **inglés y español**.

## Requisitos

- macOS 14 Sonoma o superior.
- Mac con Apple Silicon (M1 o posterior).

## Instalación

Aún no hay versiones publicadas. Cuando existan estarán en [GitHub Releases](https://github.com/iKennMarcucci/rustle-macos/releases).

Rustle no está notarizado por Apple. Las instrucciones de instalación se publicarán con la primera pre-release.

Las versiones publicadas se firman con un certificado propio de Rustle (autofirmado). macOS no lo reconoce como desarrollador identificado, así que la primera apertura pide la misma aprobación que una app sin notarizar. A cambio, el Llavero reconoce cada actualización como la misma app: los secretos guardados siguen disponibles sin volver a preguntar.

## Compilar desde el código fuente

Necesitas Rust estable 1.100 o superior y Xcode con el componente Metal Toolchain:

```bash
xcodebuild -downloadComponent MetalToolchain
```

```bash
cargo run -p rustle
```

Para generar el `.app` y el DMG:

```bash
cargo xtask dmg
```

Sin más configuración, el `.app` se firma ad hoc y el Llavero trata cada compilación como una app distinta, así que vuelve a pedir acceso a los secretos guardados. Para firmar con un certificado de firma de código que tengas en tu Llavero, indica su nombre:

```bash
RUSTLE_SIGN_IDENTITY="Rustle Code Signing" cargo xtask dmg
```

## Contribuir

Las ramas `main`, `develop`, `release/*` y `hotfix/*` están protegidas. Para contribuir, haz un fork, crea tu rama y abre un pull request hacia `develop`.

## Licencia

Rustle se distribuye bajo tu elección de cualquiera de estas licencias:

- MIT ([LICENSE-MIT](LICENSE-MIT))
- Apache License 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Las licencias de componentes de terceros se detallan en [NOTICE](NOTICE).
