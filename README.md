# TinyMouse

Remapeador global de botones del ratón para Windows 11. Un `.exe` pequeño y portable, sin ventana, consola, bandeja del sistema, servicios, drivers propios, red ni telemetría.

![Botones del ratón](mouse-buttons.png)

TinyMouse se ejecuta elevado para que el hook también reciba la entrada dirigida a ventanas de administrador. Al iniciarlo a mano, Windows pedirá UAC. Para que arranque con Windows sin UAC, `startup-add.vbs` crea una tarea programada con privilegios máximos.

## Características

- Remapea `LButton`, `RButton`, `MButton`, `XButton1` y `XButton2`.
- Permite mapeos globales o distintos para ratón y touchpad (`[Remapping]`, `[Mouse]`, `[Touchpad]`).
- Distingue touchpad y ratón automáticamente en cualquier PC (precision touchpads, touchpads ACPI integrados y patrones PnP configurables).
- Permite desactivar botones con `Disabled` o `None`.
- Se auto-eleva con UAC si el proceso no es administrador.
- Arranque con Windows mediante una tarea programada elevada, sin UAC al iniciar sesión.
- Consume el evento original antes de que llegue al resto de la cadena de hooks y a las ventanas.
- Inyecta el botón destino desde un hilo dedicado, sin bloquear el callback del hook.
- Mantiene pulsaciones y liberaciones coherentes; no genera clics duplicados ni deja botones sintéticos pegados al cerrar.
- No remapea los eventos que él mismo inyecta (`LLMHF_INJECTED`), evitando recursión.
- Instancia única por sesión.
- Configuración relativa al ejecutable, no al directorio de trabajo.
- Cero dependencias de crates (el instalador usa `sevenz-rust` solo para descomprimir el paquete `.7z`).

## Requisitos

- Windows 11 x64 (probablemente también Windows 10 x64).
- Una cuenta de administrador para la tarea de arranque y para cubrir ventanas elevadas.
- UAC para configurar el arranque y para cada inicio manual.
- No requiere runtime adicional: solo DLLs del sistema.
- Los scripts `.vbs` usan Windows Script Host, incluido en Windows.
- No incluye driver de kernel. Ver [Raw Input](#raw-input-y-el-puente-para-un-futuro-driver).

## Inicio rápido

1. Mantén juntos, como mínimo:
   - `TinyMouse.exe`
   - `config.ini`
2. Edita `config.ini` y añade al menos un mapeo.
3. Ejecuta `startup-add.vbs` una vez y acepta UAC. Crea la tarea elevada `TinyMouse` y elimina el lanzador antiguo de la carpeta Inicio.
4. Cierra sesión y vuelve a entrar, o ejecuta `TinyMouse.exe` manualmente (UAC) para probar.
5. Para cerrarlo, ejecuta `close.vbs`. Si TinyMouse está elevado, el cierre pedirá UAC.

> `TinyMouse.exe` no muestra ninguna ventana. Si `config.ini` no contiene ningún mapeo válido, el proceso termina inmediatamente y no pide UAC. Esto es intencionado.

El `config.ini` del repositorio está vacío a propósito: solo contiene ejemplos comentados. Descomenta o escribe tus propios mapeos.

## Configuración

Formato:

```ini
[Remapping]
boton_fisico=boton_nuevo
```

`[Remapping]` se aplica a todos los dispositivos. Para que un mapeo valga solo
en el ratón o solo en el touchpad, usa `[Mouse]` o `[Touchpad]`:

```ini
[Remapping]
RButton=XButton1          ; por defecto, clic derecho -> XButton1

[Mouse]
XButton2=Disabled         ; lateral 2 desactivado solo en el ratón

[Touchpad]
RButton=Disabled          ; clic derecho desactivado solo en el touchpad
MButton=MButton           ; sin cambio: anula el mapeo heredado
```

Nombres válidos: `LButton`, `RButton`, `MButton`, `XButton1`, `XButton2`.

- `[Mouse]` y `[Touchpad]` heredan de `[Remapping]` y pueden sobrescribir
  cualquier botón.
- Un mapeo a sí mismo (`MButton=MButton`) significa "sin cambio" y también
  anula un mapeo heredado de `[Remapping]`.
- Si un evento no se puede asociar a un dispositivo, se aplica `[Remapping]`.
- Se ignoran mayúsculas/minúsculas, espacios, líneas vacías y comentarios con `;` o `#`.
- Si hay líneas inválidas, se ignoran; el resto de mapeos sigue funcionando.
- No hay recarga automática: reinicia TinyMouse después de editar `config.ini`.
- Los botones no configurados siguen funcionando normalmente.

### Identificación del touchpad

Windows no le dice a `WH_MOUSE_LL` de qué dispositivo viene cada clic. TinyMouse
abre una ventana oculta que recibe `WM_INPUT` y clasifica cada dispositivo con
varias señales, sin ajustes por PC:

1. **Precision touchpad:** Windows entrega sus clics crudos con `hDevice = NULL`;
   si existe la colección HID de digitador táctil (página `0x0D`, uso `0x05`),
   esas entradas se clasifican como touchpad. También se reconocen los
   dispositivos que comparten contenedor PnP con ese digitador.
2. **Touchpads ACPI integrados:** los dispositivos enumerados como `ACPI\...`
   con un hardware ID de fabricante (por ejemplo `ACPI\AUI1712` de Alps,
   `ACPI\ETD...` de ELAN o `ACPI\SYNA...` de Synaptics) se clasifican como
   touchpad. Un ratón PS/2 genérico (`ACPI\PNP0F03`, `ACPI\PNP0F13`) sigue
   siendo ratón.
3. **Descripción PnP y patrones:** se compara el nombre interno del dispositivo,
   su descripción PnP (`Alps Pointing-device`, `Synaptics TouchPad`, etc.),
   sus hardware IDs y sus compatible IDs con los patrones por defecto
   (`touchpad`, `trackpad`, `clickpad`, `pointing device`, `synaptics`, `elan`,
   `etd`, `alps`, `aui`, `cirque`, `goodix`, `focaltech`, `VID_04F3`,
   `VID_06CB`, ...). Los patrones no distinguen mayúsculas.

Si un touchpad antiguo muy genérico no se reconoce, añade una subcadena suya en
`[Devices]`:

```ini
[Devices]
TouchpadMatch=mi touchpad, VID_1234
```

Las entradas se separan con comas (no con `;`, que inicia un comentario) y se
comparan con todas las cadenas anteriores. Si defines `TouchpadMatch`,
sustituye la lista por defecto (la detección por precision touchpad y ACPI
sigue activa).

## Administrador y UAC

TinyMouse comprueba el token de elevación real, no solo la pertenencia al grupo de administradores. Si el token no está elevado:

1. Se relanza con `ShellExecuteW(..., "runas", ...)`, lo que muestra el consentimiento de UAC.
2. El proceso original termina.
3. Si cancelas UAC o la elevación falla, no se queda reintentando.

La tarea de arranque se crea con:

- `RunLevel = Highest` (privilegios máximos).
- `LogonType = InteractiveToken` (se ejecuta en la sesión del usuario, no en sesión 0).
- Disparador `AtLogon`.
- Sin límite de tiempo de ejecución.

Por eso, al iniciar sesión, Task Scheduler arranca el proceso ya elevado y no aparece UAC. La tarea se registra para el usuario actual: ejecuta `startup-add.vbs` desde la cuenta de administrador que vaya a usar TinyMouse.

Si mueves la carpeta del programa, vuelve a ejecutar `startup-add.vbs` para actualizar la ruta de la tarea.

## Arranque con Windows

| Script | Acción |
|---|---|
| `startup-add.vbs` | Auto-eleva, crea/actualiza la tarea `TinyMouse` con privilegios máximos y elimina el antiguo `tinymouse.vbs` de la carpeta Inicio. |
| `startup-remove.vbs` | Auto-eleva, elimina la tarea `TinyMouse` y el antiguo lanzador de la carpeta Inicio. |

No se crea ningún lanzador en la carpeta Inicio, no se escriben claves de registro propias y no se instalan servicios.

## Cerrar

Ejecuta `close.vbs`. El script:

1. Localiza el proceso `TinyMouse.exe`.
2. Intenta un cierre limpio mediante el evento nombrado, sin UAC.
3. Si el proceso está elevado y el evento no es accesible, se relanza con UAC.
4. Espera a que TinyMouse libere los botones sintéticos y quite el hook.
5. Si el proceso no responde, usa WMI para terminarlo, limitado al PID capturado.

Evita cerrarlo desde el Administrador de tareas salvo que sea necesario: una terminación forzada no ejecuta la limpieza de botones sintéticos.

## Raw Input y el puente para un futuro driver

`WH_MOUSE_LL` consume los mensajes clásicos del ratón, incluidos los que van a ventanas elevadas cuando TinyMouse corre como administrador. **Raw Input no se puede bloquear desde modo usuario**, ni siquiera elevado: `WM_INPUT` llega por una ruta HID distinta. Lo mismo ocurre con DirectInput y con muchos sistemas anti-cheat.

TinyMouse usa Raw Input solo para **identificar** el dispositivo que generó cada botón. La ventana oculta nunca bloquea ni reescribe `WM_INPUT`; la supresión y la inyección siguen ocurriendo en el hook. La correlación entre ambos caminos es heurística: si cambias de ratón a touchpad justo antes de pulsar, el primer evento puede atribuirse al dispositivo anterior. A partir de ahí, el resto se clasifica correctamente. Los precision touchpad se reconocen por su `hDevice = NULL` y las colecciones HID de digitador táctil; el resto de touchpads por su identidad PnP/ACPI.

Para una interceptación fiable por dispositivo haría falta un driver de filtro HID firmado. Este repositorio **no incluye ni va a incluir un driver**. Para dejar preparado un posible trabajo futuro, [docs/RAW-INPUT-DRIVER.md](docs/RAW-INPUT-DRIVER.md) documenta el puente:

- dónde tendría que engancharse un filtro HID;
- cómo reescribir solo los bits de botón sin tocar movimiento ni rueda;
- el dispositivo de control `\\.\TinyMouseRaw`;
- el contrato de IOCTL y el formato de configuración;
- los requisitos de firma, instalación y seguridad.

Hasta que exista un driver firmado, los juegos y aplicaciones que usan Raw Input seguirán viendo el botón físico.

## Compilar

Requiere Rust estable (el proyecto usa `rust-version = "1.77"`).

```powershell
cargo test
cargo build --release
Copy-Item .\target\release\TinyMouse.exe .\TinyMouse.exe -Force
```

El repositorio incluye un `TinyMouse.exe` ya compilado. El binario incluido se generó con el target `x86_64-pc-windows-gnu`; el código también compila con MSVC.

`build.rs` incrusta `icon.ico` en el ejecutable. En lugar de depender de `windres` o `rc.exe` (que no vienen con Rust), genera el objeto COFF con la sección `.rsrc` y se lo pasa al enlazador, que rellena el directorio de recursos del PE. Funciona igual con GNU y con MSVC, y no añade dependencias.

El workflow de GitHub Actions ejecuta los tests, compila en `windows-latest` con MSVC y CRT estático (`+crt-static`), y publica un artefacto `TinyMouse-windows-x64` con el ejecutable, el instalador y los archivos de runtime.

### Instalador

`installer/` es un crate independiente que produce `TinyMouse-Setup.exe`. Es un
instalador Win32 nativo y autocontenido: incrusta `installer-config.ini`,
`uninstaller-config.ini` y un paquete `payload.7z` (generado desde
`installer/payload/`) con `TinyMouse.exe`, `config.ini`, los tres `.vbs`,
`LICENSE` y `mouse-buttons.png`.

- Si `%USER%\AppData\Local\TinyMouse\` no existe, pide UAC, muestra «Instalando
  TinyMouse», espera 3 segundos (`time.sleep(3)` de la página), extrae el
  paquete con una barra de progreso por archivos, espera otros 3 segundos y
  muestra el aviso; después ofrece iniciar con Windows y abrir la carpeta de
  instalación. `%USER%` equivale a `%USERPROFILE%`.
- Si ya existe, `if %USER%\AppData\Local\TinyMouse\ exists: goto
  uninstaller-config.ini` muestra el desinstalador: **Reinstalar** (aviso, borrado
  con barra, espera 2 s, nueva extracción, espera 3 s y página final) o
  **Desinstalar** (cierre de TinyMouse, borrado con barra, espera 3 s y
  «Desinstalación completada.»).

```powershell
powershell -ExecutionPolicy Bypass -File .\installer\build.ps1
```

El resultado queda en `dist\TinyMouse-Setup.exe`. El script compila TinyMouse,
actualiza `installer/payload/TinyMouse.exe`, comprime la carpeta
`installer/payload` en `installer/payload.7z` con 7-Zip, ejecuta los tests del
instalador y compila el setup. Los detalles del formato de
`installer-config.ini` y `uninstaller-config.ini` (incluidos `if ... exists:
goto ...`, `install-payload`, `delete=`, `%BUTTON%`, `%BACKBUTTON%` y
`time.sleep(N)`) y de los pasos manuales están en
[installer/README.md](installer/README.md).

## Estructura

```text
.
├── .github/
│   └── workflows/
│       └── build.yml
├── .gitattributes
├── .gitignore
├── Cargo.toml
├── Cargo.lock
├── build.rs
├── icon.ico
├── docs/
│   └── RAW-INPUT-DRIVER.md
├── installer/
│   ├── Cargo.toml
│   ├── Cargo.lock
│   ├── build.rs
│   ├── installer-config.ini
│   ├── uninstaller-config.ini
│   ├── install-icon.ico
│   ├── payload.7z
│   ├── payload/
│   │   ├── TinyMouse.exe
│   │   ├── config.ini
│   │   ├── close.vbs
│   │   ├── startup-add.vbs
│   │   ├── startup-remove.vbs
│   │   ├── LICENSE
│   │   └── mouse-buttons.png
│   ├── make-payload.ps1
│   ├── build.ps1
│   ├── README.md
│   └── src/
│       ├── main.rs
│       ├── config.rs
│       └── extract.rs
├── src/
│   └── main.rs
├── TinyMouse.exe
├── config.ini
├── close.vbs
├── startup-add.vbs
├── startup-remove.vbs
├── mouse-buttons.png
├── LICENSE
└── README.md
```

`mouse-buttons.png` es una referencia visual que también se incluye en el paquete del instalador.

## Cómo funciona

TinyMouse instala un hook global `WH_MOUSE_LL` en la sesión actual. En paralelo mantiene una ventana oculta que recibe `WM_INPUT` para saber de qué dispositivo viene cada evento. Cuando llega un evento de uno de los cinco botones:

1. Se elige la sección del dispositivo (`[Mouse]`, `[Touchpad]` o `[Remapping]`).
2. Si el botón no está configurado, se deja pasar.
3. Si está configurado como `Disabled`, se consume sin generar nada.
4. Si tiene un destino, se consume el evento original y se encola el botón destino.
5. Un hilo dedicado llama a `SendInput` para generar el botón destino.

La elección hecha al pulsar se guarda hasta la liberación, de modo que un cambio de dispositivo entre la pulsación y la liberación no deja botones sintéticos pegados.

El callback del hook solo hace trabajo mínimo y una entrega a la cola. Así se evita el timeout del hook, que podría dejar pasar el evento original.

## Limitaciones

- **Raw Input, DirectInput y anti-cheat:** el hook no puede bloquear esa ruta. Haría falta un driver de filtro HID firmado, que este proyecto no incluye.
- **Clasificación por dispositivo:** el primer evento después de cambiar de ratón a touchpad (o al revés) sin mover antes el puntero puede usar la sección del dispositivo anterior. Los precision touchpad (Windows los reporta con `hDevice = NULL`) y los touchpads ACPI integrados se reconocen sin configuración; si un touchpad antiguo muy genérico no se reconoce, se aplica `[Remapping]`; ajusta `[Devices] TouchpadMatch`.
- **Orden de hooks:** si otra aplicación instala un hook global después de TinyMouse, su callback puede ejecutarse antes. TinyMouse solo puede neutralizar los eventos que recibe.
- **Escritorio seguro:** UAC, pantalla de bloqueo y otras sesiones no están cubiertas.
- **Terminación forzada:** si matas el proceso desde el Administrador de tareas, no se ejecuta la limpieza de botones sintéticos.
- **Sin recarga en caliente:** los cambios de `config.ini` requieren reiniciar el proceso.
- **Solo botones:** no remapea movimiento, rueda ni teclado.
- **Una sesión:** el hook es para la sesión de escritorio actual.
- **Tarea de arranque:** está pensada para una cuenta de administrador. Si usas otra cuenta para el consentimiento UAC, la tarea puede quedar asociada a esa otra cuenta.

## Verificación

- `cargo test`: 35 tests de configuración global y por dispositivo, clasificación de touchpad (precision touchpad, ACPI, descripción PnP y patrones), estados, `Disabled`, flags de `SendInput` y layouts ABI x64.
- `cargo test --manifest-path installer/Cargo.toml`: 27 tests del parser de `installer-config.ini` y `uninstaller-config.ini` (incluidos `if ... exists: goto ...`, botones propios, `%BACKBUTTON%`, `install-payload`, `delete=` y `time.sleep(N)`), expansión de variables, rutas seguras, extracción real de `payload.7z` (7 archivos, incluido `mouse-buttons.png`) con progreso por archivo y borrado recursivo con progreso (incluidos archivos de solo lectura y procesos en ejecución en la carpeta). Los tests de las configuraciones incrustadas solo comprueban que son válidas, para que editar los `.ini` no rompa la compilación.
- Prueba instrumentada: el hook consumió `XButton1` y una ventana de prueba solo recibió `MButton`; el botón original no llegó.
- Configuración vacía: el proceso termina sin pedir UAC.
- Consumo observado: ~5 MB de working set y ~1 MB privado en reposo.
- El binario importa solo DLLs del sistema (`KERNEL32`, `USER32`, `ADVAPI32`, `SHELL32`, `SETUPAPI`, `msvcrt`, `ntdll`, `api-ms-win-core-synch`).

La ejecución elevada y la creación de la tarea con privilegios máximos requieren una sesión de administrador y no se pueden validar en un entorno sin elevación.

## Licencia

MIT. Consulta [LICENSE](LICENSE).
