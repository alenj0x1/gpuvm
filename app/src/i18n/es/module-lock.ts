export default {
  "This edition of Windows has no BitLocker, which the lock uses: it needs Windows Pro, Enterprise or Education.": "Esta edición de Windows no tiene BitLocker, que usa el bloqueo. Necesita Windows Pro, Enterprise o Education.",
  "Shutting the machine down": "Apagando la máquina",
  "Moving the machine into its vault": "Cifrando su disco",
  "Locking it": "Bloqueándola",
  "Moving the machine out of its vault": "Descifrando su disco",
  "Wrong password.": "Contraseña incorrecta.",
  "Too many wrong tries: wait before trying again.": "Demasiados intentos fallidos. Espera antes de volver a intentarlo.",

  "The attached vault has no disk number.": "El disco cifrado conectado no tiene número de disco.",
  "not a GpuVM vault header": "no es un encabezado de disco cifrado de GpuVM",
  "vault header without a version": "encabezado del disco cifrado sin versión",
  "unknown passphrase encoding": "codificación de contraseña desconocida",
  "unknown key derivation": "derivación de clave desconocida",
  "vault header: key derivation costs out of range": "encabezado del disco cifrado: costos de derivación de clave fuera de rango",
  "vault header: bad salt": "encabezado del disco cifrado: sal no válida",
  "vault header too large": "encabezado del disco cifrado demasiado grande",
  "The password must have between 1 and 1024 bytes.": "La contraseña debe tener entre 1 y 1024 bytes.",
  "That file can't be written.": "No se puede escribir ese archivo.",
};

export const patterns: [RegExp, string][] = [
  [/^'(.+)' is locked: it can only be deleted together with its disk \(everything in it is lost for good\), or unlocked first\.$/, "$1 está bloqueada. Solo se puede eliminar junto con su disco (todo lo suyo se pierde para siempre) o desbloquearla primero."],
  [/^'(.+)' has a lock: take the lock off to rename it\.$/, "$1 tiene bloqueo. Quita el bloqueo para cambiarle el nombre."],

  [/^mount the vault on (.+?): (.+?)$/s, "No se pudo montar el disco cifrado en $1: $2"],
  [/^unmount the vault from (.+?): (.+?)$/s, "No se pudo desmontar el disco cifrado de $1: $2"],
  [/^vault header version (.+?) is newer than this GpuVM$/s, "la versión $1 del encabezado del disco cifrado es más nueva que este GpuVM"],
  [/^vault header: bad (.+?)$/s, "encabezado del disco cifrado: $1 no válido"],
  [/^vault header: (.+?)$/s, "encabezado del disco cifrado: $1"],
  [/^key derivation: (.+?)$/s, "derivación de clave: $1"],
  [/^The recovery key couldn't be saved: (.+?)$/s, "No se pudo guardar la clave de recuperación: $1"],
];
