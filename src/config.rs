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
    pub libre_ctrl: bool,
    pub libre_alt: bool,
    pub libre_shift: bool,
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
            tecla: Atajo::CLIP.tecla,
            ctrl: false,
            alt: false,
            shift: false,
            tecla_libre: Atajo::GRABAR.tecla,
            libre_ctrl: false,
            libre_alt: false,
            libre_shift: false,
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

/// Teclas que se pueden elegir para los atajos.
pub const TECLAS: &[(&str, u32)] = &[
    ("F1", 0x70), ("F2", 0x71), ("F3", 0x72), ("F4", 0x73), ("F5", 0x74), ("F6", 0x75), ("F7", 0x76), ("F8", 0x77),
    ("F9", 0x78), ("F10", 0x79), ("F11", 0x7A), ("Insert", 0x2D), ("Supr", 0x2E), ("Inicio", 0x24), ("Fin", 0x23),
    ("Re Pág", 0x21), ("Av Pág", 0x22), ("Pausa", 0x13), ("Num 0", 0x60), ("Num 1", 0x61), ("Num 2", 0x62),
    ("Num 3", 0x63), ("Num 4", 0x64), ("Num 5", 0x65), ("Num 6", 0x66), ("Num 7", 0x67), ("Num 8", 0x68), ("Num 9", 0x69),
    // Teclas de más que tienen algunos teclados y ratones de juego.
    ("F13", 0x7C), ("F14", 0x7D), ("F15", 0x7E), ("F16", 0x7F), ("F17", 0x80), ("F18", 0x81),
    ("F19", 0x82), ("F20", 0x83), ("F21", 0x84), ("F22", 0x85), ("F23", 0x86), ("F24", 0x87),
    // Estas solo valen junto con Ctrl o Alt, y F12 nunca (ver «problema»).
    ("F12", F12), ("0", 0x30), ("1", 0x31), ("2", 0x32), ("3", 0x33), ("4", 0x34), ("5", 0x35), ("6", 0x36), ("7", 0x37),
    ("8", 0x38), ("9", 0x39), ("A", 0x41), ("B", 0x42), ("C", 0x43), ("D", 0x44), ("E", 0x45), ("F", 0x46), ("G", 0x47),
    ("H", 0x48), ("I", 0x49), ("J", 0x4A), ("K", 0x4B), ("L", 0x4C), ("M", 0x4D), ("N", 0x4E), ("O", 0x4F), ("P", 0x50),
    ("Q", 0x51), ("R", 0x52), ("S", 0x53), ("T", 0x54), ("U", 0x55), ("V", 0x56), ("W", 0x57), ("X", 0x58), ("Y", 0x59), ("Z", 0x5A),
];
const F4: u32 = 0x73;
const F12: u32 = 0x7B;

/// Una tecla, sola o con Ctrl, Alt y Shift. Con la tecla 0 no hay atajo.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Atajo {
    pub tecla: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl std::fmt::Display for Atajo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if *self == Self::NINGUNO {
            return f.write_str("Sin atajo");
        }
        for (on, n) in [(self.ctrl, "Ctrl + "), (self.alt, "Alt + "), (self.shift, "Shift + ")] {
            if on {
                f.write_str(n)?;
            }
        }
        f.write_str(TECLAS.iter().find(|t| t.1 == self.tecla).map_or("?", |t| t.0))
    }
}

impl Atajo {
    pub const CLIP: Atajo = Atajo { tecla: 0x78, ctrl: false, alt: false, shift: false }; // F9
    pub const GRABAR: Atajo = Atajo { tecla: 0x79, ctrl: false, alt: false, shift: false }; // F10
    pub const NINGUNO: Atajo = Atajo { tecla: 0, ctrl: false, alt: false, shift: false };
    /// Suprimir, sin nada más: al elegir un atajo sirve para quitarlo.
    pub const SUPR: Atajo = Atajo { tecla: 0x2E, ctrl: false, alt: false, shift: false };

    /// El atajo con un texto delante, o nada si no hay atajo.
    pub fn tras(&self, antes: &str) -> String {
        if *self == Self::NINGUNO { String::new() } else { format!("{antes}{self}") }
    }

    /// Por qué no se puede usar, si no se puede. El atajo se queda con la tecla en todo Windows,
    /// así que no puede ser una que haga falta para escribir, copiar o cerrar.
    pub fn problema(&self) -> Option<String> {
        let escribe = matches!(self.tecla, 0x30..=0x39 | 0x41..=0x5A);
        let solo_ctrl = self.ctrl && !self.alt && !self.shift;
        if self.tecla == F12 {
            Some("Windows se reserva F12. Elige otra tecla.".into())
        } else if escribe && !self.ctrl && !self.alt {
            Some(format!("{self} sirve para escribir. Púlsala junto con Ctrl o Alt."))
        } else if (solo_ctrl && b"ACVXZ".contains(&(self.tecla as u8))) || (self.alt && self.tecla == F4) {
            Some(format!("{self} ya sirve para otra cosa en Windows. Elige otro atajo."))
        } else {
            None
        }
    }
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
    pub fn atajo_clip(&self) -> Atajo {
        Atajo { tecla: self.tecla, ctrl: self.ctrl, alt: self.alt, shift: self.shift }
    }
    pub fn atajo_grabar(&self) -> Atajo {
        Atajo { tecla: self.tecla_libre, ctrl: self.libre_ctrl, alt: self.libre_alt, shift: self.libre_shift }
    }
    pub fn poner_atajo_clip(&mut self, a: Atajo) {
        (self.tecla, self.ctrl, self.alt, self.shift) = (a.tecla, a.ctrl, a.alt, a.shift);
    }
    pub fn poner_atajo_grabar(&mut self, a: Atajo) {
        (self.tecla_libre, self.libre_ctrl, self.libre_alt, self.libre_shift) = (a.tecla, a.ctrl, a.alt, a.shift);
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn atajo(tecla: u32, ctrl: bool, alt: bool, shift: bool) -> Atajo {
        Atajo { tecla, ctrl, alt, shift }
    }

    #[test]
    fn atajos_permitidos() {
        let (c, k) = (0x43, 0x4B);
        for a in [atajo(0x78, false, false, false), atajo(0x60, false, false, false), atajo(k, true, false, false), atajo(c, true, false, true)] {
            assert_eq!(a.problema(), None, "{a}");
        }
        for a in [atajo(k, false, false, false), atajo(k, false, false, true), atajo(c, true, false, false), atajo(F4, false, true, false), atajo(F12, true, false, false)] {
            assert!(a.problema().is_some(), "{a}");
        }
        assert_eq!((Atajo::NINGUNO.problema(), Atajo::NINGUNO.to_string(), Atajo::NINGUNO.tras("  ")), (None, "Sin atajo".into(), String::new()));
        assert_eq!(Atajo::CLIP.tras("  "), "  F9");
        assert_eq!(atajo(k, true, true, true).to_string(), "Ctrl + Alt + Shift + K");
    }

    /// Los ajustes guardados antes de la 1.1.1 no tienen Ctrl, Alt ni Shift para grabar.
    #[test]
    fn ajustes_antiguos() {
        let mut c: Config = serde_json::from_str(r#"{"tecla":119,"ctrl":true,"tecla_libre":118}"#).unwrap();
        assert_eq!((c.atajo_clip().to_string(), c.atajo_grabar().to_string()), ("Ctrl + F8".into(), "F7".into()));
        c.poner_atajo_grabar(atajo(0x4B, false, true, false));
        let c: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!((c.atajo_clip().to_string(), c.atajo_grabar().to_string()), ("Ctrl + F8".into(), "Alt + K".into()));
    }
}
