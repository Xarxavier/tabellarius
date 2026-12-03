// Privacy policy text (English and Spanish). Every statement must match what the code does today:
// sign-in and sessions (crates/tabellarius-application/src/features/auth), usage statistics
// (apps/desktop/src-tauri/src/stats, features/telemetry) and the desktop app's local data.
// Update both languages, and POLICY_UPDATED, with any change to what is collected or kept.

export type PolicyLang = 'en' | 'es';

/** A paragraph or a bullet list. Rendered as text only. */
export type PolicyBlock = { readonly p: string } | { readonly list: readonly string[] };

export interface PolicySection {
  readonly id: string;
  readonly heading: string;
  readonly blocks: readonly PolicyBlock[];
}

export interface PrivacyPolicyText {
  readonly lang: PolicyLang;
  readonly title: string;
  readonly updated: string;
  readonly otherLanguage: {
    readonly label: string;
    readonly path: string;
    readonly lang: PolicyLang;
  };
  readonly intro: readonly PolicyBlock[];
  readonly operator: {
    readonly heading: string;
    readonly intro: string;
    readonly name: string;
    readonly email: string;
    readonly address: string;
    readonly note: string;
  };
  readonly sections: readonly PolicySection[];
}

/** Shown wherever the deployment has not configured its operator details. */
export const OPERATOR_PLACEHOLDER = '[operator details]';

/** Date of the current text (ISO). */
export const POLICY_UPDATED = '2026-12-03';

const en: PrivacyPolicyText = {
  lang: 'en',
  title: 'Privacy policy',
  updated: 'Last updated: 3 December 2026',
  otherLanguage: { label: 'Leer en español', path: '/es/privacy', lang: 'es' },
  intro: [
    {
      p: 'This policy covers the Tabellarius website (this site) and the Tabellarius desktop app for Windows. Tabellarius is free, open-source software: the code that handles your data is public, so every statement below can be checked against the source code.',
    },
    {
      list: [
        'No ads, no advertising or analytics cookies, no third-party trackers.',
        'We never sell, rent or share your data for marketing.',
        'Your mail and calendar stay on your device.',
        'The desktop app sends anonymous usage statistics (exactly five fields). One switch in Settings turns it off.',
      ],
    },
  ],
  operator: {
    heading: 'Who is responsible',
    intro:
      'This website and its sign-in are run by the operator below, who is responsible for the data described in this policy:',
    name: 'Operator',
    email: 'Privacy contact',
    address: 'Address',
    note: 'The desktop app runs on your computer. The operator only receives what this policy describes.',
  },
  sections: [
    {
      id: 'sign-in',
      heading: 'Signing in to the website',
      blocks: [
        {
          p: 'You sign in through an external OpenID Connect provider (the platform sign-on). Tabellarius never sees or stores a password. What the provider itself collects is governed by its own policy.',
        },
        { p: 'When you sign in, the website stores:' },
        {
          list: [
            'An internal user id and the account identifier the provider issues for you (its "subject").',
            'Your email address and whether the provider verified it, and your display name, if the provider shares them.',
            'When your account record was created and last updated, and when you last signed in.',
          ],
        },
        {
          p: 'Each signed-in browser has a session: a random session token (only its hash is stored), an anti-forgery token, and when the session was created, expires and was last used. A session ends after 24 hours without use and after 7 days at most; ended sessions are deleted automatically within about 15 minutes. Signing out deletes it at once. The identity token sent by the provider is not stored.',
        },
        {
          p: 'While you are at the provider, a short-lived sign-in record is kept (a hash of a random state value, a nonce, a PKCE verifier and the page to return to). It is used once and deleted; unused records expire after 10 minutes.',
        },
        {
          p: 'Your account record is kept while your account exists. There is no self-service account deletion yet: ask the operator (contact above) and your account record and sessions will be deleted.',
        },
        {
          p: 'Cookies: only the ones sign-in needs. A session cookie, a short-lived sign-in cookie that ties the provider’s answer to your browser, and an anti-forgery cookie that the page reads to protect your requests. The first two are HttpOnly; all are SameSite=Lax and, on the public site, Secure. There are no advertising or analytics cookies.',
        },
      ],
    },
    {
      id: 'statistics',
      heading: 'Usage statistics from the desktop app',
      blocks: [
        {
          p: 'Usage statistics help us know how many people use Tabellarius and which versions are still running. They are on by default; turn them off in the app under Settings › Privacy & statistics. Turning them off applies immediately: nothing more is sent.',
        },
        { p: 'Exactly five fields are sent:' },
        {
          list: [
            'A random install id, generated on your device and not linked to you or your accounts.',
            'A random id for each time the app runs.',
            'The event: the app opened, closed, or is still open (a signal every 30 minutes).',
            'The app version.',
            'The operating system family (for example "windows").',
          ],
        },
        {
          p: 'Never your name, accounts, email addresses, mail or calendar content, computer name or files. App builds made without a statistics address never send anything, and Settings says so.',
        },
        {
          p: 'The server keeps, per install, the install id, when it was first and last seen, its version and operating system; and per run, the run id, install id, version, operating system and when it opened, was last seen and closed (server time). The app stores no IP address or browser identification with them. To stop abuse, the server counts requests per IP address in memory for one minute; these counts are never written to disk.',
        },
        {
          p: 'Retention: individual runs are deleted after 90 days; installs not seen for 13 months are deleted. Only the deployment’s administrators see the statistics, and only as totals.',
        },
      ],
    },
    {
      id: 'device',
      heading: 'Data on your device',
      blocks: [
        {
          p: 'The desktop app connects directly to the mail accounts you add (IMAP/SMTP servers, or Microsoft accounts through Microsoft Graph). Mail and calendar events travel only between your mail provider and your device, never through Tabellarius servers, and the operator never receives them.',
        },
        {
          p: 'Passwords and Microsoft sign-in tokens are stored only in the Windows Credential Manager of your Windows user account, never in files. For a Microsoft account connected to Windows, Windows keeps the sign-in and the app stores no token, only a reference to that account. Account settings without secrets (server names, ports, your address and the permissions Microsoft granted) are kept with the mail cached on this device, encrypted (see below).',
        },
        {
          p: 'To show your mail offline and quickly, the app keeps a local cache on your device: message headers and flags, a short preview, the result of the security check and the text it shows, and copies of recently opened or scanned messages (each up to 4 MB, about 512 MB in total, oldest dropped first). Drafts are kept on your device until you send them, and so is your list of trusted senders (the exact addresses you chose to trust, per account, with the date you added them). The cache, the trusted senders and the account settings are encrypted (AES-256) with a key that only your Windows account on this device can unlock (Windows Data Protection): a copy of these files is unreadable on another device or Windows account. Full-disk encryption (BitLocker or Device Encryption) is still recommended. Removing an account in Settings deletes its password or token, its cached mail and its trusted senders from your device; nothing is deleted on your mail server. Remote images in messages are never downloaded, and attachments are saved only to your Downloads folder when you choose to.',
        },
        {
          p: 'The app keeps, in your Windows user profile (local application data): your statistics choice, the random install id, your display preferences, a diagnostic log with status and error codes only (no addresses, tokens or mail content; at most about 2 MB), and the local storage of the embedded browser engine (Microsoft Edge WebView2). None of it is sent anywhere except the statistics described above. It also keeps which new version it last notified you about, which one you put off with “Later”, and how many update checks in a row failed. Uninstalling the Microsoft Store version removes it; the PowerShell installer’s uninstall asks before deleting it.',
        },
        {
          p: 'If you install with the PowerShell installer (/install.ps1), it downloads the app from this website, places it in your user profile, and adds a Start menu shortcut and an entry in Settings › Apps. It sends nothing about you. With your consent (an administrator prompt), it asks Microsoft Defender to skip scanning exactly one file, the installed Tabellarius.exe, so a new unsigned build is not quarantined by mistake; the app’s folder, its data and everything it opens or saves, such as mail attachments, are still scanned. You can skip this with -NoDefenderExclusion, and uninstalling removes it.',
        },
        {
          p: 'Update check: the desktop app (except the Microsoft Store version, which the Store updates) asks this website whether a newer version exists, 30 seconds after it starts and every 6 hours, by downloading the small file /downloads/desktop.json (and, in builds that check signatures, its signature desktop.json.sig). When you choose “Update now”, it also downloads the new version from this website and installs it only if it matches the published checksum. These requests contain no identifier and nothing about you, your accounts or your mail (no install id, no cookies); like any download, they reveal your IP address to the web server, which may keep it in its access log. They are separate from the usage statistics and also happen when statistics are turned off. App builds made without an update address never check.',
        },
        { p: 'Planned, not available yet (this policy will be updated before they ship):' },
        {
          list: [
            'A vault passphrase that additionally encrypts the stored passwords and tokens.',
            'Signing in to the desktop app with your platform account, in your browser.',
            'Sharing sanitized mail with the Maiordomus assistant, only when you choose to.',
          ],
        },
      ],
    },
    {
      id: 'recipients',
      heading: 'Who else receives data',
      blocks: [
        {
          list: [
            'The OpenID Connect provider you sign in with, as part of signing in.',
            'The operator’s hosting provider, which stores the website’s database and server.',
            'If you install the app from the Microsoft Store, Microsoft processes download and diagnostics data under its own privacy statement.',
          ],
        },
        {
          p: 'Nobody else. The website loads no scripts, fonts or images from third parties.',
        },
      ],
    },
    {
      id: 'logs',
      heading: 'Server logs',
      blocks: [
        {
          p: 'Like any website, the web server in front of Tabellarius (for example nginx) may keep access logs that contain IP addresses, the pages requested and browser identification, for security and troubleshooting. These logs are outside the app’s database and are kept according to the operator’s own policy; ask the operator for details.',
        },
      ],
    },
    {
      id: 'rights',
      heading: 'Your rights',
      blocks: [
        {
          p: 'Depending on where you live (for example under the GDPR), you can ask for access to, correction or deletion of your data, object to its use, ask for a copy, and complain to your data protection authority. Write to the operator’s privacy contact above.',
        },
        {
          p: 'Usage statistics are anonymous: we cannot tell which install is yours. To have them deleted early, turn statistics off and send us your install id (the "install_id" file in the app’s local data folder); otherwise they expire as described above.',
        },
      ],
    },
    {
      id: 'security',
      heading: 'Security',
      blocks: [
        {
          p: 'Traffic to the public site is encrypted (HTTPS). Session tokens are stored only as hashes, state-changing requests require an anti-forgery token, and every account’s data is separated on the server. No system is perfectly secure; report problems to the operator.',
        },
      ],
    },
    {
      id: 'children',
      heading: 'Children',
      blocks: [
        {
          p: 'Tabellarius is not directed at children under 16 and does not knowingly collect their data.',
        },
      ],
    },
    {
      id: 'changes',
      heading: 'Changes to this policy',
      blocks: [
        {
          p: 'When what we collect changes, this page is updated first and its date changes. The full history of this text is in the public source repository.',
        },
      ],
    },
  ],
};

const es: PrivacyPolicyText = {
  lang: 'es',
  title: 'Política de privacidad',
  updated: 'Última actualización: 3 de diciembre de 2026',
  otherLanguage: { label: 'Read in English', path: '/privacy', lang: 'en' },
  intro: [
    {
      p: 'Esta política cubre el sitio web de Tabellarius (este sitio) y la aplicación de escritorio Tabellarius para Windows. Tabellarius es software libre y de código abierto: el código que trata sus datos es público, por lo que cada afirmación de esta página puede comprobarse en el código fuente.',
    },
    {
      list: [
        'Sin anuncios, sin cookies publicitarias ni analíticas y sin rastreadores de terceros.',
        'Nunca vendemos, alquilamos ni compartimos sus datos con fines comerciales.',
        'Su correo y su calendario se quedan en su dispositivo.',
        'La aplicación de escritorio envía estadísticas de uso anónimas (exactamente cinco campos). Un interruptor en Configuración las desactiva.',
      ],
    },
  ],
  operator: {
    heading: 'Responsable',
    intro:
      'Este sitio web y su inicio de sesión los gestiona el operador indicado a continuación, responsable de los datos descritos en esta política:',
    name: 'Operador',
    email: 'Contacto de privacidad',
    address: 'Dirección',
    note: 'La aplicación de escritorio se ejecuta en su ordenador. El operador solo recibe lo que describe esta política.',
  },
  sections: [
    {
      id: 'sign-in',
      heading: 'Inicio de sesión en el sitio web',
      blocks: [
        {
          p: 'El inicio de sesión se realiza a través de un proveedor externo de OpenID Connect (el acceso único de la plataforma). Tabellarius nunca ve ni guarda contraseñas. Lo que recoge el propio proveedor se rige por su política.',
        },
        { p: 'Al iniciar sesión, el sitio web guarda:' },
        {
          list: [
            'Un identificador interno de usuario y el identificador de cuenta que le asigna el proveedor (su «subject»).',
            'Su dirección de correo y si el proveedor la verificó, y su nombre visible, si el proveedor los comparte.',
            'Cuándo se creó y se actualizó por última vez su registro de cuenta, y cuándo inició sesión por última vez.',
          ],
        },
        {
          p: 'Cada navegador con la sesión iniciada tiene una sesión: un token de sesión aleatorio (solo se guarda su hash), un token antifalsificación y cuándo se creó la sesión, cuándo caduca y cuándo se usó por última vez. Una sesión termina tras 24 horas sin uso y, como máximo, a los 7 días; las sesiones terminadas se eliminan automáticamente en unos 15 minutos. Cerrar sesión la elimina en el acto. El token de identidad que envía el proveedor no se guarda.',
        },
        {
          p: 'Mientras está en el proveedor se guarda un registro de inicio de sesión de corta duración (el hash de un valor aleatorio «state», un «nonce», un verificador PKCE y la página a la que volver). Se usa una sola vez y se elimina; los registros no usados caducan a los 10 minutos.',
        },
        {
          p: 'Su registro de cuenta se conserva mientras exista su cuenta. Todavía no es posible eliminar la cuenta por uno mismo: pídalo al operador (contacto arriba) y se eliminarán su registro de cuenta y sus sesiones.',
        },
        {
          p: 'Cookies: solo las que necesita el inicio de sesión. Una cookie de sesión, una cookie de inicio de sesión de corta duración que vincula la respuesta del proveedor con su navegador y una cookie antifalsificación que la página lee para proteger sus solicitudes. Las dos primeras son HttpOnly; todas son SameSite=Lax y, en el sitio público, Secure. No hay cookies publicitarias ni analíticas.',
        },
      ],
    },
    {
      id: 'statistics',
      heading: 'Estadísticas de uso de la aplicación de escritorio',
      blocks: [
        {
          p: 'Las estadísticas de uso nos ayudan a saber cuántas personas usan Tabellarius y qué versiones siguen en uso. Están activadas por defecto; desactívelas en la aplicación en Configuración › Privacidad y estadísticas (Settings › Privacy & statistics). La desactivación es inmediata: no se envía nada más.',
        },
        { p: 'Se envían exactamente cinco campos:' },
        {
          list: [
            'Un identificador de instalación aleatorio, generado en su dispositivo y no vinculado a usted ni a sus cuentas.',
            'Un identificador aleatorio para cada vez que se ejecuta la aplicación.',
            'El evento: la aplicación se abrió, se cerró o sigue abierta (una señal cada 30 minutos).',
            'La versión de la aplicación.',
            'La familia del sistema operativo (por ejemplo «windows»).',
          ],
        },
        {
          p: 'Nunca su nombre, cuentas, direcciones de correo, contenido de correo o calendario, nombre del equipo ni archivos. Las compilaciones de la aplicación sin dirección de estadísticas nunca envían nada, y Configuración lo indica.',
        },
        {
          p: 'El servidor guarda, por instalación, el identificador de instalación, cuándo se vio por primera y por última vez, su versión y su sistema operativo; y por ejecución, el identificador de ejecución, el de instalación, la versión, el sistema operativo y cuándo se abrió, se vio por última vez y se cerró (hora del servidor). La aplicación no guarda con ellos ninguna dirección IP ni identificación del navegador. Para evitar abusos, el servidor cuenta en memoria las solicitudes por dirección IP durante un minuto; esos recuentos nunca se escriben en disco.',
        },
        {
          p: 'Conservación: las ejecuciones individuales se eliminan a los 90 días; las instalaciones que no se ven durante 13 meses se eliminan. Solo los administradores del despliegue ven las estadísticas, y solo como totales.',
        },
      ],
    },
    {
      id: 'device',
      heading: 'Datos en su dispositivo',
      blocks: [
        {
          p: 'La aplicación de escritorio se conecta directamente a las cuentas de correo que usted añade (servidores IMAP/SMTP, o cuentas de Microsoft mediante Microsoft Graph). El correo y los eventos del calendario viajan solo entre su proveedor de correo y su dispositivo, nunca a través de servidores de Tabellarius, y el operador nunca los recibe.',
        },
        {
          p: 'Las contraseñas y los tokens de inicio de sesión de Microsoft se guardan solo en el Administrador de credenciales de Windows de su cuenta de usuario, nunca en archivos. Para una cuenta de Microsoft conectada a Windows, Windows conserva el inicio de sesión y la aplicación no guarda ningún token, solo una referencia a esa cuenta. La configuración de las cuentas sin secretos (nombres de servidor, puertos, su dirección y los permisos que concedió Microsoft) se guarda cifrada junto con el correo en caché de este dispositivo (véase más abajo).',
        },
        {
          p: 'Para mostrar su correo sin conexión y con rapidez, la aplicación mantiene una caché local en su dispositivo: encabezados y marcas de los mensajes, una vista previa breve, el resultado de la comprobación de seguridad y el texto que muestra, y copias de los mensajes abiertos o analizados recientemente (hasta 4 MB cada uno, unos 512 MB en total; se descartan primero los más antiguos). Los borradores se guardan en su dispositivo hasta que los envía, al igual que su lista de remitentes de confianza (las direcciones exactas en las que eligió confiar, por cuenta, con la fecha en que las añadió). La caché, los remitentes de confianza y la configuración de las cuentas se cifran (AES-256) con una clave que solo su cuenta de Windows en este dispositivo puede desbloquear (protección de datos de Windows): una copia de estos archivos es ilegible en otro dispositivo o con otra cuenta de Windows. Se sigue recomendando el cifrado completo del disco (BitLocker o Cifrado de dispositivo). Quitar una cuenta en Configuración borra de su dispositivo su contraseña o token, su correo en caché y sus remitentes de confianza; no se borra nada en su servidor de correo. Las imágenes remotas de los mensajes nunca se descargan, y los adjuntos solo se guardan en su carpeta Descargas cuando usted lo decide.',
        },
        {
          p: 'La aplicación guarda, en su perfil de usuario de Windows (datos locales de aplicaciones): su elección sobre las estadísticas, el identificador de instalación aleatorio, sus preferencias de visualización, un registro de diagnóstico solo con estados y códigos de error (sin direcciones, tokens ni contenido de correo; como máximo unos 2 MB) y el almacenamiento local del motor de navegador integrado (Microsoft Edge WebView2). Nada de ello se envía a ninguna parte salvo las estadísticas descritas arriba. También guarda de qué versión nueva le avisó por última vez, cuál pospuso con «Más tarde» y cuántas comprobaciones de actualizaciones seguidas fallaron. Desinstalar la versión de Microsoft Store lo elimina; la desinstalación del instalador de PowerShell pregunta antes de borrarlo.',
        },
        {
          p: 'Si instala con el instalador de PowerShell (/install.ps1), este descarga la aplicación desde este sitio web, la coloca en su perfil de usuario y añade un acceso directo en el menú Inicio y una entrada en Configuración › Aplicaciones. No envía nada sobre usted. Con su consentimiento (una solicitud de administrador), pide a Microsoft Defender que no analice exactamente un archivo, el Tabellarius.exe instalado, para que una compilación nueva sin firmar no se ponga en cuarentena por error; la carpeta de la aplicación, sus datos y todo lo que abre o guarda, como los adjuntos de correo, se siguen analizando. Puede omitirlo con -NoDefenderExclusion, y desinstalar la aplicación lo elimina.',
        },
        {
          p: 'Comprobación de actualizaciones: la aplicación de escritorio (salvo la versión de Microsoft Store, que actualiza la Store) pregunta a este sitio web si existe una versión nueva, 30 segundos después de iniciarse y cada 6 horas, descargando el pequeño archivo /downloads/desktop.json (y, en las compilaciones que comprueban firmas, su firma desktop.json.sig). Cuando usted elige «Actualizar ahora», descarga también la nueva versión desde este sitio web y solo la instala si coincide con la suma de comprobación publicada. Estas solicitudes no contienen ningún identificador ni nada sobre usted, sus cuentas o su correo (ni identificador de instalación ni cookies); como cualquier descarga, revelan su dirección IP al servidor web, que puede guardarla en su registro de accesos. Son independientes de las estadísticas de uso y se producen también con las estadísticas desactivadas. Las compilaciones de la aplicación sin dirección de actualización nunca comprueban.',
        },
        {
          p: 'Previsto, todavía no disponible (esta política se actualizará antes de que llegue):',
        },
        {
          list: [
            'Una frase de contraseña del almacén que cifre además las contraseñas y los tokens guardados.',
            'Inicio de sesión en la aplicación de escritorio con su cuenta de la plataforma, en su navegador.',
            'Compartir correo saneado con el asistente Maiordomus, solo cuando usted lo decida.',
          ],
        },
      ],
    },
    {
      id: 'recipients',
      heading: 'Quién más recibe datos',
      blocks: [
        {
          list: [
            'El proveedor de OpenID Connect con el que inicia sesión, como parte del inicio de sesión.',
            'El proveedor de alojamiento del operador, que almacena la base de datos y el servidor del sitio web.',
            'Si instala la aplicación desde Microsoft Store, Microsoft trata los datos de descarga y diagnóstico según su propia declaración de privacidad.',
          ],
        },
        { p: 'Nadie más. El sitio web no carga scripts, fuentes ni imágenes de terceros.' },
      ],
    },
    {
      id: 'logs',
      heading: 'Registros del servidor',
      blocks: [
        {
          p: 'Como cualquier sitio web, el servidor web situado delante de Tabellarius (por ejemplo nginx) puede guardar registros de acceso con direcciones IP, las páginas solicitadas y la identificación del navegador, por seguridad y para resolver problemas. Esos registros están fuera de la base de datos de la aplicación y se conservan según la política del propio operador; pídale los detalles.',
        },
      ],
    },
    {
      id: 'rights',
      heading: 'Sus derechos',
      blocks: [
        {
          p: 'Según dónde viva (por ejemplo, bajo el RGPD), puede solicitar el acceso a sus datos, su rectificación o supresión, oponerse a su uso, pedir una copia y reclamar ante su autoridad de protección de datos. Escriba al contacto de privacidad del operador indicado arriba.',
        },
        {
          p: 'Las estadísticas de uso son anónimas: no podemos saber qué instalación es la suya. Para que se eliminen antes, desactive las estadísticas y envíenos su identificador de instalación (el archivo «install_id» de la carpeta de datos locales de la aplicación); si no, caducan como se describe arriba.',
        },
      ],
    },
    {
      id: 'security',
      heading: 'Seguridad',
      blocks: [
        {
          p: 'El tráfico con el sitio público va cifrado (HTTPS). Los tokens de sesión se guardan solo como hash, las solicitudes que modifican datos exigen un token antifalsificación y los datos de cada cuenta están separados en el servidor. Ningún sistema es perfectamente seguro; comunique cualquier problema al operador.',
        },
      ],
    },
    {
      id: 'children',
      heading: 'Menores',
      blocks: [
        {
          p: 'Tabellarius no está dirigido a menores de 16 años y no recoge sus datos de forma consciente.',
        },
      ],
    },
    {
      id: 'changes',
      heading: 'Cambios en esta política',
      blocks: [
        {
          p: 'Cuando cambie lo que recogemos, esta página se actualizará primero y cambiará su fecha. El historial completo de este texto está en el repositorio público del código fuente.',
        },
      ],
    },
  ],
};

export const privacyPolicy: Record<PolicyLang, PrivacyPolicyText> = { en, es };
