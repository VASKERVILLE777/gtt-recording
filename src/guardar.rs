//! Junta lo que hay en memoria y lo escribe como un archivo MP4.
use crate::motor::{Estado, Formato, Fuente, HZ, Paquete, SEG, Trozo, bloquear};
use crate::mp4::{self, Mp4};
use crate::reproductor::con_bytes;
use crate::sistema::{fecha_hora, iniciar_com};
use crate::video::error;
use crate::{etiquetas, galeria, juego};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{GUID, Result};

/// Guarda un clip sin detener la grabación. Si ya se está guardando uno, no hace nada.
pub fn lanzar(est: &Arc<Estado>) {
    if est.guardando.swap(true, Relaxed) {
        return;
    }
    let est = est.clone();
    std::thread::spawn(move || {
        iniciar_com();
        match guardar(&est) {
            Ok((_, s)) => {
                est.avisar(format!("Clip guardado ({})", duracion(s.round() as u32)));
                galeria::avisar_espacio(&est);
            }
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
    let total = muestras(fin - ini);
    let copiar = |f: &Fuente| -> Vec<i16> {
        let t: Vec<Trozo> = bloquear(&f.anillo).trozos.iter().filter(|t| t.t > ini - SEG && t.t < fin).cloned().collect();
        colocar(&t, ini, total)
    };
    let (voz, juego) = (copiar(&est.mic), copiar(&est.pc));
    let sonido = comprimir(&juego, &voz, cfg.vol_pc, cfg.vol_mic, cfg.separar()).map_err(|e| e.message())?;

    let destino = nombre_libre(&cfg.carpeta, "Clip")?;
    // Se escribe con otro nombre y se renombra al final: nunca queda un clip a medias.
    let temporal = destino.with_extension("guardando.mp4");
    if let Err(e) = escribir(&temporal, &f, &video, &sonido) {
        let _ = std::fs::remove_file(&temporal);
        return Err(e.to_string());
    }
    if let Some(j) = juego::entre(est, ini, fin) {
        etiquetas::poner_juego(std::slice::from_ref(&destino), &j);
    }
    std::fs::rename(&temporal, &destino).map_err(|e| e.to_string())?;
    Ok((destino, segundos))
}

fn muestras(t: i64) -> i64 {
    (t as i128 * HZ as i128 / SEG as i128) as i64
}

/// Coloca los trozos de una fuente en su instante exacto, en una pista estéreo de `total` muestras.
fn colocar(trozos: &[Trozo], ini: i64, total: i64) -> Vec<i16> {
    let mut m = vec![0i16; total as usize * 2];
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
        if a < b {
            let o = (a - pos) as usize * 2;
            m[a as usize * 2..b as usize * 2].copy_from_slice(&t.datos[o..o + (b - a) as usize * 2]);
        }
    }
    m
}

/// Una pista de sonido ya comprimida, trama a trama.
type Tramas = Vec<Vec<u8>>;

/// Mezcla el juego y la voz, y si se pide los guarda también por separado. Cada pista va en su hilo.
fn comprimir(juego: &[i16], voz: &[i16], vol_juego: f32, vol_voz: f32, separar: bool) -> Result<Vec<Tramas>> {
    let (kj, kv) = (vol_juego / 32768.0, vol_voz / 32768.0);
    // Si la suma se pasa, se baja TODO el clip por igual hasta -1 dB: nunca satura ni comprime la voz.
    let pico = juego.iter().zip(voz).fold(0f32, |a, (j, v)| a.max((*j as f32 * kj + *v as f32 * kv).abs()));
    let g = if pico > 0.891 { 0.891 / pico } else { 1.0 };
    let pista = |kj: f32, kv: f32| -> Result<Tramas> {
        iniciar_com();
        let mut aac = Aac::nuevo()?;
        let mut tramas = vec![];
        let bloque = HZ as usize * 2;
        let mut pcm = Vec::with_capacity(bloque);
        for (j, v) in juego.chunks(bloque).zip(voz.chunks(bloque)) {
            pcm.clear();
            pcm.extend(j.iter().zip(v).map(|(j, v)| a_i16((*j as f32 * kj + *v as f32 * kv) * g)));
            aac.meter(&pcm, |t| tramas.push(t.to_vec()))?;
        }
        aac.acabar(|t| tramas.push(t.to_vec()))?;
        Ok(tramas)
    };
    let pista = &pista;
    let mezclas = if separar { vec![(kj, kv), (kj, 0.0), (0.0, kv)] } else { vec![(kj, kv)] };
    std::thread::scope(|s| {
        let hilos: Vec<_> = mezclas.into_iter().map(|(j, v)| s.spawn(move || pista(j, v))).collect();
        hilos.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(error("falló el sonido")))).collect()
    })
}

/// De -1..1 a 16 bits, sin pasarse nunca.
pub fn a_i16(x: f32) -> i16 {
    (x * 32767.0).round().clamp(-32767.0, 32767.0) as i16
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

fn escribir(ruta: &Path, f: &Formato, video: &[Paquete], sonido: &[Tramas]) -> std::io::Result<()> {
    let ini = video[0].t;
    let mut w = Mp4::crear(ruta, (f.ancho, f.alto), &video[0].datos, &nombres(sonido.len() > 1), false)?;
    let mut n = 0;
    let mut hasta = |w: &mut Mp4, t: i64| {
        while n as i64 * TRAMA as i64 * SEG / HZ <= t && sonido.iter().any(|s| n < s.len()) {
            for (i, s) in sonido.iter().enumerate() {
                if let Some(t) = s.get(n) {
                    w.audio(i, t);
                }
            }
            n += 1;
        }
    };
    for p in video {
        w.video(&p.datos, p.t - ini, p.dur, p.clave)?;
        hasta(&mut w, p.t - ini);
    }
    hasta(&mut w, i64::MAX);
    w.terminar()
}

fn nombres(separado: bool) -> Vec<&'static str> {
    if separado { vec![mp4::MEZCLA, mp4::JUEGO, mp4::VOZ] } else { vec![mp4::MEZCLA] }
}

const TRAMA: usize = 1024; // muestras por trama AAC

/// Compresor AAC de Windows: 48 kHz, estéreo, 192 kb/s.
struct Aac {
    mft: IMFTransform,
    espera: Vec<i16>, // menos de una trama, a la espera de completarse
    hechas: i64,
}
impl Aac {
    fn nuevo() -> Result<Self> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            mft.SetInputType(0, &tipo_audio(&MFAudioFormat_PCM, HZ as u32 * 4)?, 0)?;
            mft.SetOutputType(0, &tipo_audio(&MFAudioFormat_AAC, 24_000)?, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { mft, espera: vec![], hechas: 0 })
        }
    }
    fn meter(&mut self, pcm: &[i16], mut f: impl FnMut(&[u8])) -> Result<()> {
        self.espera.extend(pcm);
        let enteras = self.espera.len() / (TRAMA * 2) * TRAMA * 2;
        let espera = std::mem::take(&mut self.espera);
        for t in espera[..enteras].chunks_exact(TRAMA * 2) {
            let bytes = unsafe { std::slice::from_raw_parts(t.as_ptr() as *const u8, size_of_val(t)) };
            let cuando = self.hechas * SEG / HZ;
            self.hechas += TRAMA as i64;
            let m = muestra(bytes, cuando, self.hechas * SEG / HZ - cuando)?;
            unsafe { self.mft.ProcessInput(0, &m, 0)? };
            self.sacar(&mut f)?;
        }
        self.espera = espera[enteras..].to_vec();
        Ok(())
    }
    /// Completa la última trama con silencio y entrega todo lo que quede dentro.
    fn acabar(&mut self, mut f: impl FnMut(&[u8])) -> Result<()> {
        if !self.espera.is_empty() {
            let falta = TRAMA * 2 - self.espera.len();
            self.meter(&vec![0; falta], &mut f)?;
        }
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        self.sacar(&mut f)
    }
    fn sacar(&mut self, f: &mut impl FnMut(&[u8])) -> Result<()> {
        unsafe {
            loop {
                let m = MFCreateSample()?;
                m.AddBuffer(&MFCreateMemoryBuffer(self.mft.GetOutputStreamInfo(0)?.cbSize.max(8192))?)?;
                let mut b = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(m)), ..Default::default() }];
                let r = self.mft.ProcessOutput(0, &mut b, &mut 0);
                let m = ManuallyDrop::take(&mut b[0].pSample);
                drop(ManuallyDrop::take(&mut b[0].pEvents));
                match r {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r?,
                }
                if let Some(m) = m {
                    con_bytes(&m, |d| {
                        if !d.is_empty() {
                            f(d)
                        }
                    })?;
                }
            }
        }
    }
}

/// Archivo MP4 abierto: vídeo ya comprimido y sonido sin comprimir, que se comprime aquí.
/// Lleva una pista de sonido (la mezcla) o tres (la mezcla, el juego y la voz).
pub struct Escritor {
    mp4: Mp4,
    sonido: Vec<Aac>,
    ini: i64,
}
impl Escritor {
    /// `primero` es el fotograma clave con el que empieza el vídeo. `seguro`: que resista un apagón.
    pub fn abrir(ruta: &Path, f: &Formato, primero: &Paquete, separado: bool, seguro: bool) -> Result<Self> {
        let nombres = nombres(separado);
        let sonido = nombres.iter().map(|_| Aac::nuevo()).collect::<Result<_>>()?;
        let mp4 = Mp4::crear(ruta, (f.ancho, f.alto), &primero.datos, &nombres, seguro)?;
        Ok(Self { mp4, sonido, ini: primero.t })
    }
    pub fn video(&mut self, p: &Paquete) -> Result<()> {
        Ok(self.mp4.video(&p.datos, p.t - self.ini, p.dur, p.clave)?)
    }
    /// Añade sonido justo detrás del anterior: la mezcla, el juego y la voz (los dos últimos solo
    /// se usan si el archivo los lleva por separado).
    pub fn audio(&mut self, pistas: [&[i16]; 3]) -> Result<()> {
        for (i, (a, pcm)) in self.sonido.iter_mut().zip(pistas).enumerate() {
            a.meter(pcm, |t| self.mp4.audio(i, t))?;
        }
        Ok(())
    }
    pub fn terminar(mut self) -> Result<()> {
        let mut r = Ok(());
        for (i, a) in self.sonido.iter_mut().enumerate() {
            r = r.and(a.acabar(|t| self.mp4.audio(i, t)));
        }
        self.mp4.terminar()?; // el archivo se cierra bien aunque fallara el final del sonido
        r
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn coloca_cada_trozo_en_su_sitio() {
        let trozo = |t: i64, v: i16, n: usize| Trozo { t, datos: vec![v; n * 2].into() };
        // El primero empieza antes del clip, el segundo va pegado y el tercero tras un hueco de un segundo.
        let m = colocar(&[trozo(-SEG / 100, 1, 960), trozo(SEG / 100 + 50, 2, 480), trozo(SEG, 3, HZ as usize)], 0, HZ + 480);
        assert!(m[..960].iter().all(|x| *x == 1) && m[960..1920].iter().all(|x| *x == 2));
        assert!(m[1920..HZ as usize * 2].iter().all(|x| *x == 0) && m[HZ as usize * 2..].iter().all(|x| *x == 3));
    }
}
