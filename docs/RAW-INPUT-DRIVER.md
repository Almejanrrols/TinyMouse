# Puente para un futuro driver de Raw Input

Estado: **documento de diseño**. TinyMouse no incluye, compila ni instala un
driver. El programa sigue usando `WH_MOUSE_LL`. Este documento define la
interfaz que un driver de filtro tendría que implementar si algún día se
quisiera cubrir Raw Input.

## El problema

`WH_MOUSE_LL` consume los mensajes clásicos del ratón (`WM_LBUTTONDOWN`,
`WM_XBUTTONUP`, etc.). Raw Input es otra ruta: el stack HID entrega los informes
directamente al Raw Input Thread y las aplicaciones los leen con `WM_INPUT`.
Un hook de modo usuario no puede bloquear ni reescribir esa ruta, ni siquiera
ejecutándose como administrador. Lo mismo aplica a DirectInput y a muchos
sistemas anti-cheat.

Para que un botón físico no llegue a Raw Input hace falta un driver de kernel
que filtre los informes HID antes de que el sistema los publique.

TinyMouse usa Raw Input en modo usuario solo para clasificar el dispositivo y
elegir entre `[Mouse]` y `[Touchpad]`. Esa correlación es heurística. Un driver
de filtro puede aplicar los mapeos directamente al dispositivo correcto, sin
depender de la temporización de los mensajes.

## Arquitectura propuesta

1. **Driver de filtro HID superior** sobre la colección de ratón (por ejemplo,
   un filtro de `HIDCLASS`). Es la capa correcta para Raw Input. Un filtro de
   `mouclass` puede servir para los mensajes clásicos, pero no garantiza cubrir
   la ruta HID que usa Raw Input.
2. El driver lee el descriptor de informe, localiza los usos de botón
   (Button Page `0x09`, usos `0x01` a `0x05`) y reescribe solo esos bits.
   Las coordenadas X/Y, la rueda y el resto del informe pasan intactos.
3. El driver mantiene estado por dispositivo para no duplicar downs ni dejar
   botones pegados. Debe soportar varios ratones, report IDs y el protocolo de
   arranque.
4. TinyMouse.exe se conecta al dispositivo de control del driver antes de
   instalar el hook. Si el driver no está disponible, usa el hook actual como
   respaldo.

## Dispositivo de control

Nombre propuesto:

```text
\\.\TinyMouseRaw
```

El driver crea el dispositivo con `IoCreateDevice`, lo marca con
`FILE_DEVICE_SECURE_OPEN` y aplica una DACL que solo permita `SYSTEM` y
`Administrators`. TinyMouse.exe ya se ejecuta elevado, así que no necesita
permisos adicionales.

## Contrato de IOCTL

Valores de ejemplo; deben congelarse antes de publicar un driver real. El
contrato de abajo describe un mapeo global. Para soportar `[Mouse]` y
`[Touchpad]`, el driver necesitaría además un selector de dispositivo (VID/PID
o ruta de instancia) por bloque de configuración.

```c
#define TINYMOUSE_RAW_VERSION 1

typedef struct _TINYMOUSE_RAW_CONFIG {
    ULONG Version;        // TINYMOUSE_RAW_VERSION
    ULONG Flags;          // reservado, 0
    UCHAR Mapping[5];     // indice de origen: 0=L, 1=R, 2=M, 3=X1, 4=X2
    UCHAR Reserved[3];
} TINYMOUSE_RAW_CONFIG;

// Cada entrada de Mapping:
//   0 = pasar sin cambios
//   1 = desactivar
//   2 = LButton
//   3 = RButton
//   4 = MButton
//   5 = XButton1
//   6 = XButton2
//   otro = invalido, se ignora

#define IOCTL_TINYMOUSE_RAW_SET_CONFIG \
    CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801, METHOD_BUFFERED, FILE_WRITE_DATA)

#define IOCTL_TINYMOUSE_RAW_CLEAR_CONFIG \
    CTL_CODE(FILE_DEVICE_UNKNOWN, 0x802, METHOD_BUFFERED, FILE_WRITE_DATA)

#define IOCTL_TINYMOUSE_RAW_GET_VERSION \
    CTL_CODE(FILE_DEVICE_UNKNOWN, 0x803, METHOD_BUFFERED, FILE_READ_DATA)
```

Reglas del contrato:

- `SET_CONFIG` valida `InputBufferLength == sizeof(TINYMOUSE_RAW_CONFIG)`,
  `Version == 1` y cada entrada. Si algo falla, devuelve
  `STATUS_INVALID_PARAMETER` y no cambia la configuración activa.
- `CLEAR_CONFIG` restaura el paso sin cambios.
- `GET_VERSION` devuelve un `ULONG` con la versión del driver.
- `METHOD_BUFFERED` evita punteros de usuario en el driver.
- El driver no debe bloquear en `IRP_MJ_CREATE`, `IRP_MJ_CLOSE` ni en el
  procesamiento de informes.

## Integración futura en TinyMouse.exe

El punto de conexión sería anterior a `SetWindowsHookExW`:

```text
CreateFileW(L"\\\\.\\TinyMouseRaw", GENERIC_READ | GENERIC_WRITE, 0, NULL,
            OPEN_EXISTING, 0, NULL)
    -> si falla: continuar con el hook actual
    -> si funciona: DeviceIoControl(SET_CONFIG), y usar el driver como ruta
       principal; el hook puede quedarse como respaldo para mensajes clásicos
```

No se implementa ahora. El código actual solo deja el comentario de este puente
junto a la instalación del hook.

## Instalación y firma

Un driver de kernel necesita:

- INF y paquete de instalación.
- Firma de desarrollo (test signing) o firma WHQL/EV para distribución.
- Permisos de administrador y, normalmente, reinicio.
- Pruebas de estabilidad y de seguridad del dispositivo de control.

Nada de esto forma parte del repositorio ni de sus objetivos actuales. Hasta que
exista un driver firmado, las aplicaciones que usan Raw Input seguirán viendo el
botón físico aunque TinyMouse consuma el mensaje clásico.
