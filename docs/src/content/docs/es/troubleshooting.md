---
title: Problemas y límites conocidos
description: Pantalla negra, imagen que se traba, avisos de administrador, mandos, sincronización del driver, Plataforma de máquina virtual, anti-cheat, selección de GPU y otros límites conocidos de GPU-PV.
---

## Pantalla negra

Las causas habituales, en orden:

1. **Sunshine está capturando la pantalla básica de la VM** en lugar de la virtual. **Encender y abrir** apunta Sunshine a la pantalla virtual cada vez. Si avisa que Sunshine no ve la pantalla virtual, revisa `C:\GpuVM\setup.log` dentro de la VM.
2. **El driver de la VM no coincide con el del host** (después de actualizar el driver de NVIDIA). Al abrirla desde la app se sincroniza solo si la VM está apagada; o ejecuta `gpuvm sync-driver -Name <vm>` con la VM apagada.
3. **Escritorio remoto se llevó la sesión** de la pantalla de la GPU. Cierra Escritorio remoto y vuelve a usar **Encender y abrir**: con la contraseña del invitado guardada, GpuVM devuelve la sesión a la consola.

Las máquinas no tienen ventana de consola; para llegar al Windows de la VM sin el streaming, Escritorio remoto sigue disponible como respaldo.

Problema abierto: Sunshine puede decir "Display device configuration API is temporarily unavailable" y no cambiar la resolución.

## La imagen se traba o va lenta

Las máquinas comparten la GPU de este equipo mediante GPU-PV. Cuando otro programa usa mucho la GPU (un juego, trabajo en 3D, muchos videos), a la máquina le queda menos para dibujar y codificar su imagen, y puede trabarse. Cierra ese programa o baja lo que dibuja.

Los hologramas y escenas de GpuVM se detienen mientras se muestra la imagen de una máquina, y se dibujan a 30 FPS mientras GpuVM no tiene el foco. Si una máquina sigue conectada mientras estás en Inicio, siguen dibujándose:

- Baja **Fluidez de las animaciones** y **Calidad de las animaciones** en **Ajustes → Apariencia** ([Ajustes](/docs/es/using-the-app/#ajustes)).
- O pon **Ajustes → Ventana → Al volver a Inicio desde una máquina** en **Desconectarla**.

## Un programa espera permiso de administrador

Los avisos de administrador de Windows no se dibujan en la imagen de la máquina; GpuVM los muestra por su cuenta, bajando desde arriba de la imagen o en una tarjeta encima de todo, con **Permitir** y **Rechazar** ([Avisos de administrador](/docs/es/using-the-app/#avisos-de-administrador)). Si no aparece ninguno:

- GpuVM tiene que estar abierto (en la ventana, en la bandeja o en el modo solo de avisos después de salir): los avisos salen de la app.
- GpuVM necesita la contraseña de Windows de la VM; sin ella, la VM muestra un aviso que la pide.
- El vigilante se instala la primera vez que la VM se abre desde GpuVM; ábrela una vez con **Abrir**.

## Las ventanas se abren donde no las veo

Las VMs que comparten la GPU tienen una salida oculta extra de 1024×768; si quedaba como pantalla principal, las ventanas nuevas (Steam, instaladores) se abrían ahí en vez de en la pantalla transmitida. **Encender y abrir** lo corrige solo: deja la pantalla virtual como la única y principal. Necesita la contraseña del invitado; si todavía falta una ventana, vuelve a abrir la VM desde la app.

## Alt+F4 cerró el stream

Ya no: en pantalla completa, Alt+F4, Alt+Tab y la tecla Windows van a la VM. Para salir del stream, presiona **Ctrl+Alt+Shift+Q**. Las VMs creadas antes de este cambio también lo reciben la próxima vez que se abren.

## El mando no funciona

GpuVM instala el controlador de mandos (ViGEmBus) la primera vez que abre la VM, con la contraseña del invitado guardada; después Sunshine se reinicia para usarlo. Si un control no responde, vuelve a abrir la VM desde GpuVM y revisa que el control funcione en este equipo.

- GpuVM lee los controles de Xbox y los que se presentan como uno (XInput). Un control de PlayStation o de Switch necesita un programa que lo presente como un control de Xbox.
- La máquina recibe el control mientras su imagen está al frente.
- **Otro programa oculta tu control**: un programa de este equipo se lo quita a los demás, casi siempre con [HidHide](https://github.com/nefarius/HidHide). Cierra ese programa o deja pasar el control en los ajustes de HidHide; GpuVM lo toma en un segundo.

## Sincronizar el driver

El invitado tiene que usar **la misma versión de driver que el host**. Después de actualizar el driver de NVIDIA:

- En la app aparece un aviso en la VM; se actualiza solo la próxima vez que la enciendas desde la app, o en el momento con **Actualizar ahora** / **Apagar y actualizar**.
- Desde la [CLI](/docs/es/cli/): `gpuvm sync-driver -Name <vm>` (VM apagada), o agrega `-ShutdownIfRunning`.
- `gpuvm list` muestra si el driver de cada VM está sincronizado.

## El primer inicio tarda

El primer inicio instala Windows y el streaming, y después reinicia una vez. **Encender y abrir** espera a Windows y a Sunshine, y lo indica en el botón. Si Sunshine nunca responde, el error remite a `C:\GpuVM\setup.log` dentro de la VM. Si la VM está apagada o en pausa, abrirla lo dice al instante en vez de esperar una dirección.

## Una segunda máquina tarda más en encender

Mientras una máquina con la GPU está encendida, Windows a veces retiene el dispositivo de la GPU cuando enciende una segunda. GpuVM ve que la máquina no ha corrido a los 5 segundos y la vuelve a encender, así que ese arranque tarda hasta unos 12 segundos en vez de menos de 2. La primera máquina y las máquinas sin GPU no se ven afectadas.

## La Plataforma de máquina virtual está desactivada

GpuVM ejecuta las máquinas en la Plataforma de máquina virtual de Windows. Si está desactivada, la app muestra **Activa la Plataforma de máquina virtual**:

1. Presiona **Activar**.
2. Presiona **Reiniciar ahora** (guarda tu trabajo antes): Windows termina de activarla cuando el equipo vuelve a iniciar. También sirve reiniciar más tarde como siempre.

Desde la CLI: `gpuvm call Enable-GpuVMPlatform` y después `gpuvm call Restart-GpuVMHost`. `gpuvm call Get-GpuVMPlatform` muestra el estado; `restartPending` significa que está activada y esperando el reinicio. Si la app dice que la Plataforma de máquina virtual no está disponible, este Windows no puede ejecutar máquinas virtuales: confirma que sea Windows 10 u 11 de 64 bits y que la virtualización esté activada en el BIOS/UEFI.

## La app dice que el servicio de GpuVM está detenido o falta

La app corre sin permisos de administrador y le pide al servicio **GpuVM** que maneje las máquinas. Con el servicio en **Manual**, inícialo con **Iniciar servicio**, o cámbialo a **Con GpuVM** en **Ajustes → Servicio** ([Ajustes](/docs/es/using-the-app/#ajustes)). Si falta (por ejemplo, tras una actualización fallida), **Reparar** lo vuelve a registrar después de un aviso de UAC; reinstalar GpuVM hace lo mismo.

## No hay audio

El sonido de la VM sale del altavoz USB de GpuVM, **Altavoces (GpuVM Audio)** ([Streaming](/docs/es/streaming/#audio)). **Encender y abrir** lo instala, lo reconecta y apunta Sunshine a él (`virtual_sink`) cuando falta, siempre que la contraseña de Windows de la VM esté guardada en GpuVM. Dentro de la VM, el estado del servidor está en `C:\ProgramData\GpuVM\Audio\status.json`. Sin la contraseña, al abrir la VM aparece un aviso. Si el perfil tiene `"audio": "none"`, no se instala ningún dispositivo de audio.

## Falla el emparejamiento

Usa **Volver a emparejar el visor** en el menú **⋯**. Si falta el visor, la app lo dice: vuelve a instalar GpuVM.

## La VM no enciende por falta de memoria

La memoria fija de una VM tiene que estar libre al encenderla. Cierra programas o baja la memoria de la VM en su sección **Máquina**, o ábrela con **Abrir con N GB** cuando la app lo ofrece (o con `-Override '{"vm":{"memoryGB":6}}'`).

## Reportar un problema

**Ajustes → Servicio → Informe de diagnóstico → Guardar informe** guarda en Descargas un archivo de texto con los registros de la app y del servicio. Revísalo y adjúntalo al reporte. Cada error que GpuVM muestra, o que le devuelve el servicio, está ahí con su hora.

## Límites conocidos de GPU-PV

- **Pantalla:** las máquinas no tienen ventana de consola; se ven con el streaming.
- **Audio:** la VM no tiene tarjeta de sonido; el altavoz USB propio de GpuVM se la da.
- **Driver:** el invitado tiene que usar la misma versión que el host (ver arriba).
- **Selección de GPU:** una máquina recibe una GPU del fabricante de su perfil (`gpu.match`: NVIDIA, Intel o AMD). Si este equipo no tiene una GPU de ese fabricante que Windows pueda compartir, Windows elige una, y `check` lo advierte.
- **Sin puntos de control ni estado guardado:** la VM se apaga directamente. GpuVM tiene sus propios [puntos de restauración](/docs/es/using-the-app/#puntos-de-restauración).
- **Anti-cheat:** algunos sistemas anti-cheat bloquean las máquinas virtuales.
