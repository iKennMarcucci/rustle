<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/rustle-logo-dark.svg">
    <img src="assets/brand/rustle-logo-light.svg" alt="Rustle" width="320">
  </picture>
</h1>

Terminal para macOS y Windows 11 escrita en Rust: minimalista, rápida, liviana y personalizable, con una experiencia inspirada en Warp.

> **La versión 0.6.0 es la primera para Windows 11.** Si algo falla, cuéntalo en [Issues](https://github.com/iKennMarcucci/rustle/issues).

## Qué hace Rustle

- **Bloques de comandos:** cada comando y su salida forman un bloque que puedes seleccionar, copiar y revisar. Los que fallan se marcan en rojo.
- **Editor de comandos propio:** colorea lo que escribes, subraya en rojo los comandos que no existen y sugiere comandos, alias, rutas y opciones. Puedes apagar las sugerencias en cada terminal.
- **Paneles divididos** dentro de cada sesión.
- **Barra lateral con cuatro pestañas:**
  - **Sesiones:** las terminales abiertas y el historial, que puedes borrar cuando quieras.
  - **Tareas:** grupos de comandos que puedes ejecutar, pausar, detener y programar. Las tareas programadas solo se ejecutan con Rustle abierto y el equipo sin suspender.
  - **Control:** tus hosts SSH. Si guardas sus contraseñas, quedan en el Llavero de macOS o en el Administrador de credenciales de Windows.
  - **Alias:** tus atajos para comandos largos.
- **Dibujo con la tarjeta gráfica**, al ritmo de tu monitor y casi sin gastar procesador en reposo.
- **Temas** oscuro y claro. También puedes importar temas de Warp.
- Interfaz en **inglés y español**.

## Requisitos

En macOS:

- macOS 14 Sonoma o superior.
- Mac con Apple Silicon (M1 o posterior).
- Los bloques y el editor funcionan si tu shell de inicio de sesión es zsh (el de macOS) o bash. Con otro, como fish, la sesión es una terminal sencilla.

En Windows, desde la versión 0.6.0:

- Windows 11 versión 24H2 o superior. Para ver la tuya, pulsa la tecla Windows, escribe `winver` y pulsa Enter.
- PC con procesador x64 (Intel o AMD). Los PC con procesador ARM no son compatibles.
- Rustle usa los shells que ya tienes. Windows PowerShell 5.1 y Símbolo del sistema vienen con Windows; PowerShell 7 y Git Bash se instalan aparte. Git Bash viene con [Git para Windows](https://git-scm.com/downloads/win). El bash de WSL no aparece en la lista. La flecha junto a **+** abre una sesión con otro shell, y el predeterminado se elige en **Ajustes → General**.

## Instalación en macOS

Rustle no está notarizado por Apple, así que macOS bloquea la app cuando la descargas con el navegador. La forma recomendada de instalarla es este comando: descarga la última versión de [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases), comprueba su checksum y la copia en `/Applications` (o en `~/Applications` si no tienes permiso de escritura en `/Applications`):

```bash
curl -fsSL https://raw.githubusercontent.com/iKennMarcucci/rustle/main/packaging/install.sh | bash
```

Para instalar una versión concreta, incluidas las pre-releases, cambia `v0.6.0` por su número, con la `v` delante:

```bash
version=v0.6.0
curl -fsSL "https://raw.githubusercontent.com/iKennMarcucci/rustle/$version/packaging/install.sh" | RUSTLE_VERSION="$version" bash
```

Ejecuta el mismo comando para actualizar. El instalador comprueba el checksum y que la imagen y la app estén firmadas con el certificado de Rustle; las versiones anteriores a la 0.5.0 no llevan ese certificado y no se pueden instalar con él.

Las versiones publicadas se firman con un certificado propio de Rustle (autofirmado). macOS no lo reconoce como desarrollador identificado, así que la primera apertura pide la misma aprobación que una app sin notarizar. A cambio, el Llavero reconoce cada actualización como la misma app: los secretos guardados siguen disponibles sin volver a preguntar.

### Instalación manual desde el DMG

1. Descarga `Rustle-<versión>-arm64.dmg` desde [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases), ábrelo y arrastra Rustle a Aplicaciones.
2. Abre Rustle. macOS mostrará «No se abrió "Rustle"»: pulsa **Listo**.
3. Ve a **Configuración del Sistema → Privacidad y seguridad** (en el español de España, **Ajustes del Sistema**), baja hasta **Seguridad** y pulsa **Abrir de todos modos** (en España, **Abrir igualmente**) junto a «Se bloqueó Rustle para proteger tu Mac».
4. Vuelve a pulsar el mismo botón e ingresa tu contraseña de administrador. Solo se pide la primera vez.

Si prefieres la terminal, este comando quita el bloqueo:

```bash
xattr -dr com.apple.quarantine /Applications/Rustle.app
```

## Instalación en Windows 11

Abre PowerShell y ejecuta este comando. Descarga la última versión estable de [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases), comprueba su checksum y que esté firmada con el certificado de Rustle, y la instala solo para tu usuario, sin permisos de administrador:

```powershell
irm https://raw.githubusercontent.com/iKennMarcucci/rustle/main/packaging/windows/install.ps1 | iex
```

Para instalar una versión concreta, incluidas las pre-releases, cambia `v0.6.0` por su número, con la `v` delante:

```powershell
$env:RUSTLE_VERSION = 'v0.6.0'
irm "https://raw.githubusercontent.com/iKennMarcucci/rustle/$env:RUSTLE_VERSION/packaging/windows/install.ps1" | iex
```

Para actualizar, cierra Rustle y ejecuta el mismo comando en otra terminal, como Windows PowerShell. Se conservan tus ajustes, tu historial y las opciones que elegiste.

El comando no ofrece el icono en el escritorio, el PATH ni **Abrir en Rustle**. Si quieres esas opciones, usa el instalador.

### Instalación manual y el aviso de Windows

1. Descarga `Rustle-<versión>-windows-x64-setup.exe` desde [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases) y ábrelo.
2. Windows mostrará «Windows protegió su PC». Pulsa **Más información** y después **Ejecutar de todas formas**.
3. Elige si quieres un icono en el escritorio, añadir Rustle al PATH y la opción **Abrir en Rustle** en el menú de las carpetas (en **Mostrar más opciones**). Las tres vienen desactivadas.

El aviso aparece porque los programas de Rustle no llevan una firma de una autoridad que Windows reconozca. El comando de instalación comprueba por ti la firma propia de Rustle, que está en el archivo `.p7s` junto a cada descarga.

Si tu PC tiene activado el **Control inteligente de aplicaciones** (en inglés, *Smart App Control*), Windows puede bloquear Rustle sin ofrecer una excepción, también si lo instalas con el comando. En un PC de tu empresa o universidad puede bloquearlo también su administrador: pídele permiso a esa persona.

El instalador escribe en `%LOCALAPPDATA%\Programs\Rustle`, añade Rustle al menú Inicio y a la lista de aplicaciones instaladas, y hace solo los cambios que elegiste. No cambia ningún ajuste de seguridad.

También hay un `Rustle-<versión>-windows-x64.zip` con los mismos programas, sin instalador. Descomprímelo entero en una carpeta tuya y abre `rustle.exe` desde ahí; Windows puede mostrar el mismo aviso. No lo saques de su carpeta: sin la carpeta `conpty` que está a su lado, las sesiones no tienen bloques.

## Desinstalar en macOS

Con el menú **Rustle → Restablecer y borrar todos los datos…** o con el comando de abajo se borran el historial, las tareas, los hosts SSH con sus contraseñas guardadas, los alias, los ajustes, los temas, los registros y las descargas de actualizaciones. También se quita la línea que Rustle añadió a los archivos de inicio de tu shell. No se puede deshacer, aunque macOS puede conservar copias locales de Time Machine hasta unas 24 horas. Si usas el comando, cierra Rustle antes:

```bash
/Applications/Rustle.app/Contents/MacOS/rustle --purge-all-data
```

Después borra la app:

```bash
rm -rf /Applications/Rustle.app
```

Si Rustle está en `~/Applications`, cambia la ruta en los dos comandos.

## Desinstalar en Windows 11

Cierra Rustle y ve a **Configuración → Aplicaciones → Aplicaciones instaladas → Rustle → Desinstalar**. El desinstalador pregunta si quieres borrar también tus datos:

- **Sí:** se borran el historial, las tareas, los hosts SSH, los alias, los ajustes, los temas, los registros y las contraseñas guardadas. No se puede deshacer.
- **No:** se quedan en `%LOCALAPPDATA%\Rustle`, `%USERPROFILE%\.config\rustle` y el Administrador de credenciales, y una instalación posterior los encuentra.

Si compartes la carpeta `.config\rustle` con un Mac, haz una copia antes de borrar tus datos: se borra entera.

Si activaste tus alias en otras terminales, el desinstalador no quita la línea que Rustle añadió a tus perfiles. Si borras tus datos, esa línea ya no hace nada; si los conservas, sigue cargando tus alias. Para quitarla, antes de desinstalar abre la pestaña **Alias**, pulsa **Configurar…** junto a **Otras terminales**, desactiva los archivos y pulsa **Aplicar**.

Windows puede conservar puntos de restauración que aún contengan tus datos, normalmente unos 3 días y hasta 60 días con Restaurar sistema.

Si usas el zip, abre el menú de Rustle, elige **Restablecer y borrar todos los datos…**, que también quita esa línea, y después borra la carpeta.

## Actualizaciones

Rustle busca versiones nuevas en [GitHub Releases](https://github.com/iKennMarcucci/rustle/releases) al abrirse y una vez al día, y solo envía su número de versión. Las sugerencias del editor pueden usar programas que ya tienes, como `gh`, `kubectl`, `docker` o `curl`, y esos programas pueden conectarse a internet mientras escribes.

- Cuando hay una versión nueva aparece un aviso y un botón **Actualizar** en la barra de título. Nada se descarga hasta que lo pulsas.
- Rustle comprueba el tamaño y el checksum de la descarga, y que esté firmada con el certificado de Rustle. Si algo no cuadra, no instala nada y lo explica.
- La actualización se instala al salir de Rustle, o al momento con **Reiniciar para actualizar**.
- En **Ajustes → Actualizaciones** puedes buscar a mano, omitir una versión, desactivar la búsqueda automática y elegir el canal: estable o preliminar. Si no eliges, una versión preliminar sigue las preliminares y una estable, las estables.
- Para actualizarse, Rustle necesita poder escribir en la carpeta donde está instalado, como `/Applications` o `~/Applications` en macOS y la carpeta del instalador en Windows. Si no puede actualizarse, Ajustes muestra el motivo y un comando para hacerlo desde una terminal.

## Ajustes

Abre los ajustes con `⌘,` en macOS (menú **Rustle → Ajustes…**) o con `Ctrl+,` en Windows (botón de menú, a la izquierda de la barra de título). Cada cambio se guarda al momento en archivos de texto que también puedes editar a mano; Rustle los vuelve a leer cuando regresas a la app.

La carpeta de ajustes es `~/.config/rustle` en macOS y `%USERPROFILE%\.config\rustle` en Windows:

| Archivo | Qué guarda |
|---|---|
| `config.toml` | Idioma, sonido de clic, modo claro u oscuro y tema de cada modo, bloques, fuente, cursor, límites de almacenamiento, los textos que se ocultan al guardar, y la búsqueda de actualizaciones y su canal. En Windows, también el shell de las sesiones nuevas. |
| `keymap.toml` en macOS, `keymap.windows.toml` en Windows | Los atajos de teclado que cambiaste. Lo que no aparece aquí usa el atajo por defecto. |
| `aliases.sh` en macOS, `aliases.toml` en Windows | Tus alias. |
| `themes/` | Tus temas: los que creas o duplicas en **Temas** y los que importas de Warp. |

El historial, las tareas y los hosts SSH están en `~/Library/Application Support/io.github.ikennmarcucci.Rustle` (macOS) o en `%LOCALAPPDATA%\Rustle` (Windows), junto a estos dos archivos:

| Archivo | Qué guarda |
|---|---|
| `state.toml` | Tamaño y posición de la ventana, la pantalla donde estaba y el ancho de la barra lateral. |
| `update.toml` | Cuándo buscó actualizaciones por última vez, la versión que omitiste y la que espera para instalarse. |

Si un valor no se puede usar, Rustle lo ignora, conserva el resto del archivo y te avisa con la línea y el motivo. Si un error de sintaxis impide leer el archivo entero, te avisa y no lo cambia hasta que lo corrijas.

**Límites:** Rustle no guarda el historial para siempre. Si no cambias nada:

- Borra las sesiones cerradas que llevan 30 días sin usarse, y las más antiguas si hay más de 200 o si ocupan más de 512 MB.
- Conserva los últimos 10 MB de cada sesión.
- De cada tarea conserva las últimas 20 ejecuciones, 30 días como máximo.

Las sesiones abiertas o fijadas y las ejecuciones en marcha nunca se borran. Para guardar más, sube los límites en **Ajustes → Límites**. Si bajas ahí un límite y eso borra sesiones o ejecuciones guardadas, Rustle te dice cuántas y cuánto espacio libera antes de hacerlo.

**Si editas `config.toml` a mano:** un límite que cambies ahí se aplica sin preguntar. Si Rustle no puede leer el archivo, o el valor de un límite no sirve, ese límite no borra nada hasta que lo corrijas. En cambio, si escribes mal el nombre de un límite, como `day` en lugar de `days`, Rustle te avisa y usa el valor por defecto, que sí borra. Y si Rustle se abre sin poder leer el archivo, no oculta los textos que añadiste hasta que lo corrijas.

**Privacidad:** Rustle guarda en tu disco, sin cifrar, los comandos y su salida. De los comandos `ssh` no guarda la salida, y de las sesiones de **Control** no guarda nada si no activas **Guardar la salida** en el host. Para que una sesión no se guarde, ábrela con **Nueva sesión incógnito**.

Además de las claves y tokens que Rustle oculta siempre, puedes añadir textos o prefijos (terminados en `*`, como `sk_live_*`). Se ocultan en lo que se guarde desde ese momento; lo ya guardado no se reescribe. Las entradas se guardan como texto en `config.toml`, así que no escribas un secreto completo.

**Contraseñas guardadas:** en macOS se guardan en el Llavero. En Windows se guardan en el Administrador de credenciales: están cifradas para tu usuario, pero otros programas que ejecutes pueden leerlas.

### Atajos principales en Windows

| Atajo | Qué hace |
|---|---|
| `Ctrl+Shift+T` | Nueva sesión |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` | Dividir a la derecha / hacia abajo |
| `Ctrl+Shift+W` | Cerrar el panel |
| `Alt+flecha` | Ir a otro panel |
| `Ctrl+C` | Copia si hay texto seleccionado; si no, detiene el programa |
| `Ctrl+Shift+V` | Pegar |
| `Ctrl+Shift+Espacio` | Abrir el menú |

Puedes cambiarlos en **Ajustes → Teclado**, menos los de copiar y pegar.

## Límites conocidos

En macOS y Windows:

- **Salidas muy largas:** cada terminal con bloques conserva hasta 40 MB de salida, normalmente más de 100 000 líneas entre todos sus comandos (menos si llevan muchos colores). Si se pasa, lo más antiguo desaparece sin aviso, y una salida muy larga pierde el principio. Una terminal sencilla, sin bloques, conserva 10 000 líneas. En el historial se guardan como máximo las últimas 10 000 líneas de cada comando.
- **Otro shell dentro de una sesión:** si abres a mano otro shell, como PowerShell o bash, o entras en otro equipo con `ssh` o `Enter-PSSession`, no hay bloques nuevos hasta que salgas.

En Windows:

- **Lectores de pantalla:** los botones y los campos tienen nombre y se llega a ellos con Tab, pero puede que el lector no consiga pulsar un botón por sí mismo. Llega a él con Tab y pulsa Enter.
- **Contraste alto:** Rustle usa sus propios colores y no sigue los temas de contraste de Windows.
- **PowerShell limitado por tu empresa:** la sesión es una terminal sencilla, sin bloques.
- **Alias en Símbolo del sistema:** solo funcionan dentro de Rustle.
- **Pausar una tarea** no detiene los programas abiertos como administrador ni los de WSL.
- **`Ctrl+C` mientras un programa arranca:** puede no detenerlo, sobre todo con el PC muy cargado. Púlsalo otra vez.
- **Programas de Git en PowerShell o Símbolo del sistema:** si detienes con `Ctrl+C` uno de la carpeta `usr\bin` de Git, como `sleep`, lo que escribas en ese mismo instante se puede perder.

En Símbolo del sistema:

- Si Rustle no está seguro de si un comando falló, no lo marca.
- Si envías varios comandos en varias líneas, cada uno tiene su bloque.
- Una línea de más de unos 8000 caracteres no se ejecuta; Rustle te avisa.
- Un tabulador se envía como un espacio.
- Lo que escribas mientras un comando se ejecuta se pierde si el comando termina antes de que pulses Enter. Espera al editor para escribir el siguiente. En los demás shells, el texto vuelve al editor.
- Si un programa abierto con `start /b` escribe justo después del prompt, puede parecer que el comando sigue en marcha hasta que pulses Enter.
- Después de `echo off` o de cambiar el `prompt`, la sesión se ve como una terminal sencilla. Tras `echo off`, escribe `echo on` para recuperar los bloques; si cambiaste el `prompt`, abre otra sesión.
- Un programa que ejecutes ahí puede imitar las señales de Rustle y mostrar un bloque falso.

En Git Bash:

- Lo que escribas en los 0,3 segundos siguientes a `Ctrl+C`, `Ctrl+Z` o `Ctrl+\` puede llegar hasta 0,3 segundos tarde a un programa que sigue en marcha.
- En un bucle de comandos muy cortos, a veces hay que pulsar `Ctrl+C` dos veces.
- Si un archivo de inicio hace una pregunta y termina el texto con un salto de línea, tu respuesta puede tardar 20 segundos en llegar. Espera y no la escribas otra vez, sobre todo si es una contraseña.
- Si un archivo de inicio escribe un texto sin salto de línea, como `Cargando…`, y sigue cargando, una línea muy larga que escribas mientras tanto se puede perder en un PC muy cargado.
- Si `read -s -t` se queda sin tiempo dentro de una función, un script o unos paréntesis, lo que escribiste puede aparecer en el editor. Bórralo si era una contraseña.
- Si escribes `PROMPT_COMMAND=…` al final de una línea, ese bloque dice «En ejecución» hasta el comando siguiente.
- Un programa de Git Bash que cierras con `taskkill /F` aparece como si hubiera terminado bien.
- Si cierras el shell con `Ctrl+D`, puede quedar un último bloque que no escribiste. No ejecuta nada.
- Si desviaste los errores de la sesión con `exec 2>`, un programa dentro de `( … )` puede recibir las teclas hasta 10 segundos tarde.
- `set -e` escrito en la sesión o en un archivo de inicio no la cierra al primer error. En scripts y dentro de `( … )` funciona como siempre.

En Windows todavía no se ha probado con el Escritorio remoto, dos monitores de distinta escala, monitores de más de 60 Hz, tarjetas NVIDIA o AMD, un teclado físico en español, el Control inteligente de aplicaciones activado, Microsoft Defender en un PC real, escritura en japonés o chino, ni con una persona que use lector de pantalla a diario. Si es tu caso, cuéntanos cómo te va en [Issues](https://github.com/iKennMarcucci/rustle/issues).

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

La versión de Windows incluye, sin cambios, el programa de consola de Microsoft (ConPTY y OpenConsole). Las licencias de componentes de terceros se detallan en [NOTICE](NOTICE).
