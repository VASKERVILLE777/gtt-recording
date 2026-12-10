//! Junta lo que hay en memoria y lo escribe como un archivo MP4.
use crate::motor::{Estado, Formato, Fuente, HZ, Paquete, SEG, Trozo, bloquear};
use crate::sistema::{fecha_hora, iniciar_com};
use crate::video::tipo_video;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{GUID, HSTRING, Result};

/// Guarda un clip sin detener la grabación. Si ya se está guardando uno, no hace nada.
pub fn lanzar(est: &Arc<Estado>) {
    if est.guardando.swap(true, Relaxed) {
        return;
    }
    let est = est.clone();
    std::thread::spawn(move || {
        iniciar_com();
        match guardar(&est) {
            Ok((_, s)) => est.avisar(format!("Clip guardado ({})", duracion(s.round() as u32))),
            Err(e) => est.avisar(format!("No se pudo guardar el clip: {e}")),
        }
        est.guardando.store(false, Relaxed);
    });
}

pub fn duracion(s: u32) -> String {
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{}:{:02} min", s / 60, s % 60),
        _ => format!("{}:{:02}:{:02} h", s / 3600, s / 60 % 60, s % 60),
    }
}

/// Crea la carpeta si hace falta y devuelve un nombre que no exista todavía.
pub fn nombre_libre(carpeta: &Path, tipo: &str) -> std::result::Result<PathBuf, String> {
    std::fs::create_dir_all(carpeta).map_err(|e| format!("no puedo usar la carpeta: {e}"))?;
    let base = format!("{tipo} {}", fecha_hora());
    let mut destino = carpeta.join(format!("{base}.mp4"));
    let mut n = 2;
    while destino.exists() {
        destino = carpeta.join(format!("{base} ({n}).mp4"));
        n += 1;
    }
    Ok(destino)
}

pub fn guardar(est: &Estado) -> std::result::Result<(PathBuf, f32), String> {
    let cfg = est.config();
    let (f, video) = {
        let v = bloquear(&est.video);
        let Some(fin) = v.paquetes.back().map(|p| p.t + p.dur) else {
            return Err("todavía no hay nada grabado".into());
        };
        let limite = fin - cfg.segundos as i64 * SEG;
        let claves = || v.paquetes.iter().enumerate().filter(|(_, p)| p.clave);
        let Some(i) = claves().take_while(|(_, p)| p.t <= limite).last().or_else(|| claves().next()).map(|x| x.0) else {
            return Err("todavía no hay nada grabado".into());
        };
        (v.formato, v.paquetes.iter().skip(i).cloned().collect::<Vec<Paquete>>())
    };
    let (ini, fin) = (video[0].t, video.last().map_or(0, |p| p.t + p.dur));
    let segundos = (fin - ini) as f32 / SEG as f32;
    if segundos < 1.0 {
        return Err("espera un momento, acaba de empezar a grabar".into());
    }
    // El audio llega unas centésimas después que la imagen.
    std::thread::sleep(Duration::from_millis(150));
    let copiar = |f: &Fuente| -> Vec<Trozo> {
        bloquear(&f.anillo).trozos.iter().filter(|t| t.t > ini - SEG && t.t < fin).cloned().collect()
    };
    let audio = mezclar(&[(copiar(&est.mic), cfg.vol_mic), (copiar(&est.pc), cfg.vol_pc)], ini, fin);

    let destino = nombre_libre(&cfg.carpeta, "Clip")?;
    // Se escribe con otro nombre y se renombra al final: nunca queda un clip a medias.
    let temporal = destino.with_extension("guardando.mp4");
    if let Err(e) = escribir(&temporal, &f, &video, &audio) {
        let _ = std::fs::remove_file(&temporal);
        return Err(e.message());
    }
    std::fs::rename(&temporal, &destino).map_err(|e| e.to_string())?;
    Ok((destino, segundos))
}

/// Coloca cada fuente en su instante exacto y las suma en una sola pista estéreo.
fn mezclar(fuentes: &[(Vec<Trozo>, f32)], ini: i64, fin: i64) -> Vec<i16> {
    let muestras = |t: i64| (t as i128 * HZ as i128 / SEG as i128) as i64;
    let total = muestras(fin - ini);
    let mut m = vec![0f32; total as usize * 2];
    for (trozos, vol) in fuentes {
        let mut sigue: Option<i64> = None;
        for t in trozos {
            let pos = muestras(t.t - ini);
            // Trozos seguidos se pegan sin huecos; solo se recoloca si hubo un corte real (>20 ms).
            let pos = match sigue {
                Some(s) if (s - pos).abs() < HZ / 50 => s,
                _ => pos,
            };
            let n = t.datos.len() as i64 / 2;
            sigue = Some(pos + n);
            let (a, b) = (pos.clamp(0, total), (pos + n).clamp(0, total));
            if a >= b {
                continue;
            }
            let o = ((a - pos) * 2) as usize;
            for (d, s) in m[a as usize * 2..b as usize * 2].iter_mut().zip(&t.datos[o..]) {
                *d += *s as f32 / 32768.0 * vol;
            }
        }
    }
    // Si la suma se pasa, se baja TODO el clip por igual hasta -1 dB: nunca satura ni comprime la voz.
    let pico = m.iter().fold(0f32, |a, x| a.max(x.abs()));
    let g = if pico > 0.891 { 0.891 / pico } else { 1.0 };
    m.iter().map(|x| (x * g * 32767.0).round() as i16).collect()
}

/// Cabecera SPS+PPS que los reproductores necesitan para abrir el vídeo.
fn cabecera(d: &[u8]) -> Vec<u8> {
    let mut inicios = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i..i + 3] == [0, 0, 1] {
            inicios.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut r = Vec::new();
    for (k, &a) in inicios.iter().enumerate() {
        let mut b = inicios.get(k + 1).map_or(d.len(), |x| x - 3);
        while b > a && d[b - 1] == 0 {
            b -= 1;
        }
        if a < b && matches!(d[a] & 31, 7 | 8) {
            r.extend([0, 0, 0, 1]);
            r.extend(&d[a..b]);
        }
    }
    r
}

fn muestra(datos: &[u8], t: i64, dur: i64) -> Result<IMFSample> {
    unsafe {
        let b = MFCreateMemoryBuffer(datos.len() as u32)?;
        let mut p = std::ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(datos.as_ptr(), p, datos.len());
        b.Unlock()?;
        b.SetCurrentLength(datos.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(t)?;
        s.SetSampleDuration(dur)?;
        Ok(s)
    }
}

pub fn tipo_audio(subtipo: &GUID, bytes_seg: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtipo)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, HZ as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_seg)?;
        if *subtipo == MFAudioFormat_PCM {
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        }
        Ok(t)
    }
}

fn escribir(ruta: &Path, f: &Formato, video: &[Paquete], audio: &[i16]) -> Result<()> {
    let w = Escritor::abrir(ruta, f, &video[0])?;
    let bloque = HZ as usize / 5; // 0,2 s
    let mut v = video.iter().peekable();
    for (i, a) in audio.chunks(bloque * 2).enumerate() {
        let t = i as i64 * SEG / 5;
        while let Some(p) = v.next_if(|p| p.t - video[0].t <= t) {
            w.video(p)?;
        }
        w.audio(a, (i * bloque) as i64)?;
    }
    for p in v {
        w.video(p)?;
    }
    w.terminar()
}

/// Archivo MP4 abierto, con una pista de vídeo y otra de audio.
pub struct Escritor {
    w: IMFSinkWriter,
    pista_video: u32,
    pista_audio: u32,
    ini: i64,
}
impl Escritor {
    /// `primero` es el fotograma clave con el que empieza el vídeo.
    pub fn abrir(ruta: &Path, f: &Formato, primero: &Paquete) -> Result<Self> {
        unsafe {
            let mut at = None;
            MFCreateAttributes(&mut at, 1)?;
            if let Some(a) = &at {
                a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            }
            let w = MFCreateSinkWriterFromURL(&HSTRING::from(ruta.as_os_str()), None, at.as_ref())?;
            // El vídeo ya está comprimido: se copia tal cual, sin perder calidad.
            let tv = tipo_video(&MFVideoFormat_H264, f)?;
            let cab = cabecera(&primero.datos);
            if !cab.is_empty() {
                tv.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &cab)?;
            }
            let pista_video = w.AddStream(&tv)?;
            w.SetInputMediaType(pista_video, &tv, None)?;
            let pista_audio = w.AddStream(&tipo_audio(&MFAudioFormat_AAC, 24_000)?)?;
            w.SetInputMediaType(pista_audio, &tipo_audio(&MFAudioFormat_PCM, HZ as u32 * 4)?, None)?;
            w.BeginWriting()?;
            Ok(Self { w, pista_video, pista_audio, ini: primero.t })
        }
    }
    pub fn video(&self, p: &Paquete) -> Result<()> {
        unsafe {
            let m = muestra(&p.datos, p.t - self.ini, p.dur)?;
            m.SetUINT32(&MFSampleExtension_CleanPoint, p.clave as u32)?;
            self.w.WriteSample(self.pista_video, &m)
        }
    }
    /// `desde`: número de la primera muestra, contando desde el principio del vídeo.
    pub fn audio(&self, a: &[i16], desde: i64) -> Result<()> {
        unsafe {
            let bytes = std::slice::from_raw_parts(a.as_ptr() as *const u8, size_of_val(a));
            let (t, fin) = (desde * SEG / HZ, (desde + a.len() as i64 / 2) * SEG / HZ);
            self.w.WriteSample(self.pista_audio, &muestra(bytes, t, fin - t)?)
        }
    }
    pub fn terminar(self) -> Result<()> {
        unsafe { self.w.Finalize() }
    }
}
