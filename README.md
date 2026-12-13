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

## Ajustes

Abre la ventana de ajustes con `⌘,` (menú **Rustle → Ajustes…**). Cada cambio se guarda al momento en archivos de texto que también puedes editar a mano; Rustle los vuelve a leer cuando regresas a la app.

| Archivo | Qué guarda |
|---|---|
| `~/.config/rustle/config.toml` | Idioma, sonido de clic, modo claro u oscuro y tema de cada modo, bloques compactos, fuente (familia, tamaño, interlineado y ligaduras), forma y parpadeo del cursor, límites de almacenamiento de sesiones y tareas, y los textos que se ocultan al guardar. |
| `~/.config/rustle/keymap.toml` | Los atajos de teclado que cambiaste. Lo que no aparece aquí usa el atajo por defecto. |
| `~/.config/rustle/themes/` | Tus temas: los que creas o duplicas en **Temas** y los que importas de Warp. |
| `~/Library/Application Support/io.github.ikennmarcucci.Rustle/state.toml` | Tamaño y posición de la ventana, la pantalla donde estaba y el ancho de la barra lateral. |

Si una línea no se puede usar, Rustle la ignora, conserva el resto del archivo y te avisa con la línea y el motivo.

**Límites:** cuando bajas un límite y eso borra sesiones o ejecuciones guardadas, Rustle te dice cuántas y cuánto espacio libera antes de hacerlo. Las sesiones abiertas o fijadas y las ejecuciones en marcha nunca se borran.

**Privacidad:** además de las claves y tokens que Rustle oculta siempre, puedes añadir textos o prefijos (terminados en `*`, como `sk_live_*`). Se ocultan en lo que se guarde desde ese momento; lo ya guardado no se reescribe. Las entradas se guardan como texto en `config.toml`, así que no escribas un secreto completo.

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
