//! Juego y favorito de cada clip. Se guardan en %APPDATA%\GTT RECORDING\clips.json, sin tocar los vídeos.
use crate::config;
use crate::motor::bloquear;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Etiqueta {
    pub juego: String, // vacío = no se sabe
    pub favorito: bool,
}

/// Por nombre de archivo: si mueves la carpeta de los clips a otro sitio, se conservan.
type Todas = BTreeMap<String, Etiqueta>;
static TODAS: Mutex<Option<Todas>> = Mutex::new(None);

fn cargar() -> Todas {
    let r = config::ruta("clips.json");
    let Ok(b) = std::fs::read(&r) else { return Todas::new() };
    serde_json::from_slice(&b).unwrap_or_else(|_| {
        // Dañado: se aparta en vez de escribir encima.
        let _ = std::fs::rename(&r, r.with_extension("danado.json"));
        Todas::new()
    })
}

fn clave(ruta: &Path) -> String {
    ruta.file_name().unwrap_or_default().to_string_lossy().to_string()
}

pub fn de(ruta: &Path) -> Etiqueta {
    bloquear(&TODAS).get_or_insert_with(cargar).get(&clave(ruta)).cloned().unwrap_or_default()
}

fn cambiar(rutas: &[PathBuf], f: impl Fn(&mut Etiqueta)) {
    let mut t = bloquear(&TODAS);
    let t = t.get_or_insert_with(cargar);
    let mut cambios = false;
    for r in rutas {
        let e = t.entry(clave(r)).or_default();
        let antes = e.clone();
        f(e);
        cambios |= *e != antes;
    }
    t.retain(|_, e| *e != Etiqueta::default());
    if cambios && let Ok(b) = serde_json::to_vec_pretty(t) {
        let _ = config::escribir(&config::ruta("clips.json"), &b);
    }
}

pub fn poner_juego(rutas: &[PathBuf], juego: &str) {
    cambiar(rutas, |e| e.juego = juego.trim().to_string());
}

pub fn poner_favorito(rutas: &[PathBuf], si: bool) {
    cambiar(rutas, |e| e.favorito = si);
}
