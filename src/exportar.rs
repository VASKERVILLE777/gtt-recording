//! Crea la copia editada: recorta, encuadra, cambia el tamaño y pinta los dibujos, todo con la tarjeta gráfica.
use crate::dibujo::{Encuadre, Trazo, rasterizar};
use crate::guardar::{Escritor, nombre_libre};
use crate::motor::{Formato, HZ, Paquete, SEG, bloquear};
use crate::reproductor::{AUDIO, Info, VIDEO, con_bytes, informacion, ir_a, lector, lector_audio, siguiente};
use crate::sistema::iniciar_com;
use crate::video::{Codificador, crear_gestor, crear_gpu, crear_reserva, error, textura_de, vista_salida};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{Interface, Result};

#[derive(Clone)]
pub struct Pedido {
    pub origen: PathBuf,
    pub carpeta: PathBuf,
    pub ini: i64,
    pub fin: i64,
    pub encuadre: Encuadre,
    pub alto: u32,  // 0 = sin reducir
    pub megas: u32, // peso máximo; 0 = sin límite
    pub trazos: Vec<Trazo>,
}

#[derive(Default)]
pub struct Progreso {
    pub mil: AtomicU32, // de 0 a 1000
    pub cancelar: AtomicBool,
    pub resultado: Mutex<Option<std::result::Result<PathBuf, String>>>,
}

pub fn lanzar(p: Pedido) -> Arc<Progreso> {
    let pr = Arc::new(Progreso::default());
    let q = pr.clone();
    std::thread::spawn(move || {
        iniciar_com();
        let r = exportar(&p, &q);
        *bloquear(&q.resultado) = Some(r);
    });
    pr
}

/// Medidas y calidad del vídeo final.
pub fn plan(p: &Pedido, i: &Info, bytes_origen: u64) -> Formato {
    let (cw, ch) = (i.ancho as f64 * p.encuadre.w as f64, i.alto as f64 * p.encuadre.h as f64);
    let seg = ((p.fin - p.ini) as f64 / SEG as f64).max(0.1);
    let original = bytes_origen as f64 * 8.0 / (i.dur as f64 / SEG as f64).max(0.1);
    let medir = |alto: f64| {
        let e = if alto > 0.0 { (alto / ch).min(1.0) } else { 1.0 };
        let e = e.min(4096.0 / cw).min(4096.0 / ch);
        let par = |x: f64| ((x * e).round() as u32).max(64) & !1;
        (par(cw), par(ch))
    };
    let (mut w, mut h) = medir(p.alto as f64);
    let bitrate = if p.megas > 0 {
        // Se reserva el sonido (192 kb/s) y un margen para no pasarse.
        let b = ((p.megas as f64 * 8e6 * 0.94) / seg - 200e3).max(150e3);
        // Con poco peso, menos resolución se ve mejor que una imagen grande llena de cuadros.
        for alto in [1080.0, 720.0, 480.0, 360.0] {
            if b / (w as f64 * h as f64 * i.fps) >= 0.035 {
                break;
            }
            if alto < h as f64 {
                (w, h) = medir(alto);
            }
        }
        b.min(original.max(8e6))
    } else {
        let parte = (w as f64 * h as f64) / (i.ancho as f64 * i.alto as f64);
        (original * parte.powf(0.75)).clamp(3e6, 60e6)
    };
    Formato { ancho: w, alto: h, fps: i.fps.round() as u32, bitrate: bitrate as u32 }
}

fn exportar(p: &Pedido, pr: &Progreso) -> std::result::Result<PathBuf, String> {
    let bytes = std::fs::metadata(&p.origen).map_err(|e| e.to_string())?.len();
    let destino = nombre_libre(&p.carpeta, "Editado")?;
    let temporal = destino.with_extension("guardando.mp4");
    let mut ajuste = 1.0;
    for intento in 0..4 {
        if let Err(e) = codificar(p, pr, &temporal, bytes, ajuste) {
            let _ = std::fs::remove_file(&temporal);
            return Err(if pr.cancelar.load(Relaxed) { "Cancelado".into() } else { e.message() });
        }
        let peso = std::fs::metadata(&temporal).map_or(0, |m| m.len()) as f64;
        let tope = p.megas as f64 * 1e6;
        if p.megas == 0 || peso <= tope {
            break;
        }
        // Se pasó del peso: otra vuelta con menos calidad.
        if intento == 3 {
            let _ = std::fs::remove_file(&temporal);
            return Err(format!("No cabe en {} MB. Recórtalo más corto o elige un peso mayor.", p.megas));
        }
        ajuste *= tope / peso * 0.93;
    }
    std::fs::rename(&temporal, &destino).map_err(|e| e.to_string())?;
    Ok(destino)
}

/// Combina el fotograma del vídeo (recortado y escalado) con la capa de dibujos.
struct Compositor {
    dev: ID3D11Device,
    vdev: ID3D11VideoDevice,
    ctx: ID3D11VideoContext,
    lista: ID3D11VideoProcessorEnumerator,
    proc_: ID3D11VideoProcessor,
    f: Formato,
}
impl Compositor {
    fn nuevo(dev: &ID3D11Device, c: &ID3D11DeviceContext, (w, h): (u32, u32), recorte: RECT, f: &Formato) -> Result<Self> {
        unsafe {
            let (vdev, ctx): (ID3D11VideoDevice, ID3D11VideoContext) = (dev.cast()?, c.cast()?);
            let r = DXGI_RATIONAL { Numerator: f.fps, Denominator: 1 };
            let lista = vdev.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: r,
                InputWidth: w,
                InputHeight: h,
                OutputFrameRate: r,
                OutputWidth: f.ancho,
                OutputHeight: f.alto,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
            })?;
            let proc_ = vdev.CreateVideoProcessor(&lista, 0)?;
            let todo = RECT { left: 0, top: 0, right: f.ancho as i32, bottom: f.alto as i32 };
            for (i, zona, color) in [(0, recorte, 4 | 1 << 4), (1, todo, 0)] {
                ctx.VideoProcessorSetStreamFrameFormat(&proc_, i, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                ctx.VideoProcessorSetStreamAutoProcessingMode(&proc_, i, false);
                ctx.VideoProcessorSetStreamSourceRect(&proc_, i, true, Some(&zona));
                ctx.VideoProcessorSetStreamDestRect(&proc_, i, true, Some(&todo));
                let c = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: color };
                ctx.VideoProcessorSetStreamColorSpace(&proc_, i, &c);
            }
            ctx.VideoProcessorSetStreamAlpha(&proc_, 1, true, 1.0);
            ctx.VideoProcessorSetOutputTargetRect(&proc_, true, Some(&todo));
            ctx.VideoProcessorSetOutputColorSpace(&proc_, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 4 | 1 << 4 });
            Ok(Self { dev: dev.clone(), vdev, ctx, lista, proc_, f: *f })
        }
    }
    fn entrada(&self, t: &ID3D11Texture2D, sub: u32) -> Result<ID3D11VideoProcessorInputView> {
        unsafe {
            let mut d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            d.Anonymous.Texture2D = D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: sub };
            let mut v = None;
            self.vdev.CreateVideoProcessorInputView(t, &self.lista, &d, Some(&mut v))?;
            v.ok_or_else(|| error("sin vista de entrada"))
        }
    }
    /// Sube la capa de dibujos a la tarjeta gráfica.
    fn capa(&self, bgra: &[u8]) -> Result<ID3D11VideoProcessorInputView> {
        unsafe {
            let d = D3D11_TEXTURE2D_DESC {
                Width: self.f.ancho,
                Height: self.f.alto,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let datos =
                D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as _, SysMemPitch: self.f.ancho * 4, SysMemSlicePitch: 0 };
            let mut t = None;
            self.dev.CreateTexture2D(&d, Some(&datos), Some(&mut t))?;
            self.entrada(&t.ok_or_else(|| error("sin textura"))?, 0)
        }
    }
    fn componer(&self, fuente: &IMFSample, capa: Option<&ID3D11VideoProcessorInputView>, destino: &IMFSample) -> Result<()> {
        unsafe {
            let (t, sub) = textura_de(fuente)?;
            let salida = vista_salida(&self.vdev, &self.lista, destino)?;
            let flujo = |v: ID3D11VideoProcessorInputView| D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(v)),
                ..Default::default()
            };
            let mut s = vec![flujo(self.entrada(&t, sub)?)];
            s.extend(capa.cloned().map(flujo));
            let r = self.ctx.VideoProcessorBlt(&self.proc_, &salida, 0, &s);
            for x in &mut s {
                ManuallyDrop::drop(&mut x.pInputSurface);
            }
            r
        }
    }
}

/// Sonido del trozo elegido, en bloques que encajan exactamente con el principio del recorte.
struct Sonido {
    r: Option<IMFSourceReader>,
    ini: i64,
    total: i64,   // muestras que debe durar
    escrito: i64, // muestras ya entregadas
}
impl Sonido {
    fn escribir(&mut self, w: &Escritor, hasta: i64) -> Result<()> {
        while self.escrito < hasta.min(self.total) {
            let sig = match &self.r {
                Some(r) => siguiente(r, AUDIO)?,
                None => None,
            };
            let Some((t, m)) = sig else {
                // Sin sonido (o se acabó antes que la imagen): silencio hasta completar.
                self.r = None;
                let n = (self.total - self.escrito).min(HZ / 5);
                w.audio(&vec![0; n as usize * 2], self.escrito)?;
                self.escrito += n;
                continue;
            };
            let datos: Vec<i16> =
                con_bytes(&m, |d| d.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())?;
            let pos = (t - self.ini) * HZ / SEG;
            let quitar = (self.escrito - pos).clamp(0, datos.len() as i64 / 2);
            let n = (datos.len() as i64 / 2 - quitar).min(self.total - self.escrito);
            if n > 0 {
                w.audio(&datos[quitar as usize * 2..(quitar + n) as usize * 2], self.escrito)?;
                self.escrito += n;
            }
        }
        Ok(())
    }
}

fn codificar(p: &Pedido, pr: &Progreso, ruta: &Path, bytes: u64, ajuste: f64) -> Result<()> {
    unsafe {
        let (dev, ctx) = crear_gpu()?;
        let gestor = crear_gestor(&dev)?;
        let r = lector(&p.origen, VIDEO, Some(&gestor), false)?;
        let info = informacion(&r)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        r.SetCurrentMediaType(VIDEO, None, &t)?;
        let mut f = plan(p, &info, bytes);
        f.bitrate = ((f.bitrate as f64 * ajuste) as u32).max(100_000);

        let mut cod = Codificador::nuevo(&gestor, &f)?;
        let reserva = crear_reserva(&gestor, &f)?;
        let (w, h) = (info.ancho as f32, info.alto as f32);
        let e = p.encuadre;
        let recorte = RECT {
            left: (e.x * w).round() as i32 & !1,
            top: (e.y * h).round() as i32 & !1,
            right: (((e.x + e.w) * w).round()).min(w) as i32,
            bottom: (((e.y + e.h) * h).round()).min(h) as i32,
        };
        let mut comp: Option<Compositor> = None;
        let mut capa = None;
        let mut pintados: Vec<usize> = vec![];
        let mut sonido = Sonido { r: lector_audio(&p.origen), ini: 0, total: 0, escrito: 0 };
        let mut escritor: Option<Escritor> = None;
        let mut listos: Vec<Paquete> = vec![];
        let cuadro = SEG / f.fps.max(1) as i64;

        ir_a(&r, p.ini)?;
        let mut primero = None;
        let mut fin_real = 0;
        loop {
            if pr.cancelar.load(Relaxed) {
                return Err(error("Cancelado"));
            }
            let fuente = siguiente(&r, VIDEO)?.filter(|(t, _)| *t < p.fin);
            if let Some((t, _)) = &fuente
                && *t + cuadro / 2 < p.ini
            {
                continue;
            }
            if let Some((t, m)) = &fuente {
                let base = *primero.get_or_insert_with(|| {
                    // El sonido arranca justo con la primera imagen.
                    sonido.ini = *t;
                    sonido.total = (p.fin.min(info.dur) - *t) * HZ / SEG;
                    if let Some(a) = &sonido.r {
                        let _ = ir_a(a, *t);
                    }
                    *t
                });
                if comp.is_none() {
                    let mut td = D3D11_TEXTURE2D_DESC::default();
                    textura_de(m)?.0.GetDesc(&mut td);
                    comp = Some(Compositor::nuevo(&dev, &ctx, (td.Width, td.Height), recorte, &f)?);
                }
                let Some(c) = &comp else { return Err(error("sin compositor")) };
                let ahora: Vec<usize> = (0..p.trazos.len()).filter(|i| p.trazos[*i].visible(*t)).collect();
                if ahora != pintados {
                    let v: Vec<&Trazo> = ahora.iter().map(|i| &p.trazos[*i]).collect();
                    capa = if v.is_empty() {
                        None
                    } else {
                        Some(c.capa(&rasterizar(&v, f.ancho as usize, f.alto as usize, w / h, &e))?)
                    };
                    pintados = ahora;
                }
                // Espera a que el codificador pida otra imagen y haya una libre.
                let destino = loop {
                    cod.atender(|p| listos.push(p))?;
                    if cod.pedidos > 0
                        && let Ok(m) = reserva.AllocateSample()
                    {
                        break m;
                    }
                    std::thread::sleep(Duration::from_micros(500));
                };
                c.componer(m, capa.as_ref(), &destino)?;
                cod.enviar(&destino, *t - base, cuadro)?;
                fin_real = *t - base + cuadro;
                let hecho = (*t - p.ini) as f64 / (p.fin - p.ini).max(1) as f64;
                pr.mil.store((hecho * 1000.0).clamp(0.0, 999.0) as u32, Relaxed);
            } else {
                cod.vaciar(|p| listos.push(p))?;
            }
            for mut q in listos.drain(..) {
                q.dur = cuadro;
                if escritor.is_none() {
                    escritor = Some(Escritor::abrir(ruta, &f, &q)?);
                }
                if let Some(w) = &escritor {
                    w.video(&q)?;
                    sonido.escribir(w, q.t * HZ / SEG)?;
                }
            }
            if fuente.is_none() {
                break;
            }
        }
        let w = escritor.ok_or_else(|| error("El trozo elegido no tiene imágenes"))?;
        sonido.total = sonido.total.min(fin_real * HZ / SEG);
        sonido.escribir(&w, i64::MAX)?;
        w.terminar()
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    fn pedido(alto: u32, megas: u32, encuadre: Encuadre) -> Pedido {
        Pedido { origen: "".into(), carpeta: "".into(), ini: 0, fin: 30 * SEG, encuadre, alto, megas, trazos: vec![] }
    }
    #[test]
    fn medidas_y_peso() {
        let i = Info { dur: 60 * SEG, ancho: 2580, alto: 1080, fps: 60.0 };
        let f = plan(&pedido(0, 0, Encuadre::TODO), &i, 150_000_000);
        assert_eq!((f.ancho, f.alto, f.bitrate), (2580, 1080, 20_000_000));
        let f = plan(&pedido(720, 0, Encuadre::TODO), &i, 150_000_000);
        assert_eq!((f.ancho, f.alto), (1720, 720));
        // 10 MB en 30 s: baja la resolución y el total no supera el peso.
        let f = plan(&pedido(0, 10, Encuadre::TODO), &i, 150_000_000);
        assert!(f.alto < 1080 && (f.bitrate as f64 + 192e3) * 30.0 / 8.0 < 10e6);
        // Vertical 9:16.
        let e = Encuadre { x: 0.3, y: 0.0, w: 607.5 / 2580.0, h: 1.0 };
        let f = plan(&pedido(0, 0, e), &i, 150_000_000);
        assert!((606..=608).contains(&f.ancho) && f.alto == 1080);
    }
}
