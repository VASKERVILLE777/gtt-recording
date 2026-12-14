<p align="center"><img src="assets/logo.png" width="220" alt="Logo de GTT RECORDING"></p>

# GTT RECORDING

Programa para Windows que graba tus mejores momentos mientras juegas. Hecho en Rust.

## Qué hace

- **Clips al instante (F9):** guarda lo que acaba de pasar, desde 10 segundos hasta los últimos 10 minutos.
- **Grabación manual (F10):** empiezas y paras cuando quieras. Se escribe directamente en el disco.
- **Tu voz y el sonido del PC**, cada uno con su volumen y en una sola pista, para que se oiga en cualquier reproductor.
- **Hasta 60 FPS**, comprimiendo el vídeo con la tarjeta gráfica.
- **Tus clips a la vista:** arrástralos a otro programa o cópialos con Ctrl + C. Elige varios con Ctrl o Mayús + clic para arrastrarlos, copiarlos, editarlos uno tras otro o eliminarlos (van a la papelera).
- **Editor incluido (doble clic en un clip):** dibujar encima, recortar el tiempo y la imagen, y cambiar la resolución o el peso máximo. El original nunca se modifica.

Los clips se guardan en `Vídeos\Mis clips`. Todo se queda en tu PC: el programa no se conecta a internet.

## Descarga

Baja `GTT-RECORDING-1.0.2.exe` desde [Releases](https://github.com/VASKERVILLE777/gtt-recording/releases/latest) y ábrelo. No hay que instalar nada.

Como el programa es nuevo y no está firmado, Windows puede mostrar «Windows protegió su PC». Si lo has bajado de aquí, pulsa **Más información** y **Ejecutar de todas formas**.

## Qué necesita

- Windows 11 (64 bits). En Windows 10 no está probado.
- Una tarjeta gráfica con codificador H.264. Está probado con una NVIDIA RTX 3050.

## Cómo compilarlo

1. Instala [Rust](https://rustup.rs) y las herramientas de C++ de Visual Studio.
2. Descarga este proyecto y, dentro de su carpeta, ejecuta:

```powershell
cargo run --release
```

El programa queda en `target\release\gtt_recording.exe`.

## Ten en cuenta

- Graba todo lo que se ve en la pantalla elegida y todo lo que suena, incluidas las voces de tus llamadas. Avisa a los demás si vas a compartirlo.
- Con **Pausar** deja de grabar y borra lo que tenía en memoria.
- Si el PC se apaga de golpe durante una grabación manual, esa grabación se pierde.
