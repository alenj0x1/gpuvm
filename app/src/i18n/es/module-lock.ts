export default {
  "This edition of Windows has no BitLocker, which the lock uses: it needs Windows Pro, Enterprise or Education.": "Esta edición de Windows no tiene BitLocker, que usa el bloqueo. Necesita Windows Pro, Enterprise o Education.",
  "Shutting the machine down": "Apagando la máquina",
  "Moving the machine into its vault": "Cifrando su disco",
  "Locking it": "Bloqueándola",
  "Moving the machine out of its vault": "Descifrando su disco",
  "Wrong password.": "Contraseña incorrecta.",
  "Too many wrong tries: wait before trying again.": "Demasiados intentos fallidos. Espera antes de volver a intentarlo.",
};

export const patterns: [RegExp, string][] = [
  [/^'(.+)' is locked: it can only be deleted together with its disk \(everything in it is lost for good\), or unlocked first\.$/, "$1 está bloqueada. Solo se puede eliminar junto con su disco (todo lo suyo se pierde para siempre) o desbloquearla primero."],
  [/^'(.+)' has a lock: take the lock off to rename it\.$/, "$1 tiene bloqueo. Quita el bloqueo para cambiarle el nombre."],
];
