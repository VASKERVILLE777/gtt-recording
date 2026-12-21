//! Actualización automática: al abrir se mira en GitHub si hay una versión más nueva y,
//! si la persona acepta, se descarga el .exe nuevo, se pone en lugar del actual y se reinicia.
use crate::motor::bloquear;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

const ULTIMA: &str = "https://api.github.com/repos/VASKERVILLE777/gtt-recording/releases/latest";
pub const PAGINA: &str = "https://github.com/VASKERVILLE777/gtt-recording/releases/latest";
pub const ACTUAL: &str = env!("CARGO_PKG_VERSION");

/// Se pone a `true` cuando el .exe nuevo ya está en su sitio: al cerrar la ventana se abre otra vez.
pub static REINICIAR: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct Nueva {
    pub version: String,
    pub notas: String,
    url: String,
    tam: u64,
}

#[derive(Clone, Default)]
pub enum Fase {
    #[default]
    Nada,
    Hay(Nueva),
    Bajando { version: String, hecho: u64, total: u64 },
    Lista,
    Error(String),
}

pub type Compartido = Arc<Mutex<Fase>>;

/// Empieza a buscar en segundo plano; la ventana mira el resultado en cada fotograma.
pub fn buscar() -> Compartido {
    let fase: Compartido = Default::default();
    let f = fase.clone();
    std::thread::spawn(move || {
        limpiar_restos();
        // Si no hay internet o GitHub falla, simplemente no se avisa de nada.
        if let Ok(Some(n)) = ultima() {
            *bloquear(&f) = Fase::Hay(n);
        }
    });
    fase
}

/// Descarga la versión nueva y la deja en lugar del .exe actual.
pub fn instalar(fase: &Compartido, n: Nueva) {
    *bloquear(fase) = Fase::Bajando { version: n.version.clone(), hecho: 0, total: n.tam };
    let f = fase.clone();
    std::thread::spawn(move || {
        let r = descargar_y_cambiar(&f, &n);
        *bloquear(&f) = match r {
            Ok(()) => {
                REINICIAR.store(true, Relaxed);
                Fase::Lista
            }
            Err(e) => Fase::Error(e),
        };
    });
}

/// Abre el .exe (ya el nuevo) cuando esta ventana termina de cerrarse.
pub fn relanzar() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--actualizado").spawn();
    }
}

fn ultima() -> Result<Option<Nueva>, String> {
    let datos = pedir(ULTIMA, &mut |_, _| {})?;
    let j: serde_json::Value = serde_json::from_slice(&datos).map_err(|e| e.to_string())?;
    let etiqueta = j["tag_name"].as_str().unwrap_or_default();
    if !es_mas_nueva(etiqueta, ACTUAL) {
        return Ok(None);
    }
    let exe = j["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.to_lowercase().ends_with(".exe")));
    let Some(a) = exe else { return Ok(None) };
    Ok(Some(Nueva {
        version: etiqueta.trim_start_matches(['v', 'V']).to_string(),
        notas: j["body"].as_str().unwrap_or_default().trim().to_string(),
        url: a["browser_download_url"].as_str().unwrap_or_default().to_string(),
        tam: a["size"].as_u64().unwrap_or(0),
    }))
}

/// "v1.0.10" es más nueva que "1.0.9": se comparan los números uno a uno.
fn es_mas_nueva(etiqueta: &str, actual: &str) -> bool {
    let partes = |t: &str| -> Vec<u64> { t.trim().trim_start_matches(['v', 'V']).split('.').map(|x| x.parse().unwrap_or(0)).collect() };
    let (a, b) = (partes(etiqueta), partes(actual));
    !etiqueta.is_empty() && a > b
}

fn con_extension(exe: &Path, ext: &str) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(ext);
    s.into()
}

/// Borra el .exe viejo de la actualización anterior (puede tardar en soltarse si aún se está cerrando).
fn limpiar_restos() {
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = std::fs::remove_file(con_extension(&exe, ".nuevo"));
    let viejo = con_extension(&exe, ".viejo");
    for _ in 0..30 {
        if !viejo.exists() || std::fs::remove_file(&viejo).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn descargar_y_cambiar(fase: &Compartido, n: &Nueva) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let nuevo = con_extension(&exe, ".nuevo");
    let viejo = con_extension(&exe, ".viejo");
    let datos = pedir(&n.url, &mut |hecho, total| {
        if let Fase::Bajando { hecho: h, total: t, .. } = &mut *bloquear(fase) {
            *h = hecho;
            if total > 0 {
                *t = total;
            }
        }
    })?;
    // Un .exe de Windows empieza por «MZ»; si llega otra cosa (una página de error) no se instala.
    if !datos.starts_with(b"MZ") || (n.tam > 0 && datos.len() as u64 != n.tam) {
        return Err("La descarga llegó incompleta. Prueba otra vez más tarde.".into());
    }
    let sin_permiso = |e: std::io::Error| format!("No se pudo guardar en la carpeta del programa ({e}).");
    std::fs::File::create(&nuevo).and_then(|mut f| f.write_all(&datos)).map_err(sin_permiso)?;
    // Windows deja renombrar un .exe que está abierto (pero no borrarlo).
    let _ = std::fs::remove_file(&viejo);
    if let Err(e) = std::fs::rename(&exe, &viejo) {
        let _ = std::fs::remove_file(&nuevo);
        return Err(sin_permiso(e));
    }
    if let Err(e) = std::fs::rename(&nuevo, &exe) {
        let _ = std::fs::rename(&viejo, &exe);
        let _ = std::fs::remove_file(&nuevo);
        return Err(sin_permiso(e));
    }
    Ok(())
}

/// Cierra el identificador de WinHTTP al salir de la función, pase lo que pase.
struct Asa(*mut core::ffi::c_void);
impl Drop for Asa {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// GET por HTTPS con WinHTTP (viene con Windows: no hace falta ninguna librería extra).
/// Sigue las redirecciones solo (GitHub manda las descargas a otro servidor).
fn pedir(url: &str, avance: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>, String> {
    let sin_red = |e: windows::core::Error| format!("Sin conexión con GitHub ({}).", e.message());
    let resto = url.strip_prefix("https://").ok_or("Dirección no válida")?;
    let (servidor, ruta) = resto.split_at(resto.find('/').unwrap_or(resto.len()));
    let ruta = if ruta.is_empty() { "/" } else { ruta };
    unsafe {
        let agente = HSTRING::from(format!("GTT-RECORDING/{ACTUAL}"));
        let sesion = Asa(WinHttpOpen(&agente, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if sesion.0.is_null() {
            return Err(sin_red(windows::core::Error::from_thread()));
        }
        // Resolver, conectar, enviar, recibir (ms): si algo se cuelga, se deja de esperar.
        let _ = WinHttpSetTimeouts(sesion.0, 10_000, 10_000, 15_000, 30_000);
        let conexion = Asa(WinHttpConnect(sesion.0, &HSTRING::from(servidor), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if conexion.0.is_null() {
            return Err(sin_red(windows::core::Error::from_thread()));
        }
        let pedido = Asa(WinHttpOpenRequest(conexion.0, w!("GET"), &HSTRING::from(ruta), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if pedido.0.is_null() {
            return Err(sin_red(windows::core::Error::from_thread()));
        }
        let cabeceras: Vec<u16> = "Accept: application/vnd.github+json, application/octet-stream\r\n".encode_utf16().collect();
        WinHttpSendRequest(pedido.0, Some(&cabeceras), None, 0, 0, 0).map_err(sin_red)?;
        WinHttpReceiveResponse(pedido.0, std::ptr::null_mut()).map_err(sin_red)?;
        let numero = |que: u32| -> u64 {
            let (mut v, mut tam) = (0u32, 4u32);
            let ok = WinHttpQueryHeaders(pedido.0, que | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut v as *mut u32 as _), &mut tam, std::ptr::null_mut());
            if ok.is_ok() { v as u64 } else { 0 }
        };
        let estado = numero(WINHTTP_QUERY_STATUS_CODE);
        if estado != 200 {
            return Err(format!("GitHub respondió {estado}."));
        }
        let total = numero(WINHTTP_QUERY_CONTENT_LENGTH);
        let mut datos = Vec::with_capacity(total as usize);
        let mut trozo = vec![0u8; 64 * 1024];
        loop {
            let mut leido = 0u32;
            WinHttpReadData(pedido.0, trozo.as_mut_ptr() as _, trozo.len() as u32, &mut leido).map_err(sin_red)?;
            if leido == 0 {
                break;
            }
            datos.extend_from_slice(&trozo[..leido as usize]);
            avance(datos.len() as u64, total);
        }
        Ok(datos)
    }
}

#[cfg(test)]
mod pruebas {
    use super::es_mas_nueva;

    #[test]
    fn compara_versiones() {
        assert!(es_mas_nueva("v1.0.10", "1.0.9"));
        assert!(es_mas_nueva("1.1.0", "1.0.9"));
        assert!(!es_mas_nueva("v1.0.9", "1.0.9"));
        assert!(!es_mas_nueva("v1.0.8", "1.0.9"));
        assert!(!es_mas_nueva("", "1.0.9"));
    }
}
