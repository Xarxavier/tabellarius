import type { Catalog, Translation } from './types';

/**
 * Errors from the Rust side (`{ code, message }`). Rust words `message` in English for people;
 * the UI shows it as-is in English and maps the stable codes below in other languages (see
 * `I18n.error`). Codes whose message depends on the case keep a generic wording here.
 */
export const errorsEn = {
  'error.generic': 'Something went wrong',
  'error.desktopOnly': 'This works in the desktop app',
  'error.tabMailInvalidInput': 'Check the details you entered.',
  'error.tabMailNotFound': 'This item was not found. Try again after the next sync.',
  'error.tabMailStorage': 'The local mail cache could not be read or written.',
  'error.tabMailCredentials': 'The Windows Credential Manager could not be used.',
  'error.tabMailConnectFailed':
    'Could not reach the mail server. Check the server name, port and your connection.',
  'error.tabMailAuthFailed':
    'The mail server refused the user name or password. Some providers need an app password.',
  'error.tabMailServerError': 'The mail server answered with an error.',
  'error.tabMailSignInRequired': 'Sign in to this account again.',
  'error.tabMailSignInUnavailable': 'Microsoft accounts are not available in this build.',
  'error.tabMailSignInCancelled': 'Sign-in was cancelled or timed out.',
  'error.tabMailSignInFailed': 'The sign-in did not complete.',
  'error.tabMailPermissionMissing': 'The provider did not grant a permission this needs.',
  'error.tabMailReadOnly': 'This calendar is read-only.',
  'error.tabMailSendFailed':
    'The message could not be sent. It is still in Drafts; try again later.',
  'error.tabMailAttachmentBlocked':
    'This attachment is blocked because it could run code on this PC.',
  'error.tabMailDuplicateAccount': 'This account is already added.',
  'error.tabMailTooLarge': 'The message is too large to send from this account.',
  'error.tabMailConflict': 'It changed elsewhere in the meantime; it was reloaded, try again.',
  'error.tabMailStarting': 'Tabellarius is still opening your mail.',
  'error.tabMailStoreInUse':
    'Another Tabellarius window is using your mail. Close it, then start Tabellarius again.',
  'error.tabMailUpdating': 'Tabellarius is restarting to finish the update.',
  'error.tabMailOpenFailed': 'Tabellarius could not open your mail.',
  'error.tabSignInUnavailable': 'Sign-in is not available yet.',
} as const satisfies Catalog;

export const errorsEs: Translation<typeof errorsEn> = {
  'error.generic': 'Se ha producido un error',
  'error.desktopOnly': 'Esto funciona en la aplicación de escritorio',
  'error.tabMailInvalidInput': 'Revise los datos introducidos.',
  'error.tabMailNotFound':
    'No se ha encontrado el elemento. Inténtelo de nuevo tras la próxima sincronización.',
  'error.tabMailStorage': 'No se ha podido leer ni escribir la caché local del correo.',
  'error.tabMailCredentials': 'No se ha podido usar el Administrador de credenciales de Windows.',
  'error.tabMailConnectFailed':
    'No se ha podido conectar con el servidor de correo. Compruebe el nombre del servidor, el puerto y la conexión.',
  'error.tabMailAuthFailed':
    'El servidor de correo ha rechazado el nombre de usuario o la contraseña. Algunos proveedores exigen una contraseña de aplicación.',
  'error.tabMailServerError': 'El servidor de correo ha respondido con un error.',
  'error.tabMailSignInRequired': 'Vuelva a iniciar sesión en esta cuenta.',
  'error.tabMailSignInUnavailable':
    'Las cuentas de Microsoft no están disponibles en esta versión.',
  'error.tabMailSignInCancelled': 'El inicio de sesión se ha cancelado o ha caducado.',
  'error.tabMailSignInFailed': 'El inicio de sesión no se ha completado.',
  'error.tabMailPermissionMissing': 'El proveedor no ha concedido un permiso necesario.',
  'error.tabMailReadOnly': 'Este calendario es de solo lectura.',
  'error.tabMailSendFailed':
    'No se ha podido enviar el mensaje. Sigue en Borradores; inténtelo de nuevo más tarde.',
  'error.tabMailAttachmentBlocked':
    'Este adjunto está bloqueado porque podría ejecutar código en este equipo.',
  'error.tabMailDuplicateAccount': 'Esta cuenta ya está añadida.',
  'error.tabMailTooLarge': 'El mensaje es demasiado grande para enviarlo desde esta cuenta.',
  'error.tabMailConflict': 'Cambió en otro lugar mientras tanto; se ha vuelto a cargar, inténtalo de nuevo.',
  'error.tabMailStarting': 'Tabellarius todavía está abriendo su correo.',
  'error.tabMailStoreInUse':
    'Otra ventana de Tabellarius está usando su correo. Ciérrela y vuelva a iniciar Tabellarius.',
  'error.tabMailUpdating': 'Tabellarius se está reiniciando para terminar la actualización.',
  'error.tabMailOpenFailed': 'Tabellarius no ha podido abrir su correo.',
  'error.tabSignInUnavailable': 'El inicio de sesión aún no está disponible.',
};
