[English](README.md) | Español | [简体中文](README.zh-CN.md)

<p align="center">
  <img src=".github/assets/logo.svg" width="72" alt="Logo de GpuVM">
</p>

<h1 align="center">GpuVM</h1>

<p align="center">
  Máquinas virtuales Windows 10/11 que usan tu propia GPU: se crean, se encienden y se abren en un clic.
</p>

<p align="center">
  <a href="https://github.com/alenj0x1/gpuvm/releases"><img src="https://img.shields.io/github/v/release/alenj0x1/gpuvm?label=versi%C3%B3n" alt="Versión"></a>
  <a href="https://gpuvm.alenj.dev/"><img src="https://img.shields.io/badge/sitio-gpuvm.alenj.dev-2f5bd3" alt="Sitio web"></a>
  <a href="https://gpuvm.alenj.dev/docs/es/"><img src="https://img.shields.io/badge/docs-Espa%C3%B1ol%20%7C%20English-2f5bd3" alt="Documentación"></a>
  <a href="CHANGELOG.es.md"><img src="https://img.shields.io/badge/cambios-%C3%BAltima%20versi%C3%B3n-6b6e75" alt="Registro de cambios"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licencia-MIT-2f9e6a" alt="Licencia MIT"></a>
</p>

<p align="center">
  <a href="https://github.com/alenj0x1/gpuvm/releases/latest"><b>Descargar para Windows</b></a> · <a href="https://gpuvm.alenj.dev/">Sitio web</a> · <a href="https://gpuvm.alenj.dev/docs/es/">Documentación</a>
</p>

<p align="center">
  <img src=".github/assets/home-es-dark.webp" alt="Inicio de GpuVM: la máquina en uso como un cubo holograma en su espacio, con su uso al lado">
</p>

## Qué hace

- **Cada máquina, un holograma.** Cada máquina se dibuja como un holograma dentro de un cubo de vidrio: placa base, procesador, memoria, tarjeta gráfica y disco, con rayos que llegan a cada pieza según trabaja, y que sigue lo que cambias antes de guardar. Gíralo, acércalo y decóralo: su propio color, un letrero LED que corre alrededor del vidrio, stickers y figuras de bloques.
- **Espacios con su propio mundo.** Agrupa las máquinas según para qué son; cada espacio es un mundo propio (un estudio, una placa base o un mundo de bloques de día, de tarde o de noche) e Inicio muestra un espacio a la vez. Arrastra las máquinas entre espacios y al orden que quieras.
- **Juegos mientras esperas.** Cuatro juegos pequeños se juegan en el espacio de las máquinas (*Overclock*, *Bit a bit*, *Stack* y *Cache*), con tus máquinas como naves, solo o en equipo.
- **Español, inglés y chino.** Toda la app, la bandeja y lo que informa el servicio siguen el idioma de Windows o el que elijas en Ajustes.
- **Tu GPU dentro de la VM, en cualquier edición de Windows.** La paravirtualización de GPU (GPU-PV) comparte la GPU del equipo con la VM, que usa el mismo driver que el host. Sin passthrough ni segunda GPU. Las máquinas corren en el Host Compute Service de Windows, que solo necesita la Plataforma de máquina virtual (GpuVM la activa), así que también funciona en Windows Home.
- **Se abre en un clic.** «Encender y abrir» enciende la VM, espera a Windows, corrige la sesión y la pantalla, empareja el visor y abre la imagen dibujada y codificada por la GPU (Sunshine + NVENC), con sonido. Una VM ya encendida muestra su imagen en unos 14 s, y en unos 3 s al volver a abrirla.
- **Agentes de IA que usan tus máquinas.** GpuVM es un servidor MCP: Claude Code, conectado en un clic, o cualquier cliente MCP trabaja en una máquina Windows desechable como usuario estándar mientras ves su cursor, sus clics y sus teclas sobre la imagen. Un clic te da el control; los permisos de administrador, la red y los archivos se aprueban en GpuVM, nunca en el chat, y cada sesión se graba.
- **El visor propio de GpuVM.** Basado en Moonlight, muestra la máquina dentro de la app o en pantalla completa. **Inicio** (o Ctrl+Alt+Shift+H) deja la máquina conectada, así al abrirla de nuevo vuelves directo a su imagen. Las animaciones de la app se detienen mientras se muestra una imagen y dejan la GPU a las máquinas.
- **Panel lateral.** Ctrl+Alt+Shift+G abre un tablero de widgets junto a la imagen: máquinas, acciones, los números de la imagen, archivos, portapapeles, capturas, un reloj, los juegos y el clima, que se ordena con **Editar**.
- **Sin Hyper-V, sin PowerShell, rápida.** El instalador pesa 47,8 MB (antes 125,6 MB), las consultas de la app responden en 0 a 15 ms, una máquina enciende en 0,8 s (mediana), una copia de una plantilla tarda 0,7 s y un disco compartido nuevo de 20 GB, 0,75 s.
- **Baja latencia, al ritmo de tu monitor.** De una tecla, un clic o un movimiento del mouse hasta el cambio en pantalla pasan unos 16,6 ms a 120 FPS o más, unos 11 ms más que jugando en el equipo. La VM transmite a la frecuencia de tu monitor, donde la sincronización vertical no agrega latencia y los tirones bajan a la mitad.
- **Un tipo de uso por máquina.** Juegos, Películas y video o Trabajo ajustan los FPS, la sincronización vertical, el ritmo de cuadros y el mouse; el códec, la calidad de imagen y lo demás se ajustan por máquina.
- **Modo juegos.** Un interruptor prepara el Windows de una máquina para juegos: cuadros directo en la GPU, procesadores que no se duermen, OpenGL y Vulkan en la GPU, y NVIDIA DLSS.
- **Mandos.** Los controles de Xbox (XInput) conectados a tu equipo llegan a la VM como un control de Xbox 360 (ViGEmBus, que instala GpuVM).
- **Se corrige sola.** Vuelve a copiar el driver de la GPU si cambió el del equipo, devuelve la sesión de Windows a la pantalla de la GPU y ajusta la resolución a la de la imagen.
- **Crea máquinas sin pasar por el instalador.** Eliges un ISO oficial de Windows y un perfil: la imagen se aplica directo al disco y se configura sola.
- **Estadísticas y opciones.** Uso en vivo de CPU, memoria y GPU; procesadores, memoria, disco y calidad de la imagen de cada VM.
- **Biblioteca.** Tus propios perfiles (procesadores, memoria, GPU, disco, ISO, apps, cómo se abre la imagen), los discos que quedaron de VMs eliminadas para volver a crearlas, y las ISOs que usaste.
- **Plantillas y discos compartidos.** Guarda una VM como plantilla y crea otras encima en segundos, que se mantienen al día en segundo plano; deja tu biblioteca de juegos en un disco compartido que pasa de una VM a otra, importada desde la biblioteca de Steam de tu equipo.
- **Windows limpio.** Elige un nivel (privacidad, sin apps de más, mínimo) para quitar telemetría, publicidad, sugerencias, Copilot y apps preinstaladas, sin tocar Defender, Windows Update ni el firewall.
- **Apps en un paso.** 16 apps (tiendas de juegos, navegadores, multimedia, Discord, 7-Zip, WinRAR, Proton VPN) con buscador y categorías, instaladas dentro de la VM solo si las firma su empresa o coinciden con un hash fijado.
- **Avisos de administrador en la imagen.** Los avisos de administrador de Windows en la VM se ven en su imagen y se responden con tu mouse o teclado; para una máquina que no estás mirando, GpuVM los muestra en una tarjeta con Permitir y Rechazar, que solo se responde desde tu equipo. La imagen aparece unos segundos después de conectar, también la de los juegos en pantalla completa exclusiva.
- **Archivos, portapapeles y capturas.** Suelta archivos sobre la imagen para copiarlos a la VM, ten tus últimas 8 copias listas para pegar, y toma capturas, graba o guarda los últimos 30 segundos con un atajo.
- **Puntos de restauración, máquinas desechables, exportar.** Vuelve a un punto de restauración en cerca de un segundo, abre una copia desechable de una plantilla que se borra al apagarse y lleva una máquina a otro equipo como un solo archivo `.gpuvm`.
- **Bloqueo con contraseña por máquina.** En Windows Pro, Enterprise o Education, una máquina puede vivir en su propio disco cifrado con BitLocker, con sus puntos de restauración, capturas y ajustes: solo tu contraseña (Argon2id) o su clave de recuperación de 48 dígitos la abren. Se bloquea al apagarse, al cerrar GpuVM, al bloquear tu sesión de Windows o suspender el equipo, y tras el tiempo sin uso que elijas; bloqueada, solo muestra su nombre y su ícono, y se rechaza todo comando, agente o llamada de la consola sobre ella.
- **Mantiene aparte al equipo.** La app corre sin permisos de administrador, y el visor corre en su propio AppContainer, con una identidad de emparejamiento por máquina y filtros de red que solo lo dejan llegar a la imagen de su máquina; un servicio de Windows que solo la app de GpuVM puede usar maneja las máquinas, y borrar pide un aviso de administrador de Windows. Las máquinas aisladas llegan a internet pero no a tu equipo, a tu red local, a tu router, a la dirección pública de tu red ni entre ellas, y las que tienen red local tampoco llegan a tu equipo; eso se aplica fuera de la máquina. GpuVM nunca sigue los enlaces que una máquina deja en su disco. Cada copia de una plantilla recibe su propia contraseña de Windows aleatoria, que solo la app puede mostrar. El portapapeles solo va del PC a la VM, nunca al revés.
- **La GPU, por máquina.** Compartir la GPU deja que una máquina se comunique con el driver de gráficos de tu equipo, así que cada máquina elige: tus máquinas la comparten, las desechables y las de agentes tienen gráficos básicos salvo que la elijas, y solo la ventana de la app puede dársela a una máquina existente. Ninguna máquina la recibe si Windows no tiene la actualización de seguridad de julio de 2026 para la GPU compartida (CVE-2026-50382).
- **Informe de diagnóstico.** **Ajustes → Servicio → Guardar informe** junta los registros de la app y del servicio en un archivo de texto, para adjuntarlo al reportar un problema.

<p align="center">
  <img src=".github/assets/agents-es-dark.webp" alt="Agentes: el agente trabajando, sus controles, los archivos que entrega y el historial de sesiones">
</p>

<p align="center">
  <img src=".github/assets/personalize-es-dark.webp" width="49%" alt="Personalizar una máquina: color, letrero LED, stickers y figuras">
  <img src=".github/assets/options-es-dark.webp" width="49%" alt="Imagen y control: tipo de uso, FPS y lo demás">
</p>

<p align="center">
  <img src=".github/assets/create-es-dark.webp" width="49%" alt="Crear máquina: secciones a la izquierda, resumen a la derecha">
  <img src=".github/assets/games-es-dark.webp" width="49%" alt="Juegos en el espacio de las máquinas">
</p>

<p align="center">
  <img src=".github/assets/library-es-dark.webp" width="49%" alt="La Biblioteca: perfiles, plantillas, discos e ISOs en tarjetas">
  <img src=".github/assets/settings-es-dark.webp" width="49%" alt="Ajustes con vista previa del tema y el énfasis">
</p>

## Requisitos

- Windows 10 u 11 de 64 bits, cualquier edición (Home, Pro, Enterprise, Education, Pro for Workstations).
- La virtualización activada en el BIOS/UEFI.
- La Plataforma de máquina virtual de Windows: si está desactivada, GpuVM ofrece activarla y después pide reiniciar.
- Una GPU con driver WDDM 2.5 o posterior que Windows pueda compartir con máquinas virtuales (GPU-PV; probado con una NVIDIA GeForce RTX 4060).
- Una cuenta de administrador del equipo.
- Un ISO oficial de Windows 10 u 11.
- Solo para el bloqueo con contraseña: Windows Pro, Enterprise o Education (BitLocker).

## Instalación

Descarga `GpuVM_x.y.z_x64-setup.exe` desde [Releases](https://github.com/alenj0x1/gpuvm/releases) y ejecútalo. GpuVM se instala para todos los usuarios en Program Files, con el servicio **GpuVM**, que maneja las máquinas; no necesita PowerShell. La app se abre sin permisos de administrador; borrar una máquina o un disco pide confirmarlo en un aviso de administrador de Windows. Los datos que cambian (componentes descargados, datos de los agentes) van a `%ProgramData%\GpuVM`.

## Primeros pasos

1. Abre GpuVM y elige **Crear máquina**: nombre, ISO de Windows, perfil, usuario y contraseña de Windows.
2. Espera a que esté lista; Windows termina de configurarse solo en unos minutos.
3. Presiona **Abrir**. La imagen de la máquina se abre dentro de GpuVM cuando está lista.
4. Para que Claude Code use una máquina, presiona **Agentes → Conectar** y pídeselo con tus palabras, por ejemplo: *toma una máquina desechable de GpuVM y prueba ahí mi app*.

GpuVM habla español, inglés y chino: sigue el idioma de Windows, y **Ajustes → Apariencia → Idioma** fija uno.

## Documentación

Guía completa, referencia de la CLI, arquitectura y solución de problemas: **[gpuvm.alenj.dev/docs/es](https://gpuvm.alenj.dev/docs/es/)** (español e inglés; las primeras páginas también en chino).

## Cómo funciona

| Parte | Qué hace |
|---|---|
| `app/` | App de escritorio (Tauri 2 + React), sin elevar, y la consola `gpuvm`. `app/host` es el servicio GpuVM (`gpuvm-host.exe`): detrás de una tubería con nombre, su worker ejecuta cada comando de la app y de la consola (`app/host/src/commands`: creación, perfiles, sincronización del driver, streaming, máquinas de agentes), y ejecuta las máquinas en el Host Compute Service (`app/host/src/hcs`). |
| `guest/` | Scripts que corren dentro de la VM: primer inicio, optimizaciones, streaming, resolución de la pantalla, avisos de administrador, el agente de GpuVM. |
| `profiles/` | Perfiles JSON con herencia (`balanced`, `max-performance`). |
| `streaming/components.json` | Componentes de terceros fijados por versión y SHA-256. |
| `viewer/` | El visor de GpuVM, compilado desde el repositorio aparte [gpuvm-viewer](https://github.com/alenj0x1/gpuvm-viewer) e incluido por el instalador. |
| `labs/` | Las mediciones detrás de cada decisión. |

## Desarrollo

```powershell
npm --prefix app install
npm --prefix app run dev          # interfaz con datos de ejemplo en el navegador (?mock=empty, ?mock=noservice, ?vms=30)
npm --prefix app run i18n         # cada texto en inglés tiene su español y su chino (app/src/i18n/es, app/src/i18n/zh)
node tools/screenshots/shoot.mjs  # capturas para el README, la doc y el sitio (con la interfaz en :1430)
npm --prefix app run installer    # instalador en app/src-tauri/target/release/bundle/nsis/
cargo test --manifest-path app/host/Cargo.toml       # pruebas del servicio
cargo test --manifest-path app/src-tauri/Cargo.toml  # pruebas de la app
python tests/layers.py            # capas rápidas de pruebas: la interfaz con datos de ejemplo, el servicio con un Hyper-V falso, el contrato MCP (GitHub las corre en cada pull request)
pwsh -File tests/real/run.ps1     # capa real: la app instalada con máquinas reales (como administrador; publicar pide todas las capas)
node scripts/site/changelog.mjs   # sitio web (site/): lo nuevo, desde los changelogs
npm --prefix app run build:embed  # sitio web: los componentes en vivo de la app (site/assets/embed.js)
npm --prefix docs run dev         # sitio de documentación
python scripts/release.py 1.0.0   # versión nueva: changelog, versiones, commit y etiqueta (--dry-run, --next)
```

Los cambios van en **Unreleased** de `CHANGELOG.md` y **Sin publicar** de `CHANGELOG.es.md` hasta que se publican.

La consola tiene las mismas funciones: `gpuvm check`, `new`, `list`, `sync-driver`, `set`, `remove`, `start`, `call` y más, desde `C:\Program Files\GpuVM` (ver la documentación).

## Componentes de terceros

GpuVM descarga e instala dentro de la VM, verificados por SHA-256:

- [Sunshine](https://github.com/LizardByte/Sunshine) (GPL-3.0): servidor de streaming. La versión propia de GpuVM, [gpuvm-sunshine](https://github.com/alenj0x1/gpuvm-sunshine) (GPL-3.0, con un ayudante de Windows.Graphics.Capture), viene con el instalador y se instala encima.
- [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver): monitor virtual dibujado por la GPU.
- [nefcon](https://github.com/nefarius/nefcon): instalador de drivers.
- [usbip-win2](https://github.com/vadimgrn/usbip-win2) (BSD-2-Clause): cliente USB/IP con drivers firmados por Microsoft; conecta el altavoz USB propio de GpuVM dentro de la VM.
- [ViGEmBus](https://github.com/nefarius/ViGEmBus) (BSD-3-Clause): bus de mandos virtuales, para los controles que reenvía el visor.

El agente de GpuVM incluye [Wintun](https://www.wintun.net/) 0.14.1 (WireGuard LLC, sin modificar, bajo su licencia de binarios precompilados), que les da internet a las máquinas aisladas a través del retransmisor de GpuVM.

En el equipo, el visor de GpuVM está basado en [Moonlight](https://github.com/moonlight-stream/moonlight-qt) (moonlight-qt, GPL-3.0). El fork vive en el repositorio aparte [gpuvm-viewer](https://github.com/alenj0x1/gpuvm-viewer) (rama `gpuvm`), con licencia GPL-3.0, y el instalador lo incluye.

El catálogo de apps muestra el ícono de cada app, tomado de su instalador o sitio oficial; los íconos y nombres son marcas de sus dueños y solo identifican sus apps.

## Registro de cambios

Ver [CHANGELOG.es.md](CHANGELOG.es.md).

## Licencia

[MIT](LICENSE). Los componentes de terceros mantienen sus propias licencias.
