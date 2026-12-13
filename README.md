# TinyMouse

Remapeador global de botones del ratón para Windows 11. Un `.exe` pequeño, portable y sin interfaz: sin consola, bandeja del sistema, servicios, drivers, registro, red ni telemetría.

![Botones del ratón](mouse-buttons.jpg)

## Características

- Remapea `LButton`, `RButton`, `MButton`, `XButton1` y `XButton2`.
- Permite desactivar botones con `Disabled` o `None`.
- Consume el evento original antes de que llegue al resto de la cadena de hooks y a las ventanas.
- Inyecta el botón destino desde un hilo dedicado, sin bloquear el callback del hook.
- Mantiene pulsaciones y liberaciones coherentes; no genera clics duplicados ni deja botones sintéticos pegados al cerrar.
- No remapea los eventos que él mismo inyecta (`LLMHF_INJECTED`), evitando recursión.
- Instancia única por sesión.
- Configuración relativa al ejecutable, no al directorio de trabajo.
- Cero dependencias de crates.

## Requisitos

- Windows 11 x64 (probablemente también Windows 10 x64).
- No requiere permisos de administrador para el uso normal.
- No requiere runtime adicional: solo DLLs del sistema.
- Los scripts `.vbs` usan Windows Script Host, incluido en Windows.

## Inicio rápido

1. Descarga el repositorio o el artefacto de GitHub Actions.
2. Mantén juntos, como mínimo:
   - `TinyMouse.exe`
   - `config.ini`
3. Edita `config.ini` y añade al menos un mapeo.
4. Ejecuta `TinyMouse.exe`.
5. Para cerrarlo, ejecuta `close.vbs`.

> `TinyMouse.exe` no muestra ninguna ventana. Si `config.ini` no contiene ningún mapeo válido, el proceso termina inmediatamente. Esto es intencionado.

El `config.ini` del repositorio está vacío a propósito: solo contiene ejemplos comentados. Descomenta o escribe tus propios mapeos.

## Configuración

Formato:

```ini
[Remapping]
boton_fisico=boton_nuevo
```

Ejemplos:

```ini
[Remapping]
RButton=XButton1          ; clic derecho -> XButton1
MButton=RButton           ; botón central -> clic derecho
XButton2=Disabled         ; botón lateral 2 desactivado
LButton=None              ; clic izquierdo desactivado
```

Nombres válidos: `LButton`, `RButton`, `MButton`, `XButton1`, `XButton2`.

- Se ignoran mayúsculas/minúsculas, espacios, líneas vacías y comentarios con `;` o `#`.
- Si hay líneas inválidas, se ignoran; el resto de mapeos sigue funcionando.
- Si una línea asigna un botón a sí mismo, se trata como “sin cambio”.
- No hay recarga automática: reinicia TinyMouse después de editar `config.ini`.
- Los botones no configurados siguen funcionando normalmente.

## Arranque con Windows

Dos scripts, sin registro y sin administrador:

| Script | Acción |
|---|---|
| `startup-add.vbs` | Crea `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\tinymouse.vbs`, un lanzador silencioso de `TinyMouse.exe`. |
| `startup-remove.vbs` | Elimina ese lanzador. |

Si mueves la carpeta de TinyMouse, vuelve a ejecutar `startup-add.vbs` para actualizar la ruta.

## Cerrar

Ejecuta `close.vbs`. El script:

1. Localiza el proceso `TinyMouse.exe`.
2. Le pide un cierre limpio mediante un evento nombrado.
3. Espera a que libere los botones sintéticos y quite el hook.
4. Si el proceso no responde, usa WMI para terminarlo, limitado al PID capturado.

Evita cerrarlo desde el Administrador de tareas salvo que sea necesario: una terminación forzada no ejecuta la limpieza de botones sintéticos.

## Compilar

Requiere Rust estable (el proyecto usa `rust-version = "1.77"`).

```powershell
cargo test
cargo build --release
Copy-Item .\target\release\TinyMouse.exe .\TinyMouse.exe -Force
```

El repositorio incluye un `TinyMouse.exe` ya compilado. El binario incluido se generó con el target `x86_64-pc-windows-gnu`; el código también compila con MSVC.

El workflow de GitHub Actions ejecuta los tests, compila en `windows-latest` con MSVC y CRT estático (`+crt-static`), y publica un artefacto `TinyMouse-windows-x64` con el ejecutable y los archivos de runtime.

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
├── src/
│   └── main.rs
├── TinyMouse.exe
├── config.ini
├── close.vbs
├── startup-add.vbs
├── startup-remove.vbs
├── mouse-buttons.jpg
├── LICENSE
└── README.md
```

`mouse-buttons.jpg` es solo una referencia visual; no es necesario para ejecutar TinyMouse.

## Cómo funciona

TinyMouse instala un hook global `WH_MOUSE_LL` en la sesión actual. Cuando llega un evento de uno de los cinco botones:

1. Si el botón no está configurado, se deja pasar.
2. Si está configurado como `Disabled`, se consume sin generar nada.
3. Si tiene un destino, se consume el evento original y se encola el botón destino.
4. Un hilo dedicado llama a `SendInput` para generar el botón destino.

El callback del hook solo hace trabajo mínimo y una entrega a la cola. Así se evita el timeout del hook, que podría dejar pasar el evento original.

## Limitaciones

- **Orden de hooks:** si otra aplicación instala un hook global después de TinyMouse, su callback puede ejecutarse antes. TinyMouse solo puede neutralizar los eventos que recibe.
- **Aplicaciones elevadas:** un proceso no elevado no recibe el input dirigido a ventanas elevadas. TinyMouse no se ejecuta como administrador por defecto.
- **Raw Input, DirectInput y anti-cheat:** Windows sigue registrando el estado físico del botón aunque el hook consuma el mensaje clásico. Un hook de modo usuario no puede reescribir esa ruta; haría falta un driver de filtro de ratón, que este proyecto no incluye.
- **Escritorio seguro:** UAC, pantalla de bloqueo y otras sesiones no están cubiertas.
- **Terminación forzada:** si matas el proceso desde el Administrador de tareas, no se ejecuta la limpieza de botones sintéticos.
- **Sin recarga en caliente:** los cambios de `config.ini` requieren reiniciar el proceso.
- **Solo botones:** no remapea movimiento, rueda ni teclado.
- **Una sesión:** el hook es para la sesión de escritorio actual.

## Verificación

- `cargo test`: 16 tests de configuración, estados, `Disabled`, flags de `SendInput` y layouts ABI x64.
- Prueba instrumentada: el hook consumió `XButton1` y una ventana de prueba solo recibió `MButton`; el botón original no llegó.
- Cierre limpio verificado con `close.vbs`, sin procesos residuales.
- Consumo observado: ~5 MB de working set y ~1 MB privado en reposo.
- El binario incluido solo importa DLLs del sistema (`KERNEL32`, `USER32`, `msvcrt`, `ntdll`, `api-ms-win-core-synch`).

## Publicar en GitHub

```powershell
git init
git add .
git commit -m "Initial commit"
git branch -M main
git remote add origin https://github.com/USER/TinyMouse.git
git push -u origin main
```

Sustituye `USER/TinyMouse` por tu repositorio. El workflow de Actions se ejecutará en el primer push.

## Licencia

MIT. Consulta [LICENSE](LICENSE).
