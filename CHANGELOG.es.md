# Registro de cambios

Aquí se documentan los cambios importantes de GpuVM. El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/) y el proyecto usa [versionado semántico](https://semver.org/lang/es/).

[English](CHANGELOG.md)

Los cambios que esperan la próxima versión van en **Sin publicar**, arriba (esa sección solo existe mientras haya alguno y el sitio de documentación no la muestra); `scripts/release.py` la convierte en la versión nueva.

## [1.7.1] - 2026-12-24

### Corregido
- «El visor se cerró al iniciar», que aparece cuando el visor no puede arrancar, salía siempre en inglés. Ahora también está en español y en chino.
- Actualizar una plantilla podía borrar un disco que usa una máquina, y con él su Windows, si `template.json` se había recuperado de un respaldo. Ahora ese disco se queda.
- Borrar una plantilla, o limpiar lo que dejó una actualización interrumpida, se rechaza mientras no se pueda leer el disco de una máquina o, al actualizar, mientras haya una máquina bloqueada: podría depender de él.
- Una máquina nueva cuyos ajustes no se podían guardar (por un disco lleno, por ejemplo) quedaba a medio crear, con el nombre ocupado y sin forma de borrarla. Ahora no queda nada de ella.
- Si se cortaba la luz mientras se creaba una máquina, quedaba a medio crear, con el nombre ocupado, y GpuVM no podía borrarla. Ahora se borra desde su menú.
- Una máquina no se enciende, ni se abre su imagen, mientras Windows no pueda decir qué direcciones y rutas tiene esta PC: podía quedar en el rango de una VPN o de tu propia red, o el visor sin sus bloqueos.
- Cuando Windows rechazaba un cambio en los filtros de red de GpuVM, podía quedar alguno viejo sin que nadie lo supiera, como el permiso hacia una dirección que ahora tiene otra máquina. Ahora se deshace todo el cambio y se avisa.
- El filtro que impide a las máquinas con red compartida llegar a las otras direcciones de esta PC se revisa cada minuto, y no solo cuando cambia una dirección.
- Cualquier programa de esta PC podía impedir que se encendieran las máquinas aisladas si tomaba el nombre del candado de red de GpuVM. Ahora el candado es un archivo que solo Windows y los administradores pueden tocar.
- La carpeta de GpuVM también se recupera para los administradores cuando sus permisos tienen una entrada que GpuVM no puede leer o que se aplica con una condición.
- Encender o apagar una máquina podía esperar hasta cinco minutos, o no esperar a otra, cuando otro programa de este equipo había tomado el nombre del candado de encendido de GpuVM. Ahora también es un archivo protegido.
- La configuración de una máquina podía perderse si Windows fallaba a mitad de guardarla. Ahora se intenta de nuevo, y la copia nueva nunca se borra cuando es la única que queda.
- Copiar el disco de una plantilla, o aplicar Windows en uno, podía darse por terminado cuando una escritura quedaba corta o no se podía leer su resultado. Ahora es un error.
- **Plataforma de máquina virtual** podía quedarse en «Desconocido» hasta reiniciar el servicio después de leer las imágenes de un ISO, y los monitores podían salir vacíos mientras se conectaba uno.
- El puntero retenido dentro de la imagen podía quedarse ahí después de un aviso de administrador, o con la imagen en parte fuera de la pantalla.
- Un comando que un agente corre en una máquina siempre responde a tiempo, y al agotarse el tiempo termina todo lo que el comando inició. Un programa que no dejaba de escribir, o que dejaba otro abierto, podía hacerlo esperar para siempre.

### Seguridad
- Dentro de las máquinas, el agente de GpuVM nunca inicia su ayudante de sesión para un administrador cuando Windows no puede decir quién inició sesión, nunca sigue un enlace al leer o escribir un archivo para el servicio, y no deja copias de una contraseña en la memoria. Las máquinas reciben el agente nuevo (0.7.1) la próxima vez que GpuVM lo actualiza.
- El bloqueo de máquinas no deja copias sueltas de una contraseña o clave de recuperación en la memoria, y una respuesta que BitLocker no da es un error: un bloqueo que no se podía leer contaba como abierto.
- El inicio de sesión de Sunshine no se envía cuando Windows no puede comprobar su certificado.
- Se rechazan los archivos que suelta un programa que oculta quién es, y una lista de archivos copiada o soltada se comprueba antes de que Windows la lea.
- Los programas del instalador ya no llevan dentro las carpetas de la PC que los compiló.

## [1.7.0] - 2026-12-23

### Agregado
- **Chino simplificado.** GpuVM habla chino además de español e inglés: la app, la bandeja y las notificaciones siguen el idioma de Windows o el elegido en **Ajustes → Apariencia → Idioma**, y la confirmación de administrador y el instalador siguen el de Windows. El README y las páginas de introducción, requisitos e instalación de la documentación también están en chino. Gracias a [SkyearGuan](https://github.com/SkyearGuan) ([#50](https://github.com/alenj0x1/gpuvm/pull/50)).

### Corregido
- Una lista o un menú abierto justo después de desplazar la página podía cerrarse solo antes de que eligieras algo. Ahora se cierra únicamente cuando la página se mueve debajo.

### Seguridad
- Enviar un archivo a una máquina nunca lee uno que solo los administradores pueden leer. Se le escapaban los archivos que nombran el otro grupo de administradores de Windows, el de las cuentas de esta PC.

## [1.6.2] - 2026-12-23

### Agregado
- Cuando hay un control conectado pero otro programa lo oculta a los demás (HidHide), la imagen avisa **Otro programa oculta tu control**, en vez de que el control simplemente no funcione en la máquina.
- La página **Agentes** muestra en **Solicitudes** las que se quedaron sin tiempo y sin tu respuesta (las últimas cinco del último día, mientras el servicio de GpuVM siga en marcha), marcadas **Sin respuesta**. Las entregas ya mostraban las suyas como **Vencido**.

### Cambiado
- El registro del servicio, que va en **Ajustes → Servicio → Guardar informe**, ahora dice cuándo se creó una máquina (para ti, para qué agente o desde la consola, con qué plantilla y cuánto tardó), cuándo falló una creación y por qué (como máximo 30 por hora de las que no pediste tú), y cuándo venció sin respuesta una solicitud o una entrega de un agente. Esas líneas nunca llevan el nombre de la máquina, el del archivo ni lo que el agente escribió en su solicitud, y nada que escriba un agente puede pasar por una línea del registro.
- El registro del servicio y el de energía dicen de qué máquina habla cada línea por su identificador y no por su nombre, así una máquina que bloquees después no deja ahí su nombre.

### Corregido
- Los controles vuelven a funcionar en las máquinas. Desde que el visor corre en su sandbox, Windows no le entrega ningún control; ahora la app de GpuVM los lee (los de Xbox y los que se presentan como uno, hasta cuatro) y se los pasa al visor, con vibración. Solo la máquina cuya imagen está al frente recibe lo que presionas. Lo que presionaste antes de salir de la imagen nunca llega después, y un botón que ya tienes presionado al volver a ella cuenta cuando lo presionas otra vez.
- Cuando un agente pedía permiso, ofrecía un archivo o te necesitaba con GpuVM cerrado, nadie te avisaba y la solicitud vencía en silencio. Ahora GpuVM arranca en la bandeja, sin abrir su ventana ni quitarte el foco, y muestra su notificación de siempre. Desde ahí no se aprueba nada: sigues respondiendo en GpuVM.
- Con GpuVM cerrado, un agente que corre como administrador abría GpuVM también como administrador al mostrarte una máquina. Ahora GpuVM se abre como lo abrirías tú, sin esos permisos.
- Lo que un agente había pedido se retira cuando detienes su sesión o cuando el agente se cierra, en vez de seguir esperando y terminar como vencido; al agente detenido se le dice eso.
- El primer arranque después de instalar ya no escribe "viewer sandbox: The GpuVM service isn't running." en el registro de GpuVM: espera al servicio, que arranca con la app, y solo lo escribe si el servicio está en marcha y aun así no responde.
- Algunos mensajes sobre los agentes y sus solicitudes, sus máquinas, el bloqueo y los filtros de red salían en inglés con la app en español.
- Abrir una máquina, o la grabación que hace el agente de ella, justo después de que arrancara su Windows podía fallar con «Failed to initialize video capture/encoding. Is a display connected and turned on? (Error 503)», porque la pantalla de la máquina todavía no estaba lista. Ahora GpuVM espera un momento y la abre una vez más antes de mostrar el error.
- Borrar o apagar una máquina mientras la grabación del agente todavía la abría ya no deja «The viewer closed before showing the picture» como error en el registro de GpuVM.
- Si GpuVM se había cerrado de golpe con una máquina en pantalla, a un agente que volvía a abrirla se le decía que ya la estabas viendo cuando GpuVM apenas arrancaba. Ahora espera a que salga la imagen.
- Cuando un agente abría una máquina en pantalla completa mientras estabas en otro programa, la ventana de GpuVM podía quedarse vacía encima de la imagen. Ahora la imagen sale encima.
- La confirmación de administrador para borrar algo seguía en pantalla después de sus dos minutos, cuando responder **Sí** ya no hacía nada y el error no decía por qué. Ahora se cierra sola y GpuVM avisa que venció.
- Con la app en español, los archivos enviados desde los paneles **Archivos** y **Portapapeles** de una máquina llegaban a una segunda carpeta, **Recibidos**, en vez de a la carpeta **Received** de la máquina.
- Cuando el servicio tardaba más de tres minutos en contestar, una acción que esperaba detrás decía «La operación tardó demasiado; vuelve a intentarlo.» y aun así podía ocurrir después. Ya no.
- Si tomabas el control de una máquina justo cuando terminaba un comando del agente, el aviso sobre la imagen podía seguir diciendo que el agente estaba trabajando, con **Tomar el control**, hasta que cambiara otra cosa.

## [1.6.1] - 2026-12-09

### Cambiado
- El dock de solicitudes y la página **Agentes** muestran las palabras del agente sin la línea vertical a su lado.
- **Ajustes → Servicio → Guardar informe** es más rápido con registros largos: lee solo el final de cada registro, las 3000 líneas que guarda el informe, en lugar del archivo entero. El informe es el mismo.

### Corregido
- Detener el servicio de GpuVM desde **Ajustes** ya no anota «El servicio de GpuVM se está deteniendo/está detenido» como errores en el registro de GpuVM ni en el informe de diagnóstico: es un estado que elegiste, no un error.
- **Guardar 30 s** en el panel lateral del visor seguía sin poder usarse después de activar **Guardar los últimos 30 s** en **Ajustes → Capturas**: el panel se quedaba con el ajuste que había leído antes. Ahora lo sigue.
- Abrir una máquina, o la grabación que hace el agente de ella, podía fallar con «Sunshine no responde», «Socket operation timed out» o «Failed to connect to» cuando la máquina se reiniciaba mientras se abría, como cuando **Apagar y aplicar** cambiaba **Juegos** justo después de que arrancara, y la siguiente apertura tardaba un minuto más; además, open_viewer de un agente podía responder que el visor se cerró cuando solo había fallado la apertura de la grabación. Ahora la apertura espera a que la máquina y su streaming vuelvan, empieza de nuevo cuando la máquina se reinició y volvió mientras esperaba, y abrir la máquina mientras el visor de la grabación aún arranca muestra la imagen cuando está lista, en vez de nunca.
- Apagar una máquina desechable podía dejar un error en el registro del servicio cuando la app la borraba mientras aún se apagaba. Ahora el apagado de una máquina y su borrado se turnan.
- **Conservar** una máquina desechable recién creada, o que se estaba abriendo, podía deshacerse unos segundos después: GpuVM, al terminar de preparar la máquina, guardaba su estado tal como lo había leído antes, y la máquina volvía a contar como desechable, así que podía borrarse al apagarla y no podía guardar puntos de restauración. Ahora conservar una máquina siempre se mantiene, los guardados del estado de una máquina se turnan, y lo que GpuVM termina de preparar mientras una máquina se abre guarda solo lo que cambió, así que ya no deshace un ajuste que cambiaste mientras tanto.
- Un agente podía pedirle a GpuVM que te diera menos de un minuto para responderle, hasta 10 segundos, aunque **Ajustes → Agentes → Tiempo para responder** empieza en 1 minuto; un tiempo de menos de un minuto guardado a mano también contaba. Ahora siempre tienes al menos 1 minuto, y `Set-GpuVMAgentSettings -ApprovalTimeoutSec` rechaza menos de 60.
- **Permitir en esta tarea** en lo que pide un agente seguía permitiendo sus siguientes pedidos del mismo tipo en esa máquina después de que la soltaba y la volvía a tomar, incluso para otra tarea. Ahora termina cuando el agente suelta la máquina, así que una tarea nueva te vuelve a preguntar.
- **restore_point_revert** de un agente nunca encontraba el punto de restauración que nombraba, aun después de que la persona lo permitiera, y respondía que no existía. Ahora lo encuentra por su id o su nombre.
- Un agente cuya solicitud vencía en GpuVM justo cuando terminaba su espera por tu respuesta recibía que aún no habías respondido y que lo intentara más tarde, aunque la solicitud ya no existía. Ahora recibe que la solicitud venció sin respuesta, como cuando vence mientras el agente espera.
- Pulsar **Ajustes → Servicio → Guardar informe** dos veces en el mismo segundo dejaba solo el segundo informe: se guardaba encima del primero. Otro informe en el mismo segundo ahora se guarda como `GpuVM-report-<hora> (2).txt`, `(3)`…, nunca encima de uno anterior.
- Un agente que pedía tu permiso con una espera corta retiraba la solicitud apenas terminaba su espera, así que el dock la mostraba solo un momento. Ahora una solicitud queda abierta al menos un minuto, el **Tiempo para responder** más corto.
- Si le devolvías una máquina a su agente (**Volver al agente** o Ctrl+Alt+Shift+A) y volvías a tomar el control a los pocos segundos, con un clic, una tecla o **Tomar el control**, el siguiente **Volver al agente** a veces no hacía nada: la muesca de estado dejaba de decir **Tomaste el control** unos segundos y el agente seguía esperando con la máquina en pausa. GpuVM confundía tu nueva toma de control con la que acababas de terminar. Ahora devolver la máquina funciona siempre, también si presionas Ctrl+Alt+Shift+A justo después del clic o la tecla que tomó el control, antes de que GpuVM pausara al agente.
- **Desconectar** en **Acciones** del panel lateral cierra la imagen de inmediato, igual que **Inicio** cuando **Al volver a Inicio desde una máquina** está en **Desconectarla**: antes, la imagen volvía a crecer a todo el ancho mientras el panel se deslizaba y luego desaparecía. Cambiar a otra máquina desde **Máquinas** del panel también oculta de inmediato la imagen anterior; antes, seguía en pantalla hasta que se abría la nueva.
- Cuando un agente abre la imagen de una máquina mientras escribes en otro programa, la imagen pasa al frente y el teclado se queda en tu programa; antes, la imagen te lo quitaba.
- Unos 300 mensajes que muestra el servicio mientras trabaja (los pasos de una tarea, sus errores y avisos, como el error de **Juegos** cuando los archivos de NVIDIA no están en el Windows de la máquina) y el progreso de **Importar carpeta** en un disco compartido de la **Biblioteca** salían en inglés con GpuVM en español. Ahora están en español, y un mensaje muy largo ya no detiene la app medio segundo mientras se traduce.
- Un doble clic en el borde del panel lateral del visor no lo devolvía a su ancho de siempre: cada clic guardaba el ancho que tenía.
- Cuando un agente pedía mostrarte una máquina mientras otra tarea corría en ella, como una instalación, la imagen no se abría si esa tarea tardaba más de tres minutos. Ahora se abre cuando la tarea termina, dure lo que dure.
- Renombrar una máquina que se había detenido sola, o cuyo arranque había fallado, se rechazaba como si estuviera encendida. Renombrar una que estaba arrancando podía detener ese arranque; ahora ese cambio de nombre se rechaza hasta que la máquina esté apagada.
- Una máquina cuyo arranque fallaba conservaba el puerto de red que ese arranque ya había borrado, y un puerto que Windows no podía borrar al arrancar quedaba sin borrar. Ahora el puerto se olvida una vez borrado, y uno que aún no se puede borrar se borra después, como tras un apagado.
- Una llamada que un agente hacía justo al cerrar su sesión MCP podía abrir igual una conexión nueva con GpuVM después de que la sesión terminara.
- **open_viewer** revisa primero **waitSeconds**, y una herramienta de entrada (**click**, **act**…) revisa **screenshotAfter** antes de que la entrada llegue a la máquina: un valor incorrecto se responde con un error y no cambia nada.
- **restore_point_create** indica en su esquema los 60 caracteres que GpuVM permite en una etiqueta, así que un agente conoce el límite antes de llamarla.
- Después de que un agente retiraba su pedido con **cancel_request**, su siguiente llamada podía decirle también que le habías devuelto la máquina, aunque nunca la tuviste.
- Si tomabas el control de una máquina con una tecla mientras su agente trabajaba y se la devolvías enseguida con Ctrl+Alt+Shift+A, Windows podía quedarse con Ctrl y Alt presionadas para todos los programas: el siguiente Escape mandaba la imagen detrás de la ventana de GpuVM, y las teclas que escribías después se volvían atajos. Ahora el visor deja que Windows vea soltarse esas teclas.

## [1.6.0] - 2026-12-07

### Agregado
- **Modo juegos.** Una máquina que comparte la GPU tiene **Juegos** en su sección **Máquina**: prepara el Windows de la máquina para juegos con la GPU NVIDIA de tu PC, y lo deja tal como viene cuando está desactivado. Sus opciones, todas activadas al principio:
  - **Directo a la GPU:** los juegos dibujan y muestran cada cuadro en la GPU, sin copiarlo antes a la pantalla de Windows, con más cuadros y menos retraso.
  - **Procesadores siempre activos:** los procesadores de la máquina no se duermen entre cuadros, con cerca de 10 % más cuadros (usa más procesador de tu PC mientras la máquina está encendida).
  - **OpenGL y Vulkan:** las apps de OpenGL dibujan en la GPU en lugar del procesador, y los juegos de Vulkan arrancan, a la frecuencia de tu monitor con sincronización vertical.
  - **DLSS:** los juegos compatibles con NVIDIA DLSS lo encuentran.
  - **Actualizaciones de NVIDIA:** el actualizador de NVIDIA puede traer versiones nuevas de DLSS; desactivado, una regla del firewall de la máquina lo bloquea.

  Las opciones que cambian archivos de Windows lo dicen, con lo que arriesgan (algunos antitrampas pueden rechazar los archivos de GpuVM). Actualizar el driver de la máquina los conserva, y desactivar el modo juegos devuelve los archivos propios de NVIDIA. Un cambio que no puede terminar deja la máquina como estaba. Su comando, `Set-GpuVMGames`, solo se ejecuta desde la app.

### Corregido
- Una copia de una plantilla hecha sin la GPU (máquinas para agentes, máquinas desechables) a la que le dabas la GPU no tenía el driver de NVIDIA en su Windows, así que no tenía GPU. Una copia que comparte la GPU ahora recibe el driver de este equipo al crearse, salvo que su plantilla ya tenga el mismo. Una máquina que comparte la GPU y cuyo Windows todavía no tiene el driver ahora lo avisa, con **Actualizar driver**.
- Una máquina desechable se borraba cuando **Apagar y aplicar** le cambiaba la GPU o **Apagar y actualizar** su driver: GpuVM la tomaba por una que un agente ya había terminado de usar, porque estaba apagada. Ahora se queda mientras se reinicia.
- **Rechazar** o **Permitir** en la tarjeta de GpuVM de un aviso de administrador a veces fallaba con «No se pudo responder el aviso», y el aviso seguía abierto: el Windows de la máquina puede tardar varios segundos en mostrar el aviso mientras se envía su imagen, y la respuesta llegaba antes. Ahora la respuesta espera a que el aviso esté.
- Un agente que borraba una máquina y después tomaba o creaba otra podía pedirle a GpuVM que se la mostrara y no recibir imagen: GpuVM seguía contando la borrada como la máquina que tenía. Ahora abre la que el agente tiene.

## [1.5.1] - 2026-12-06

### Corregido
- La ventana de GpuVM gastaba hasta un tercio de un hilo del procesador y la GPU aunque no la estuvieras mirando, y los juegos de tus máquinas lo notaban. Sus animaciones ahora se detienen mientras la ventana está minimizada, en la bandeja, en otro escritorio o casi del todo tapada por otras ventanas, y las que no se ven (más abajo en la página o detrás de la imagen) ya no se dibujan. Nada se ve distinto.
- Una pestaña de la página de una máquina o de la Biblioteca (**Máquina**, **Imagen y control**…) a veces dejaba la página donde estaba en vez de llevarte a su sección: el desplazamiento esperaba cuadros que la ventana no estaba dibujando. Ahora siempre termina en la sección.
- La actualización automática de plantillas encendía su copia temporal sin revisar la memoria libre, así que con una máquina encendida fallaba al arrancar («0x800705AA») una vez al día, y podía quitarle la memoria a una sesión de agente que estaba por usarla. Ahora espera, y lo intenta más tarde, mientras la copia no cabe en la memoria libre, mientras una sesión de agente está trabajando (actuó en los últimos 10 minutos o tiene una máquina) o mientras hay una máquina desechable encendida; la espera se anota una sola vez en el registro del servicio. Además espera 10 minutos después de abrir GpuVM en vez de 1. `Update-GpuVMTemplate -Name` dice cuánta memoria necesita la copia en vez de fallar al encenderla.
- Cuando la configuración de Sunshine fallaba en la copia temporal de una actualización de plantilla, el error ahora dice por qué.
- Una línea de comandos de `gpuvm-host` mal escrita se muestra en la consola y ya no se anota en el registro del servicio.
- Detener el servicio de GpuVM siempre tardaba 5 segundos más de lo necesario: esperaba la solicitud con la que la app sigue lo que hacen los agentes, que solo termina sola a los 10 segundos. Esa solicitud ahora termina en cuanto el servicio empieza a detenerse; los trabajos igual terminan.
- Mientras el servicio se detenía (con un trabajo en curso que puede tardar minutos), GpuVM decía que estaba **detenido** y ofrecía **Iniciar servicio**, que no hacía nada. Ahora dice al instante que se está deteniendo, con palabras simples qué espera («la actualización de la plantilla»), y **Iniciar** se activa cuando de verdad se detuvo, también en **Ajustes → Servicio**. Cuando el servicio inicia con GpuVM o con Windows, GpuVM ya no espera 30 segundos para decirlo, y lo vuelve a iniciar cuando se detuvo.

## [1.5.0] - 2026-12-02

### Cambiado
- **Color completo.** La imagen se transmite en 4:4:4: el texto de color, las líneas finas y los detalles pequeños conservan su color (con 4:2:0, una línea roja de 1 píxel salía gris rosado). Donde la GPU de este PC no puede decodificarlo, o la máquina no tiene GPU, la imagen sigue en 4:2:0. El bitrate por defecto se duplica para eso, dentro de este PC.
- Las grabaciones y los clips de los últimos 30 s se guardan en H.264, que cualquier reproductor abre, sin la extensión HEVC de Microsoft: a 60 fps mientras grabas, o al ritmo de la imagen después de detener (**Ajustes → Capturas → Grabaciones**). Las capturas conservan el color completo. Se quitó el ajuste **Videos en HEVC**.

### Corregido
- Después de un rato en el stream, una máquina se ponía lenta (la imagen bajaba de 180 a 60-100 cuadros por segundo) y mostraba cuñas negras o grises durante un cuadro, sobre todo con un video reproduciéndose. El driver de NVIDIA no cuenta el trabajo de una máquina al elegir la velocidad de la GPU, así que la bajaba a ~210 MHz y la máquina no alcanzaba a dibujar a tiempo. El visor ahora mantiene la GPU a toda velocidad mientras transmite, y la captura en la máquina espera los cuadros que Windows no terminó de dibujar también cuando se limpian a un color opaco.
- Con el mouse **Para juegos**, **Ctrl+Alt+Shift+C** no hacía nada y el puntero se quedaba dentro del visor; ahora libera el mouse, como **Ctrl+Alt+Shift+Z**.
- Una plantilla creada desde una máquina que ya se había abierto guardaba el certificado de streaming de esa máquina, así que sus copias (incluidas las de agentes) se rechazaban al abrirlas («showed another certificate») y actualizar la plantilla fallaba. Ahora cada copia guarda su propio certificado.

## [1.4.0] - 2026-12-01

### Añadido
- **Dos pantallas.** La opción **Monitores** de una máquina marca los monitores donde muestra una pantalla, hasta dos, con el principal fijado con una estrella. Con dos, la máquina tiene una segunda pantalla al lado de la primera, acomodada como tus monitores, cada una a pantalla completa en su monitor y delante de las ventanas de ese monitor. El puntero pasa de una a otra y el clic que trae la otra al frente llega a la máquina. La segunda pantalla va a la frecuencia de su monitor y la principal conserva el sonido y los controles; **Ctrl+Alt+Shift+Q** en cualquiera cierra las dos. Un segundo Sunshine en la máquina transmite la segunda pantalla, en puertos 100 por encima de los principales y solo al alcance del visor de esa máquina en este PC. `Set-GpuVMStreamingClient -SecondMonitor` elige el monitor (`none` para una pantalla).

### Cambiado
- **Monitores** reemplaza a **Abrir en**: un solo selector para los monitores y el principal.
- En modo claro, la opción elegida de un selector es una píldora blanca sobre una pista gris suave, en la app y en el sitio web.

### Corregido
- A pantalla completa con más de un monitor, el puntero del PC podía salirse de la imagen hacia el otro monitor mientras el de la máquina se quedaba en el borde, y un clic ahí iba al otro monitor. Ahora el puntero se queda en la imagen mientras el visor está al frente, también con **Para juegos**; **Ctrl+Alt+Shift+Z** o cambiar de ventana lo suelta.
- Cuando Windows detenía la pantalla virtual de la máquina (código 43, a veces después de que se reinicia por un cambio en la cantidad de pantallas o en la frecuencia), la máquina se abría en otra pantalla o con la imagen negra. Ahora, al abrirla, la pantalla virtual vuelve a arrancar.

## [1.3.1] - 2026-11-30

### Corregido
- Crear una máquina desde un ISO de Windows que aún no estaba preparado fallaba con **bcdboot falló (código 3)**: en un PC con las actualizaciones de arranque de Windows de 2023, bcdboot buscaba archivos de arranque que la imagen no tiene. Ahora escribe los archivos de arranque de la propia imagen (en modo offline, a través de una letra de unidad temporal), y si bcdboot falla se muestra su propio mensaje.

## [1.3.0] - 2026-11-30

### Agregado
- **Bloqueo con contraseña por máquina.** **Máquina → Bloquear con contraseña** pasa una máquina a su propio disco cifrado en este equipo: un VHDX con un volumen BitLocker (XTS-AES-256) cuya clave sale de tu contraseña con Argon2id. Su disco, puntos de restauración, capturas y ajustes quedan adentro; solo la contraseña o su clave de recuperación de 48 dígitos, que se muestra una sola vez al bloquearla, la abren. Necesita Windows Pro, Enterprise o Education, que traen BitLocker; en Home la opción lo explica y queda apagada. La contraseña pide al menos 8 caracteres, con un medidor de seguridad.
- **Se bloquea sola.** Una máquina con bloqueo se apaga y se bloquea al apagarla, al cerrar GpuVM, cuando el servicio de GpuVM arranca o se detiene, cuando bloqueas tu sesión de Windows o cierras sesión (la sesión de otra persona o cambiar de usuario no bloquea las máquinas que abriste tú), cuando el equipo se suspende, y tras un tiempo sin uso (**Ajustes → Máquinas → Bloquear tras inactividad**, 30 minutos por defecto; una máquina que quedó desbloqueada y apagada se bloquea a los 15 minutos aunque esté en **Nunca**).
- **Una máquina bloqueada no muestra nada.** Solo se ven su nombre y su ícono, en la barra lateral, en Inicio y en su página, donde se desbloquea con la contraseña o la clave de recuperación. Todo comando sobre ella se rechaza, venga de la app, la consola, un agente o MCP, y solo la ventana de la app puede desbloquearla, ponerle bloqueo, cambiar su contraseña o quitar el bloqueo. Cada intento fallido hace esperar más al siguiente (1 s, 2 s, 4 s… hasta 15 minutos), también tras reiniciar.
- **Desbloqueada, funciona como siempre**, con sus puntos de restauración. **Bloquear ahora** (o **Apagar y bloquear** si está encendida), **Cambiar contraseña** (con la actual o la clave de recuperación) y **Quitar el bloqueo** (con la máquina apagada) están en su sección **Máquina**, que también dice qué queda fuera del cifrado: sus discos compartidos y los archivos que aceptas en Descargas.
- **Las capturas se quedan en el disco cifrado.** Las capturas, grabaciones y grabaciones de sesiones de agentes de una máquina con bloqueo se guardan dentro de su disco cifrado, nunca en Imágenes ni Videos. La tarjeta **Capturas** de la página de la máquina las lista mientras está desbloqueada y exporta cada una a la carpeta que elijas; la copia queda marcada como venida de otra máquina y nunca reemplaza un archivo que ya esté ahí. Antes de entrar, una captura se escribe sin cifrar un instante en la carpeta del visor dentro de AppData y luego se borra sin sobrescribirse, y en los primeros 10 segundos después de ponerle bloqueo a una máquina una captura todavía puede quedar en Imágenes o Videos.
- **Borrar el espacio libre tras bloquear.** Los archivos de antes que deja una máquina al pasar a su disco cifrado se borran pero no se sobrescriben; el paso opcional **Borrar espacio libre** (tres pasadas sobre el espacio libre de la unidad) los sobrescribe. Mientras corre, las máquinas no encienden.
- Una máquina bloqueada solo se puede eliminar desde su página junto con su disco, tras la confirmación de administrador; lo que tenía adentro se pierde para siempre.
- **La GPU, por máquina.** Una opción **GPU** en la sección **Máquina** de cada máquina y en **Crear máquina** (también al importar desde un archivo): **Compartida con tu PC** o **Ninguna**. Una máquina sin GPU enciende sin ella, no recibe ningún driver y transmite con codificación por software. Cambiarla necesita la máquina apagada; **Apagar y aplicar** lo hace en un solo reinicio junto con procesador, memoria y disco. Los agentes solo la piden al crear una máquina desechable (`create_disposable` acepta `gpu`, `false` por defecto).

### Cambiado
- **Internet y red local** ahora llega a los demás equipos de tu red, pero no a este.
- Una máquina recibe hasta los hilos del equipo menos uno (al menos dos si el equipo los tiene); pedir más le da ese máximo con una advertencia en vez de fallar.

### Seguridad
- **Solo los administradores de este equipo llegan al servicio de GpuVM.** Cualquier usuario con sesión en el equipo podía abrir su canal; lo que el servicio hace por sí mismo (el bloqueo, los ajustes de agentes) ahora también pide un administrador, con UAC o ya elevado, como todo lo demás.
- **Un disco cifrado abierto se vuelve a comprobar.** Desbloquear un disco cifrado que un bloqueo fallido o un cierre inesperado dejó abierto también le pide la contraseña a BitLocker, en vez de abrirlo con cualquier respuesta.
- **Las máquinas desechables y las de agentes encienden sin la GPU de tu PC.** Compartir la GPU deja que una máquina se comunique con el kernel y el driver de gráficos del equipo, así que tienen gráficos básicos salvo que la elijas. Tus máquinas, también las que ya existen, la conservan. Solo la ventana de la app puede darle la GPU a una máquina existente, no la consola, un agente ni MCP.
- **Sin GPU sin el parche de julio de 2026.** Ninguna máquina recibe la GPU si Windows no tiene la actualización de seguridad para la salida a través de GPU-PV (CVE-2026-50382), revisada con la revisión corregida que Microsoft publica para cada compilación (19045.7548 en Windows 10 22H2, 26100.8875 en Windows 11 24H2…). Una compilación cuya corrección GpuVM no conoce, o una versión que no puede leer, tampoco la recibe; la opción dice por qué.
- **Cada copia de una plantilla tiene su propia contraseña de Windows.** Una copia nueva recibe una contraseña aleatoria de 32 caracteres en cuanto su Windows está listo, del servicio de GpuVM aunque la app esté cerrada, así una copia comprometida no puede iniciar sesión en sus hermanas. El agente de GpuVM la cambia dentro de Windows con la anterior, pasa el inicio de sesión automático a ella (en el almacén protegido de LSA, nunca en texto plano) y el host la guarda sellada con DPAPI. La sección **Windows** la muestra y la copia (la copia es privada y se vacía a los 30 segundos), le da a una máquina encendida una **Nueva contraseña** y guarda una que cambiaste dentro de la máquina tras comprobarla. Las copias hechas antes conservan la contraseña de la plantilla; la fila marca toda máquina que comparte una, incluido el origen de la plantilla. Solo la app puede leerla o cambiarla: la consola, los agentes y el MCP no pueden, nunca llega a un registro y los búferes que la llevan se ponen en cero.
- Un agente antiguo dentro de una máquina se actualiza antes de que la máquina encienda.
- **Las máquinas no llegan a este equipo.** Filtros de la Plataforma de filtrado de Windows en los adaptadores de GpuVM hacen que el equipo no acepte nada de una máquina aislada y solo abra los puertos de Sunshine en ella, así que una ruta de archivos compartidos, WebDAV o administración remota nunca le envía tus credenciales. En el modo de red local el equipo solo acepta el DHCP y el DNS de la máquina, y también se rechaza la conexión que la máquina haga a las direcciones de este equipo en la red (que el uso compartido de Windows devuelve hacia el equipo). Los filtros están por encima de las reglas de otros proveedores, incluido un cliente VPN, y los adaptadores de GpuVM pierden IPv6, el uso compartido de archivos y NetBIOS.
- **Las máquinas aisladas solo llegan a la ruta predeterminada de internet.** El relé solo atiende a máquinas aisladas de GpuVM encendidas y rechaza todo destino al que el equipo no llegue por su ruta predeterminada, así que las redes de una VPN de túnel dividido quedan fuera de alcance.
- **Las máquinas aisladas no llegan a la dirección pública de esta red.** Un router con puertos reenviados y NAT hairpin devolvía a tu red una conexión a su propia dirección de internet; ahora el relé aprende esa dirección y la rechaza igual que las del equipo. Primero le pregunta al router (NAT-PMP, PCP, UPnP); sin respuesta, hace ping a cada destino nuevo con un número limitado de saltos, así que solo se permite uno que el router reenvía hacia afuera; STUN queda como último recurso. Sigue los cambios de red y mide cada adaptador de red por separado.
- **Para un agente, una máquina bloqueada de una persona no existe.** Todas las herramientas de agentes responden sobre ella igual que sobre un nombre que no existe, en vez de que algunas digan que está bloqueada; las máquinas bloqueadas para agentes se siguen listando como bloqueadas.
- Las rutas escritas con nombres cortos 8.3 (`ABCDEF~1`) se escriben completas antes de las revisiones de carpetas protegidas, así un nombre corto no puede esquivarlas.
- **El visor de cada máquina corre en su propio AppContainer.** Las transmisiones y el emparejamiento de una máquina corren aislados: su visor no puede leer tus archivos ni tu registro, ni la carpeta del visor de otra máquina (servidor guardado, capturas, registros), y sus filtros de red solo lo dejan llegar a Sunshine en su propia máquina, nunca a otra máquina, a este equipo, a tu red ni a internet. El espacio aislado de una máquina la sigue cuando se renombra y se va cuando se borra; el que compartían antes todos los visores se elimina, después de que cada máquina tome de él su propio servidor guardado (así no se empareja de nuevo) y de pasar cualquier captura que quedara en él a una carpeta `recovered` dentro de la carpeta GpuVM de Imágenes o Vídeos. Cada máquina tiene su propia identidad de emparejamiento, que el servicio guarda con DPAPI, así que un visor tomado por una máquina no tiene nada de las demás. Su proceso no lo pueden leer ni cambiar otros programas que corren con integridad baja. Los archivos que arrastras desde tu equipo a la imagen siguen llegando: GpuVM detecta el arrastre por su cuenta, ya que el visor aislado no puede.
- **Los discos de las máquinas se manejan sin seguir enlaces.** La sincronización del driver, las plantillas, la exportación, la importación a discos compartidos y la instalación del agente abren los archivos de una máquina por identificador y rechazan enlaces y uniones que ella pudo dejar para desviar el trabajo de GpuVM a las carpetas de este equipo. Encender o apagar una máquina ya no monta su disco, y las revisiones sin encenderla lo conectan primero de solo lectura. Se rechazan colmenas del registro de más de 128 MB y listas de índices mal formadas.
- **Agentes y textos de la máquina.** Un archivo que entrega un agente se guarda solo con el tamaño exacto que aprobaste; su extensión siempre se ve completa, los programas, scripts, accesos directos, instaladores y archivos de Office con macros llevan una advertencia, y las palabras del agente se separan de lo que dice GpuVM. Todo texto que viene de una máquina se limpia de caracteres invisibles o que cambian la dirección del texto antes de mostrarse o registrarse. El saludo del agente tiene un único plazo de 10 segundos.
- Las solicitudes al Sunshine de una máquina nunca envían credenciales de Windows y rechazan respuestas demasiado grandes; cada copia de una plantilla recibe su propio inicio de sesión web de Sunshine; el archivo de respuestas de Windows, que guarda la contraseña, se borra en todos los lugares donde se copió; una captura cuya marca de internet no se puede escribir se descarta.

### Corregido
- Apagar o destruir una máquina aislada ya no corta unos segundos la conexión por cable de este PC. Borrar la red de la máquina hacía que algunos adaptadores Ethernet (aquí un Intel I219-V) se reiniciaran unos 6 s después; ahora las redes aisladas se guardan y las reutiliza la siguiente máquina aislada, reiniciadas para ella (filtros, dirección, la caché de vecinos del host, permisos del visor). Se guardan hasta cuatro sin usar; una cuyo rango empiece a usar una VPN u otra red se quita al momento.
- Quitar una máquina desechable desde la app ya no falla con "couldn't create the isolated networks' lock".
- El visor se vuelve a emparejar cuando Sunshine ya no lo lista (por ejemplo, tras desemparejarlo en la página de Sunshine), y una lista de clientes que no se puede leer se detiene en vez de adivinar.
- El visor ya no se bloquea al cerrarse (por ejemplo, cuando una máquina se apaga con él abierto) después de haber visto un mando: en su espacio aislado lee los mandos directamente con Windows.Gaming.Input en vez de XInput.
- Los archivos enviados a una máquina con nombres que llevan caracteres fuera de ASCII llegan con su nombre intacto; el `tar` de Windows los saltaba.
- Una ruta con nombres cortos 8.3 se acepta como el mismo lugar en vez de rechazarse como un enlace; una unión se sigue rechazando.
- La **Biblioteca** cuenta una máquina con bloqueo por el tamaño de su disco cifrado, bloqueada o no, y el resumen de almacenamiento lo suma.
- El control **Bloquear tras inactividad** muestra el valor guardado, también uno entre sus marcas (1 minuto ya no aparece como **Nunca**), y todas las marcas se pueden elegir.

## [1.2.0] - 2026-11-29

### Destacado
- **GpuVM ya no usa Hyper-V.** Todas las máquinas corren con el Host Compute Service de Windows, en todas las ediciones, Home incluida, y solo necesitan la Plataforma de máquina virtual (GpuVM la activa). El aislamiento de red es siempre la red propia de cada máquina con el relé de GpuVM.
- **GpuVM ya no necesita PowerShell.** Todo lo que piden la app, la consola y los agentes corre en el servicio de GpuVM, así que nada de lo que hace GpuVM inicia PowerShell (unos 190 MB y 1,4 s solo en arrancar). El instalador ya no trae PowerShell 7 ni el módulo de PowerShell: pasó de 125,6 MB a 47,8 MB, y la app instalada ocupa unos 250 MB menos. Al actualizar se borran las copias que instaló una versión anterior.
- **Las máquinas creadas con Hyper-V se pasan solas al motor de GpuVM** al abrir la app: el mismo disco, sus puntos de restauración, su configuración y su contraseña guardada. Una máquina encendida en Hyper-V espera a que la apagues ahí; sus discos compartidos hay que volver a conectarlos. Comando nuevo: `Move-GpuVMHyperVMachine`.
- **Lo que solo tenía Hyper-V, en todas las máquinas.** Puntos de restauración, cambio de nombre, pausa, discos compartidos, envío de archivos y discos compactados al exportar o crear plantillas.
- **Los avisos de administrador se responden en la imagen de la máquina.** El aviso de administrador de Windows se ve en la imagen, así que GpuVM ya no baja su propio dock encima: respóndelo ahí con el mouse o el teclado. Una máquina cuya imagen no está en pantalla sigue mostrando la tarjeta de GpuVM con Permitir y Rechazar, igual que el modo solo de avisos después de salir. Los agentes de IA siguen sin poder responderlos.
- **La consola es `gpuvm`** (`gpuvm.exe` en la carpeta de GpuVM, con `gpuvm.com` para que la terminal espere su respuesta). Tiene los comandos que tenía `gpuvm.ps1` (`check`, `list`, `new`, `set`, `remove`, `rename`, `repair`, `sync-driver`, `profiles`) más `templates`, `start`, `shutdown`, `turn-off`, `restart` y `call` para cualquier comando que envía la app, y habla con el servicio de GpuVM igual que la app. Un primer valor sin parámetro es el nombre de la máquina (el perfil en `check`), `null` significa ninguno, y los números se pueden escribir como texto (`-ApprovalTimeoutSec 60`). Un comando desconocido responde con un error y el código de salida 2 en vez de abrir la app, y el JSON redirigido (`gpuvm list -Json > maquinas.json`) conserva los acentos y símbolos como escapes `\u`.

### Más rápido
- **La app abre sin iniciar PowerShell.** El servicio de GpuVM contesta él mismo las consultas de la app (las máquinas y su uso, el inicio, los perfiles, las plantillas, los discos, las ISOs, los monitores, los avisos de administrador): de 0 a 15 ms cada una en vez de 3 a 1100 ms (los datos de este equipo: 1 ms en vez de 1,1 s), y una petición con un valor equivocado se rechaza en 0 a 2 ms en vez de 3 a 400 ms. Encender y apagar máquinas, los puntos de restauración, los ajustes, los discos compartidos, crear, exportar e importar máquinas, las plantillas, las apps del catálogo, los archivos, el portapapeles, la sincronización del controlador, la preparación y el emparejamiento del visor e instalar el agente de GpuVM con winget también corren en el servicio.
- **Una máquina enciende en 0,8 s** (mediana; 9 de cada 10 arranques en menos de 1,8 s), ahora que ningún arranque cae en la reparación automática de Windows (ver Corregido).
- **Plantillas y discos compartidos.** Una copia de una plantilla se crea en 0,7 s en vez de 5,3 s, y crear una plantilla tardó 16 s en vez de 173 s en la mejor ronda medida (varía de una ronda a otra). Un disco compartido nuevo de 20 GB queda listo en 0,75 s en vez de 7,3 s, y llenarlo tarda 0,5 s en vez de 3,6 s.
- **Abrir una máquina.** De apagada a conectada en 58,5 s en vez de 65,7 s; una máquina ya encendida en 13,7 s en vez de 17,2 s, y volver a abrirla tarda unos 3 s. Emparejar el visor tarda unos 5 s (antes 7,9 s).
- **Dentro de una máquina encendida.** Instalar una app (7-Zip) tarda 4,8 s en vez de 10 s, y enviar 300 MB desde tu PC 19,2 s en vez de 27,8 s.
- **Una máquina nueva lee los archivos del controlador de la GPU sin WMI.** La lista de archivos que se copian a ella sale de la cola de instalación del propio controlador: los mismos 53 archivos que daba WMI, en unos 14 s en vez de 28 s. Una ISO que ya tienes abierta en el Explorador se usa donde está.

### Seguridad
- **La consola no puede responder por ti.** `gpuvm call` ya no puede responder las solicitudes de los agentes ni los archivos que ofrecen, ni los avisos de administrador, cambiar los ajustes de los agentes ni elegir qué máquinas usan: eso queda en la app.
- **La confirmación de administrador muestra lo que borra** (la máquina, disco, plantilla o punto de restauración) y solo aprueba cuando dices Sí.
- **El trabajo de administrador de GpuVM ya no toma las carpetas de Windows de tu entorno.** Un programa sin permisos de administrador podía poner `SystemRoot` o `ProgramData` en tus variables de usuario y mandar el trabajo de administrador de GpuVM a sus propias carpetas. Las carpetas de Windows ahora vienen de Windows, el worker recibe las variables propias de Windows y cada programa de Windows que ejecuta se inicia por su ruta completa.
- **La carpeta de datos se protege antes de usarla.** `%ProgramData%\GpuVM` se crea solo para administradores; una carpeta que un usuario creó ahí antes, o un enlace, se mueve aparte y nunca se lee. Las descargas solo las nombra la lista instalada con GpuVM, así una lista plantada no puede escribir un archivo en cualquier lugar.
- **El agente se instala sin cargar el registro de la máquina en tu equipo.** GpuVM lee y modifica el registro de Windows de la máquina (su colmena SYSTEM, con sus registros de transacciones) en su propio proceso, así que lo que haya escrito la máquina nunca lo procesa el registro de tu equipo. Importa sobre todo al importar una máquina desde un archivo.
- `-Profile` solo acepta nombres de perfiles y `-Override` no puede mover dónde viven las máquinas ni nombrar un ISO.
- Mover las máquinas hechas con Hyper-V ejecuta Windows PowerShell solo con los módulos de Windows.
- El certificado de Sunshine de cada máquina se comprueba antes de que GpuVM envíe su acceso, los paquetes de Microsoft deben terminar en las raíces de Microsoft (con revocación comprobada), las opciones de transmisión del visor y las imágenes nuevas de Windows se revisan para que nada escape, la carpeta del ejecutor en el invitado es solo para administradores y las contraseñas generadas son uniformes.

### Corregido
- **Una máquina ya no queda congelada después de apagarla a la fuerza.** Tras dos apagados poco después de arrancar Windows, su administrador de arranque abría la reparación automática (Windows RE) en vez de Windows, y esta esperaba en una pantalla que GpuVM no muestra: uno de cada tres arranques parecía congelado hasta volver a apagarla. GpuVM ahora desactiva la reparación automática en la configuración de arranque de cada máquina (y la vuelve a revisar después de cada apagado forzado), así que todo arranque llega a Windows: 15 de 15 arranques después de un apagado forzado salieron bien.
- **Una máquina con GPU ya no espera dos minutos para arrancar.** Mientras Windows retenía su GPU (a menudo con otra máquina con GPU encendida), el arranque se quedaba unos dos minutos antes de que Windows iniciara. Ahora GpuVM ve que la máquina no ha corrido a los 5 segundos y la vuelve a arrancar; el peor arranque medido tardó 12 segundos.
- **Una máquina nueva abre a la primera aunque una borrada tuviera su dirección.** Las máquinas aisladas reutilizan direcciones, y el visor tomaba por la máquina nueva un equipo guardado que alguna vez tuvo esa dirección: el emparejamiento fallaba con "The viewer didn't ask to pair in time" y la apertura con "has not been paired". Ahora GpuVM le da al visor el identificador del Sunshine de la máquina, el visor solo toma el equipo que responde con ese identificador, y GpuVM vuelve a emparejar cuando el visor perdió el emparejamiento de una máquina.
- Abrir una máquina por primera vez ya no falla con "request failed (WinHTTP error 12152)" cuando Sunshine corta la conexión mientras se empareja: el emparejamiento empieza de nuevo.
- **Borrar una máquina también la quita del visor** (su equipo guardado y su certificado), y los visores abiertos a la vez ya no deshacen los emparejamientos de los otros: cada uno guarda sus equipos mezclados con lo que escribieron los demás (visor de GpuVM compilado desde gpuvm-viewer `v6.2.0+gpuvm`, con `forget`).
- **Ir a Inicio desde la imagen muestra GpuVM, y la imagen se queda oculta.** Ctrl+Alt+Shift+H podía dejar al frente el programa que estaba debajo de la imagen en vez de GpuVM, y un agente que pedía mostrar una imagen que ya estaba en pantalla la tapaba con GpuVM un momento y la traía de vuelta medio segundo después, aunque hubieras ido a Inicio (así un aviso de administrador en ella nunca llegaba a la tarjeta de GpuVM).
- Instalar el agente de GpuVM en una máquina nueva ya no falla de vez en cuando con "Unable to remove the file to be replaced": cuando otro programa (un análisis del antivirus) todavía lee uno de los archivos de GpuVM, GpuVM vuelve a intentarlo por un momento en vez de rendirse.
- La copia temporal en la que trabaja la actualización de una plantilla (`<plantilla>-update`) ya no aparece entre tus máquinas mientras dura la actualización.
- El `destroy` de un agente ya no responde "Not allowed" con una copia desechable que se borró sola en cuanto se apagó.
- **Una máquina ya no pierde su agente cuando el servicio lleva una hora encendido.** Instalar el agente de GpuVM en una máquina (lo recibe toda copia para agentes) dejaba su registro sin la marca del motor de GpuVM, y la limpieza de cada hora tomaba esos registros por restos de máquinas de Hyper-V: a un agente que trabajaba en una copia de más de 10 minutos se le decía entonces que la máquina no existía.
- **Las copias de una plantilla ya no arrancan diciendo que su protección antivirus está desactualizada.** Actualizar una plantilla (y crearla desde una máquina encendida) ahora pone al día las definiciones de Microsoft Defender dentro de ella mientras tiene internet, así sus copias (las aisladas no pueden actualizarse) empiezan con definiciones actuales. Sin internet la plantilla conserva las que tenía, con un aviso; Defender nunca se desactiva.
- Abrir una máquina ya no falla mientras el Explorador de Windows se reinicia: GpuVM lo espera un momento y, si no vuelve, abre el visor con una tarea programada de un solo uso, "Limitada", a tu nombre.
- Convertir una máquina en máquina de agente ya no se detiene a la mitad: el instalador dentro de ella ya no reinicia el agente por el que GpuVM le habla.
- Las carpetas que GpuVM escribe en el Windows de una máquina antes de arrancarla quedan a nombre de sus Administradores (el instalador del agente las rechazaba).
- **Reiniciar ahora** (después de activar la Plataforma de máquina virtual) funciona: su comando del módulo no estaba exportado.
- Una máquina aislada con un nombre de más de nueve letras no arrancaba ("no host adapter"): Windows recorta el nombre del adaptador a 15 caracteres.
- Cuando un agente apagaba su máquina, el aviso "Grabación guardada" destellaba un instante mientras se cerraba el visor; ya no aparece cuando el visor se cierra junto con él.
- Una máquina importada muestra la fecha en que se exportó (siempre salía vacía).
- Reconstruir el estado perdido de una máquina (`gpuvm repair`) lo escribe en la carpeta de la máquina; antes quedaba una carpeta más arriba, donde ninguna máquina lo lee.
- Borrar lo que dejó una máquina desechable ya no falla cuando todavía hay un disco en su carpeta.
- Borrar un punto de restauración cuyo disco siguiente seguía en uso fallaba después de la fusión y dejaba el punto en la lista, así que volver a él daba un estado posterior; ahora el punto se quita y el disco en uso queda como una capa vacía.
- Encender una máquina que todavía instala Windows desde una ISO ya no espera 5 s una configuración de arranque que aún no tiene (ahora 40 ms), y borrar una máquina encendida ya no revisa la configuración de arranque del disco que está por borrar. Volver a un punto de restauración la revisa de nuevo en el siguiente encendido.
- Copiar una carpeta a un disco compartido justo después de quitarlo de su máquina espera la partición del disco en vez de fallar con "has no data partition", y `C:` solo se rechaza como unidad entera.
- Abrir una máquina o listar las plantillas ya no falla con un nombre de carpeta o de capa con tildes.
- Una actualización de plantilla cuya copia temporal no se pudo marcar la borra, en vez de bloquear todas las actualizaciones siguientes de esa plantilla.
- `Remove-GpuVMDisposable -Name` falla cuando el Host Compute Service no responde, en vez de contestar como si no hubiera nada que borrar.
- Borrar un Windows preparado detecta cuando una máquina nueva todavía lo está copiando.
- Un componente cuyo hash publicado está en mayúsculas ya no se descarga otra vez cada vez.
- Una máquina sin pantalla cuyo apagado y encendido falló de forma inesperada ya no queda "en reparación" para siempre.
- Un comando que GpuVM ejecuta dentro de una máquina y que imprime más de 1 MB ya no espera hasta que se le acaba el tiempo, y su respuesta sigue llegando después de mucha otra salida (agente de GpuVM 0.5.1).
- El identificador de la app ya no lleva un nombre personal; las preferencias guardadas se copian solas la primera vez.
- **El Sunshine de GpuVM ya no se cae cada vez que se detiene** (evento 1000, 0xc0000409 y un informe de errores de Windows cada vez que Sunshine se reiniciaba o la máquina se apagaba): en una máquina con GPU-P el controlador de NVIDIA no deja guardar los ajustes de Sunshine, y Sunshine reintentaba esa restauración al cerrarse, cuando su registro ya no existía (gpuvm-sunshine `2c235528`).
- La primera apertura de una máquina nueva ya no falla cuando el servidor web de Sunshine, en sus primeros segundos, cierra una conexión sin responder: GpuVM vuelve a preguntar, y los errores nombran la petición que falló.
- El visor y el Sunshine que incluye GpuVM quedan fijados en `streaming/forks.json` (versión y SHA-256 de cada archivo); compilar la app se detiene con un mensaje claro cuando las copias de `viewer\` o `sunshine\` no son esas compilaciones. El `gpuvm\publish.ps1` de cada fork actualiza su entrada.

### Eliminado
- El backend de Hyper-V, la consola de Hyper-V, el conmutador predeterminado y las reglas de puerto.
- PowerShell 7 y el módulo de PowerShell de GpuVM: `gpuvm.ps1`, los cmdlets del módulo (`Get-GpuVM` y los demás), `Update-GpuVMComponent` y los comandos de laboratorio. La consola `gpuvm` los reemplaza.
- Las opciones de los perfiles que solo usaba Hyper-V (reserva y peso de CPU, hilos por núcleo, conmutador, TPM, MMIO).
- El porcentaje **GPU para la VM**, de la app y de los perfiles (`gpu.allocationPercent`): cada máquina comparte la GPU entera con tu PC, y ese porcentaje no tenía efecto.

## [1.1.0] - 2026-11-24

### Agregado
- **Todas las ediciones de Windows 10 y 11, Home incluida.** Donde Windows trae Hyper-V, GpuVM lo sigue usando; en las demás ejecuta las máquinas con el Host Compute Service de Windows, que solo necesita la característica Plataforma de máquina virtual (la que usa WSL 2). La GPU se comparte igual y el stream es tan fluido como con Hyper-V. Las máquinas se controlan con el agente de GpuVM, que se instala en el disco de la máquina antes de su primer arranque.
- **Activar la Plataforma de máquina virtual desde la app.** En un equipo sin Hyper-V donde está apagada, GpuVM muestra una pantalla con **Activar** y luego **Reiniciar ahora**, porque Windows la termina de activar al volver a iniciar. Comandos nuevos del módulo: `Get-GpuVMPlatform`, `Enable-GpuVMPlatform`, `Restart-GpuVMHost`.
- **Aislamiento de red sin Hyper-V.** Una máquina aislada (la opción por defecto, siempre en las máquinas de agente) recibe su propia red, donde el único otro integrante es tu equipo, cerrada con filtros en tu equipo, y llega a internet solo a través del relé de GpuVM, que abre conexiones únicamente a direcciones públicas. No alcanza tu red local, los servicios de tu equipo ni tus otras máquinas, ni siquiera como administrador dentro de ella, y su internet va a la velocidad de la red normal, TCP y UDP.
- **Avisos de administrador en máquinas sin Hyper-V.** El aviso de UAC aparece sobre la imagen y se responde ahí, igual que con Hyper-V.

### Cambiado
- Agente de GpuVM 0.5.0: arma la red aislada y su relé (con Wintun 0.14.1 de WireGuard LLC, que viaja con él) y lee y escribe los datos que usa el aviso de UAC.
- Los textos ya no dan por hecho Hyper-V, y la opción **Ver consola de Hyper-V** solo aparece en las máquinas que corren en Hyper-V.

### Corregido
- Cambiarle el nombre a una máquina cuyo disco Hyper-V no puede leer ya no se detiene con un error sobre `ParentPath`.
- Abrir una máquina que se borra o se apaga mientras tanto se detiene al instante en vez de esperar hasta 15 minutos, lo que además impedía detener el servicio.
- Actualizar una plantilla de agente ya no falla porque el archivo del agente está en uso.

## [1.0.0] - 2026-11-23

### Agregado
- **Los agentes de IA pueden usar tus máquinas.** GpuVM es un servidor MCP (`gpuvm.exe --mcp`): Claude Code, o cualquier cliente MCP, crea una máquina Windows desechable a partir de una plantilla de agente o toma una de las tuyas, y trabaja en ella con capturas, clics, teclas, arrastres, UI Automation, comandos y archivos mientras miras. Los agentes trabajan como un usuario estándar de Windows propio (`agent`), nunca como administrador; lo importante te lo piden en GpuVM, no en el chat: permisos de administrador, red, archivos que entran a la máquina, volver a un punto de restauración. Los avisos de UAC, la pantalla de bloqueo, las contraseñas y los pagos son siempre tuyos (`request_human`). Cada sesión de un agente queda grabada.
- **Mira a tu agente trabajar.** Sobre la imagen de la máquina se mueve el cursor del agente con su nombre, cada clic deja una onda, los arrastres dibujan su trazo y las teclas que presiona se ven un momento. La muesca de estado dice qué está haciendo con sus palabras («Claude Code · Dibujando la luna») o en simple («Ejecutando un comando», «Pensando…»), con **Tomar el control** al lado.
- **Toma el control cuando quieras.** Un clic, o una tecla con la imagen al frente, pausa al agente hasta que presionas **Volver al agente**; mover el mouse sobre la imagen nunca lo hace, así que puedes cruzarla para responder algo en otra ventana. Mientras el agente trabaja, nada de lo que hagas sobre la imagen llega a la máquina hasta que tomas el control. **Ajustes → Agentes** puede dejarlo solo para el botón.
- **Sección Agentes e historial.** Los agentes conectados con lo que hacen y sus últimos pasos, las solicitudes que te esperan, los archivos que entregan y el **Historial** de cada sesión: qué agente, en qué máquinas, cuándo, cuánto duró, cuántas acciones, comandos, aprobaciones y archivos, si tomaste el control, y su grabación. La página de cada máquina muestra los suyos.
- **Conecta Claude Code en un clic.** **Agentes → Conectar** agrega GpuVM a Claude Code y deja que sus herramientas corran sin que Claude Code pida permiso en cada paso; GpuVM sigue pidiendo lo importante, en su propio dock.
- **Entregas desde una máquina.** Un agente deja archivos en la **Bandeja de salida** de la máquina y te los ofrece; llegan a tu PC (Descargas\GpuVM) solo si los aceptas, copiados con tus propios permisos y marcados como descargados de internet.
- **Suelta archivos sobre una máquina y comparte el portapapeles.** Suelta archivos o carpetas sobre la imagen para copiarlos a la carpeta **Recibidos** de la máquina (1 GB en unos 25 segundos), envía lo seleccionado en el Explorador de una máquina a otra, y guarda las últimas 8 copias en el widget **Portapapeles** (solo en memoria; se saltan las copias privadas de los gestores de contraseñas).
- **Capturas, grabaciones y los últimos 30 segundos.** El widget **Captura** y Ctrl+Alt+Shift+P / R / B toman una captura, graban o guardan los últimos 30 segundos, sin recodificar y sin costo medible para la imagen. Los archivos van a Imágenes y Videos\GpuVM\<máquina>.
- **Puntos de restauración, máquinas desechables, exportar e importar.** Guarda un punto de restauración de una máquina y vuelve a él en un segundo (Hyper-V no admite puntos de control en máquinas con GPU, así que GpuVM usa los suyos); crea máquinas desechables desde una plantilla en un clic, que se borran al apagarse; exporta una máquina a un solo archivo `.gpuvm` e impórtala en otro PC. Las plantillas y exportaciones van compactadas.
- **Avisos de administrador en GpuVM.** El aviso de UAC de una máquina baja desde arriba de su imagen para responderlo ahí, en un tercio de segundo. Al salir de GpuVM con máquinas encendidas, un modo mínimo solo de avisos los sigue mostrando.
- **Un solo lugar para los avisos de estado.** Grabando, captura guardada, tomaste el control, un agente en pausa o trabajando: una muesca abajo de la imagen, o donde la pongas en **Ajustes → Apariencia**.
- **Los agentes pueden mirar mientras corre un comando.** `run` acepta `background: true`: responde al instante con un id, el agente sigue tomando capturas y actuando mientras el comando trabaja, y la herramienta nueva `run_result` da el código de salida y la salida. Dentro de la máquina, las capturas, la entrada, UI Automation y cada comando corren en paralelo, así que una captura nunca espera detrás de ninguno, y las acciones de entrada llegan siempre en el orden en que se enviaron.
- **`delayMs` en capturas y entrada.** `screenshot` espera ese tiempo antes de capturar; `click`, `type`, `key`, `scroll`, `drag` y `act` esperan después de actuar, antes de responder y antes de `screenshotAfter` (hasta 10 segundos). Los agentes ya no necesitan un `run` de `Start-Sleep` solo para esperar una ventana.
- **Los agentes pueden dibujar.** El `drag` de un agente también sigue un `path` de puntos, o varios `strokes` que se presionan y sueltan cada uno por su cuenta (un círculo, una espiral y una estrella en una sola llamada), con el `button` y la duración (`durationMs`) que elija. Se agregan movimientos intermedios para que apps como Paint reciban líneas suaves. Los agentes ya no tienen que escribir scripts de mouse dentro de la máquina para dibujar; si la persona toma el control, igual los detiene a mitad del trazo, con el botón suelto.
- **Informe de diagnóstico.** **Ajustes → Servicio → Guardar informe** guarda en Descargas un archivo de texto con los registros de la app y del servicio, para revisarlo y adjuntarlo al reportar un problema. Cada error que GpuVM muestra, o que le devuelve el servicio, queda ahora en el registro de la app con su hora.
- **winget en las máquinas de agentes.** Los agentes pueden instalar aplicaciones con `winget` como su propio usuario estándar (`--scope user`), sin Microsoft Store. GpuVM trae App Installer de la versión oficial de Microsoft, fijada por su SHA-256 y con la firma de Microsoft comprobada en este PC y otra vez dentro de la máquina, y lo instala para todos los usuarios. Una directiva bloquea los ajustes que debilitarían las comprobaciones de winget, y el origen de Microsoft Store queda apagado, así que un comando `winget` nunca se detiene en su aviso de condiciones. Las plantillas de agentes lo reciben en su próxima actualización; las demás máquinas de agentes, la próxima vez que se instale su agente.

### Cambiado
- **Sin límite en las sesiones de agentes por defecto.** Las sesiones se cortaban a los 500 pasos o 60 minutos, y se veía como «Paso 37 de 500»; ahora muestran lo que hicieron («212 acciones · 14 min») y **Ajustes → Agentes → Límite por sesión** pone un tiempo máximo para quien lo quiera.
- **El Sunshine propio de GpuVM en todas las máquinas.** Las máquinas transmiten con el fork de Sunshine de GpuVM ([gpuvm-sunshine](https://github.com/alenj0x1/gpuvm-sunshine)), siempre como servicio de Windows, sea cual sea su uso. Con la captura **Rápida** (la predeterminada), un ayudante pequeño captura como el usuario que inició sesión y le pasa los cuadros al servicio: hay imagen donde desktop duplication se quedaba en negro en la pantalla virtual, y ese usuario ya no puede leer la configuración ni las claves de Sunshine. Las máquinas creadas antes lo reciben la próxima vez que se abren, y se quita la configuración vieja que corría Sunshine como el usuario. Las máquinas de agentes y las demás funcionan igual, y las de agentes pueden elegir su captura como cualquier otra.
- **Las grabaciones del trabajo de los agentes ocupan de 10 a 35 veces menos.** El visor las recodifica mientras graba, en H.264 a 30 cuadros por segundo y calidad constante, en vez de guardar la transmisión de 180 fps: entre 0,3 y 1 GB por hora de trabajo de un agente en vez de casi 10 GB. El texto y los menús se ven nítidos, cualquier reproductor de Windows las abre y lo que ves en vivo no cambia; tus propias grabaciones conservan la transmisión completa. Requiere el visor actualizado.
- **Las plantillas se mantienen al día.** Cuando GpuVM trae un Sunshine o un agente más nuevo, sus plantillas lo reciben una vez, como una capa encima, en segundo plano (la app revisa al abrir y cada hora). Las copias de una plantilla de agentes quedan listas en menos de un minuto en vez de unos cinco; las máquinas ya creadas desde una plantilla conservan la suya sin cambios.

### Corregido
- Cuando un agente abre la imagen de una máquina, GpuVM y la imagen pasan al frente de tus otras ventanas (sin quitarte el teclado); antes, una imagen a pantalla completa podía abrirse detrás de la terminal mientras al agente se le decía que la veías.
- Los pedidos de un agente (como usar una de tus máquinas) salen como una notificación de Windows que se queda en pantalla hasta que la abras o la cierres, y se quita sola cuando lo respondes en GpuVM.
- El pedido del agente y la vista en vivo sobre la imagen ya no destellan en blanco o negro al aparecer.
- El número de pedidos pendientes junto a **Agentes** usa los dígitos normales de la app.
- Seguridad: el ayudante de captura de Sunshine solo habla con el ayudante que Sunshine inició; actualizar una plantilla ya no monta en tu PC el disco de la copia temporal (se limpia y se revisa desde dentro de la copia); el visor arranca con las mitigaciones de procesos de Windows (sin DLLs que él pueda escribir ni de red, sin extensiones inyectadas, ASLR forzado, manejadores estrictos).
- Actualizar GpuVM ya no deja instalado el servicio viejo cuando tardaba en detenerse.
- Abrir a mano una copia nueva de una plantilla de agentes ya no espera hasta 15 minutos en "Iniciando sesión en Windows".
- El `destroy` de un agente ya no informa un error cuando GpuVM ya había borrado la máquina.
- La imagen ya no se queda congelada cuando el servicio de captura de Windows falla dentro de la máquina: vuelve sola en unos 2 segundos, en vez de quedarse en el último cuadro hasta reabrir la máquina.
- Ya no aparecen franjas ni destellos negros sobre la imagen de una máquina (con juegos, videos, apps abriéndose, lo que sea). Windows a veces entregaba a la captura de GpuVM un cuadro del escritorio de la máquina que todavía estaba dibujando, y lo que faltaba dibujar salía negro durante un cuadro: una franja, una cuña con bordes escalonados o toda la pantalla. Ahora la captura revisa cada cuadro y, si no está terminado, lo vuelve a tomar cuando Windows lo termina, casi siempre en menos de un milisegundo. Las máquinas lo reciben la próxima vez que se abren. Las capturas de pantalla de los agentes hacen lo mismo (agente 0.4.10), así que un agente ya no recibe capturas con franjas negras.
- Las grabaciones se abren con el reproductor de Windows en PCs sin la extensión HEVC de Microsoft: con el códec en automático, esos PCs transmiten en H.264.
- La captura que toma un agente justo después de una acción muestra esa acción. Antes, una captura justo después de un `drag` (o de un clic que abre algo) solía volver sin ella, y los agentes tomaban una segunda captura para verla. Las capturas tardan unos 30 ms más (un `settleMs` que el agente puede cambiar). Requiere el agente 0.4.9.
- La muesca de estado, el cursor del agente, sus solicitudes y el panel lateral aparecen en todas las máquinas, no solo en la primera tras abrir GpuVM: una ventana ocultada por GpuVM quedaba oculta para siempre. También vuelven los avisos de la muesca (captura, grabación, últimos 30 segundos), y Ctrl+Alt+Shift+G abre el panel lateral cada vez.
- Ya no aparece una barra «GpuVM» arriba a la derecha al cerrar el panel lateral, la imagen o la muesca, ni un fondo claro detrás de las esquinas redondeadas de la muesca: las ventanas de GpuVM sobre la imagen ya no tienen una superficie que Windows pueda pintar.
- La muesca y la solicitud de arriba de la imagen se quedan donde están al abrir el panel lateral; solo se corre la que el panel taparía.
- Mientras un agente trabaja, y mientras tienes el control, el puntero se mueve libre sobre la imagen, así que **Tomar el control** y **Volver al agente** de la muesca responden al clic sin pulsar antes Ctrl+Alt+Shift+Z. Requiere el visor actualizado.
- Un solo clic en la imagen toma el control mientras trabaja un agente (hacían falta dos), y el cursor propio de la máquina ya no se ve detrás del cursor del agente.
- Cuando un agente volvía a abrir la imagen de una máquina después de que fuiste a Inicio, la ventana de GpuVM podía quedar encima, en negro; ahora la imagen pasa al frente, y también se mantiene delante de la ventana de GpuVM cuando se ve dentro de ella.
- **Ajustes → Agentes**: un Tiempo para responder o un límite de sesión cambiado justo antes de ir a una máquina se guarda al momento; GpuVM lo retenía hasta que su ventana volvía al frente, y los agentes seguían recibiendo el valor anterior.
- En PCs con Windows 10 y dos GPU que se pueden compartir (la integrada y la tarjeta gráfica), una máquina encendida mientras otra ya lo estaba recibía la GPU integrada y se quedaba sin imagen: Windows le da cada máquina nueva a la GPU con menos máquinas. Ahora GpuVM iguala esa cuenta por un momento con máquinas vacías, así que todas reciben la tarjeta gráfica.
- Los avisos emergentes de Windows (un dispositivo que se configura, las ofertas de OneDrive) ya no aparecen en las máquinas de agentes, donde se quedaban con el foco y las teclas del agente iban a ellos (agente 0.4.13).
- La imagen se queda delante de GpuVM cuando sale de pantalla completa dentro de la ventana (quedaba detrás y dejaba la ventana en negro), y la muesca, la solicitud y el cursor del agente quedan sobre la imagen cuando esta pasa al frente.
- Los programas que un agente abre con `run` pasan al frente, como cuando los abre una persona, en vez de quedar detrás de la ventana activa (agente 0.4.12).
- `ui_invoke` funciona con los ids que lista `ui_tree` (salían como «?» y todo invoke fallaba), y `ui_tree` también lista un menú contextual o ventana emergente abierta (agente 0.4.12).
- «Permitir en esta tarea» deja pasar las siguientes solicitudes del mismo tipo en la misma máquina sin volver a preguntar.
- La notificación de Windows de una solicitud desaparece cuando la solicitud vence, y las que quedaron de una ejecución anterior se borran al abrir GpuVM.
- Las sugerencias de «Información guardada» del navegador ya no tapan los botones de los diálogos, un aviso nunca tapa los botones de un diálogo abierto, y el diálogo de espacios ya no se dibuja debajo de la barra lateral.
- Las actualizaciones de plantillas se reintentan una hora después si al PC le falta memoria, en vez de fallar.
- El servicio de GpuVM ya no deja de responder a todo (hasta reiniciarlo) cuando la lista de agentes de la app y la lista de máquinas de un agente se leían en el mismo instante.
- Cambiar el nombre de una máquina con puntos de restauración funciona siempre: la segunda vez fallaba («Failed to modify device 'Virtual Hard Disk'») porque su disco se conectaba en la carpeta nueva antes de que llegaran sus puntos de restauración.
- Una tecla pulsada justo después de **Volver al agente** vuelve a tomar el control cuando el agente sigue trabajando, en vez de perderse; y los botones de la muesca quedan siempre sobre la imagen, así que un clic en ellos nunca cae en la máquina.

## [0.9.0] - 2026-11-18

### Agregado
- **Visor propio de GpuVM.** Las máquinas se abren dentro de la app, en el visor de GpuVM (basado en Moonlight): el cubo de la máquina pasa al centro con los pasos mientras se conecta y luego la imagen llena la ventana bajo la barra de título. **Inicio** (en la barra de título, el panel lateral o Ctrl+Alt+Shift+H) se aleja hasta Inicio y deja la máquina conectada, así que al abrirla otra vez vuelve al instante a su imagen; **Ajustes → Ventana** puede desconectarla en su lugar. Una máquina configurada a pantalla completa pasa a pantalla completa cuando su imagen está lista, y la pantalla completa se cambia desde el panel. Cambiar de máquina se aleja de una y trae la otra al centro, y las esperas muestran consejos.
- **Panel lateral junto a la imagen.** Ctrl+Alt+Shift+G abre un panel que corre la imagen a un lado. Es un tablero de widgets que acomodas: máquinas con sus cubos, acciones (Inicio, pantalla completa, estadísticas sobre la imagen, desconectar), los números de la imagen con su historial, un reloj, un estante con las figuras de cada máquina, los juegos y el clima. **Editar** agrega, quita, mueve y cambia el tamaño de los widgets, y la distribución se recuerda; cada widget muestra más a medida que crece. Su borde se arrastra para ensancharlo. El clima queda apagado hasta escribir una ciudad, y a Open-Meteo solo va el nombre de la ciudad.
- **Fluidez y calidad de las animaciones.** **Ajustes → Apariencia** limita los cuadros por segundo de los hologramas y escenas (15, 30, 60, 120 o todos los que muestre el monitor) y la resolución con que se dibujan (25 a 100 %), para dejar más GPU a las máquinas. Por defecto nada cambia.

### Cambiado
- **La app le devuelve la GPU a las máquinas.** Los hologramas y escenas se detienen mientras se ve la imagen de una máquina, dentro de la app o a pantalla completa, y dibujan a 30 cuadros por segundo mientras GpuVM no tiene el foco. La pantalla del cubo y sus líneas de escaneo cuestan menos de dibujar.
- **Menos latencia en la transmisión.** Las máquinas con NVIDIA codifican en una sola pasada, cerca de 1 ms menos por cuadro (latencia de entrada de unos 13,4 a 11,4 ms en promedio). Las máquinas ya creadas lo reciben la próxima vez que se abren.
- **Inicio carga** como los cubos de las propias máquinas unidos por líneas por donde viaja la luz, en lugar de un anillo.

### Corregido
- Cambiar la pantalla virtual o la salida de audio de una máquina que captura con Windows Graphics Capture ya no deja detenido su servidor de transmisión, lo que hacía fallar la siguiente apertura.
- Abrir una máquina cuyo visor se cerró mientras tanto la abre de nuevo en lugar de mostrar una pantalla oscura.
- La tarjeta de Ajustes ya no parpadea al cambiar de sección, y las tarjetas de Inicio ya no se cortan entre 1100 y 1300 px de ancho.

### Seguridad
- **El visor corre aislado.** Lee lo que envía el servidor de transmisión de la máquina, así que corre con integridad baja y un token restringido (sin derechos de administrador aunque GpuVM corra elevada) dentro de un job: un solo proceso, que termina con la app, sin cambiar de escritorio, cerrar sesión, cambiar parámetros del sistema ni modos de pantalla, ni escribir en el portapapeles. No puede escribir tus archivos ni el registro, abrir el proceso de GpuVM ni enviar mensajes a sus ventanas. La app le habla por una tubería privada que solo tu usuario puede abrir, con un token de un solo uso, y lo sigue por el identificador de su proceso.
- La ventana del visor se usa solo si pertenece a su propio proceso, se trae al frente solo justo después de que la app pidió la imagen, y se abre una máquina a la vez.
- Cada ventana de la app solo puede llamar a sus propios comandos: el panel lateral no puede tocar el servicio ni reabrir GpuVM como administrador.

## [0.8.0] - 2026-11-16

### Agregado
- **Inglés.** GpuVM habla inglés además de español. **Ajustes → Apariencia → Idioma** sigue al de Windows (español si Windows está en español, inglés si no) o queda fijo; todas las pantallas, el menú de la bandeja y lo que informa el módulo (pasos, avisos y errores) cambian a la vez.
- **Reordenar arrastrando.** Arrastra una máquina en la barra lateral a otro lugar, en su espacio o en otro: las demás le hacen lugar mientras pasa y se ve atenuada donde caería. Los espacios se reordenan igual, arrastrando su nombre.
- **Logo nuevo.** Un chip de GPU dividido en cuatro con una parte en color: la parte de la GPU que recibe cada máquina. Es el ícono de la app, del instalador y el de la barra lateral.
- **Color de énfasis.** En **Ajustes** se elige el color (azul, violeta, turquesa, verde o ámbar), cada muestra mitad clara y mitad oscura; el cambio de tema claro u oscuro también está ahí.
- **Elegir el usuario de Windows** al crear una máquina (antes siempre era `gpuvm`), con aviso al escribir si Windows reserva ese nombre.
- **Nueva plantilla desde la Biblioteca.** Se elige la máquina de la que se guarda Windows y su nombre, igual que desde el menú de la máquina.
- **Personalizar una máquina.** Una sección nueva, **Personalizar**, decora su cubo: un color propio para el holograma, los rayos y su ícono (el de énfasis si no se elige); un letrero LED cuyo texto corre alrededor del vidrio, en ámbar, rojo, verde, blanco o el color de la máquina, y si se quiere con el uso de su GPU y su procesador; stickers para el vidrio (GpuVM, estrella, rayo, corazón, gato, perro, araña, fantasma, cohete, fuego, diamante, luna, control o una imagen propia); y figuras de bloques que se paran encima, dibujadas en la GPU (gato de la suerte, planta, patito, robot, cactus, hongos, control, taza, pingüino, cohete, bonsái, perro, gato, araña, cubo mágico, conejo, oso, unicornio, tigre, cervatillo). **Decorar al azar** lo llena todo en un clic, también al crear una máquina, que tiene su propia sección Personalizar. Al arrastrar se ven las celdas de la cara iluminadas con el color de énfasis y lo movido encaja en ellas; el letrero LED también se sube y se baja arrastrándolo. Se arrastran al cubo y sobre él, y se giran manteniendo el clic derecho y arrastrando de lado (encajan cada 15°), y con un clic derecho cambian de tamaño, se duplican o se quitan, o se eligen y quitan desde la lista de lo que tiene la máquina. Se pueden elegir varios a la vez (Shift o Ctrl y clic, un recuadro con Shift en un espacio vacío, o Ctrl+A) y se mueven, giran, duplican (Ctrl+D) o quitan juntos; las flechas los mueven de a una celda. Lo elegido se ve con una capa tenue del color de énfasis. Cada máquina conserva su decoración, también al cambiarle el nombre, y se ve en Inicio. Sin máquinas todavía, Inicio muestra máquinas decoradas al azar, una nueva cada pocos segundos.
- **Juegos en el espacio de máquinas.** **Jugar**, sobre el espacio de Inicio, abre una galería de juegos, cada uno en una tarjeta donde el propio juego se juega solo, con su récord. Antes de jugar, una pantalla muestra el juego corriendo con la máquina y el modo que elijas (en equipo, tus otras máquinas vuelan a su lado; al cambiar de máquina o de modo, las que salen se van volando y entran las nuevas), los controles dibujados como teclas y botones del mouse, algunos consejos y tu récord. *Overclock*: tu máquina vuela entre bloques y máquinas rivales, se mueve con el teclado y apunta con el mouse a cualquier parte; los stickers traen armas (más rápida, triple, ráfagas, en todas direcciones), un escudo o una vida; derribar llena un frenesí en el que todo se acelera y tus figuras salen gigantes y atraviesan todo. Disparar y derribar cargan una habilidad que se usa con el clic derecho (o E): al principio un pulso, y los núcleos que pasan la cambian por un láser, tiempo lento, clones o un imán. Empieza en el mundo del espacio donde se juega y cada 40 segundos cruza a otra zona (el estudio, una placa base, un mundo de bloques), y lo que viene hacia ti está hecho de esa zona: placas de holograma, chips, condensadores y resistencias, o bloques y figuras de bloques. Eliges la máquina con la que juegas (vuela con su color y su figura encima) y un modo: **Solo**, o **En equipo**, donde tus otras máquinas vuelan contigo y disparan solas contra más rivales y más duros. *Bit a bit*: tu máquina salta entre los huecos de las columnas, en el estudio (pilares de holograma), sobre una placa base o entre bloques, con bits que valen doble. Cada juego y modo guarda su récord. *Stack*: un bloque se desliza sobre la torre y un clic lo suelta; lo que sobresale se cae y la torre se angosta, soltarlo justo encima es un Perfecto que vale doble y tres seguidos hacen crecer el bloque. Tu máquina es la base y su figura va en la cima; cada 8 pisos la torre sube a otro mundo (bloques, una placa base, el estudio y luego el espacio) y se pone más difícil. *Cache*: llueven figuras de bloques y tu máquina las atrapa a lo largo del suelo con el mouse (o A/D); cada una que llega al suelo cuesta un corazón. Las doradas valen cinco, las arañas cuestan un corazón si las atrapas y los stickers traen un clon que atrapa a tu lado, más ancho, tiempo lento, imán, escudo o un corazón.
- **Cubo más ancho.** En la página de una máquina, arrastrando el borde del panel del cubo se ensancha (nunca aprieta las opciones y se recuerda).
- **Cambiar el nombre de una máquina.** **Cambiar nombre** en el menú de la máquina (apagada) revisa el nombre nuevo mientras se escribe, y el cubo de al lado lo graba en la etiqueta de serie de la placa. La máquina cambia de nombre en Hyper-V junto con su carpeta y su disco; conserva su configuración, el emparejamiento con Moonlight, los discos compartidos, la última apertura y el diseño de banner elegido. Si un paso falla, se deshace lo que ya se había renombrado. El módulo suma `Rename-GpuVM` (`./gpuvm.ps1 rename`).
- **Espacios.** Agrupa las máquinas según para qué son (trabajo, juegos, pruebas con IA…). Inicio muestra un espacio a la vez, elegido en pestañas sobre el escenario que se desplazan con la rueda, solo con sus máquinas; la barra lateral las lista bajo su espacio; una máquina nueva va al espacio desde donde se crea; en **Personalizar** de una máquina se cambia de espacio o se crea uno nuevo. Las máquinas también se arrastran desde la barra lateral o desde las tarjetas de Inicio a otro espacio y se deslizan a su lugar nuevo. Un espacio sin máquinas ofrece una tarjeta **Nueva máquina** y las máquinas de otros espacios para traer.
- **Mundos para los espacios.** Cada espacio tiene su mundo: **Placa base** (chips, condensadores, conectores, pistas con datos que corren en el color de énfasis y los nombres del espacio y de la máquina impresos junto a su zócalo) o **Bloques** (una placa de studs con caminos, un estanque, árboles, casas y las figuras de bloques, de día, de tarde, de noche o según la hora), o el **Estudio** de siempre. El mundo gira y se acerca con el cubo, cubre toda la vista, tiene una luz que sombrea cada pieza y proyecta sombras (también las de las máquinas) y el holograma ilumina el suelo bajo cada máquina. Entre bloques, la máquina también está hecha de bloques, sus rayos son cadenas de bloquecitos y su pantalla un mosaico con un paisaje del mismo momento del día.
- **Vistas fijas al personalizar.** Un panel sobre el cubo lo muestra de frente, de cada lado, por detrás o desde arriba y lo deja quieto ahí.
- **Copiar, cortar y pegar la decoración.** Ctrl+C, Ctrl+X y Ctrl+V (también en el menú del clic derecho) copian stickers y figuras, también de una máquina a otra.
- **Detalles.** Al cambiar de máquina, su página abre en la misma sección y en el mismo lugar; la fila de máquinas de Inicio se mueve arrastrándola; arrastrar con la rueda presionada mueve el cubo; el texto seleccionado toma el color de énfasis; al contraer la barra lateral, los nombres de los espacios cierran su lugar y las máquinas suben juntas.

### Cambiado
- **Interfaz nueva.**
  - Tema oscuro en grises grafito neutros, sin tinte azul; la barra lateral y la barra de título son una sola superficie y el contenido va encima con una esquina redondeada. Inicio, Biblioteca y Ajustes están en la barra lateral; arrastrando su borde se cambia el ancho y con un clic en la línea del borde (o arrastrándola hasta angostarla) se contrae.
  - El ícono de cada máquina muestra las cuatro celdas del logo con su parte en su color. Su banner es una escena de chips que se mueve con la GPU, parpadea con el procesador y se llena con la memoria; **Otro banner** en su menú cambia entre tres.
  - Junto a las opciones de una máquina, siempre a la vista, está la máquina en holograma dentro de un cubo de vidrio: placa madre, procesador (una celda por hilo), memoria (un módulo por cada 4 GB), tarjeta gráfica (su parte de la GPU como una tira de luces) y disco, las apps flotando alrededor y su pantalla proyectada arriba. Los rayos llegan a cada pieza tanto como trabaja; lo que la limpieza deja fuera rebota en el vidrio. Se gira arrastrando, se acerca con la rueda y vuelve con doble clic. Sigue lo que se cambia antes de guardar: la cámara se acerca a la pieza que cambia y luego vuelve, y un perfil que cambia varias a la vez las recorre mientras el holograma se rearma. Al crear una máquina se ve el mismo cubo, armado según lo que se elige.
  - El cubo comparte su espacio con tus otras máquinas, dibujadas pequeñas debajo; si se deja un rato, la máquina flota y luego se une a ellas como una constelación, y al volver a usarla regresa al frente. Abrir otra máquina sigue en el mismo espacio: la que estabas viendo vuelve con las demás y la nueva pasa al frente. Cada app tiene su lugar dentro del cubo, sean las que sean.
  - La placa lleva una etiqueta de serie con el nombre de la máquina; al escribirlo al crear una máquina, la cámara va hacia ella mientras se graba letra por letra.
  - El encabezado de la máquina y su franja de uso son un solo panel; su Windows, su GPU y su perfil (con su nombre, Equilibrado) van como piezas pequeñas con ícono.
  - Cambiar de máquina es rápido, como un corte: la cámara gira de golpe mientras cambian de lugar.
  - La parte de color del logo sigue el color de énfasis.
  - La página de una máquina es una sola, con una barra que marca la sección a la vista (máquina, imagen y control, Windows). Procesador, memoria, GPU y tiempo encendida van en una franja con sus últimos cinco minutos en pequeñas gráficas.
  - Las opciones son filas con ícono y una línea que las explica. Los controles deslizantes muestran su escala y lo que le queda al PC; las listas y el monitor usan la lista desplegable propia de la app.
  - Los cuadros por segundo se ofrecen según el monitor donde se abre la máquina (su ritmo, los que van parejos con él y los que pueden dar tirones) y un valor personalizado.
  - **Tipo de uso** encabeza su grupo y fija debajo los cuadros por segundo, la sincronización vertical, el ritmo de cuadros y el mouse; cambiar uno a mano lo pasa a **Personalizado**.
  - La limpieza de Windows lista todo lo que Windows trae (rastreo, publicidad, Bing, Copilot, apps preinstaladas, OneDrive, widgets, servicios de fondo) cada cosa dice qué hace ahora o, si el nivel elegido la quita, cómo queda Windows sin ella, junto a una escena donde esas piezas dejan de llegar a Windows.
  - Apps: el catálogo por categoría en mosaico o lista a la izquierda, con las instaladas marcadas; el buscador y las apps de esta máquina a la derecha.
  - Los discos compartidos dicen para qué sirven.
  - Inicio abre en el espacio de las máquinas: la que está en uso (o la última abierta) en su cubo con las demás al lado, y junto a ella el uso de procesador, memoria y GPU, la memoria libre y sus acciones. Debajo, las demás máquinas con su acción, la Biblioteca de un vistazo con **Crear máquina** y lo pendiente.
  - La Biblioteca es una sola página con todas sus secciones. Arriba, en qué se va el espacio de GpuVM en el disco (discos de máquinas, plantillas, discos compartidos e ISOs, cada uno con su color) y cuánto queda libre. Los perfiles son tarjetas con un cubito de lo que dan, la cuadrícula crece con los que haya y su última tarjeta crea uno nuevo. Plantillas, discos compartidos, discos de máquinas e ISOs son tarjetas igual, cada una con un dibujo de lo que es (el Windows de una plantilla, un disco lleno hasta donde se usa, un disco de instalación). Al editar un perfil, la máquina que arma se ve al lado del formulario.
  - Ajustes: las secciones a la izquierda (Apariencia, Ventana, Máquinas, Servicio) cambian lo que se muestra al centro, con una vista previa en vivo del tema y el color de énfasis a la derecha.
  - Los avisos (un driver que actualizar, apps que faltan) van sobre la superficie de las tarjetas; solo su ícono lleva el color de advertencia.
  - Inicio cabe en la ventana sin desplazarse, y la Biblioteca abre arriba. En Inicio, las líneas entre sus partes se arrastran para cambiar su tamaño (el espacio de las máquinas y la fila de abajo, el panel del espacio, las máquinas, la Biblioteca y lo pendiente; doble clic vuelve al tamaño normal); la fila de máquinas se desplaza de lado cuando son muchas. Las tarjetas se deslizan a su nuevo lugar al cambiar el tamaño de la ventana o al aparecer o irse una.
  - En la barra lateral, una máquina encendida muestra una pequeña gráfica de su último minuto: procesador, memoria y GPU con sus colores.
  - Con muchas máquinas todo sigue fluido: las escenas fuera de la vista no se dibujan e Inicio solo vuelve a dibujar las tarjetas que cambiaron.
  - Sin máquinas, Inicio muestra una máquina vacía en el cubo con lo que la Biblioteca ya tiene listo y **Crear máquina**; una Biblioteca vacía muestra en cada sección la tarjeta para agregar el primero.
  - Crear una máquina es un diálogo grande: secciones a la izquierda y un resumen siempre a la vista a la derecha. Un perfil llena todo, y lo que se cambie se puede guardar como perfil nuevo.
- **El tamaño de los discos cuenta el espacio prometido a las demás máquinas.** Un disco dinámico crece hasta su tamaño a medida que la máquina escribe, así que el espacio libre de la unidad no era el límite real: se podía dar a varias máquinas más de lo que cabe. Crear una máquina, el control **Disco** de un perfil y **Opciones → Disco** ahora llegan hasta lo que cabe con todos los discos de esa unidad llenos, dejando 20 GB para Windows. **Opciones** muestra una barra con el disco de esta máquina, lo reservado para las demás y lo que quedaría libre. `Get-GpuVMHostInfo` lo devuelve como `disk` y `Get-GpuVMOverview` como `options.diskBudget`.
- **El mundo de bloques sigue fluido con la cámara baja.** Las tachuelas de la base se dibujan en la GPU de una vez (miles cerca del suelo), así que girar la cámara a ras del piso ya no da tirones.
- **El borde del cubo llega hasta el final.** En la página de una máquina, la línea entre las opciones y el cubo va de borde a borde: a la derecha el cubo se pliega en una franja y a la izquierda ocupa todo el ancho; doble clic la devuelve a su lugar. Con la columna de opciones angosta, cada control va debajo de su texto.
- **Las pestañas de sección se deslizan** hasta su sección en la Biblioteca y en la página de una máquina, y la dejan justo bajo la barra.
- **Un modo claro más limpio.** El texto secundario se lee mejor sobre blanco, los banners se notan más, el hover y la selección en listas son un blanco apenas gris, las opciones van sin líneas entre ellas, lo que va debajo de una opción usa todo el ancho de la tarjeta, los íconos de máquina son tonos de su propio color, los mosaicos y los stickers van sin borde gris y las esquinas del cubo son cuadradas.

### Corregido
- **Los menús abiertos dentro de un diálogo se ven encima de él.**
- **El nombre vuelve a grabarse en la placa** mientras lo escribes al crear una máquina, y el diálogo de cambiar nombre queda al lado del cubo en vez de debajo.

## [0.7.0] - 2026-11-09

### Añadido
- **Elige el monitor donde se abre una máquina.** **Preferencias → Abrir las máquinas en** lo fija para todas (**Principal**, el predeterminado, sigue al monitor principal de Windows) y **Opciones → Abrir en** de cada máquina puede cambiarlo. Moonlight no tiene un ajuste para esto, así que GpuVM mantiene sus ventanas en ese monitor mientras se abre; la elección se guarda y, si el monitor no está conectado, se abre en el principal. Con los FPS en **Monitor**, el stream usa la frecuencia de ese monitor. El módulo suma `Get-GpuVMMonitor`, `Connect-GpuVM -Monitor` y `Set-GpuVMStreamingClient -Monitor`.
- **Apps ya instaladas.** La tarjeta **Apps** las muestra con una marca en lugar de la casilla, así que no se pueden elegir otra vez. Con un clic, o clic derecho, ofrecen **Reinstalar** y **Desinstalar**, que usa el desinstalador de la propia app tras pedir confirmación. El módulo suma `Get-GpuVMInstalledApp`, `Uninstall-GpuVMApp` e `Install-GpuVMApp -Reinstall`; las plantillas y sus copias conservan la lista.

### Corregido
- **Abrir una máquina apagada espera a que Windows inicie sesión.** La pantalla, la captura de Sunshine y el sonido se preparan cuando Windows ya inició sesión, con **Iniciando sesión en Windows** en el botón mientras tanto; antes fallaban con avisos y dejaban la imagen en otra resolución. GpuVM también dice cuándo Windows está terminando actualizaciones o se reinicia para terminarlas.
- **Apagar avisa cuando Windows instala actualizaciones.** Puede tardar minutos, y el siguiente encendido dice que Windows las está terminando; salir de GpuVM con **Apagarlas** también lo recuerda. El botón principal de la máquina es más ancho para que quepan sus pasos.

## [0.6.0] - 2026-11-09

### Añadido
- **Biblioteca → Discos** muestra cada **Windows preparado** con el espacio que ocupa, y se puede borrar tras confirmar en UAC. El módulo suma `Get-GpuVMBase` y `Remove-GpuVMBase`.

### Cambiado
- Crear una máquina tarda cerca de 1 minuto en vez de casi 3, y el equipo ya no se pone lento mientras tanto. Windows se aplica una vez por ISO y edición (unos 12,5 GB, guardados en la carpeta de las VMs) y cada máquina nueva lo copia; la primera máquina con un ISO nuevo tarda unos 6 minutos, también sin frenar el equipo.
- Aplicar Windows corre con prioridad baja, y la copia regula sus propias escrituras para que los guardados de los demás programas no se traben mientras corre.
- Los discos se montan sin letra de unidad mientras se crea una máquina, así no aparece ninguna unidad en el Explorador de archivos.
- La lista de archivos del driver de la GPU se recuerda por versión del driver, así crear una máquina o actualizar su driver se ahorra unos 30 s de búsqueda.
- `max-performance` usa disco dinámico: uno fijo no era más rápido dentro de la VM y escribir sus 96 GB al crearla tardaba minutos. **Fijo** sigue disponible en los perfiles personalizados.

## [0.5.0] - 2026-11-08

### Añadido
- Los mandos funcionan en las máquinas: GpuVM instala el controlador de mando virtual (ViGEmBus) en la VM, y un control conectado a este equipo llega a Windows en la VM como un control de Xbox 360.
- Cada máquina tiene un **Tipo de uso** que ajusta Moonlight para lo que haces en ella. **Juegos**, **Películas y video** o **Trabajo** ajustan los FPS, la sincronización vertical, el ritmo de cuadros y el mouse de Moonlight para ese uso; si cambias alguno a mano, aparece **Personalizado**. Los perfiles de la Biblioteca también lo guardan.
- Sincronización vertical, ritmo de cuadros y, en **Avanzado**, el mouse (para juegos, o libre como en escritorio remoto), el códec y la calidad de imagen se ajustan por máquina.
- La máquina puede transmitir a la frecuencia de tu monitor con los FPS **Monitor**. Se toma en cada apertura y GpuVM agrega esa frecuencia a la pantalla virtual de la VM si no la tiene. A la frecuencia del monitor, la sincronización vertical no agrega latencia y los tirones bajan a la mitad. Las máquinas nuevas la usan, con la sincronización vertical activada.
- Cuando Windows en una máquina pide permiso de administrador, GpuVM muestra una tarjeta pequeña encima de todo, Moonlight incluido, con el programa y su editor; **Permitir** y **Rechazar** lo responden. Solo este equipo puede responder: un programa dentro de la máquina no puede aprobarse a sí mismo.
- Puedes elegir cuándo corre el servicio de GpuVM, en **Preferencias**. **Con GpuVM** (la predeterminada) enciende el servicio al abrir la app y lo apaga al cerrarla, cuando termina lo que estaba haciendo; **Con Windows** lo enciende con Windows; **Manual** lo enciende y apaga solo desde **Preferencias**, que también muestra su estado.
- Si el servicio de GpuVM está detenido o falta, la app lo dice con un botón para iniciarlo o repararlo.

### Cambiado
- Abrir una máquina encendida tarda 7-10 s hasta ver la imagen en vez de unos 25 s: GpuVM hace cada preparación una vez por arranque de Windows y por una sola conexión, y el botón **Abrir** espera a que aparezca la imagen. Volver a hacer clic trae al frente la ventana de Moonlight abierta en vez de abrir otra.
- La captura predeterminada ahora es **Rápida** (Windows.Graphics.Capture): la imagen aparece unos 2,6 s después de conectar, cuando la duplicación de escritorio podía quedar en negro hasta que algo cambiara en pantalla, y además se ven los juegos en pantalla completa exclusiva. **Clásica** (duplicación de escritorio) sigue disponible por máquina.
- GpuVM se abre sin permisos de administrador, así los programas que manejan otras ventanas (herramientas de teclado, control o accesibilidad) también pueden manejarlo. El nuevo servicio de Windows **GpuVM** hace el trabajo de Hyper-V con los permisos de administrador de tu cuenta.
- Borrar una máquina, un disco, un disco compartido o una plantilla pide confirmarlo en un aviso de administrador de Windows; si dices que no, no se borra nada.
- GpuVM trae su propio PowerShell 7 (7.6.9), así la app ya no necesita tenerlo instalado.
- Los grupos de opciones pasan a una opción por fila cuando la ventana es angosta, en vez de partirse dentro de su píldora.

### Seguridad
- Solo la app de GpuVM, abierta por una cuenta de administrador con sesión iniciada en el equipo, puede usar el servicio; otros programas y conexiones de red se rechazan.
- Los archivos y carpetas que nombra una petición (un ISO, una carpeta a importar) se abren primero con tus propios permisos, sin elevar, y se rechazan las rutas que pasan por un enlace a otro lugar.

### Corregido
- Abrir una máquina apagada ya no espera hasta 20 minutos su dirección de red: GpuVM avisa al instante que está apagada.
- El mensaje de memoria dice exactamente cuánta memoria libre necesita la máquina, con el margen de seguridad incluido.
- Una petición mal formada ya no detiene el proceso de PowerShell del módulo.
- Después de crear una máquina, la app la abre en vez de volver a **Inicio**.
- Sitio de documentación: el botón de menú solo aparece en el celular, con un solo ícono (tres líneas cerrado, X abierto) y con espacio junto al selector de idioma; el índice de la derecha es más angosto.
- Sitio de documentación: las tablas de dos columnas sin títulos ya no muestran una primera fila vacía.

## [0.4.1] - 2026-10-28

### Añadido
- Un sitio web en [alenj0x1.github.io/gpuvm](https://alenj0x1.github.io/gpuvm/): la app misma, en vivo y para usar con datos de ejemplo (Inicio, una máquina, plantillas, discos compartidos, Windows limpio), los patrones y perfiles, lo nuevo de la última versión (leído de este changelog) y la instalación. La documentación pasa a [/gpuvm/docs](https://alenj0x1.github.io/gpuvm/docs/).
- Tres clics rápidos en el patrón de cualquier máquina cambian todos los patrones a morado, negro y azul; otros tres los devuelven.

### Cambiado
- El encabezado de la máquina pasa a dos líneas en una ventana angosta en vez de apretar sus botones.

### Corregido
- Elegir una opción de un selector dentro de un formulario (como **Desde plantilla** en **Crear máquina**) ya no envía el formulario ni crea la máquina.

## [0.4.0] - 2026-10-28

### Añadido
- **Inicio.** La app abre en **Inicio**, con tu última máquina, la memoria libre y lo que necesita atención. Muestra la última máquina que abriste, lista para volver a abrirla; cuánta memoria tiene libre el equipo, qué la usa más y si cabe cada máquina; y lo que necesita atención en todas (un driver de la GPU desactualizado, Moonlight sin emparejar, apps pendientes, la contraseña de Windows sin guardar, poco espacio en el disco), cada cosa con el botón que la arregla.
- **Memoria antes del clic.** Una máquina que no cabe en memoria lo dice antes de abrirla, con cuánto le falta, y ofrece abrirla con la memoria que sí cabe en un clic, en la máquina y en Inicio.
- **Plantillas.** Guarda el Windows de una VM, con sus apps, nivel de limpieza y contraseña, como disco base de solo lectura (**⋯ → Crear plantilla**). Una VM creada desde ella recibe un disco diferencial que solo guarda lo que cambia: queda lista en segundos y ocupa pocos GB. Cada copia tiene su propia identidad de Sunshine (Moonlight se empareja con ella como un equipo nuevo) y su propio nombre de equipo. La pestaña **Plantillas** de la biblioteca las muestra con las máquinas creadas sobre cada una; no se puede borrar una mientras una máquina dependa de ella (lab 016).
- **Discos compartidos.** Un disco de datos (por ejemplo, una biblioteca de juegos) que pasa de una VM a otra: créalo en la pestaña **Compartidos** de la biblioteca y conéctalo o desconéctalo desde la tarjeta **Discos compartidos** de la VM, también con ella encendida. Dentro recibe una letra de unidad, y un disco de juegos suma `SteamLibrary` a Steam (GpuVM cierra Steam para eso y lo vuelve a abrir). **Importar carpeta** copia una carpeta de este equipo al disco, como una biblioteca de Steam, para no volver a descargar los juegos en la VM (lab 017).
- **Windows limpio.** Elige qué tan limpio queda Windows al crear la VM, en un perfil o después en la tarjeta **Windows** de cada VM: *Privacidad* (datos de diagnóstico al mínimo que permite la edición, sin identificador de publicidad, historial de actividad, sugerencias, Spotlight, Bing en Inicio, Copilot ni Recall), *Sin apps de más* (además quita apps preinstaladas como Noticias, El tiempo, Solitario, Clipchamp, Teams personal y el Outlook nuevo, OneDrive y los widgets) o *Mínimo* (además apaga la telemetría, el informe de errores y servicios que no hacen falta). Cada nivel incluye los anteriores y uno más bajo deshace los ajustes de los más altos; las apps quitadas vuelven desde Microsoft Store. Nunca se tocan Microsoft Defender, Windows Update, SmartScreen, UAC, el firewall, la Store ni Xbox (una prueba lo garantiza). En Pro, Windows no permite bajar los datos de diagnóstico de «Requerido».
- Nueve apps más en el catálogo: Battle.net, EA app, GOG Galaxy, Ubisoft Connect, VLC, OBS Studio, Spotify, 7-Zip y WinRAR, cada una verificada con la firma de su editor y, si la versión está fijada, con su hash. 7-Zip no lo firma su autor, así que se fija solo por hash; Spotify no se deja instalar como administrador, así que se instala como el usuario de la VM.
- El selector de apps tiene buscador y pestañas por categoría, ocupa como mucho cuatro filas y muestra el ícono de cada app a color.

### Seguridad
- Importar a un disco compartido solo copia de este equipo al disco y nunca deja de revisar: un enlace en cualquier parte del destino, o una carpeta que no se puede revisar, detiene la copia, y no se pueden importar las carpetas de GpuVM, Windows ni carpetas que las contengan. Steam nunca se apunta a un `SteamLibrary` que sea un enlace.
- Las plantillas y los discos compartidos solo los pueden leer Administradores y SYSTEM (Hyper-V da a cada VM acceso a sus propios discos), no el proceso de cada VM.
- Los instaladores de apps quedan abiertos, solo de lectura para los demás, desde que se revisan su firma y su hash hasta que terminan, así nada dentro de la VM puede cambiarlos entremedio.

### Cambiado
- Los íconos de las máquinas muestran un animal o un objeto (un zorro, un búho, un planeta, un cohete...) dentro del cuadrado del color de la máquina, en vez de un patrón abstracto; **Otro patrón** pasa al siguiente. El logo de la barra lateral es el ícono de la app.
- La resolución, los FPS y el modo de ventana de Moonlight van lado a lado en una sola fila en **Opciones**.
- Las ventanas de diálogo dejan fijos su encabezado y sus botones y desplazan solo el contenido, con un único scroll (la lista de apps ya no se desplaza por dentro). **Crear máquina** usa dos columnas, y su botón, como **Guardar perfil**, queda deshabilitado hasta que el formulario esté completo, con los errores junto a cada campo mientras escribes.
- Los botones, casillas, sliders y el foco usan un solo azul fijo en vez del color de cada máquina, para que una acción nunca se vea roja como una advertencia; el rojo queda para borrar y para errores. El color de la máquina sigue en su patrón.

## [0.3.0] - 2026-10-28

### Cambiado
- **Audio real sin Steam.** La salida de VB-CABLE le llegaba muda a Sunshine dentro de la VM; el sonido que parecía funcionar venía de Steam Streaming Speakers (laboratorio 011). Ahora la VM tiene el altavoz USB propio de GpuVM, **Altavoces (GpuVM Audio)**: un servidor dentro de la VM presenta un dispositivo de audio USB, usbip-win2 (drivers firmados por Microsoft) lo conecta y Windows lo maneja con su propio driver. Llega a Moonlight con más volumen que los altavoces de Steam, no necesita reinicio, vuelve solo después de cada reinicio y nunca sale de la VM (`127.0.0.1`, `LOCAL SERVICE`). Las VMs existentes pasan a él la próxima vez que se abren (laboratorio 012).
- El primer arranque ya no reinicia la VM por el audio.
- `components-update` se salta los componentes retenidos; usbip-win2 se mantiene en 0.9.8.0 hasta que un laboratorio pruebe una versión nueva.

### Seguridad
- **La VM queda aislada de tu red por defecto.** Conserva internet, pero no llega a este equipo ni a tu red local, salvo al DHCP y DNS del Default Switch y a las respuestas de las conexiones que abre Moonlight. Las reglas viven en el puerto del switch virtual de la VM y las aplica el equipo, así que una VM dañada o infectada no puede quitarlas; se renuevan antes de cada encendido porque el Default Switch cambia la dirección del equipo. Se desactiva por VM en **Opciones → Red** (por ejemplo, para llegar a un NAS). No se aplica en un switch externo, con un aviso (laboratorio 010).

## [0.2.0] - 2026-10-27

### Agregado
- **Biblioteca** (ícono de capas en la barra de título) con tres pestañas:
  - **Perfiles**: crea, edita, duplica y borra tus propios perfiles a partir de los incluidos. Cada uno guarda procesador, memoria, parte de la GPU, tamaño y tipo de disco, ISO de Windows, apps por instalar y cómo abre Moonlight (resolución, FPS, pantalla completa o ventana). «Crear máquina» llena todo con el perfil elegido.
  - **Discos**: muestra qué VM usa cada disco, vuelve a crear una VM con un disco que se conservó al eliminarla, o borra los discos libres.
  - **ISOs**: recuerda las ISOs que usaste (con las máquinas que las usaron) y las ofrece primero; puedes agregarlas o quitarlas de la lista.
- **Apps para instalar en la VM**: Steam, Epic Games, Discord, Chrome, Proton VPN y Firefox. Se eligen al crear la máquina (se instalan la primera vez que se abre) o después desde la tarjeta Apps de la VM. Cada instalador se descarga dentro de la VM y solo se ejecuta si Windows confirma que lo firma su empresa; las versiones fijas también se comprueban por SHA-256.
- **Pegar en la VM**: un botón pasa el texto copiado en este equipo al portapapeles de la VM, listo para Ctrl+V. Solo va del PC a la VM; la VM nunca lee el portapapeles de este equipo.
- **Opción de captura** por VM (Opciones → Captura): «Estándar» (por defecto) o «Pantalla completa exclusiva», que además muestra programas en pantalla completa exclusiva a cualquier resolución. En ese modo los avisos de administrador de Windows no se ven en el stream.
- **Ampliar el disco** desde Opciones; el disco C: de la VM crece solo la próxima vez que se abre.
- **Abrir en ventana**: Moonlight puede abrir la VM en pantalla completa o en una ventana del tamaño de la resolución elegida.
- **Preferencia «Al salir de GpuVM»**: dejar las máquinas encendidas o apagarlas de forma ordenada.
- Clic en el patrón de una máquina o perfil para cambiarlo; el nuevo se ve en todas partes al instante.
- Labs 008 (tiempo de arranque del stream) y 009 (captura de programas en pantalla completa exclusiva), y un medidor de latencia de punta a punta en `tools/latency`.

### Cambiado
- **Abrir una VM es mucho más rápido**: si GpuVM ya apagó la pantalla de Hyper-V, Sunshine ya no reconfigura la pantalla en cada sesión, lo que lo obligaba a volver a probar todos sus codificadores. El primer cuadro llega en unos 2 s en vez de 22–27 s (lab 008).
- La pantalla virtual queda como la única y principal de la VM, así que las ventanas nuevas siempre aparecen donde se ve el stream; si ya está así, no se toca nada.
- En pantalla completa, Alt+F4, Alt+Tab y la tecla Windows van a la VM en vez de cerrar o sacarte de Moonlight (Ctrl+Alt+Shift+Q sale del stream).
- Windows Update ya no instala drivers de GPU en la VM (reemplazarían el copiado del host).
- El procesador de la VM ya no oculta instrucciones como AVX2 (compatibilidad de migración apagada).
- Se rehicieron los labs 006 y 007: el host usa el planificador root de Hyper-V, donde la reserva y el peso de CPU no tienen efecto, y la candidata de NVENC era igual a los valores por defecto de Sunshine.
- Los mensajes de espera dicen lo que pasa (un reinicio de Sunshine ya no aparece como primer arranque).

### Corregido
- Aplicar Opciones fallaba en toda VM con TPM virtual (Hyper-V no deja cambiar la plantilla de Secure Boot una vez iniciado el TPM).
- Windows y los programas podían abrirse en una salida oculta de 1024×768 de la GPU compartida en vez de la pantalla transmitida.
- Siluetas de carga casi invisibles o apiladas sin espacio; diálogos que se desbordaban en ventanas angostas; íconos de apps desalineados.

### Seguridad
- Moonlight corre sin permisos de administrador, así que una VM comprometida que hable con él no puede alcanzar un proceso elevado en el host.
- La dirección de la VM solo se acepta si está dentro de la red de Hyper-V del host, y la API de Sunshine no sigue redirecciones.
- Cuando el host debe abrir el disco de una VM (actualizar el driver), lo monta sin letra de unidad y rechaza los enlaces puestos dentro, para que una VM no pueda redirigir escrituras a archivos del host.
- `C:\GpuVM` y `%ProgramData%\GpuVM` se revisan y restringen a Administradores y SYSTEM cada vez (los procesos de las VMs solo leen); el proceso elevado ignora módulos y ajustes del entorno del usuario, y la versión publicada no tiene respaldos de desarrollo.
- Las VMs no pueden hacerse pasar por servidor DHCP ni router en la red (protecciones DHCP y router activadas).

## [0.1.1] - 2026-10-27

### Corregido
- **Audio con Windows en otros idiomas.** La VM nunca configuraba el audio de Sunshine si Windows no estaba en inglés, porque la salida del cable tiene un nombre traducido («Altavoces (VB-Audio Virtual Cable)» en español). Ahora se busca por tipo de dispositivo, así que la imagen llega con sonido con Windows en cualquier idioma.
- **«Encender y abrir» repara el audio** de las VMs creadas antes de esta corrección: si la contraseña de Windows de la VM está guardada, hace que Sunshine capture la salida del cable cuando todavía no lo hace.
- Sunshine solo se reinicia cuando su configuración cambia de verdad.

### Agregado
- Licencia MIT.

## [0.1.0] - 2026-10-27

Primera versión.

### Agregado
- **App de escritorio** (Tauri 2 + React): todas las VMs de Hyper-V en una lista, «Encender y abrir» en un clic, estadísticas en vivo de CPU, memoria y GPU, opciones (procesadores, memoria, parte de la GPU, resolución y FPS de Moonlight), asistente para crear máquinas y acciones de energía. Temas claro y oscuro con barra de título y borde de ventana propios que siguen el tema.
- **Preferencias**: tema (sistema, claro u oscuro, también desde la barra de título) y qué hace cerrar la ventana (salir por completo o quedarse en la bandeja del sistema). Abrir GpuVM otra vez muestra la ventana que ya está abierta.
- **VMs Windows con la GPU del equipo** mediante GPU partitioning de Hyper-V (GPU-P): la imagen de Windows se aplica directo a un VHDX, el driver del host se copia al invitado y la instalación es desatendida (cuenta local, inicio de sesión automático, sin OOBE).
- **Streaming**: Sunshine dentro de la VM captura una pantalla virtual dibujada por la GPU y codifica con NVENC; Moonlight en el host la abre. El emparejamiento es automático (el PIN se entrega a Sunshine por su API).
- **Audio silencioso** con VB-CABLE (firmado WHQL), con el crédito a VB-Audio que pide su licencia.
- **Autorreparación al «Encender y abrir»**: sincroniza el driver de la GPU si el del host cambió, espera a Windows y a Sunshine, devuelve la sesión de Windows a la pantalla de la GPU, elige la pantalla virtual en Sunshine y ajusta su resolución a la de Moonlight.
- **Perfiles** en JSON con herencia (`balanced`, `max-performance`) y ajustes por VM.
- **Laboratorios** para medir cada mejora (base contra candidata) antes de adoptarla, con siete laboratorios abiertos.
- **CLI** `gpuvm.ps1` y módulo de PowerShell `GpuVM` con las mismas funciones.
- Instalador NSIS (para todo el equipo, en Program Files) con el módulo, los perfiles y los scripts del invitado incluidos.

### Seguridad
- La app, que corre como administrador, solo ejecuta scripts de Program Files, y PowerShell 7 solo desde Program Files (MSI o carpeta del paquete de Microsoft Store).
- Los datos que cambian (laboratorios, descargas) viven en `%ProgramData%\GpuVM`, solo para administradores.
- Los instaladores de terceros están fijados por SHA-256 y se vuelven a verificar justo antes de copiarlos a la VM.
- Las credenciales de streaming y del invitado se cifran con DPAPI.

[1.7.1]: https://github.com/alenj0x1/gpuvm/compare/v1.7.0...v1.7.1
[1.7.0]: https://github.com/alenj0x1/gpuvm/compare/v1.6.2...v1.7.0
[1.6.2]: https://github.com/alenj0x1/gpuvm/compare/v1.6.1...v1.6.2
[1.6.1]: https://github.com/alenj0x1/gpuvm/compare/v1.6.0...v1.6.1
[1.6.0]: https://github.com/alenj0x1/gpuvm/compare/v1.5.1...v1.6.0
[1.5.1]: https://github.com/alenj0x1/gpuvm/compare/v1.5.0...v1.5.1
[1.5.0]: https://github.com/alenj0x1/gpuvm/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/alenj0x1/gpuvm/compare/v1.3.1...v1.4.0
[1.3.1]: https://github.com/alenj0x1/gpuvm/compare/v1.3.0...v1.3.1
[1.3.0]: https://github.com/alenj0x1/gpuvm/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/alenj0x1/gpuvm/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/alenj0x1/gpuvm/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/alenj0x1/gpuvm/compare/v0.9.0...v1.0.0
[0.9.0]: https://github.com/alenj0x1/gpuvm/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/alenj0x1/gpuvm/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/alenj0x1/gpuvm/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/alenj0x1/gpuvm/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/alenj0x1/gpuvm/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/alenj0x1/gpuvm/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/alenj0x1/gpuvm/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/alenj0x1/gpuvm/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/alenj0x1/gpuvm/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/alenj0x1/gpuvm/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/alenj0x1/gpuvm/tree/v0.1.0
