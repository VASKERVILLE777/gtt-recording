//! Ajustes del programa. Se guardan en %APPDATA%\GTT RECORDING\config.json
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DURACION_MIN: u32 = 10;
pub const DURACION_MAX: u32 = 600;
/// Valor de `mic` que significa «no grabar el micrófono».
pub const SIN_MIC: &str = "no";

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub segundos: u32,   // duración del clip
    pub monitor: String, // nombre del monitor; vacío = principal
    pub ventana: String,     // título de la ventana que se graba; vacío = toda la pantalla
    pub ventana_exe: String, // programa de esa ventana, para encontrarla si cambia el título
    pub fps: u32,
    pub alto: u32,   // 0 = resolución original
    pub mbps: u32,   // calidad del vídeo
    pub mic: String, // id del micrófono; vacío = predeterminado
    pub mic_nombre: String, // para volver a encontrarlo si Windows le cambia el id
    pub grabar_pc: bool,
    pub vol_mic: f32,
    pub vol_pc: f32,
    pub tecla: u32, // código de tecla de Windows
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub tecla_libre: u32, // empezar y detener la grabación manual
    pub carpeta: PathBuf,
    pub inicio: Option<bool>, // abrirse con Windows; None = todavía no se ha preguntado
    pub bandeja: bool,        // al cerrar la ventana, seguir junto al reloj
    pub bandeja_vista: bool,  // ya se explicó que sigue junto al reloj
    pub aviso_gb: u32,        // avisar cuando los clips ocupen más; 0 = nunca
    pub tam_ventana: Option<[f32; 2]>, // tamaño de la ventana del programa; None = calcularlo con la pantalla
}

impl Default for Config {
    fn default() -> Self {
        Self {
            segundos: 120,
            monitor: String::new(),
            ventana: String::new(),
            ventana_exe: String::new(),
            fps: 60,
            alto: 0,
            mbps: 20,
            mic: crate::sistema::mic_recomendado(),
            mic_nombre: String::new(),
            grabar_pc: true,
            vol_mic: 1.0,
            vol_pc: 1.0,
            tecla: 0x78, // F9
            ctrl: false,
            alt: false,
            shift: false,
            tecla_libre: 0x79, // F10
            carpeta: crate::sistema::carpeta_videos().join("Mis clips"),
            inicio: None,
            bandeja: true,
            bandeja_vista: false,
            aviso_gb: 50,
            tam_ventana: None,
        }
    }
}

fn en_appdata(carpeta: &str, archivo: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(carpeta).join(archivo)
}
/// Archivo de datos del programa.
pub fn ruta(archivo: &str) -> PathBuf {
    en_appdata(CARPETA, archivo)
}
/// Escribe aparte y cambia el nombre al final: un apagón no deja el archivo a medias.
pub fn escribir(ruta: &Path, datos: &[u8]) -> std::io::Result<()> {
    if let Some(d) = ruta.parent() {
        std::fs::create_dir_all(d)?;
    }
    let nuevo = ruta.with_extension("nuevo");
    let mut f = std::fs::File::create(&nuevo)?;
    f.write_all(datos)?;
    f.sync_data()?;
    drop(f);
    std::fs::rename(nuevo, ruta)
}
const CARPETA: &str = "GTT RECORDING";
const CARPETA_ANTIGUA: &str = "GrabadorClips"; // nombre anterior del programa

/// Teclas que se pueden elegir para guardar un clip.
pub const TECLAS: &[(&str, u32)] = &[
    ("F1", 0x70), ("F2", 0x71), ("F3", 0x72), ("F4", 0x73), ("F5", 0x74), ("F6", 0x75), ("F7", 0x76), ("F8", 0x77),
    ("F9", 0x78), ("F10", 0x79), ("F11", 0x7A), ("Insert", 0x2D), ("Supr", 0x2E), ("Inicio", 0x24), ("Fin", 0x23),
    ("Re Pág", 0x21), ("Av Pág", 0x22), ("Pausa", 0x13), ("Num 0", 0x60), ("Num 1", 0x61), ("Num 2", 0x62),
    ("Num 3", 0x63), ("Num 4", 0x64), ("Num 5", 0x65), ("Num 6", 0x66), ("Num 7", 0x67), ("Num 8", 0x68), ("Num 9", 0x69),
];

pub fn nombre(tecla: u32) -> &'static str {
    TECLAS.iter().find(|t| t.1 == tecla).map_or("?", |t| t.0)
}

impl Config {
    pub fn cargar() -> Self {
        let mut c: Config =
            std::fs::read(ruta("config.json")).or_else(|_| std::fs::read(en_appdata(CARPETA_ANTIGUA, "config.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        c.segundos = c.segundos.clamp(DURACION_MIN, DURACION_MAX);
        c.fps = if c.fps == 30 { 30 } else { 60 };
        c.mbps = c.mbps.clamp(4, 60);
        c.vol_mic = c.vol_mic.clamp(0.0, 2.0);
        c.vol_pc = c.vol_pc.clamp(0.0, 2.0);
        c
    }
    pub fn guardar(&self) -> std::io::Result<()> {
        escribir(&ruta("config.json"), &serde_json::to_vec_pretty(self)?)
    }
    /// ¿Se graban la voz y el sonido del PC? Entonces se guardan también en pistas separadas.
    pub fn separar(&self) -> bool {
        self.grabar_pc && self.mic != SIN_MIC
    }
    pub fn nombre_tecla(&self) -> String {
        let mut s = String::new();
        for (on, n) in [(self.ctrl, "Ctrl + "), (self.alt, "Alt + "), (self.shift, "Shift + ")] {
            if on {
                s += n;
            }
        }
        s + nombre(self.tecla)
    }
}
