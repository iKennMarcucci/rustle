<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/rustle-logo-dark.svg">
    <img src="assets/brand/rustle-logo-light.svg" alt="Rustle" width="320">
  </picture>
</h1>

Terminal para macOS y Windows 11 escrita 100% en Rust: minimalista, rápida, liviana y totalmente personalizable, con una experiencia de usuario inspirada en Warp.

> **Estado: en desarrollo, todavía sin versión estable.** Ya incluye la terminal con bloques de comandos, el editor de comandos con autocompletado, paneles divididos, las pestañas Sessions, Jobs, Control y Alias, y la ventana de ajustes. La primera versión estable será la 0.5.0.

## Qué será Rustle

- **Bloques de comandos:** cada comando y su salida forman un bloque que puedes seleccionar, copiar y revisar. Los que fallan se marcan en rojo.
- **Editor de comandos propio** en cada panel: resaltado de sintaxis, subrayado rojo en comandos que no existen e intellisense (comandos, alias, rutas, subcomandos y flags) que puedes activar o desactivar por terminal.
- **Paneles divididos** dentro de cada sesión.
- **Sidebar con herramientas:**
  - **Sessions:** terminales abiertas e historial de sesiones, con borrado completo y verificable del almacenamiento.
  - **Jobs:** conjuntos de comandos que se ejecutan con play, pausa y stop, con variables, programación e historial de ejecuciones.
  - **Control:** conexiones SSH guardadas, con contraseñas y passphrases protegidas en el Llavero de macOS o en el Administrador de credenciales de Windows.
  - **Alias:** gestión visual de tus alias.
- **Renderizado por GPU** sincronizado con la frecuencia de tu monitor, y 0 % de CPU en reposo.
- **Temas** oscuro y claro, con importación de temas de Warp.
- Interfaz en **inglés y español**.

## Requisitos

En macOS:

- macOS 14 Sonoma o superior.
- Mac con Apple Silicon (M1 o posterior).

En Windows, desde la versión 0.6.0:

- Windows 11 versión 24H2 o superior.
- PC con procesador x64.

## Instalación en macOS

Rustle no está notarizado por Apple, así que macOS bloquea la app cuando la descargas con el navegador. La forma recomendada de instalarla es este comando: descarga la última versión de [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases), comprueba su checksum y la copia en `/Applications` (o en `~/Applications` si no tienes permiso de escritura en `/Applications`):

```bash
curl -fsSL https://raw.githubusercontent.com/iKennMarcucci/rustle/main/packaging/install.sh | bash
```

Para instalar una versión concreta, incluidas las pre-releases, escribe su número con la `v` delante:

```bash
version=v0.5.0-rc.1
curl -fsSL "https://raw.githubusercontent.com/iKennMarcucci/rustle/$version/packaging/install.sh" | RUSTLE_VERSION="$version" bash
```

Ejecuta el mismo comando para actualizar. El instalador comprueba el checksum y que la imagen y la app estén firmadas con el certificado de Rustle; las versiones anteriores a la 0.5.0 no llevan ese certificado y no se pueden instalar con él.

Las versiones publicadas se firman con un certificado propio de Rustle (autofirmado). macOS no lo reconoce como desarrollador identificado, así que la primera apertura pide la misma aprobación que una app sin notarizar. A cambio, el Llavero reconoce cada actualización como la misma app: los secretos guardados siguen disponibles sin volver a preguntar.

### Instalación manual desde el DMG

1. Descarga `Rustle-<versión>-arm64.dmg` desde [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases), ábrelo y arrastra Rustle a Aplicaciones.
2. Abre Rustle. macOS mostrará «No se abrió "Rustle"»: pulsa **Listo**.
3. Ve a **Ajustes del Sistema → Privacidad y seguridad**, baja hasta **Seguridad** y pulsa **Abrir de todos modos** junto a «Se bloqueó Rustle para proteger tu Mac».
4. Vuelve a pulsar **Abrir de todos modos** e ingresa tu contraseña de administrador. Solo se pide la primera vez.

Si prefieres la terminal, este comando quita el bloqueo:

```bash
xattr -dr com.apple.quarantine /Applications/Rustle.app
```

## Instalación en Windows 11

> **Todavía no hay una versión estable para Windows.** El primer comando de esta sección funcionará cuando salga la 0.6.0; el segundo, cuando se publique la versión que escribas en él.

Abre PowerShell y ejecuta este comando. Descarga la última versión estable de [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases), comprueba su checksum y que esté firmada con el certificado de Rustle, y la instala solo para tu usuario, sin permisos de administrador:

```powershell
irm https://raw.githubusercontent.com/iKennMarcucci/rustle/main/packaging/windows/install.ps1 | iex
```

Para instalar una versión concreta, incluidas las pre-releases, escribe su número con la `v` delante:

```powershell
$env:RUSTLE_VERSION = 'v0.6.0-rc.1'
irm "https://raw.githubusercontent.com/iKennMarcucci/rustle/$env:RUSTLE_VERSION/packaging/windows/install.ps1" | iex
```

Para actualizar, cierra Rustle y ejecuta el mismo comando en otra terminal, como Windows PowerShell. Se conservan tus ajustes, tu historial y las opciones que elegiste.

### Instalación manual y el aviso de Windows

1. Descarga `Rustle-<versión>-windows-x64-setup.exe` desde [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases) y ábrelo.
2. Windows mostrará «Windows protegió su PC». Pulsa **Más información** y después **Ejecutar de todas formas**.
3. Elige si quieres un icono en el escritorio, añadir Rustle al PATH y la opción **Abrir en Rustle** en el menú de las carpetas (en **Mostrar más opciones**). Las tres vienen desactivadas.

El aviso aparece porque los programas de Rustle no llevan una firma de una autoridad que Windows reconozca. El comando de instalación comprueba por ti la firma propia de Rustle, que está en el archivo `.p7s` junto a cada descarga.

Si tu PC tiene activado el **Control inteligente de aplicaciones**, Windows bloquea Rustle y no ofrece una excepción. En un PC de tu empresa o universidad puede bloquearlo también su administrador: pídele permiso a esa persona.

El instalador escribe en `%LOCALAPPDATA%\Programs\Rustle`, añade Rustle al menú Inicio y a la lista de aplicaciones instaladas, y hace solo los cambios que elegiste. No cambia ningún ajuste de seguridad.

También hay un `Rustle-<versión>-windows-x64.zip` con los mismos programas, sin instalador.

## Desinstalar en macOS

Desde el menú **Rustle → Restablecer y borrar todos los datos…**, o desde la terminal, borra el historial de sesiones, los ajustes, los registros y las descargas de actualizaciones:

```bash
/Applications/Rustle.app/Contents/MacOS/rustle --purge-all-data
```

Después borra la app:

```bash
rm -rf /Applications/Rustle.app
```

## Desinstalar en Windows 11

Cierra Rustle y ve a **Configuración → Aplicaciones → Aplicaciones instaladas → Rustle → Desinstalar**. El desinstalador pregunta si quieres borrar también tu historial, tus ajustes y las contraseñas guardadas. Si respondes que no, se quedan en `%LOCALAPPDATA%\Rustle`, `%USERPROFILE%\.config\rustle` y el Administrador de credenciales, y una instalación posterior los encuentra.

## Actualizaciones

Rustle busca versiones nuevas en [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases) al abrirse y una vez al día. Es la única conexión de red que hace por su cuenta, y solo envía su número de versión.

- Cuando hay una versión nueva aparece un aviso y un botón **Actualizar** en la barra de título. Nada se descarga hasta que lo pulsas.
- Rustle descarga la imagen, comprueba su tamaño, su checksum y que esté firmada con el certificado de Rustle, y verifica de nuevo la app de dentro. Si algo no cuadra, no instala nada y lo explica.
- La actualización se instala al salir de Rustle, o al momento con **Reiniciar para actualizar**.
- En **Ajustes → Actualizaciones** puedes buscar a mano, omitir una versión, desactivar la búsqueda automática y elegir el canal: estable o preliminar. Si no eliges, una versión preliminar sigue las preliminares y una estable, las estables.
- Rustle solo se actualiza solo cuando está instalado en una carpeta donde puede escribir (por ejemplo `/Applications` o `~/Applications`). Si no puede, Ajustes muestra el motivo y el comando de instalación para hacerlo desde la terminal.

## Ajustes

Abre la ventana de ajustes con `⌘,` (menú **Rustle → Ajustes…**). Cada cambio se guarda al momento en archivos de texto que también puedes editar a mano; Rustle los vuelve a leer cuando regresas a la app.

| Archivo | Qué guarda |
|---|---|
| `~/.config/rustle/config.toml` | Idioma, sonido de clic, modo claro u oscuro y tema de cada modo, bloques compactos, fuente (familia, tamaño, interlineado y ligaduras), forma y parpadeo del cursor, límites de almacenamiento de sesiones y tareas, los textos que se ocultan al guardar, y la búsqueda de actualizaciones y su canal. |
| `~/.config/rustle/keymap.toml` | Los atajos de teclado que cambiaste. Lo que no aparece aquí usa el atajo por defecto. |
| `~/.config/rustle/themes/` | Tus temas: los que creas o duplicas en **Temas** y los que importas de Warp. |
| `~/Library/Application Support/io.github.ikennmarcucci.Rustle/state.toml` | Tamaño y posición de la ventana, la pantalla donde estaba y el ancho de la barra lateral. |
| `~/Library/Application Support/io.github.ikennmarcucci.Rustle/update.toml` | Cuándo buscó actualizaciones por última vez, la versión que omitiste y la que espera para instalarse. |

Si una línea no se puede usar, Rustle la ignora, conserva el resto del archivo y te avisa con la línea y el motivo.

**Límites:** cuando bajas un límite y eso borra sesiones o ejecuciones guardadas, Rustle te dice cuántas y cuánto espacio libera antes de hacerlo. Las sesiones abiertas o fijadas y las ejecuciones en marcha nunca se borran.

**Privacidad:** además de las claves y tokens que Rustle oculta siempre, puedes añadir textos o prefijos (terminados en `*`, como `sk_live_*`). Se ocultan en lo que se guarde desde ese momento; lo ya guardado no se reescribe. Las entradas se guardan como texto en `config.toml`, así que no escribas un secreto completo.

## Compilar desde el código fuente

### En macOS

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

### En Windows 11

Necesitas Rust estable 1.100 o superior y las herramientas de compilación de C++ de Visual Studio con el SDK de Windows. Para generar el zip y el instalador necesitas también Inno Setup 6.7.1:

```powershell
cargo xtask fetch-conpty
cargo build --release -p rustle -p rustle-helper
cargo xtask package-windows
cargo xtask release-windows
```

## Contribuir

Las ramas `main`, `develop`, `release/*` y `hotfix/*` están protegidas. Para contribuir, haz un fork, crea tu rama y abre un pull request hacia `develop`.

## Licencia

Rustle se distribuye bajo tu elección de cualquiera de estas licencias:

- MIT ([LICENSE-MIT](LICENSE-MIT))
- Apache License 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Las licencias de componentes de terceros se detallan en [NOTICE](NOTICE).
