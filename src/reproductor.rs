//! Abre un clip y lo reproduce dentro del editor, con imagen y sonido.
use crate::motor::{HZ, SEG, bloquear};
use crate::sistema::iniciar_com;
use crate::video::{crear_gpu, crear_gestor, par};
use eframe::egui::{ColorImage, Context};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HSTRING, Result};

pub const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

#[derive(Clone, Copy)]
pub struct Info {
    pub dur: i64,
    pub ancho: u32,
    pub alto: u32,
    pub fps: f64,
}

/// Abre un archivo dejando activa solo la pista pedida.
pub fn lector(ruta: &Path, pista: u32, gestor: Option<&IMFDXGIDeviceManager>, escalar: bool) -> Result<IMFSourceReader> {
    unsafe {
        let mut at = None;
        MFCreateAttributes(&mut at, 3)?;
        if let (Some(a), Some(g)) = (&at, gestor) {
            a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, g)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            if escalar {
                a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            }
        }
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(ruta.as_os_str()), at.as_ref())?;
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        r.SetStreamSelection(pista, true)?;
        Ok(r)
    }
}

pub fn informacion(r: &IMFSourceReader) -> Result<Info> {
    unsafe {
        let d = r.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
        let t = r.GetNativeMediaType(VIDEO, 0)?;
        let (tam, fps) = (t.GetUINT64(&MF_MT_FRAME_SIZE)?, t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(par(60, 1)));
        Ok(Info {
            dur: u64::try_from(&d)? as i64,
            ancho: (tam >> 32) as u32,
            alto: tam as u32,
            fps: ((fps >> 32) as f64 / (fps as u32).max(1) as f64).clamp(1.0, 240.0),
        })
    }
}

pub fn ir_a(r: &IMFSourceReader, t: i64) -> Result<()> {
    unsafe { r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(t.max(0))) }
}

/// Siguiente muestra de la pista; `None` al llegar al final.
pub fn siguiente(r: &IMFSourceReader, pista: u32) -> Result<Option<(i64, IMFSample)>> {
    unsafe {
        loop {
            let (mut fl, mut t, mut m) = (0, 0, None);
            r.ReadSample(pista, 0, None, Some(&mut fl), Some(&mut t), Some(&mut m))?;
            if let Some(m) = m {
                return Ok(Some((t, m)));
            }
            if fl & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }
}

/// Una pista de sonido, en 48 kHz estéreo de 16 bits.
struct Cinta {
    r: IMFSourceReader,
    pista: u32,
    cola: VecDeque<i16>,
    pos: Option<i64>, // muestra que ocupa el principio de `cola`
    fin: bool,
}
impl Cinta {
    fn abrir(ruta: &Path, pista: u32) -> Option<Self> {
        let r = lector(ruta, pista, None, false).ok()?;
        let t = crate::guardar::tipo_audio(&MFAudioFormat_PCM, HZ as u32 * 4).ok()?;
        unsafe { r.SetCurrentMediaType(pista, None, &t) }.ok()?;
        Some(Self { r, pista, cola: VecDeque::new(), pos: None, fin: false })
    }
    fn llenar(&mut self) -> Result<()> {
        while !self.fin && self.cola.len() < MINIMO * 2 {
            match siguiente(&self.r, self.pista)? {
                Some((t, m)) => {
                    self.pos.get_or_insert((t * HZ + SEG / 2) / SEG);
                    con_bytes(&m, |d| self.cola.extend(d.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]))))?;
                }
                None => self.fin = true,
            }
        }
        Ok(())
    }
    /// Descarta lo que haya antes de esa muestra.
    fn hasta(&mut self, pos: i64) {
        if let Some(p) = &mut self.pos {
            let n = ((pos - *p).max(0) as usize * 2).min(self.cola.len());
            self.cola.drain(..n);
            *p += n as i64 / 2;
        }
    }
}
/// Dónde están el juego y la voz, sabiendo cuáles de las pistas son de sonido. En el archivo van vídeo,
/// mezcla, juego, voz y mezcla, pero Windows suele darlas al revés: el sitio del vídeo dice en qué orden.
fn juego_y_voz(sonido: &[bool]) -> Option<[u32; 2]> {
    match sonido {
        [false, true, true, true, true] => Some([2, 3]),
        [true, true, true, true, false] => Some([2, 1]),
        _ => None,
    }
}
const MINIMO: usize = 1024; // muestras que se leen como poco de una vez

/// Un trozo de sonido listo para usar.
pub struct Bloque {
    pub pos: i64, // número de su primera muestra
    pub mezcla: Vec<i16>,
    pub juego: Vec<i16>,
    pub voz: Vec<i16>,
}

/// Sonido de un clip. Si lleva el juego y la voz por separado, los mezcla con el volumen que se pida.
pub struct Sonido {
    cintas: Vec<Cinta>, // una (todo junto) o dos (juego y voz)
    ganancia: f32,
}
impl Sonido {
    /// `None` si el vídeo no tiene sonido.
    pub fn abrir(ruta: &Path) -> Option<Self> {
        let cintas = if crate::mp4::separado(ruta) { Self::separadas(ruta) } else { None };
        let cintas = cintas.or_else(|| Some(vec![Cinta::abrir(ruta, AUDIO)?]))?;
        Some(Self { cintas, ganancia: 1.0 })
    }
    fn separadas(ruta: &Path) -> Option<Vec<Cinta>> {
        let r = lector(ruta, AUDIO, None, false).ok()?;
        let es_audio = |i: u32| Some(unsafe { r.GetNativeMediaType(i, 0).ok()?.GetMajorType().ok()? } == MFMediaType_Audio);
        let [juego, voz] = juego_y_voz(&(0..16).map_while(es_audio).collect::<Vec<_>>())?;
        Some(vec![Cinta::abrir(ruta, juego)?, Cinta::abrir(ruta, voz)?])
    }
    pub fn ir(&mut self, t: i64) -> Result<()> {
        for c in &mut self.cintas {
            ir_a(&c.r, t)?;
            c.cola.clear();
            (c.pos, c.fin) = (None, false);
        }
        Ok(())
    }
    /// Siguiente trozo, con el volumen del juego y el de la voz. `None` al llegar al final.
    pub fn siguiente(&mut self, vol: [f32; 2]) -> Result<Option<Bloque>> {
        for c in &mut self.cintas {
            c.llenar()?;
        }
        // Al saltar, cada pista puede empezar en un punto algo distinto: se igualan.
        let Some(pos) = self.cintas.iter().filter_map(|c| c.pos.filter(|_| !c.cola.is_empty())).max() else { return Ok(None) };
        for c in &mut self.cintas {
            c.hasta(pos);
            c.llenar()?;
        }
        let vivas = || self.cintas.iter().filter(|c| !c.cola.is_empty());
        let Some(n) = vivas().map(|c| c.cola.len()).min() else { return Ok(None) };
        let sacar = |c: &mut Cinta| -> Vec<i16> {
            let k = n.min(c.cola.len());
            let mut v: Vec<i16> = c.cola.drain(..k).collect();
            v.resize(n, 0); // esa pista ya se acabó: silencio
            c.pos = Some(pos + n as i64 / 2);
            v
        };
        let juego = sacar(&mut self.cintas[0]);
        if self.cintas.len() == 1 {
            return Ok(Some(Bloque { pos, mezcla: juego.clone(), voz: vec![0; n], juego }));
        }
        let voz = sacar(&mut self.cintas[1]);
        let suma: Vec<f32> = juego.iter().zip(&voz).map(|(j, v)| (*j as f32 * vol[0] + *v as f32 * vol[1]) / 32768.0).collect();
        // Al subir el volumen puede pasarse: se baja enseguida y se recupera despacio.
        let pico = suma.iter().fold(0f32, |a, x| a.max(x.abs()));
        let g0 = self.ganancia;
        let g1 = (0.97 / pico.max(0.97)).min(g0 * 1.003).min(1.0);
        self.ganancia = g1;
        let rampa = |i: usize| g0 + (g1 - g0) * ((i / 2) as f32 / 64.0).min(1.0);
        let mezcla = suma.iter().enumerate().map(|(i, x)| crate::guardar::a_i16(x * rampa(i))).collect();
        Ok(Some(Bloque { pos, mezcla, juego, voz }))
    }
}

pub fn con_bytes<T>(m: &IMFSample, f: impl FnOnce(&[u8]) -> T) -> Result<T> {
    unsafe {
        let b = m.ConvertToContiguousBuffer()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        b.Lock(&mut p, None, Some(&mut n))?;
        let r = f(std::slice::from_raw_parts(p, n as usize));
        b.Unlock()?;
        Ok(r)
    }
}

struct Control {
    salir: AtomicBool,
    reproducir: AtomicBool,
    silencio: AtomicBool,
    volumen: [AtomicU32; 2], // juego y voz (f32 en bits)
    pedida: AtomicI64, // posición a la que ir; -1 = ninguna
    pos: AtomicI64,
    fin: AtomicI64, // donde se detiene
    info: Mutex<Option<Info>>,
    imagen: Mutex<Option<ColorImage>>,
    error: Mutex<Option<String>>,
    marcha: Mutex<(i64, Instant)>, // en ese instante el vídeo iba por esa posición
    gen_audio: AtomicU64,          // cambia cada vez que se empieza, se salta o se para
}

pub struct Reproductor(Arc<Control>);
impl Drop for Reproductor {
    fn drop(&mut self) {
        self.0.salir.store(true, Relaxed);
        self.0.gen_audio.fetch_add(1, Relaxed);
    }
}

impl Reproductor {
    pub fn abrir(ruta: PathBuf, ctx: Context) -> Self {
        let c = Arc::new(Control {
            salir: false.into(),
            reproducir: false.into(),
            silencio: false.into(),
            volumen: [1f32.to_bits().into(), 1f32.to_bits().into()],
            pedida: 0.into(),
            pos: 0.into(),
            fin: i64::MAX.into(),
            info: Mutex::new(None),
            imagen: Mutex::new(None),
            error: Mutex::new(None),
            marcha: Mutex::new((0, Instant::now())),
            gen_audio: 0.into(),
        });
        let (a, r) = (c.clone(), ruta.clone());
        std::thread::spawn(move || {
            iniciar_com();
            // Un fallo del sonido (p. ej. sin altavoces) no impide editar.
            while !a.salir.load(Relaxed) {
                let g = a.gen_audio.load(Relaxed);
                if a.reproducir.load(Relaxed) {
                    let _ = sonar(&a, &r, g);
                }
                while a.gen_audio.load(Relaxed) == g && !a.salir.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        let v = c.clone();
        std::thread::spawn(move || {
            iniciar_com();
            if let Err(e) = ver(&v, &ruta, &ctx) {
                *bloquear(&v.error) = Some(e.message());
                ctx.request_repaint();
            }
        });
        Self(c)
    }
    pub fn info(&self) -> Option<Info> {
        *bloquear(&self.0.info)
    }
    pub fn error(&self) -> Option<String> {
        bloquear(&self.0.error).clone()
    }
    pub fn imagen(&self) -> Option<ColorImage> {
        bloquear(&self.0.imagen).take()
    }
    pub fn pos(&self) -> i64 {
        match self.0.pedida.load(Relaxed) {
            -1 => self.0.pos.load(Relaxed),
            t => t,
        }
    }
    pub fn en_marcha(&self) -> bool {
        self.0.reproducir.load(Relaxed)
    }
    pub fn ir(&self, t: i64) {
        self.0.pedida.store(t.max(0), Relaxed);
    }
    pub fn silenciar(&self, s: bool) {
        self.0.silencio.store(s, Relaxed);
    }
    /// Volumen del juego y de la voz, si el clip los lleva por separado.
    pub fn volumen(&self, v: [f32; 2]) {
        for (a, v) in self.0.volumen.iter().zip(v) {
            a.store(v.to_bits(), Relaxed);
        }
    }
    pub fn pausar(&self) {
        if self.0.reproducir.swap(false, Relaxed) {
            self.0.gen_audio.fetch_add(1, Relaxed);
        }
    }
    /// Reproduce el trozo elegido desde donde esté el cursor.
    pub fn reproducir(&self, ini: i64, fin: i64) {
        let p = self.pos();
        self.0.fin.store(fin, Relaxed);
        self.ir(if p < ini || p >= fin - SEG / 20 { ini } else { p });
        self.0.reproducir.store(true, Relaxed);
    }
    pub fn fijar_fin(&self, fin: i64) {
        self.0.fin.store(fin, Relaxed);
    }
}

fn ver(c: &Control, ruta: &Path, ctx: &Context) -> Result<()> {
    unsafe {
        let (dev, _) = crear_gpu()?;
        let gestor = crear_gestor(&dev)?;
        let r = lector(ruta, VIDEO, Some(&gestor), true)?;
        let info = informacion(&r)?;
        // Vista previa de hasta 1280 de ancho: se ve bien y no frena el juego.
        let esc = (1280.0 / info.ancho as f64).min(1280.0 / info.alto as f64).min(1.0);
        let medida = |x: u32| ((x as f64 * esc).round() as u32).max(2) & !1;
        let (w, h) = (medida(info.ancho) as usize, medida(info.alto) as usize);
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, par(w as u32, h as u32))?;
        r.SetCurrentMediaType(VIDEO, None, &t)?;
        *bloquear(&c.info) = Some(info);

        let publicar = |m: &IMFSample| -> Result<()> {
            let img = con_bytes(m, |d| {
                // Cada fila puede llevar relleno hasta un múltiplo de 16 píxeles.
                let paso = if d.len() == w * h * 4 { w * 4 } else { w.next_multiple_of(16) * 4 };
                let mut v = Vec::with_capacity(w * h * 4);
                for fila in d.chunks(paso).take(h) {
                    for p in fila.chunks_exact(4).take(w) {
                        v.extend([p[2], p[1], p[0], 255]);
                    }
                }
                v.resize(w * h * 4, 0);
                ColorImage::from_rgba_premultiplied([w, h], &v)
            })?;
            *bloquear(&c.imagen) = Some(img);
            ctx.request_repaint();
            Ok(())
        };
        let cuadro = (SEG as f64 / info.fps) as i64;
        let mut proxima: Option<(i64, IMFSample)> = None;
        while !c.salir.load(Relaxed) {
            let pedida = c.pedida.load(Relaxed);
            if pedida >= 0 {
                c.gen_audio.fetch_add(1, Relaxed); // calla el sonido mientras se salta
                ir_a(&r, pedida)?;
                // Se llega al fotograma clave anterior; se avanza hasta el punto exacto.
                let mut ultima = None;
                while let Some((t, m)) = siguiente(&r, VIDEO)? {
                    let llega = t + cuadro > pedida;
                    ultima = Some((t, m));
                    if llega || c.pedida.load(Relaxed) != pedida {
                        break;
                    }
                }
                proxima = None;
                if let Some((_, m)) = ultima {
                    publicar(&m)?;
                }
                // Ese fotograma suele empezar algo antes de lo pedido, pero se sigue desde lo pedido: si no,
                // el editor vería el cursor fuera del recorte y volvería a saltar sin fin.
                c.pos.store(pedida, Relaxed);
                *bloquear(&c.marcha) = (pedida, Instant::now());
                // Si mientras tanto se pidió otra posición, se atiende esa.
                if c.pedida.compare_exchange(pedida, -1, Relaxed, Relaxed).is_ok() {
                    c.gen_audio.fetch_add(1, Relaxed);
                }
                continue;
            }
            if !c.reproducir.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            if proxima.is_none() {
                proxima = siguiente(&r, VIDEO)?;
            }
            let (t0, cuando) = *bloquear(&c.marcha);
            let va = t0 + cuando.elapsed().as_nanos() as i64 / 100;
            match &proxima {
                Some((t, _)) if *t < c.fin.load(Relaxed) => {
                    if *t > va {
                        std::thread::sleep(Duration::from_nanos(((*t - va) * 100) as u64).min(Duration::from_millis(10)));
                        continue;
                    }
                    c.pos.store((*t).max(t0), Relaxed); // nunca antes de donde se saltó
                    // Si el PC va justo se salta la imagen, pero el tiempo sigue bien.
                    if va - *t < SEG / 10
                        && let Some((_, m)) = &proxima
                    {
                        publicar(m)?;
                    }
                    proxima = None;
                }
                _ => {
                    c.reproducir.store(false, Relaxed);
                    c.gen_audio.fetch_add(1, Relaxed);
                    ctx.request_repaint();
                }
            }
        }
        Ok(())
    }
}

fn sonar(c: &Control, ruta: &Path, g: u64) -> Result<()> {
    unsafe {
        let Some(mut r) = Sonido::abrir(ruta) else { return Ok(()) };
        let lista: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let cliente: IAudioClient = lista.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let fmt = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 2,
            nSamplesPerSec: HZ as u32,
            nAvgBytesPerSec: HZ as u32 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let banderas = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        cliente.Initialize(AUDCLNT_SHAREMODE_SHARED, banderas, SEG / 5, 0, &fmt, None)?;
        let salida: IAudioRenderClient = cliente.GetService()?;
        let total = cliente.GetBufferSize()?;
        let retraso = cliente.GetStreamLatency().unwrap_or(0);
        let (t0, cuando) = *bloquear(&c.marcha);
        r.ir(t0)?;

        // Empieza por donde va la imagen ahora mismo, contando lo que tardó en prepararse.
        let mut cola: Vec<i16> = Vec::new();
        let mut usado = 0usize;
        let mut saltar = t0 + cuando.elapsed().as_nanos() as i64 / 100 + SEG / 50 + retraso;
        let mut fin = false;
        let mut empezado = false;
        while c.gen_audio.load(Relaxed) == g && !c.salir.load(Relaxed) {
            let hueco = (total - cliente.GetCurrentPadding()?) as usize;
            while (cola.len() - usado) / 2 < hueco && !fin {
                match r.siguiente([0, 1].map(|i| f32::from_bits(c.volumen[i].load(Relaxed))))? {
                    Some(b) => {
                        let quitar = (saltar * HZ / SEG - b.pos).max(0) as usize * 2;
                        cola.extend(&b.mezcla[quitar.min(b.mezcla.len())..]);
                        if quitar < b.mezcla.len() {
                            saltar = 0;
                        }
                    }
                    None => fin = true,
                }
            }
            let n = hueco.min((cola.len() - usado) / 2);
            if n > 0 {
                let p = salida.GetBuffer(n as u32)?;
                std::ptr::copy_nonoverlapping(cola[usado..].as_ptr() as *const u8, p, n * 4);
                let callar = if c.silencio.load(Relaxed) { AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 } else { 0 };
                salida.ReleaseBuffer(n as u32, callar)?;
                usado += n * 2;
                if usado > 1 << 17 {
                    cola.drain(..usado);
                    usado = 0;
                }
            }
            if !empezado {
                cliente.Start()?;
                empezado = true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = cliente.Stop();
        Ok(())
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn encuentra_el_juego_y_la_voz() {
        let archivo = ["video", "mezcla", "juego", "voz", "mezcla"];
        let al_reves: Vec<&str> = archivo.iter().rev().copied().collect();
        for orden in [&archivo[..], &al_reves[..]] {
            let sonido: Vec<bool> = orden.iter().map(|p| *p != "video").collect();
            assert_eq!(super::juego_y_voz(&sonido).map(|v| v.map(|i| orden[i as usize])), Some(["juego", "voz"]));
        }
        assert_eq!(super::juego_y_voz(&[false, true]), None);
    }
}
