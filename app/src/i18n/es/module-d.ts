export default {
} as Record<string, string>;

export const patterns: [RegExp, string][] = [
  [/^Disk: A disposable machine needs (\d+) GB free on (.+) besides what is reserved for the other machines; there are (\d+) GB\.$/, "Disco: Una máquina desechable necesita $1 GB libres en $2 además de lo reservado para las otras máquinas; hay $3 GB."],
  [/^GPU: There's no GPU matching '(.+?)'\.$/, "GPU: No hay una GPU que coincida con '$1'."],
  [/^Space: (.+?) GB free on (.+?); about (.+?) GB are needed$/, "Espacio: $1 GB libres en $2; se necesitan ~$3 GB"],
  [/^Space: The drive for (.+) doesn't exist$/, "Espacio: No existe la unidad de $1"],
  [/^The machine '(.+?)' has no disk\.$/, "La máquina '$1' no tiene disco."],
  [/^The machine was imported but couldn't turn on: (.+)$/, "La máquina se importó pero no pudo encender: $1"],
  [/^Couldn't delete the disposable machine '(.+?)': (.+)$/, "No se pudo borrar la máquina desechable '$1': $2"],
  [/^Couldn't delete (.+?): (.+)$/, "No se pudo borrar $1: $2"],
  [/^Argument not allowed: (.+)$/, "Argumento no permitido: $1"],

  [/^The Host Compute Service didn't answer \((.+?)\); '(.+?)' isn't deleted now\.$/s, "El Host Compute Service no respondió ($1); '$2' no se borra ahora."],
  [/^The Host Compute Service didn't answer \((.+?)\); no disposable machine is deleted now\.$/s, "El Host Compute Service no respondió ($1); no se borra ninguna máquina desechable ahora."],
  [/^There's no machine called '(.+?)'\.$/s, "No hay una máquina llamada '$1'."],
  [/^'(.+?)' isn't a disposable machine; it isn't deleted this way\.$/s, "'$1' no es una máquina desechable; no se borra de esta forma."],
  [/^'(.+?)' is running: turn it off first\.$/s, "'$1' está encendida: apágala primero."],
  [/^'(.+?)' is paused: turn it off first\.$/s, "'$1' está en pausa: apágala primero."],
  [/^'(.+?)' is saved: turn it off first\.$/s, "'$1' está guardada: apágala primero."],
  [/^'(.+?)' is (.+?): turn it off first\.$/s, "'$1' no está apagada ($2): apágala primero."],
];
