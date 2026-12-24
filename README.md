<p align="center"><img src="assets/logo.png" width="220" alt="Logo de GTT RECORDING"></p>

# GTT RECORDING

Programa para Windows que graba tus mejores momentos mientras juegas. Hecho en Rust.

## Qué hace

- **Clips al instante (F9):** guarda lo que acaba de pasar, desde 10 segundos hasta los últimos 10 minutos.
- **Grabación manual (F10):** empiezas y paras cuando quieras. Se escribe directamente en el disco y resiste un apagón: si el PC se apaga de golpe, al volver a abrir GTT la grabación se recupera (se pierden como mucho los últimos segundos).
- **Atajos a tu gusto:** cambia las teclas de guardar clip y de grabar con el botón **Atajos**: una tecla sola o con Ctrl, Alt o Shift. Con Suprimir se quedan sin atajo.
- **Tu voz y el sonido del PC**, cada uno con su volumen. El vídeo lleva la mezcla, para que se oiga en cualquier reproductor, y además la voz y el juego por separado, para ajustarlos en el editor.
- **Siempre listo:** puede iniciarse con Windows y quedarse junto al reloj con la repetición activa. Al cerrar la ventana sigue ahí; para cerrarlo del todo, clic derecho en el icono y **Salir**.
- **Hasta 60 FPS**, comprimiendo el vídeo con la tarjeta gráfica.
- **Graba lo que quieras:** una pantalla entera o solo una ventana, con vista previa en directo en la pestaña Vídeo.
- **Tus clips a la vista:** arrástralos a otro programa o cópialos con Ctrl + C. Elige varios con Ctrl o Mayús + clic para arrastrarlos, copiarlos, unirlos en un solo vídeo o eliminarlos (van a la papelera).
- **Clips ordenados:** cada clip se apunta en su juego. Hay favoritos, buscador, orden por peso y un aviso cuando ocupan demasiado.
- **Editor incluido (doble clic en un clip):**
  - Línea de tiempo por pistas: los dibujos van en su propia pista y se mueven o alargan arrastrándolos.
  - Dibujar encima (lápiz, flecha, cuadro y círculo), recortar el tiempo y la imagen, y cambiar la resolución o el peso máximo.
  - Dividir el clip (S), elegir trozos y eliminarlos (Supr o clic derecho), y deshacer o rehacer cualquier cambio (Ctrl + Z / Ctrl + Y).
  - Subir, bajar o quitar tu voz o el sonido del juego (en los clips grabados desde la 1.0.10).
  - Varios clips elegidos se unen, del más antiguo al más nuevo, para editarlos como uno solo.
  - El original nunca se modifica.

Los clips se guardan en `Vídeos\Mis clips`. Tus vídeos no salen de tu PC. El programa solo se conecta a internet para mirar en GitHub si hay una versión nueva y descargarla si aceptas; el botón de Discord abre el enlace en tu navegador.

## Descarga

Baja el `.exe` más reciente desde [Releases](https://github.com/VASKERVILLE777/gtt-recording/releases/latest) y ábrelo. No hay que instalar nada.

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
- Si lo inicias con Windows, la repetición graba en memoria desde que enciendes el PC. Se puede pausar desde el icono junto al reloj.

## Créditos

La interfaz usa la fuente [Inter](https://github.com/rsms/inter), con licencia SIL Open Font License 1.1 (`assets/fuentes/OFL.txt`).

El logo de Discord del botón es una marca de Discord Inc. y se usa solo para enlazar al servidor de Discord del proyecto.
