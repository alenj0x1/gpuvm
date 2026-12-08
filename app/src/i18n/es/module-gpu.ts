export default {
  "Copying the GPU driver to the machine": "Copiando el driver de la GPU a la máquina",
  "Sunshine encodes in software (the machine has no GPU)": "Sunshine codifica por software (la máquina no tiene GPU)",
  "Sunshine encodes on the GPU again": "Sunshine vuelve a codificar con la GPU",

  "Windows' folder isn't known.": "No se sabe cuál es la carpeta de Windows.",
  "Updating games mode's files in the machine": "Actualizando los archivos del modo juegos en la máquina",
  "Override goes with a games mode change made with the machine off.": "Override va con un cambio del modo juegos hecho con la máquina apagada.",
} as Record<string, string>;

export const patterns: [RegExp, string][] = [
  [/^Windows on this PC \((.+?)\) lacks the July 2026 security update that closes a way out of a machine through the shared GPU \(CVE-2026-50382\)\. Update Windows to (.+?) or later to give a machine the GPU\.$/,
    "Windows en este equipo ($1) no tiene la actualización de seguridad de julio de 2026 que cierra una salida de la máquina a través de la GPU compartida (CVE-2026-50382). Actualiza Windows a $2 o posterior para darle la GPU a una máquina."],
  [/^GpuVM couldn't read this PC's Windows version, so it can't confirm the July 2026 security update that closes a way out of a machine through the shared GPU \(CVE-2026-50382\)\. No machine gets the GPU\.$/,
    "GpuVM no pudo leer la versión de Windows de este equipo, así que no puede confirmar la actualización de seguridad de julio de 2026 que cierra una salida de la máquina a través de la GPU compartida (CVE-2026-50382). Ninguna máquina recibe la GPU."],
  [/^GpuVM doesn't know which update of Windows build (\d+) closes a way out of a machine through the shared GPU \(CVE-2026-50382\), so no machine gets the GPU\. Use a supported Windows 10 or 11 version, up to date\.$/,
    "GpuVM no sabe qué actualización de la compilación $1 de Windows cierra una salida de la máquina a través de la GPU compartida (CVE-2026-50382), así que ninguna máquina recibe la GPU. Usa una versión de Windows 10 u 11 con soporte y al día."],
  [/^The machine '(.+?)' started without the GPU: (.+)$/, "La máquina '$1' encendió sin la GPU: $2"],
  [/^(.+?) is running; its GPU changes with it off\.$/, "$1 está encendida; su GPU se cambia con la máquina apagada."],
  [/^(.+?) didn't turn off; its GPU changes with it off\.$/, "$1 no se apagó; su GPU se cambia con la máquina apagada."],
  [/^The GPU driver couldn't be copied to (.+?) \((.+)\); it is copied the next time you open it\.$/, "No se pudo copiar el driver de la GPU a $1 ($2); se copia la próxima vez que la abras."],

  [/^The driver's folder for (.+?) wasn't found in the DriverStore\.$/s, "No se encontró en el DriverStore la carpeta del driver de $1."],
  [/^Couldn't update games mode's files in the machine: (.+?)$/s, "No se pudieron actualizar los archivos del modo juegos en la máquina: $1"],
  [/^(.+?) is running; games mode changes with it off\.$/s, "$1 está encendida; el modo juegos se cambia con la máquina apagada."],
  [/^(.+?) didn't turn off; games mode changes with it off\.$/s, "$1 no se apagó; el modo juegos se cambia con la máquina apagada."],
  [/^Windows in (.+?) didn't take games mode now \(exit (.+?)\); it is applied at its next start\.$/s, "Windows en $1 no tomó el modo juegos ahora (código $2); se aplica en su próximo encendido."],
  [/^Windows in (.+?) didn't take games mode now \((.+?)\); it is applied at its next start\.$/s, "Windows en $1 no tomó el modo juegos ahora ($2); se aplica en su próximo encendido."],
  [/^'(.+?)' isn't an option of games mode\.$/s, "'$1' no es una opción del modo juegos."],
  [/^A file games mode needs isn't in this GpuVM build \((.+?): (.+?)\)\.$/s, "A esta compilación de GpuVM le falta un archivo que necesita el modo juegos ($1: $2)."],
  [/^Another machine on the GPU kept changing power for (.+?) s; '(.+?)' goes ahead anyway\.$/s, "Otra máquina con la GPU estuvo encendiéndose o apagándose durante $1 s; '$2' sigue de todos modos."],
  [/^unknown GPU choice (.+?)$/s, "Opción de GPU desconocida: $1"],
  [/^(.+?) is running; how its GPU presents changes with it off$/s, "$1 está encendida; la forma en que muestra su GPU se cambia con la máquina apagada"],
  [/^NVIDIA's (.+?) isn't in the machine's Windows: its GPU driver isn't copied\. Update the GPU driver from the machine's menu, then turn games mode on\.$/s, "El $1 de NVIDIA no está en el Windows de la máquina: su driver de la GPU no está copiado. Actualiza el driver de la GPU desde el menú de la máquina y luego activa el modo juegos."],
  [/^NVIDIA's (.+?) isn't kept beside GpuVM's in the machine's Windows\. Update the GPU driver from the machine's menu, then turn games mode off\.$/s, "El $1 de NVIDIA no está guardado junto al de GpuVM en el Windows de la máquina. Actualiza el driver de la GPU desde el menú de la máquina y luego desactiva el modo juegos."],
];
