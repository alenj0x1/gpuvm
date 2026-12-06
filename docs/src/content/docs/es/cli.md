---
title: Referencia de la CLI
description: Los comandos de la consola gpuvm y todos los comandos que ejecuta el servicio GpuVM.
---

La consola de GpuVM es `gpuvm.exe`, la propia app, instalada en `C:\Program Files\GpuVM`. Habla con el servicio GpuVM por su pipe, igual que la app, así que no necesita PowerShell ni una terminal de administrador: el servicio solo acepta el `gpuvm.exe` instalado.

```powershell
& "$env:ProgramFiles\GpuVM\gpuvm" <comando> [-Parámetro valor ...]    # PowerShell
"%ProgramFiles%\GpuVM\gpuvm" <comando> [-Parámetro valor ...]         # cmd
```

- El instalador deja `gpuvm.com` junto a `gpuvm.exe`: un programa de consola pequeño que la terminal ejecuta antes que el `.exe` del mismo nombre y al que espera, y que ejecuta `gpuvm.exe` en la misma terminal. Escribe `gpuvm` (sin `.exe`) y la terminal espera la respuesta. Los scripts llaman a `gpuvm.com`: PowerShell no espera a `gpuvm.exe` por sí solo.
- La carpeta no se agrega al `PATH`; escribe la ruta completa o agrégala tú.
- `gpuvm help` (o ningún comando) muestra la lista de comandos.
- Los parámetros se escriben como en PowerShell: `-Nombre valor`, un switch solo (`-Start`) o `-Nombre:valor` (`-DeleteDisk:false`). `true` y `false` son switches, `null` es sin valor, y un valor que empieza con `{` o `[` es JSON (`-Override`, `-Credential`). Los números se escriben tal cual (`-TimeoutSec 30`): el servicio los lee como números donde el parámetro es un número. Un primer valor suelto es el nombre de la máquina (`gpuvm start win11`), o el perfil en `check` (`gpuvm check balanced`); `profiles` y `templates` no llevan ninguno.
- La respuesta sale por la salida estándar en JSON (`check` muestra una tabla Status / Name / Detail; agrega `-Json` para la respuesta tal cual). Redirigido a un archivo u otro programa, el JSON es ASCII: los acentos y símbolos se escriben como escapes `\u`, así cualquier página de códigos lo lee igual. Las líneas de progreso y las de `WARNING:` salen por la salida de error.
- Código de salida: `0` funcionó, `1` falló (el motivo está en la salida de error), `2` el comando no existe o no se pudieron leer los argumentos. Desde `gpuvm.com` un comando desconocido nunca abre la app.
- `remove` pide confirmación de administrador (UAC), igual que la app.

## Comandos

| Comando | Comando del servicio | Qué hace |
|---|---|---|
| `check` | `Test-GpuVMHost` | Revisa si el equipo está listo para crear una VM con el perfil indicado. |
| `list` | `Get-GpuVM` | Lista las VMs creadas con GpuVM e indica si su driver de GPU coincide con el del host. |
| `new` | `New-GpuVM` | Crea una VM Windows 10/11 con la GPU del host, instalada de forma desatendida desde un ISO, o una copia de una plantilla. |
| `set` | `Set-GpuVM` | Cambia una VM existente y apagada (perfil u override). |
| `remove` | `Remove-GpuVM` | Quita la VM. |
| `rename` | `Rename-GpuVM` | Cambia el nombre de la VM con su carpeta y su disco. |
| `repair` | `Repair-GpuVMState` | Reconstruye el archivo de estado de una VM creada con GpuVM. |
| `sync-driver` | `Sync-GpuVMDriver` | Copia al invitado el driver de GPU del host. |
| `profiles` | `Get-GpuVMProfile` | Lista los perfiles o muestra uno ya resuelto. |
| `templates` | `Get-GpuVMTemplate` | Lista las plantillas. |
| `start` / `shutdown` / `turn-off` / `restart` | `Invoke-GpuVMPower` | Enciende una VM, apaga Windows en ella, la apaga de golpe o la reinicia. |
| `call` | cualquiera | Ejecuta cualquier [comando del servicio](#comandos-del-servicio) por su nombre, tal como lo envía la app. |

## Parámetros

### check

| Parámetro | Por defecto | |
|---|---|---|
| `-Profile` | `balanced` | Perfil contra el que se revisa. |
| `-Override` | | JSON que se combina sobre el perfil. |

Revisa la versión de Windows, los permisos de administrador, la virtualización, la Plataforma de máquina virtual y el Host Compute Service, las GPUs que Windows puede compartir, el perfil frente a tu hardware, la memoria libre, la GPU, el espacio en disco, el visor de GpuVM y los componentes de streaming.

### new

| Parámetro | Por defecto | |
|---|---|---|
| `-Name` | obligatorio | Letras, números, `_` o `-`, hasta 40 caracteres. |
| `-IsoPath` | obligatorio sin `-Template` | ISO de Windows 10/11. |
| `-Template` | | Una plantilla para copiar en lugar de instalar desde un ISO. |
| `-Profile` | `balanced` | |
| `-Override` | | JSON que se combina sobre el perfil. |
| `-Edition` | `guest.edition` del perfil (`Pro`) | Edición de Windows del ISO. |
| `-Credential` | obligatorio con `-IsoPath` | Cuenta local del invitado, en JSON: `{"user":"yo","password":"..."}`. |
| `-Start` | | Encender la VM al crearla. |
| `-Disposable` | | Una máquina desechable, que se borra al apagarse. |

### set

`-Name` (obligatorio), `-Profile`, `-Override`. La VM debe estar apagada. Sin `-Profile` parte de la configuración actual de la VM; con `-Profile` conserva el disco, la carpeta y las preferencias de imagen.

### list

`-Name` (por defecto `*`). Muestra nombre, estado, perfil, backend, CPU, memoria, GPU, versión del driver, si el driver está sincronizado y la edición.

### sync-driver

`-Name` (obligatorio), `-ShutdownIfRunning` (apaga la VM, sincroniza y la vuelve a encender). Úsalo después de actualizar el driver de NVIDIA.

### remove

`-Name` (obligatorio), `-DeleteDisk` (borra también la carpeta y el disco de la VM; no se puede deshacer).

### rename

`-Name` y `-NewName` (obligatorios). La VM debe estar apagada. Le cambia el nombre a ella, a su carpeta y a su disco, y conserva su configuración, el emparejamiento del visor y los discos compartidos. El nombre nuevo sigue las mismas reglas que en `new`; si un paso falla, se deshace lo que ya se había renombrado.

### repair

`-Name` (obligatorio), `-Profile` (por defecto `balanced`), `-Override`. Reconstruye `gpuvm.json` de una VM creada con GpuVM cuyo estado se perdió. La VM debe estar apagada. Si el invitado todavía no arrancó, también recupera la contraseña de Sunshine desde su disco.

### profiles

`-Name`, `-Override`. Sin nombre lista los perfiles; con nombre muestra el perfil con la herencia y el override aplicados.

### start, shutdown, turn-off, restart

`-Name` (obligatorio). `shutdown` le pide a Windows en la VM que se apague; `turn-off` corta la energía de inmediato.

### call

`call <Comando>` seguido de pares `-Parámetro valor`, o de un solo objeto JSON con los argumentos (para valores anidados):

```powershell
gpuvm call Get-GpuVMTemplate
gpuvm call Set-GpuVMStreamingClient -Name win11 -Fps 60
gpuvm call Set-GpuVMStreamingClient '{"Name":"win11","Fps":60}'
```

Solo se envían nombres de comandos de GpuVM; el servicio rechaza cualquier comando que no ejecuta. Lo que solo decide la persona se rechaza desde la consola y queda en la app: responder las solicitudes de los agentes y los archivos que ofrecen (`Resolve-GpuVMAgentRequest`, `Resolve-GpuVMAgentOffer`), responder los avisos de administrador (`Resolve-GpuVMAdminPrompt`), los ajustes y el historial de los agentes, detener o pausar sesiones de agentes y qué máquinas usan los agentes (`Set-GpuVMUse`, `Set-GpuVMAgentUser`). Consulta [La app y la consola](/docs/es/architecture/#entre-la-app-y-el-servicio).

## Ejemplos

```powershell
cd "$env:ProgramFiles\GpuVM"
.\gpuvm check -Profile max-performance          # revisar el equipo
.\gpuvm new -Name win11 -IsoPath D:\Win11.iso -Profile max-performance -Credential '{"user":"yo","password":"..."}' -Start
.\gpuvm list                                     # VMs y si su driver coincide con el del host
.\gpuvm sync-driver -Name win11                  # después de actualizar el driver de NVIDIA (VM apagada)
.\gpuvm set -Name win11 -Profile balanced        # cambiar de perfil (VM apagada)
.\gpuvm rename -Name win11 -NewName juegos       # cambiar el nombre (VM apagada)
.\gpuvm remove -Name win11                       # agrega -DeleteDisk para borrar también el disco
```

## Comandos del servicio

Además de los comandos anteriores, el servicio ejecuta estos, que usa sobre todo la app. Ejecuta cualquiera con `gpuvm call <Comando>`:

| Comando | Qué hace |
|---|---|
| `Get-GpuVMOverview` | Todas las máquinas de GpuVM con su estado y uso en vivo (CPU, memoria, GPU). `options.diskBudget` dice hasta dónde puede crecer su disco, contando el espacio prometido a las demás máquinas de esa unidad. |
| `Get-GpuVMHostInfo` | Hilos, memoria y nombre de la GPU del host, y en `disk` el espacio que tiene el disco de una máquina nueva en la unidad de GpuVM con todos los discos de las máquinas llenos, dejando 20 GB para Windows. |
| `Get-GpuVMPlatform` | Si este equipo puede ejecutar las máquinas de GpuVM: `backend` (`hcs`), `platform` (Plataforma de máquina virtual: `Enabled`, `Disabled` o `Unknown`), `ready`, `restartPending` (activada, esperando un reinicio) y `canEnable`. |
| `Enable-GpuVMPlatform` | Activa la Plataforma de máquina virtual de Windows, sobre la que corren las máquinas. Devuelve `enabled` y `restartNeeded`: Windows termina de activarla al reiniciar. Necesita administrador; admite `-WhatIf`. |
| `Restart-GpuVMHost` | Reinicia este equipo en 5 segundos para terminar de activar la Plataforma de máquina virtual. Solo mientras eso está pendiente; admite `-WhatIf`. |
| `Get-GpuVMIsoList` | ISOs de Windows en Descargas y Escritorio. |
| `Invoke-GpuVMPower` | `-Action` `Start`, `Shutdown`, `TurnOff`, `Restart`, `Pause` o `Resume` sobre cualquier VM. |
| `Set-GpuVMGuestCredential` | Guarda la cuenta del invitado (DPAPI) de una VM. GpuVM llega a Windows dentro de la máquina por su agente. |
| `Get-GpuVMGuestPassword` | La cuenta y la contraseña de Windows que GpuVM guarda de una VM. Solo la app de GpuVM puede usarlo; la consola y los agentes no. |
| `Reset-GpuVMGuestPassword` | Da a una VM encendida una contraseña de Windows nueva y aleatoria (su inicio de sesión automático la sigue). Con `-IfPending`, solo una copia de plantilla que aún espera la suya y está lista, sin esperar. Solo la app. |
| `Set-GpuVMStreamingClient` | Cambia cómo se abre la imagen de la VM. No requiere apagarla. Consulta [más abajo](#set-gpuvmstreamingclient). |
| `Connect-GpuVM` | `-Name`, `-Pair`, `-Monitor`, `-MemoryGB`. Deja una máquina lista para el visor de GpuVM (driver, encendido, Windows, sesión, pantalla, emparejamiento) y devuelve los argumentos del stream (`viewerLaunch`); la app abre el visor por su cuenta. Consulta [Streaming](/docs/es/streaming/#desde-powershell). |
| `Get-GpuVMViewerIdentity` / `Get-GpuVMViewerSandbox` | `-Name`. La identidad de emparejamiento de la VM, para el visor que la app va a abrir / el AppContainer del visor de una VM (sin `-Name`, el de todas, con `complete` en false mientras alguna no se pueda nombrar), para que la app lo cree antes de emparejar y quite los de VMs borradas. Solo desde la app, salvo que la consola puede pedir el espacio aislado de una VM con `-Name` (`gpuvm connect` lo crea antes de emparejar); los agentes no. Consulta [El visor](/docs/es/architecture/#el-visor). |
| `Get-GpuVMAdminPrompt` | Los avisos de administrador de Windows abiertos en las máquinas de GpuVM encendidas: `name`, `id`, `app`, `publisher`. Se lo pregunta al agente de GpuVM de cada máquina; la app lo consulta cada segundo. |
| `Resolve-GpuVMAdminPrompt` | `-Name`, `-Answer` `Allow` o `Deny`, `-PromptId` (el `id` de `Get-GpuVMAdminPrompt`). Presiona Sí o No en la VM a través del agente de GpuVM, solo si ese aviso sigue siendo el que está abierto; si no, falla sin presionar nada. Solo desde la app. Consulta [Avisos de administrador](/docs/es/streaming/#avisos-de-administrador). |
| `Update-GpuVMSettings` | Aplica procesador, memoria o GPU aunque la VM esté encendida: valida, la apaga, aplica y la vuelve a encender; si no puede encenderla, restaura la configuración anterior. |
| `Set-GpuVMGpu` | `-Name`, `-Shared` (`$true` o `$false`), `-ShutdownIfRunning`, `-Override`. Comparte la GPU de este equipo con una VM o se la quita. Necesita la VM apagada; `-ShutdownIfRunning` la apaga, aplica (con el procesador, la memoria y el disco de `-Override`, así se reinicia una sola vez) y la vuelve a encender, y vuelve a la configuración anterior si no enciende. Activarla copia el driver, y se rechaza mientras el Windows de este equipo no tenga el parche de julio de 2026 (CVE-2026-50382). Solo desde la app. Consulta [La GPU, por máquina](/docs/es/architecture/#la-gpu-por-máquina). |
| `Set-GpuVMGames` | `-Name`, `-Games` (un objeto con cualquiera de `on`, `directGpu`, `cpuAwake`, `openGl`, `dlss`, `nvidiaUpdates`, cada uno `$true` o `$false`), `-ShutdownIfRunning`, `-Override`. Cambia el modo juegos de la VM. `on`, `directGpu`, `openGl` y `dlss` cambian su Windows y necesitan la VM apagada; `-ShutdownIfRunning` la apaga, aplica (con el procesador, la memoria y el disco de `-Override`, así se reinicia una sola vez) y la vuelve a encender, y un cambio que no puede terminar deja la máquina como estaba. `cpuAwake` y `nvidiaUpdates` se aplican al momento. Solo desde la app. Consulta [Máquina](/docs/es/using-the-app/#máquina). |
| `Get-GpuVMHome` | Lo que muestra el Inicio de la app: la última máquina abierta, qué máquinas caben en memoria y lo que necesita atención. |
| `Stop-GpuVMAll` | Apaga de forma ordenada todas las máquinas de GpuVM encendidas, a la vez. |
| `Send-GpuVMClipboard` | Pone texto en el portapapeles de la VM (solo del PC a la VM). |
| `Set-GpuVMNetworkIsolation` | Activa (la predeterminada) o desactiva el aislamiento de red de la VM. Se aplica en el siguiente inicio de la máquina; las máquinas de agentes siempre están aisladas. Consulta [Aislamiento de red](/docs/es/architecture/#aislamiento-de-red). |
| `Get-GpuVMCleanup` / `Set-GpuVMCleanup` | Los niveles de limpieza de Windows / aplica uno a una VM. |
| `Get-GpuVMMonitor` | Los monitores de este equipo, de izquierda a derecha (`id`, nombre, tamaño, frecuencia y cuál es el principal), para elegir dónde se abre una VM. |
| `Get-GpuVMApp` / `Install-GpuVMApp` | El catálogo de apps / instala apps en una VM (la enciende si hace falta). Las que ya están instaladas quedan como están; `-Reinstall` primero las desinstala y luego las instala de nuevo. |
| `Get-GpuVMInstalledApp` | `-Name`. Las apps del catálogo instaladas en una VM: se revisan dentro de Windows mientras está encendida; apagada, las últimas que se vieron. |
| `Uninstall-GpuVMApp` | `-Name`, `-App`. Desinstala apps con el desinstalador de cada una, en silencio (enciende la VM si hace falta). El de Battle.net no tiene modo silencioso: se abre en el escritorio de la VM para terminarlo ahí. |
| `Add-GpuVMIso` / `Remove-GpuVMIso` | Recuerda un ISO en la biblioteca / lo olvida (el archivo queda). |
| `Get-GpuVMDisk` / `Restore-GpuVM` / `Remove-GpuVMDisk` | Los discos de la carpeta de GpuVM / vuelve a crear una VM con un disco conservado / borra un disco libre. |
| `Get-GpuVMBase` / `Remove-GpuVMBase` | Los Windows preparados (uno por ISO y edición) / borra uno; la próxima VM con ese Windows lo vuelve a preparar. |
| `Save-GpuVMProfile` / `Remove-GpuVMProfile` | Crea o actualiza un perfil propio / lo borra. |
| `New-GpuVMTemplate` / `Get-GpuVMTemplate` / `Remove-GpuVMTemplate` | Guarda una VM apagada como plantilla / lista las plantillas (con `stale`, `updating` y `layers`) / borra una sobre la que no hay VMs. |
| `Update-GpuVMTemplate` | `-Name` o `-Stale` (todas las que lo necesiten), `-Force`. Pone una plantilla al día con el Sunshine de este GpuVM (y el agente, si es de agentes) como una capa de solo lectura encima: una copia temporal recibe la instalación una vez, se apaga limpio y su disco pasa a ser la capa más nueva, así las copias no lo instalan una por una. Las copias anteriores conservan su capa. La app ejecuta `-Stale` 10 minutos después de abrir y cada hora; esa ejecución espera, y lo intenta más tarde, mientras la copia no cabe en la memoria libre, una sesión de agente está trabajando o hay una máquina desechable encendida. |
| `New-GpuVMSharedDisk` / `Get-GpuVMSharedDisk` / `Connect-GpuVMSharedDisk` / `Disconnect-GpuVMSharedDisk` / `Import-GpuVMSharedDisk` / `Remove-GpuVMSharedDisk` | Discos compartidos: crear, listar, conectar, desconectar, copiar a uno una carpeta de este equipo, borrar. |
| `Move-GpuVMHyperVMachine` | `-Name` (opcional). Pasa al Host Compute Service las máquinas que GpuVM creó con Hyper-V antes de la 1.2: el mismo disco, puntos de restauración, ajustes y contraseña guardada. Una máquina encendida en Hyper-V se deja hasta que se apague allí; los discos compartidos hay que volver a conectarlos. La app lo ejecuta al abrirse. Necesita administrador; admite `-WhatIf`. |
| `Get-GpuVMRestorePoint` / `New-GpuVMRestorePoint` / `Restore-GpuVMRestorePoint` / `Remove-GpuVMRestorePoint` | Puntos de restauración de una VM apagada: listar, guardar, volver (`-SaveCurrent` guarda antes cómo está ahora como un punto nuevo), borrar. |
| `Export-GpuVM` / `Get-GpuVMImportInfo` / `Import-GpuVM` | Guarda una VM apagada en un solo archivo `.gpuvm`, sin su contraseña de Windows / lee qué contiene un archivo / crea una VM desde él, con su propia identidad de streaming. |
| `Set-GpuVMDisposable` / `Remove-GpuVMDisposable` | Conserva una máquina desechable como una normal / borra las máquinas desechables apagadas. |
| `Send-GpuVMFile` / `Get-GpuVMExplorerSelection` | Copia archivos y carpetas de este equipo, o de otra VM encendida, al `Desktop\Received` de una VM / lo seleccionado en el Explorador de archivos de una VM. |
| `Stop-GpuVMTransfer` | `-TransferId`. Cancela el `Send-GpuVMFile` iniciado con ese `-TransferId`. |
| `Set-GpuVMUse` / `Install-GpuVMAgent` / `Uninstall-GpuVMAgent` | Convierte una VM en máquina de agentes o la devuelve a una persona / instala o quita el agente de GpuVM dentro de ella. Los demás comandos `*-GpuVMAgent*` atienden a la sección [Agentes](/docs/es/agents/) y al servidor MCP. |
| `Get-GpuVMLockStatus` | `-Name` (opcional). Si esta edición de Windows admite el [bloqueo con contraseña](/docs/es/lock/), la preferencia de inactividad y el estado del bloqueo de cada máquina (`plain`, `locked`, `unlocked` o `damaged`), con lo que queda fuera de su cifrado. |
| `Lock-GpuVM` | `-Name` o `-All`. Apaga una máquina con bloqueo (limpiamente y, si no, a la fuerza) y bloquea su disco cifrado. |
| `Get-GpuVMCapture` | `-Name`. Las capturas guardadas en el disco cifrado de una máquina desbloqueada. Exportar una (`Export-GpuVMCapture`) es solo para la app. |
| `Start-GpuVMWipeFreeSpace` / `Get-GpuVMWipeFreeSpace` / `Stop-GpuVMWipeFreeSpace` | Sobrescribe el espacio libre de una unidad en tres pasadas / su avance / lo detiene. Las máquinas no encienden mientras corre. |

`Remove-GpuVM`, `Remove-GpuVMDisk`, `Remove-GpuVMBase`, `Remove-GpuVMSharedDisk`, `Remove-GpuVMTemplate`, `Remove-GpuVMRestorePoint` y `Uninstall-GpuVMAgent` piden confirmación en UAC, desde la app y desde la consola ([Arquitectura](/docs/es/architecture/#entre-la-app-y-el-servicio)). Todo comando sobre una máquina bloqueada se rechaza con el código `locked`, y desbloquear, ponerle bloqueo a una máquina, cambiar su contraseña y quitarlo solo funcionan desde la app ([Bloqueo con contraseña](/docs/es/lock/#mientras-está-bloqueada)).

### Set-GpuVMStreamingClient

| Parámetro | |
|---|---|
| `-Name` | Obligatorio. |
| `-Resolution` | Por ejemplo `2560x1440`. |
| `-Fps` | De 10 a 480, o `0` para la frecuencia del monitor del equipo, que se lee cada vez que se abre la VM. |
| `-BitrateKbps` | De 0 a 500000; `0` deja que el visor lo elija según la resolución y los FPS. |
| `-Codec` | `auto`, `H.264`, `HEVC` o `AV1`. |
| `-DisplayMode` | `fullscreen`, `windowed` (una ventana del tamaño de la resolución que se puede redimensionar) o `borderless`. |
| `-VSync` | `true` o `false`. Sin indicarlo, queda como está. |
| `-FramePacing` | `true` o `false`. Se apaga siempre que la sincronización vertical está apagada. |
| `-Mouse` | `capture` (la VM toma el mouse, para juegos) o `absolute` (el puntero se mueve libre, como en escritorio remoto). |
| `-Monitor` | El monitor donde se abre la VM: un `id` de `Get-GpuVMMonitor`, `primary`, o `default` para seguir lo elegido en Ajustes de la app. |

```powershell
gpuvm call Set-GpuVMStreamingClient '{"Name":"win11","Fps":0,"VSync":true,"FramePacing":false,"Mouse":"capture"}'   # el uso «Juegos»
```
