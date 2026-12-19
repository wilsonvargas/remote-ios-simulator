# RemoteSimulator

Usa el simulador de iOS de una Mac desde una ventana en Windows o Linux.

El simulador y la compilación corren en la Mac, que debe tener Xcode. El cliente muestra la
pantalla, envía los toques y guarda las capturas. Todo viaja por SSH, así que el agente no abre
ningún puerto en la Mac.

> **Estado: prototipo.** Todavía hay que compilarlo a mano en ambos equipos. La meta es publicar
> binarios listos para usar, sin que nadie tenga que instalar Rust.

## Estructura

| Crate | Función |
|---|---|
| `crates/protocol` | Mensajes que intercambian el agente y los clientes |
| `crates/agent` | `rsim-agent`: controla y transmite el simulador desde la Mac |
| `crates/client` | `rsim`: la app para Windows y Linux |

## Uso

En la Mac necesitas Xcode completo, **Sesión remota** activada en Ajustes del Sistema → General →
Compartir y, por ahora, [Rust](https://rustup.rs) para compilar el agente:

```sh
cd ~/RemoteSimulator
cargo build --release -p rsim-agent
```

En Windows o Linux:

```sh
cargo run --release -p rsim
```

1. Escribe la IP de la Mac o pulsa **Search** para buscarla en tu red.
2. Entra con tu usuario y contraseña de la Mac. Si dejas la contraseña vacía, usa tus claves SSH.
3. Enciende un simulador de la lista. Se abre en su propia ventana, y puedes tener varios a la vez.

Al cerrar la ventana de un simulador, se apaga. Al cerrar la lista o desconectarte, se apagan todos los
que tengas abiertos.

| Acción | Botón | Teclado en Windows y Linux |
|---|---|---|
| Tocar y arrastrar | El ratón | |
| Inicio | Casa | Ctrl+Mayús+H |
| Captura en resolución nativa | Cámara | Ctrl+S |

Las capturas se guardan en `Imágenes/RemoteSimulator`. Si el agente está en otra carpeta de la Mac,
indícala con `--agent`. `rsim --help` muestra las demás opciones.

## Diagnóstico desde la Mac

```sh
./target/release/rsim-agent list            # simuladores; * indica los encendidos
./target/release/rsim-agent doctor          # versiones y transporte de toques que se usará
./target/release/rsim-agent swipe 0.8 0.5 0.2 0.5
./target/release/rsim-agent tap 0.5 0.5
./target/release/rsim-agent home
./target/release/rsim-agent screenshot pantalla.png
```

Las coordenadas son fracciones de la pantalla: `0 0` es la esquina superior izquierda y `1 1` la
inferior derecha.

## Cómo funciona

**Conexión.** Una sola conexión SSH sirve para todo y se recupera sola si se corta. La primera vez
pide que confirmes la identidad de la Mac y la guarda en `~/.ssh/known_hosts`, igual que `ssh`. La
contraseña solo está en memoria mientras la app está abierta; nunca se guarda. La búsqueda prueba el
puerto SSH de las direcciones cercanas, y solo se hace al pulsar el botón.

**Pantalla.** El agente lee la superficie en la que dibuja el simulador directamente de
CoreSimulator, sin pedir el permiso de Grabación de pantalla, y la codifica en H.264 por hardware.
Solo envía una imagen cuando algo cambia, hasta 60 por segundo, y la reduce a 1600 píxeles de alto
para que el cliente la decodifique a tiempo (`--max-height` lo cambia).

**Toques.** Apple no ofrece una API pública, así que el agente usa una de dos vías según la versión
de CoreSimulator:

| Transporte | Xcode | Vía | Probado en un simulador |
|---|---|---|---|
| `indigo` | 26 o anterior | Mensajes mach mediante SimulatorKit | No |
| `dtuhid` | 27 o posterior | XPC con `dtuhidd`, dentro del simulador | Sí |

Ambas partes usan API privadas de Apple, por lo que una actualización de Xcode puede romperlas. Se
basan en el trabajo de [idb](https://github.com/facebook/idb); consulta
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Limitaciones actuales

- No hay teclado, gestos con dos dedos ni más botones que el de inicio.
- Al girar el dispositivo, la imagen no gira en la ventana.
- Compilar e instalar apps sigue siendo un paso aparte.

## Desarrollo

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
por ejemplo `v0.1.0`. GitHub Actions compila los binarios y los deja en un borrador de release.

## Licencia

[MIT](LICENSE). Los archivos de cada versión incluyen las licencias de las dependencias. Este
proyecto no está afiliado a Apple.
