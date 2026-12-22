//! GTT RECORDING: guarda en memoria los últimos minutos y, al pulsar una tecla, los convierte en un vídeo.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actualizar;
mod arrastre;
mod audio;
mod bandeja;
mod config;
mod dibujo;
mod editor;
mod etiquetas;
mod exportar;
mod galeria;
mod grabacion;
mod guardar;
mod juego;
mod motor;
mod mp4;
mod reproductor;
mod sistema;
mod tecla;
mod ventana;
mod video;

use config::Config;
use motor::{Estado, bloquear};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MessageBoxW};
use windows::core::w;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            eprintln!("Media Foundation no disponible: {e}");
            return;
        }
    }
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--prueba") {
        std::process::exit(prueba(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("--prueba-editor") {
        std::process::exit(prueba_editor(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("--prueba-reproducir") {
        std::process::exit(prueba_reproducir(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("--prueba-recuperar") {
        std::process::exit(prueba_recuperar(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("--prueba-libre") {
        std::process::exit(prueba_libre(&args[2..]));
    }
    // `--salir`: cierra del todo el que esté abierto, aunque esté junto al reloj.
    if args.get(1).map(String::as_str) == Some("--salir") {
        std::process::exit(!bandeja::cerrar_el_abierto() as i32);
    }
    // Solo una ventana a la vez: dos se pelearían por la tecla.
    // Tras actualizarse, la versión vieja puede tardar un momento en cerrarse: se la espera.
    let escondido = args.iter().any(|a| a == "--bandeja"); // abierto por Windows al iniciar sesión
    let espera = if args.get(1).map(String::as_str) == Some("--actualizado") { 100 } else { 0 };
    let _unico = unsafe {
        let mut intento = 0;
        loop {
            let m = CreateMutexW(None, false, w!("GrabadorClipsUnico"));
            if GetLastError() != ERROR_ALREADY_EXISTS {
                break m;
            }
            if intento >= espera {
                if escondido || bandeja::mostrar_el_abierto() {
                    return;
                }
                MessageBoxW(None, w!("GTT RECORDING ya está abierto."), w!("GTT RECORDING"), MB_ICONINFORMATION);
                return;
            }
            if let Ok(m) = m {
                let _ = CloseHandle(m);
            }
            intento += 1;
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    // Leer la configuración usa COM; va en otro hilo para no interferir con la ventana.
    let cfg = std::thread::spawn(|| {
        sistema::iniciar_com();
        Config::cargar()
    })
    .join()
    .expect("no se pudo leer la configuración");
    // Si el programa cambió de sitio o de nombre, Windows tiene que abrir el de ahora.
    if cfg.inicio == Some(true) {
        let _ = sistema::iniciar_con_windows(true);
    }
    let est = Estado::nuevo(cfg);
    let cortadas = grabacion::a_medias(&est.config().carpeta);
    let e = est.clone();
    std::thread::spawn(move || grabacion::recuperar(&e, cortadas));
    est.arrancar();
    let e = est.clone();
    std::thread::spawn(move || tecla::hilo(e));
    let e = est.clone();
    std::thread::spawn(move || bandeja::hilo(e));
    ventana::abrir(est, escondido);
    bandeja::quitar();
    if actualizar::REINICIAR.load(Relaxed) {
        actualizar::relanzar();
    }
}

/// `--prueba-editor <clip> <carpeta> <desde s> <hasta s> <alto> <MB> <encuadre x,y,w,h> [vol. juego] [vol. voz]`: guarda una copia editada.
fn prueba_editor(a: &[String]) -> i32 {
    use dibujo::{Encuadre, Forma, Trazo};
    sistema::iniciar_com();
    let n = |i: usize| a[i].parse::<f64>().unwrap_or(0.0);
    let e: Vec<f32> = a[6].split(',').map(|x| x.parse().unwrap_or(0.0)).collect();
    let (ini, fin) = ((n(2) * motor::SEG as f64) as i64, (n(3) * motor::SEG as f64) as i64);
    let trazo = |forma, puntos, color, hasta| Trazo { forma, puntos, color, grosor: 0.02, desde: 0, hasta };
    let p = exportar::Pedido {
        trozos: vec![exportar::Trozo { origen: (&a[0]).into(), ini, fin }],
        carpeta: (&a[1]).into(),
        encuadre: Encuadre { x: e[0], y: e[1], w: e[2], h: e[3] },
        alto: n(4) as u32,
        megas: n(5) as u32,
        vol: [a.get(7), a.get(8)].map(|v| v.and_then(|x| x.parse().ok()).unwrap_or(1.0)), // juego y voz
        separar: false,
        trazos: vec![
            trazo(Forma::Flecha, vec![[0.35, 0.3], [0.5, 0.5]], [255, 45, 45], i64::MAX),
            trazo(Forma::Circulo, vec![[0.45, 0.35], [0.6, 0.65]], [255, 225, 0], i64::MAX),
            trazo(Forma::Rectangulo, vec![[0.4, 0.1], [0.6, 0.25]], [40, 170, 255], ini + motor::SEG),
        ],
    };
    let t = Instant::now();
    let pr = exportar::lanzar(p);
    let r = loop {
        if let Some(r) = bloquear(&pr.resultado).take() {
            break r;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    println!("{r:?} en {:?}", t.elapsed());
    r.is_err() as i32
}

/// `--prueba-reproducir <clip> <desde s> <hasta s> [<desde s> <hasta s>…]`: reproduce esos trozos como el editor,
/// sin ventana ni sonido, y falla si la reproducción se atasca.
fn prueba_reproducir(a: &[String]) -> i32 {
    sistema::iniciar_com();
    let n: Vec<i64> = a[1..].iter().map(|x| (x.parse::<f64>().unwrap_or(0.0) * motor::SEG as f64) as i64).collect();
    let trozos: Vec<(i64, i64)> = n.chunks_exact(2).map(|t| (t[0], t[1])).collect();
    let (ini, fin) = (trozos[0].0, trozos[trozos.len() - 1].1);
    let dura = trozos.iter().map(|(a, b)| b - a).sum::<i64>() as f64 / motor::SEG as f64;
    let rep = reproductor::Reproductor::abrir((&a[0]).into(), Default::default());
    rep.silenciar(true);
    while rep.info().is_none() {
        if let Some(e) = rep.error() {
            println!("error: {e}");
            return 1;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    rep.reproducir(ini, fin);
    let (t, mut imagenes, mut visto) = (Instant::now(), 0, ini);
    while rep.en_marcha() && t.elapsed().as_secs_f64() < dura + 5.0 {
        editor::seguir(&rep, &trozos);
        imagenes += rep.imagen().is_some() as u32;
        visto = visto.max(rep.pos());
        std::thread::sleep(Duration::from_millis(5));
    }
    let bien = !rep.en_marcha() && visto > fin - motor::SEG / 5;
    let s = |x: i64| x as f64 / motor::SEG as f64;
    println!("{}: llegó a {:.2} de {:.2} s en {:.2} s (dura {dura:.2}), {imagenes} imágenes", if bien { "bien" } else { "ATASCADO" }, s(visto), s(fin), t.elapsed().as_secs_f64());
    !bien as i32
}

/// `--prueba-recuperar <carpeta>`: arregla las grabaciones que se cortaron en esa carpeta.
fn prueba_recuperar(a: &[String]) -> i32 {
    let est = Estado::nuevo(Config::default());
    let rutas = grabacion::a_medias(a.first().map_or("", |x| x).as_ref());
    println!("a medias: {}", rutas.len());
    grabacion::recuperar(&est, rutas);
    println!("{}", bloquear(&est.mensaje));
    0
}

/// `--prueba-libre <segundos> <carpeta> [volumen]`: graba a mano ese tiempo, con solo 10 s de memoria.
fn prueba_libre(a: &[String]) -> i32 {
    sistema::iniciar_com();
    let seg = a.first().and_then(|x| x.parse().ok()).unwrap_or(20);
    let vol = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(1.0);
    let carpeta = a.get(1).map(Into::into).unwrap_or_else(std::env::temp_dir);
    let est = Estado::nuevo(Config { segundos: 10, carpeta, vol_mic: vol, vol_pc: vol, ..Default::default() });
    est.arrancar();
    std::thread::sleep(Duration::from_secs(3));
    grabacion::alternar(&est);
    std::thread::sleep(Duration::from_secs(seg));
    grabacion::alternar(&est);
    while est.libre_activa.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{} | {} s | {} bytes", bloquear(&est.mensaje), est.libre_segundos.load(Relaxed), est.libre_bytes.load(Relaxed));
    0
}

/// `--prueba <segundos grabando> <duración del clip> <carpeta> [alto]`: graba y guarda sin abrir la ventana.
fn prueba(a: &[String]) -> i32 {
    sistema::iniciar_com();
    let num = |i: usize, d: u32| a.get(i).and_then(|x| x.parse().ok()).unwrap_or(d);
    let carpeta = a.get(2).map(Into::into).unwrap_or_else(std::env::temp_dir);
    let est = Estado::nuevo(Config { segundos: num(1, 10), alto: num(3, 0), carpeta, ..Default::default() });
    est.arrancar();
    std::thread::sleep(Duration::from_secs(num(0, 12) as u64));
    let t = Instant::now();
    let r = guardar::guardar(&est);
    println!("guardado en {:?}: {r:?}", t.elapsed());
    {
        let v = bloquear(&est.video);
        let b: usize = v.paquetes.iter().map(|p| p.datos.len()).sum();
        let f = v.formato;
        println!("en memoria: {:.2} s, {} fotogramas, {} KB, {}x{}", v.segundos(), v.paquetes.len(), b / 1024, f.ancho, f.alto);
    }
    for (n, e) in [("video", &est.error_video), ("mic", &est.mic.error), ("pc", &est.pc.error)] {
        println!("error {n}: {:?}", bloquear(e));
    }
    for (n, f) in [("mic", &est.mic), ("pc", &est.pc)] {
        let x = bloquear(&f.anillo);
        let pico = x.trozos.iter().flat_map(|t| t.datos.iter()).map(|s| s.unsigned_abs()).max().unwrap_or(0);
        println!("{n}: {} trozos, pico {:.4}", x.trozos.len(), pico as f32 / 32768.0);
    }
    est.salir.store(true, Relaxed);
    std::thread::sleep(Duration::from_millis(300));
    r.is_err() as i32
}
