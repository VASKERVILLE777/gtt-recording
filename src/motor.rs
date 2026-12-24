//! Estado compartido entre los hilos y las memorias circulares («anillos») de vídeo y audio.
use crate::config::{Atajo, Config};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const HZ: i64 = 48_000; // muestras de audio por segundo
pub const SEG: i64 = 10_000_000; // un segundo en unidades de 100 ns

#[derive(Clone)]
pub struct Paquete {
    pub t: i64,
    pub dur: i64,
    pub clave: bool, // fotograma completo: un clip solo puede empezar en uno de estos
    pub datos: Arc<[u8]>,
}

#[derive(Clone, Copy, Default)]
pub struct Formato {
    pub ancho: u32,
    pub alto: u32,
    pub fps: u32,
    pub bitrate: u32,
}

#[derive(Default)]
pub struct AnilloVideo {
    pub serie: u64, // cambia cada vez que la captura vuelve a empezar
    pub formato: Formato,
    pub paquetes: VecDeque<Paquete>,
}
impl AnilloVideo {
    pub fn meter(&mut self, p: Paquete, segundos: u32) {
        let limite = p.t + p.dur - segundos as i64 * SEG;
        self.paquetes.push_back(p);
        // Se borra por bloques: solo cuando el siguiente fotograma clave ya cubre la duración pedida.
        while let Some(i) = self.paquetes.iter().skip(1).position(|p| p.clave).map(|i| i + 1) {
            if self.paquetes[i].t > limite {
                break;
            }
            self.paquetes.drain(..i);
        }
    }
    pub fn segundos(&self) -> f32 {
        match (self.paquetes.front(), self.paquetes.back()) {
            (Some(a), Some(b)) => (b.t + b.dur - a.t) as f32 / SEG as f32,
            _ => 0.0,
        }
    }
}

/// Trozo de audio estéreo de 16 bits con la hora de su primera muestra.
#[derive(Clone)]
pub struct Trozo {
    pub t: i64,
    pub datos: Arc<[i16]>,
}
#[derive(Default)]
pub struct AnilloAudio {
    pub trozos: VecDeque<Trozo>,
}
impl AnilloAudio {
    pub fn meter(&mut self, t: Trozo, segundos: u32) {
        let limite = t.t - (segundos as i64 + 5) * SEG;
        self.trozos.push_back(t);
        while self.trozos.front().is_some_and(|x| x.t < limite) {
            self.trozos.pop_front();
        }
    }
}

#[derive(Default)]
pub struct Fuente {
    pub anillo: Mutex<AnilloAudio>,
    pub nivel: AtomicU32, // pico reciente (f32 en bits), para el medidor
    pub error: Mutex<String>,
}

/// Elegir un atajo pulsándolo. La ventana lo pide y lo recoge; lo lee el hilo de las teclas.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Captura {
    #[default]
    Nada,
    Esperando,
    Pulsada(Atajo), // falta que se suelte: si no, el atajo nuevo saltaría al ponerlo
    Lista(Atajo),
}

pub struct Estado {
    pub cfg: Mutex<Config>,
    pub grabando: AtomicBool,
    pub salir: AtomicBool,
    pub guardando: AtomicBool,
    pub gen_video: AtomicU64, // cambia cuando hay que reiniciar la captura
    pub gen_audio: AtomicU64,
    pub gen_tecla: AtomicU64,
    pub captura: Mutex<Captura>, // atajo nuevo que se está eligiendo
    pub video: Mutex<AnilloVideo>,
    pub mic: Fuente,
    pub pc: Fuente,
    pub error_video: Mutex<String>,
    pub error_tecla: Mutex<String>,
    pub error_tecla_libre: Mutex<String>,
    pub libre: AtomicBool,        // el usuario quiere grabación manual
    pub libre_activa: AtomicBool, // hay una en marcha (o terminando de guardarse)
    pub libre_segundos: AtomicU32,
    pub libre_bytes: AtomicU64,
    pub aviso: Mutex<Option<(String, Instant)>>, // mensaje sobre la pantalla
    pub mensaje: Mutex<String>,                  // mensaje en la ventana
    pub juegos: Mutex<VecDeque<(i64, Arc<str>)>>, // qué programa estaba delante en cada segundo
    pub vista_pedida: AtomicBool,                // la ventana está mostrando la vista previa
    pub vista: Mutex<Vista>,                     // última miniatura de lo que se graba
}

/// Miniatura pequeña (RGBA) de lo que se está capturando, para la vista previa.
#[derive(Default)]
pub struct Vista {
    pub ancho: usize,
    pub alto: usize,
    pub rgba: Vec<u8>,
    pub numero: u64, // cambia con cada miniatura nueva
}

/// Bloquea aunque otro hilo haya fallado: perder la grabación sería peor.
pub fn bloquear<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Estado {
    pub fn nuevo(cfg: Config) -> Arc<Self> {
        Arc::new(Self {
            cfg: Mutex::new(cfg),
            grabando: AtomicBool::new(true),
            salir: AtomicBool::new(false),
            guardando: AtomicBool::new(false),
            gen_video: AtomicU64::new(1),
            gen_audio: AtomicU64::new(1),
            gen_tecla: AtomicU64::new(1),
            captura: Default::default(),
            video: Default::default(),
            mic: Default::default(),
            pc: Default::default(),
            error_video: Default::default(),
            error_tecla: Default::default(),
            error_tecla_libre: Default::default(),
            libre: Default::default(),
            libre_activa: Default::default(),
            libre_segundos: Default::default(),
            libre_bytes: Default::default(),
            aviso: Default::default(),
            mensaje: Default::default(),
            juegos: Default::default(),
            vista_pedida: Default::default(),
            vista: Default::default(),
        })
    }
    pub fn config(&self) -> Config {
        bloquear(&self.cfg).clone()
    }
    pub fn avisar(&self, texto: impl Into<String>) {
        let t = texto.into();
        *bloquear(&self.mensaje) = t.clone();
        *bloquear(&self.aviso) = Some((t, Instant::now() + Duration::from_millis(2500)));
    }
    /// Pausa o reanuda. Al pausar, cada hilo borra lo que tenía en memoria.
    pub fn cambiar_grabacion(&self, on: bool) {
        self.grabando.store(on, Relaxed);
        self.gen_video.fetch_add(1, Relaxed);
        self.gen_audio.fetch_add(1, Relaxed);
    }
    pub fn arrancar(self: &Arc<Self>) {
        let hilo = |nombre: &str, f: fn(Arc<Estado>)| {
            let e = self.clone();
            std::thread::Builder::new().name(nombre.into()).spawn(move || f(e)).expect("no se pudo crear un hilo");
        };
        hilo("video", crate::video::hilo);
        hilo("juego", crate::juego::hilo);
        hilo("mic", |e| crate::audio::hilo(e, false));
        hilo("pc", |e| crate::audio::hilo(e, true));
    }
}
