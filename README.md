# RemoteSimulator

<img src="crates/client/assets/icon.png" alt="" width="96">

Usa el simulador de iOS de una Mac desde Windows o Linux, en una ventana o en una pestaña de Visual
Studio Code.

El simulador y la compilación corren en la Mac, que debe tener Xcode. El cliente muestra la
pantalla, envía los toques y guarda las capturas. Todo viaja por SSH, así que el agente no abre
ningún puerto en la Mac.

## Instalación

Descarga de [Releases](https://github.com/wilsonvargas/remote-ios-simulator/releases) lo que vayas a
usar. En la Mac no hay que instalar nada.

| Archivo | Para |
|---|---|
| `rsim-windows-x64-setup.exe` | Instalar la app en Windows. No pide permisos de administrador |
| `rsim-windows-x64.zip` | Usar la app en Windows sin instalarla |
| `rsim-linux-x64.tar.gz` | Usar la app en Linux |
| `rsim-vscode-win32-x64.vsix` | La extensión para Visual Studio Code en Windows |
| `rsim-vscode-linux-x64.vsix` | La extensión para Visual Studio Code en Linux |

El instalador no está firmado, así que Windows puede avisar de que no reconoce la app. Para seguir,
pulsa **Más información** y **Ejecutar de todas formas**. Para actualizar, ejecuta el instalador nuevo.

## Estructura

| Crate | Función |
|---|---|
| `crates/protocol` | Mensajes que intercambian el agente y los clientes |
| `crates/agent` | `rsim-agent`: controla y transmite el simulador desde la Mac |
| `crates/client` | `rsim`: la app para Windows y Linux |
| `vscode` | La extensión para Visual Studio Code, que usa `rsim` sin ventana |

## Uso

En la Mac necesitas Xcode completo y **Sesión remota** activada en Ajustes del Sistema → General →
Compartir. En Windows o Linux, abre la app:

1. Escribe la IP de la Mac o pulsa **Search** para buscarla en tu red.
2. Entra con tu usuario y contraseña de la Mac. Si dejas la contraseña vacía, usa tus claves SSH.
3. La primera vez, la app copia el agente a la Mac. No tienes que instalar nada en ella.
4. Enciende un simulador de la lista. Se abre en su propia ventana, y puedes tener varios a la vez.

Al cerrar la ventana de un simulador, se apaga. Al cerrar la lista o desconectarte, se apagan todos los
que tengas abiertos.

| Acción | Botón | Teclado en Windows y Linux |
|---|---|---|
| Tocar y arrastrar | El ratón | |
| Pellizcar y girar con dos dedos | Arrastrar con el botón derecho | Alt mientras arrastras |
| Mover dos dedos juntos | Mayús y arrastrar con el botón derecho | Alt+Mayús mientras arrastras |
| Girar a la izquierda | Flecha a la izquierda | Ctrl+Mayús+L |
| Girar a la derecha | Flecha a la derecha | Ctrl+Mayús+R |
| Instalar una app | Flecha hacia abajo, o arrastrarla a la ventana | |
| Inicio | Casa | Ctrl+Mayús+H |
| Captura en resolución nativa | Cámara | Ctrl+S |
| Escribir | | Las teclas van al simulador |
| Atajos de iOS, como ⌘C o ⌘V | | Ctrl en lugar de ⌘ |

Las teclas se envían por su posición. El carácter que escriben depende de la distribución de teclado
del simulador, que puede no ser la de tu equipo.

El texto que copias en tu equipo se puede pegar en el simulador, con Ctrl+V o con el menú de iOS. Para
eso, la app lo envía al simulador cuando su ventana pasa a estar en uso. Lo que copias en el simulador
no llega a tu equipo, y las imágenes tampoco se envían.

Al girar, se gira el dispositivo entero. Si la app abierta no admite esa posición, se ve de lado, igual
que en un dispositivo real; es lo que hace la pantalla de inicio del iPhone.

Se instalan apps compiladas para el simulador: una carpeta `.app`, o un `.zip`, `.tar.gz` o `.ipa` que
la contenga. Las compiladas para dispositivos reales no funcionan en él. En Linux con Wayland no se
pueden arrastrar a la ventana, así que usa el botón.

Las capturas se guardan en `Imágenes/RemoteSimulator`. `rsim --help` muestra las opciones.

## Visual Studio Code

La extensión muestra los simuladores en una pestaña, junto al código. Se instala desde su archivo
`.vsix` con **Extensions: Install from VSIX…** (con doble clic lo puede abrir el instalador de Visual
Studio, que es otro programa), e incluye `rsim` y el agente. Su uso está en
[vscode/README.md](vscode/README.md). A diferencia de la app, cerrar la pestaña no apaga el simulador.

## Diagnóstico desde la Mac

Con el agente que instaló la app, o con el del paquete `rsim-agent-macos`:

```sh
cd ~/Library/Application\ Support/RemoteSimulator
./rsim-agent-1.0.0 list            # simuladores; * indica los encendidos
./rsim-agent-1.0.0 doctor          # versiones y transporte de toques que se usará
./rsim-agent-1.0.0 swipe 0.8 0.5 0.2 0.5
./rsim-agent-1.0.0 tap 0.5 0.5
./rsim-agent-1.0.0 home
./rsim-agent-1.0.0 key 4           # la tecla A; es su número en las tablas de USB HID
./rsim-agent-1.0.0 copy 'año'      # texto para pegar en el simulador
./rsim-agent-1.0.0 pinch           # separa dos dedos; con --close los junta
./rsim-agent-1.0.0 rotate landscape-left
./rsim-agent-1.0.0 install ~/MiApp.app
./rsim-agent-1.0.0 screenshot ~/pantalla.png
```

Las coordenadas son fracciones de la pantalla: `0 0` es la esquina superior izquierda y `1 1` la
inferior derecha.

## Cómo funciona

**Conexión.** Una sola conexión SSH sirve para todo y se recupera sola si se corta. La primera vez
pide que confirmes la identidad de la Mac y la guarda en `~/.ssh/known_hosts`, igual que `ssh`. La
contraseña solo está en memoria mientras la app está abierta; nunca se guarda. La búsqueda prueba el
puerto SSH de las direcciones cercanas, y solo se hace al pulsar el botón.

**Agente.** Los paquetes de Windows y Linux incluyen `rsim-agent-macos`, el agente para Apple silicon
e Intel. Al conectar, la app comprueba si su misma versión ya está en la Mac y, si falta, la copia por
la conexión SSH a `~/Library/Application Support/RemoteSimulator`. Cada versión tiene su propio
archivo, así que equipos con versiones distintas pueden usar la misma Mac. Para desinstalarlo, borra
esa carpeta.

**Pantalla.** El agente lee la superficie en la que dibuja el simulador directamente de
CoreSimulator, sin pedir el permiso de Grabación de pantalla, y la codifica en H.264 por hardware.
Solo envía una imagen cuando algo cambia, hasta 60 por segundo, y la reduce a 1600 píxeles de alto
para que el cliente la decodifique a tiempo (`--max-height` lo cambia).

**Giro.** La pantalla del simulador nunca gira: las apps dibujan de lado en ella. RemoteSimulator gira la
imagen y los toques según cómo esté el dispositivo.

**Toques y teclas.** Apple no ofrece una API pública, así que el agente usa una de dos vías según la
versión de CoreSimulator:

| Transporte | Xcode | Vía | Probado en un simulador |
|---|---|---|---|
| `indigo` | 26 o anterior | Mensajes mach mediante SimulatorKit | No |
| `dtuhid` | 27 o posterior | XPC con `dtuhidd`, dentro del simulador | Sí |

Ambas partes usan API privadas de Apple, por lo que una actualización de Xcode puede romperlas. Se
basan en el trabajo de [idb](https://github.com/facebook/idb); consulta
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Limitaciones actuales

- El único botón del dispositivo que hay es el de inicio.
- Lo que se copia en el simulador no llega a tu equipo.
- Las apps se compilan aparte.

## Desarrollo

Para probar cambios en el agente, compílalo en la Mac con [Rust](https://rustup.rs) y dile a la app
dónde está. Con `--agent`, la app usa ese archivo y no instala nada:

```sh
cargo build --release -p rsim-agent                                             # en la Mac
cargo run --release -p rsim -- --agent RemoteSimulator/target/release/rsim-agent  # en Windows o Linux
```

Los tests corren en cualquier sistema. Desde Windows o Linux, el código de macOS se puede revisar,
pero no enlazar ni ejecutar. `DOCS_RS=1` evita que una dependencia intente compilar Objective-C:

```sh
cargo test
rustup target add aarch64-apple-darwin
DOCS_RS=1 cargo clippy -p rsim-agent --target aarch64-apple-darwin --all-targets
```

Para trabajar en la ventana sin una Mac hay un servidor que la imita, con simuladores de prueba. La
contraseña es `mac`:

```sh
cargo run -p rsim --example fake_mac
cargo run -p rsim -- ana@127.0.0.1:2222 --agent rsim-agent
```

Para publicar una versión, cambia `version` en `Cargo.toml` y sube una etiqueta con el mismo número,
por ejemplo `v1.0.0`. `vscode/package.json` tiene que llevar la misma versión. GitHub Actions compila la
app, el instalador de Windows (`installer/windows.iss`) y la extensión, y los deja en un borrador de
release.

## Licencia

[MIT](LICENSE). Los archivos de cada versión incluyen las licencias de las dependencias. Este
proyecto no está afiliado a Apple.
