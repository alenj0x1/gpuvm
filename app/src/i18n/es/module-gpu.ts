export default {
  "Copying the GPU driver to the machine": "Copiando el driver de la GPU a la máquina",
  "Sunshine encodes in software (the machine has no GPU)": "Sunshine codifica por software (la máquina no tiene GPU)",
  "Sunshine encodes on the GPU again": "Sunshine vuelve a codificar con la GPU",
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
];
