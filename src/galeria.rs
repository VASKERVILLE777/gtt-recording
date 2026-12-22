//! Lee la carpeta de clips en segundo plano: miniatura, fecha, duración y tamaño de cada uno.
use crate::motor::{Estado, SEG, bloquear};
use eframe::egui::ColorImage;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_Media_Duration;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Interface, Result};

pub struct Clip {
    pub ruta: PathBuf,
    pub titulo: String,
    pub detalle: String,
    pub imagen: Option<ColorImage>,
    pub bytes: u64,
    fecha: SystemTime,
    intentos: u32,
}

/// Clips de la carpeta, del más nuevo al más antiguo.
pub type Lista = Arc<Mutex<Vec<Arc<Clip>>>>;

pub fn arrancar(est: Arc<Estado>) -> Lista {
    let lista = Lista::default();
    let l = lista.clone();
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        while !est.salir.load(Relaxed) {
            revisar(&est, &l);
            std::thread::sleep(Duration::from_millis(700));
        }
    });
    lista
}

fn revisar(est: &Estado, lista: &Lista) {
    let mut archivos = clips_en(&est.config().carpeta);
    archivos.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));

    let antes = bloquear(lista).clone();
    let mut nueva = Vec::with_capacity(archivos.len());
    for (i, (ruta, fecha, bytes)) in archivos.iter().enumerate() {
        if est.salir.load(Relaxed) {
            return;
        }
        let previo = antes.iter().find(|c| c.ruta == *ruta && c.fecha == *fecha);
        // Windows puede tardar en crear la miniatura de un clip recién guardado: se reintenta.
        if let Some(c) = previo
            && (c.imagen.is_some() || c.intentos >= 5)
        {
            nueva.push(c.clone());
            continue;
        }
        nueva.push(Arc::new(leer(ruta, *fecha, *bytes, previo.map_or(0, |c| c.intentos) + 1)));
        // Se van mostrando según se leen, sin esperar a toda la carpeta.
        let resto = archivos[i + 1..].iter().filter_map(|a| antes.iter().find(|c| c.ruta == a.0).cloned());
        let parcial = nueva.iter().cloned().chain(resto).collect();
        *bloquear(lista) = parcial;
    }
    *bloquear(lista) = nueva;
}

fn leer(ruta: &Path, fecha: SystemTime, bytes: u64, intentos: u32) -> Clip {
    let nombre = ruta.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let item: Option<IShellItem2> = unsafe { SHCreateItemFromParsingName(&HSTRING::from(ruta.as_os_str()), None) }.ok();
    let dur = item.as_ref().and_then(|i| unsafe { i.GetUInt64(&PKEY_Media_Duration) }.ok());
    let megas = format!("{:.0} MB", (bytes as f64 / 1_048_576.0).max(1.0));
    let tipo = match () {
        _ if nombre.starts_with("Grabación ") => "Grabación · ",
        _ if nombre.starts_with("Editado ") => "Editado · ",
        _ => "",
    };
    Clip {
        ruta: ruta.to_path_buf(),
        titulo: titulo(&nombre),
        detalle: match dur {
            Some(d) => format!("{tipo}{} · {megas}", crate::guardar::duracion((d as f64 / SEG as f64).round() as u32)),
            None => format!("{tipo}{megas}"),
        },
        imagen: item.and_then(|i| miniatura(&i).ok().flatten()),
        bytes,
        fecha,
        intentos,
    }
}

/// «23,4 GB»
pub fn tam_texto(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb < 1000.0 { format!("{mb:.0} MB") } else { format!("{:.1} GB", mb / 1024.0).replace('.', ",") }
}

/// ¿Pasan del límite que se eligió en los ajustes?
pub fn demasiado(bytes: u64, aviso_gb: u32) -> bool {
    aviso_gb > 0 && bytes > (aviso_gb as u64) << 30
}

/// Tras guardar algo: si los clips ya ocupan demasiado, avisa junto al reloj (una vez por sesión).
pub fn avisar_espacio(est: &Estado) {
    static HECHO: AtomicBool = AtomicBool::new(false);
    let c = est.config();
    let bytes = clips_en(&c.carpeta).iter().map(|a| a.2).sum();
    if demasiado(bytes, c.aviso_gb) && !HECHO.swap(true, Relaxed) {
        crate::bandeja::globo("Tus clips ocupan mucho", &format!("Ya son {}. Abre GTT para borrar los que no quieras.", tam_texto(bytes)));
    }
}

/// Vídeos terminados de la carpeta: ruta, fecha y tamaño.
fn clips_en(carpeta: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    std::fs::read_dir(carpeta)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.ends_with(".mp4") && !n.ends_with(".guardando.mp4")
        })
        .filter_map(|e| e.metadata().ok().and_then(|m| Some((e.path(), m.modified().ok()?, m.len()))))
        .collect()
}

/// «Clip 2026-12-10 01-27-43» → «10/12/2026 · 01:27». Si lo renombraste, deja tu nombre.
fn titulo(nombre: &str) -> String {
    let Some(r) = ["Clip ", "Grabación ", "Editado "].iter().find_map(|p| nombre.strip_prefix(p)) else {
        return nombre.into();
    };
    let n: Vec<&str> = r.split([' ', '-']).take(6).collect();
    match n[..] {
        [a, m, d, h, min, s] if [a, m, d, h, min, s].iter().all(|x| x.bytes().all(|b| b.is_ascii_digit())) => {
            format!("{d}/{m}/{a} · {h}:{min}")
        }
        _ => nombre.into(),
    }
}

fn miniatura(item: &IShellItem2) -> Result<Option<ColorImage>> {
    unsafe {
        let f: IShellItemImageFactory = item.cast()?;
        let hb = f.GetImage(SIZE { cx: 400, cy: 400 }, SIIGBF_THUMBNAILONLY)?;
        let mut b = BITMAP::default();
        GetObjectW(hb.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _));
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut d = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lineas = GetDIBits(dc, hb, 0, h as u32, Some(d.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(hb.into());
        if lineas == 0 || d.is_empty() {
            return Ok(None);
        }
        for p in d.chunks_exact_mut(4) {
            p.swap(0, 2); // BGR → RGB
            p[3] = 255;
        }
        Ok(Some(ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &d)))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn tamanos() {
        assert_eq!(tam_texto(300 << 20), "300 MB");
        assert_eq!(tam_texto(24_000 << 20), "23,4 GB");
        assert!(demasiado(11 << 30, 10) && !demasiado(9 << 30, 10) && !demasiado(1 << 50, 0));
    }
    #[test]
    fn titulos() {
        assert_eq!(titulo("Clip 2026-12-10 01-27-43"), "10/12/2026 · 01:27");
        assert_eq!(titulo("Clip 2026-12-10 01-27-43 (2)"), "10/12/2026 · 01:27");
        assert_eq!(titulo("Clip de la caída"), "Clip de la caída");
        assert_eq!(titulo("Grabación 2026-12-10 09-05-00"), "10/12/2026 · 09:05");
        assert_eq!(titulo("Mi jugada"), "Mi jugada");
    }
}
