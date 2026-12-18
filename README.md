<p align="center"><img src="assets/logo.png" width="220" alt="Logo de GTT RECORDING"></p>

# GTT RECORDING

Programa para Windows que graba tus mejores momentos mientras juegas. Hecho en Rust.

## QuÃ© hace

- **Clips al instante (F9):** guarda lo que acaba de pasar, desde 10 segundos hasta los Ãºltimos 10 minutos.
- **GrabaciÃ³n manual (F10):** empiezas y paras cuando quieras. Se escribe directamente en el disco.
- **Tu voz y el sonido del PC**, cada uno con su volumen y en una sola pista, para que se oiga en cualquier reproductor.
- **Hasta 60 FPS**, comprimiendo el vÃ­deo con la tarjeta grÃ¡fica.
- **Graba lo que quieras:** una pantalla entera o solo una ventana, con vista previa en directo en la pestaÃ±a VÃ­deo.
- **Tus clips a la vista:** arrÃ¡stralos a otro programa o cÃ³pialos con Ctrl + C. Elige varios con Ctrl o MayÃºs + clic para arrastrarlos, copiarlos, unirlos en un solo vÃ­deo o eliminarlos (van a la papelera).
- **Editor incluido (doble clic en un clip):**
  - LÃ­nea de tiempo por pistas: los dibujos van en su propia pista y se mueven o alargan arrastrÃ¡ndolos.
  - Dibujar encima (lÃ¡piz, flecha, cuadro y cÃ­rculo), recortar el tiempo y la imagen, y cambiar la resoluciÃ³n o el peso mÃ¡ximo.
  - Dividir el clip (S), elegir trozos y eliminarlos (Supr o clic derecho), y deshacer o rehacer cualquier cambio (Ctrl + Z / Ctrl + Y).
  - Varios clips elegidos se unen, del mÃ¡s antiguo al mÃ¡s nuevo, para editarlos como uno solo.
  - El original nunca se modifica.

Los clips se guardan en `VÃ­deos\Mis clips`. Todo se queda en tu PC: el programa no se conecta a internet (el botÃ³n de Discord solo abre el enlace en tu navegador).

## Descarga

Baja `GTT-RECORDING-1.0.8.exe` desde [Releases](https://github.com/VASKERVILLE777/gtt-recording/releases/latest) y Ã¡brelo. No hay que instalar nada.

Como el programa es nuevo y no estÃ¡ firmado, Windows puede mostrar Â«Windows protegiÃ³ su PCÂ». Si lo has bajado de aquÃ­, pulsa **MÃ¡s informaciÃ³n** y **Ejecutar de todas formas**.

## QuÃ© necesita

- Windows 11 (64 bits). En Windows 10 no estÃ¡ probado.
- Una tarjeta grÃ¡fica con codificador H.264. EstÃ¡ probado con una NVIDIA RTX 3050.

## CÃ³mo compilarlo

1. Instala [Rust](https://rustup.rs) y las herramientas de C++ de Visual Studio.
2. Descarga este proyecto y, dentro de su carpeta, ejecuta:

```powershell
cargo run --release
```

El programa queda en `target\release\gtt_recording.exe`.

## Ten en cuenta

- Graba todo lo que se ve en la pantalla elegida y todo lo que suena, incluidas las voces de tus llamadas. Avisa a los demÃ¡s si vas a compartirlo.
- Con **Pausar** deja de grabar y borra lo que tenÃ­a en memoria.
- Si el PC se apaga de golpe durante una grabaciÃ³n manual, esa grabaciÃ³n se pierde.

## CrÃ©ditos

La interfaz usa la fuente [Inter](https://github.com/rsms/inter), con licencia SIL Open Font License 1.1 (`assets/fuentes/OFL.txt`).

El logo de Discord del botÃ³n es una marca de Discord Inc. y se usa solo para enlazar al servidor de Discord del proyecto.
