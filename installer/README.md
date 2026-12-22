# Instalador de TinyMouse

`TinyMouse-Setup.exe` es un instalador ligero y autocontenido:

- Interfaz Win32 nativa, sin runtime web ni framework gráfico.
- `installer-config.ini`, `uninstaller-config.ini` y `payload.7z` van incrustados
  en el ejecutable.
- `payload.7z` contiene los archivos de ejecución de TinyMouse, `LICENSE` y
  `mouse-buttons.png`.
- La barra de progreso avanza según el número de archivos extraídos o
  eliminados.
- El manifiesto PE pide administrador (`requireAdministrator`) y el proceso
  comprueba además el token elevado antes de mostrar la ventana.

## Uso

Ejecuta `TinyMouse-Setup.exe`. La regla
`if %USER%\AppData\Local\TinyMouse\ exists: goto uninstaller-config.ini` decide
el modo:

- **Si TinyMouse no está instalado** se usa `installer-config.ini`:
  1. Pide elevación (UAC), muestra «Instalando TinyMouse» y espera los 3
     segundos de `time.sleep(3)` antes de empezar.
  2. Extrae el paquete en `%USER%\AppData\Local\TinyMouse\` con la barra de
     progreso y, al terminar, espera otros 3 segundos (`time.sleep(3) go to
     [PAGE 2]`).
  3. Muestra el aviso de que TinyMouse no tiene interfaz y hay que editar
     `config.ini`.
  4. Permite, ya marcadas por defecto, registrar el inicio con Windows
     (`startup-add.vbs`) y abrir la carpeta de instalación. Después se cierra.
- **Si ya está instalado** se usa `uninstaller-config.ini`:
  1. Ofrece **Reinstalar** o **Desinstalar**.
  2. **Desinstalar** cierra TinyMouse si está en ejecución, borra
     `%USER%\AppData\Local\TinyMouse\` con la barra de progreso, espera los
     3 segundos de `time.sleep(3) go to [PAGE 5]` y muestra «Desinstalación
     completada.».
  3. **Reinstalar** avisa de que se borran las configuraciones (con botones
     **Siguiente** y **Atrás** para volver al menú), cierra TinyMouse y borra
     la carpeta (espera 2 segundos), vuelve a extraer el paquete (espera 3
     segundos) y termina en la misma página final de casillas y cierre.

`%USER%` no es una variable estándar de Windows; el instalador la resuelve como
la carpeta del perfil del usuario (`%USERPROFILE%`). Cualquier otra variable
`%NOMBRE%` de las rutas se expande con el entorno del proceso.

## Configuración

Los archivos son `installer-config.ini` y `uninstaller-config.ini`. Ambos se
incrustan al compilar, así que para cambiar el comportamiento hay que volver a
compilar el instalador.

Extracto de `installer-config.ini`:

```ini
if %USER%\AppData\Local\TinyMouse\ exists: goto uninstaller-config.ini
admin-permissions-required=True
if admin-permissions-granted=False: exit
installer-icon=install-icon.ico
titlebar=Instalador de TinyMouse
install-location=%USER%\AppData\Local\TinyMouse\

[PAGE 1]
title="Instalando TinyMouse"
time.sleep(3)
install-payload %PROGRESSBAR%
when progressbar-finish = True: time.sleep(3) go to [PAGE 2]

[PAGE 2]
title="Aviso"
text="TinyMouse no tiene interfaz a propósito, no aparece en la bandeja del sistema, para configurarlo tendrás que configurarlo en config.ini, si no lo configuras, TinyMouse se cerrará automáticamente. Para cerrar el programa puedes ejecutar close.vbs, para que se inicie con Windows puedes ejecutar startup-add.vbs, para que no se inicie con Windows puedes ejecutar startup-remove.vbs.
%NEXTBUTTON%
when nextbutton-clicked = True: go to [PAGE 3]

[PAGE 3]
title="Ya casi está."
%CHECKBOX% "Iniciar con Windows"
"Iniciar con Windows"=True admin-run %USER%\AppData\Local\TinyMouse\startup-add.vbs
%CHECKBOX% "Abrir el directorio de instalación"
"Abrir el directorio de instalación"=True open %USER%\AppData\Local\TinyMouse\
%CLOSEBUTTON%
when closebutton-clicked = True: exit
```

Extracto de `uninstaller-config.ini`:

```ini
admin-permissions-required=True
if admin-permissions-granted=False: exit
titlebar=Instalador de TinyMouse
install-location=%USER%\AppData\Local\TinyMouse\

[PAGE 1]
title="TinyMouse ya está instalado. ¿Qué quieres hacer?"
%BUTTON% text="Reinstalar"
when button-clicked = True: go to [PAGE 2]
%BUTTON% text="Desinstalar"
when button-clicked = True: go to [PAGE 3]

[PAGE 2]
title="Reinstalar"
text="Advertencia: la reinstalación borra las configuraciones."
%NEXTBUTTON%
when button-clicked = True: go to [PAGE 4]
%BACKBUTTON%
when button-clicked = True: go to [PAGE 1]

[PAGE 3]
title="Desinstalando"
delete=%USER%\AppData\Local\TinyMouse\
%PROGRESSBAR%
when progressbar-finish = True: time.sleep(3) go to [PAGE 5]

[PAGE 5]
title="Desinstalación completada."
%CLOSEBUTTON%
```

Notas del formato:

- `admin-permissions-required` decide el nivel del manifiesto en compilaciones
  `release` (`True` → `requireAdministrator`; `False` → `asInvoker`). Las
  compilaciones de test/debug usan `asInvoker` para que `cargo test` pueda
  ejecutarse sin UAC; la comprobación de elevación en tiempo de ejecución se
  aplica en todos los casos. Por compatibilidad se acepta también la grafía
  `admin-permissions-requited`.
- `if admin-permissions-granted=False: exit` hace que el proceso termine sin
  mostrar nada si no está elevado.
- `if <ruta> exists: goto <archivo.ini>` cambia a otra configuración incrustada
  cuando la ruta existe (admite variables de entorno). Al arrancar se evalúan
  en orden; si ninguna coincide se usa el propio archivo.
- `installer-icon` es la ruta del `.ico` que `build.rs` incrusta como icono del
  ejecutable. El icono de la ventana se carga desde el recurso `1`.
- `install-location` admite variables de entorno. `%USER%` equivale a
  `%USERPROFILE%`.
- En `[PAGE N]` se admiten `title`, `text`, `%PROGRESSBAR%`, `%NEXTBUTTON%`,
  `%BACKBUTTON%`, `%CLOSEBUTTON%`, `%CHECKBOX% "Etiqueta"`,
  `%BUTTON% text="Etiqueta"`, las operaciones `install-payload %PROGRESSBAR%` y
  `delete=<ruta>`, una línea `time.sleep(N)` y reglas
  `when evento = True: go to [PAGE N]` o `...: exit`.
- `%BACKBUTTON%` crea el botón «Atrás» abajo a la izquierda; su acción se
  asigna con `when button-clicked = True: ...` (o `backbutton-clicked`).
- `install-payload` extrae el paquete incrustado en `install-location`;
  `delete=<ruta>` borra esa carpeta (y su contenido) antes de continuar. La
  barra avanza por archivos extraídos o eliminados y al terminar se dispara
  `when progressbar-finish = True: ...`. Antes de borrar, `delete=` cierra los
  procesos cuyo ejecutable esté dentro de esa carpeta (TinyMouse se cierra
  limpiamente con su evento `Local\TinyMouse.Exit` y, si no responde, se
  termina), y elimina también archivos y carpetas con atributo de solo
  lectura. Así se evita el error `os error 5` al borrar `TinyMouse.exe`
  mientras está en ejecución.
- `time.sleep(N)` como línea suelta dentro de una página retrasa el inicio de
  su operación (`install-payload` o `delete`) sin bloquear la interfaz.
- Cualquier acción de una regla `when` admite el prefijo `time.sleep(N)`, con
  `N` en segundos (admite decimales, p. ej. `time.sleep(1.5)`):
  `when progressbar-finish = True: time.sleep(3) go to [PAGE 2]` espera tres
  segundos sin bloquear la ventana antes de navegar; también funciona con
  `exit`. Un `time.sleep(0)` ejecuta la acción de inmediato.
- `%BUTTON% text="Etiqueta"` crea un botón propio; la siguiente regla
  `when button-clicked = True: ...` le asigna su acción. Si no hay un `%BUTTON%`
  pendiente, `button-clicked` actúa sobre el último botón estándar declarado
  (`%NEXTBUTTON%`, `%BACKBUTTON%` o `%CLOSEBUTTON%`). Un `%CLOSEBUTTON%` sin
  regla explícita cierra el instalador.
- Cada `%CHECKBOX%` va seguida de `"Etiqueta"=True|False acción ruta`. Las
  acciones son `admin-run` (ejecuta elevado; los `.vbs` se lanzan con
  `wscript.exe ... --elevated` para que no vuelvan a pedir UAC) y `open` (abre
  con el manejador predeterminado).
- La comilla de cierre ausente en el `text=` del aviso se tolera: el parser
  toma el resto de la línea como texto. También se acepta la comilla cerrada.

## Compilar

Requisitos: Rust estable, `cargo` y `7z.exe` (7-Zip) para regenerar el paquete.
El repositorio incluye `payload.7z`, así que para compilar solo el instalador
basta con Rust.

Desde la raíz del repositorio:

```powershell
powershell -ExecutionPolicy Bypass -File .\installer\build.ps1
```

El script compila TinyMouse en release, copia `target\release\TinyMouse.exe` a
`installer\payload\TinyMouse.exe`, regenera `installer/payload.7z`, ejecuta los
tests del instalador, compila `TinyMouse-Setup.exe` y lo copia a
`dist\TinyMouse-Setup.exe`.

Pasos manuales equivalentes:

```powershell
cargo build --release --locked
Copy-Item .\target\release\TinyMouse.exe .\installer\payload\TinyMouse.exe -Force
.\installer\make-payload.ps1
cargo test --locked --manifest-path installer\Cargo.toml
cargo build --release --locked --manifest-path installer\Cargo.toml
```

El instalador queda en `installer\target\release\TinyMouse-Setup.exe`.

`installer\make-payload.ps1` comprime el contenido de la carpeta
`installer\payload` en `installer\payload.7z`; los archivos quedan en la raíz
del paquete (se extraen directamente en `install-location`, sin crear una
subcarpeta `payload`). La carpeta contiene:

- `TinyMouse.exe`
- `config.ini`
- `close.vbs`
- `startup-add.vbs`
- `startup-remove.vbs`
- `LICENSE`
- `mouse-buttons.png`

Para cambiar el paquete, añade, quita o edita archivos en `installer\payload` y
vuelve a ejecutar `make-payload.ps1` antes de compilar el instalador.
`installer\build.ps1` y el workflow de CI actualizan `payload\TinyMouse.exe` con
el binario recién compilado y regeneran el `.7z` automáticamente.

## Estructura

```text
installer/
├── Cargo.toml
├── Cargo.lock
├── build.rs              # icono + manifiesto PE (UAC, controles comunes, DPI)
├── installer-config.ini  # configuración incrustada del instalador
├── uninstaller-config.ini # configuración incrustada si ya está instalado
├── install-icon.ico      # icono del instalador
├── make-payload.ps1      # comprime installer/payload en payload.7z
├── build.ps1             # compila TinyMouse + payload + instalador
├── payload.7z            # paquete incrustado
├── payload/              # contenido que se comprime en payload.7z
│   ├── TinyMouse.exe
│   ├── config.ini
│   ├── close.vbs
│   ├── startup-add.vbs
│   ├── startup-remove.vbs
│   ├── LICENSE
│   └── mouse-buttons.png
└── src/
    ├── main.rs           # ventana Win32, páginas, temporizadores y acciones
    ├── config.rs         # parser de installer/uninstaller-config.ini
    └── extract.rs        # extracción 7z y borrado con progreso por archivo
```

## Tests

```powershell
cargo test --locked --manifest-path installer\Cargo.toml
```

Los tests cubren el parser de ambas configuraciones embebidas (reglas
`if ... exists: goto ...`, botones propios, `%BACKBUTTON%`, `install-payload`,
`delete=`, `time.sleep(N)`), la expansión de variables, la seguridad de rutas
del archivo, la extracción real de `payload.7z` contando sus 7 archivos (entre
ellos `mouse-buttons.png`) y el borrado recursivo con progreso, incluidos
archivos de solo lectura y procesos en ejecución dentro de la carpeta.
