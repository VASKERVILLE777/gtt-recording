//! Crea la copia editada: recorta, encuadra, cambia el tamaño y pinta los dibujos, todo con la tarjeta gráfica.
use crate::dibujo::{Encuadre, Trazo, rasterizar};
use crate::guardar::{Escritor, nombre_libre};
use crate::motor::{Formato, HZ, Paquete, SEG, bloquear};
use crate::reproductor::{Info, Sonido, VIDEO, informacion, ir_a, lector, siguiente};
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

/// Un trozo de un vídeo: de `ini` a `fin` (100 ns, en el tiempo de ese vídeo).
#[derive(Clone, PartialEq, Debug)]
pub struct Trozo {
    pub origen: PathBuf,
    pub ini: i64,
    pub fin: i64,
}

#[derive(Clone)]
pub struct Pedido {
    pub trozos: Vec<Trozo>, // se ponen uno detrás de otro
    pub carpeta: PathBuf,
    pub encuadre: Encuadre,
    pub alto: u32,  // 0 = sin reducir
    pub megas: u32, // peso máximo; 0 = sin límite
    pub trazos: Vec<Trazo>,
    pub vol: [f32; 2],  // juego y voz, en los clips que los llevan por separado
    pub separar: bool,  // guardar también el juego y la voz en sus propias pistas
}

#[derive(Default)]
pub struct Progreso {
    pub mil: AtomicU32, // de 0 a 1000
    pub cancelar: AtomicBool,
    pub resultado: Mutex<Option<std::result::Result<PathBuf, String>>>,
}

impl Pedido {
    /// Lo que durará el resultado.
    pub fn duracion(&self) -> i64 {
        self.trozos.iter().map(|t| (t.fin - t.ini).max(0)).sum()
    }
}

/// Une varios clips, uno detrás de otro, en un vídeo temporal para editarlos como uno solo.
pub fn unir(rutas: Vec<PathBuf>, destino: PathBuf) -> Arc<Progreso> {
    let pr = Arc::new(Progreso::default());
    let q = pr.clone();
    std::thread::spawn(move || {
        iniciar_com();
        let r = unir_ya(&rutas, &destino, &q).map(|()| destino.clone());
        if r.is_err() {
            let _ = std::fs::remove_file(&destino);
        }
        *bloquear(&q.resultado) = Some(r.map_err(|e| if q.cancelar.load(Relaxed) { "Cancelado".into() } else { e.message() }));
    });
    pr
}

fn unir_ya(rutas: &[PathBuf], destino: &Path, pr: &Progreso) -> Result<()> {
    let mut trozos = vec![];
    let mut grande = Info { dur: 0, ancho: 0, alto: 0, fps: 0.0 };
    let mut bytes = 0;
    for r in rutas {
        let i = informacion(&lector(r, VIDEO, None, false)?)?;
        // Se usa el tamaño del clip más grande; los demás se ajustan sin deformarse.
        if i.ancho * i.alto > grande.ancho * grande.alto {
            (grande.ancho, grande.alto) = (i.ancho, i.alto);
        }
        grande.fps = grande.fps.max(i.fps);
        grande.dur += i.dur;
        bytes += std::fs::metadata(r).map_or(0, |m| m.len());
        trozos.push(Trozo { origen: r.clone(), ini: 0, fin: i.dur });
    }
    let separar = rutas.iter().any(|r| crate::mp4::separado(r));
    let p = Pedido { trozos, carpeta: PathBuf::new(), encuadre: Encuadre::TODO, alto: 0, megas: 0, trazos: vec![], vol: [1.0; 2], separar };
    let mut f = plan(&p, &grande, bytes);
    f.bitrate = f.bitrate.max(12_000_000); // es un paso intermedio: que no pierda calidad
    codificar(&p, pr, destino, f)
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
    let seg = (p.duracion() as f64 / SEG as f64).max(0.1);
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
    let primero = p.trozos.first().ok_or("No queda ningún trozo del vídeo")?;
    let bytes = std::fs::metadata(&primero.origen).map_err(|e| e.to_string())?.len();
    let info = lector(&primero.origen, VIDEO, None, false).and_then(|r| informacion(&r)).map_err(|e| e.message())?;
    let destino = nombre_libre(&p.carpeta, "Editado")?;
    let temporal = destino.with_extension("guardando.mp4");
    let mut ajuste = 1.0;
    for intento in 0..4 {
        let mut f = plan(p, &info, bytes);
        f.bitrate = ((f.bitrate as f64 * ajuste) as u32).max(100_000);
        if let Err(e) = codificar(p, pr, &temporal, f) {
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
            // Si la imagen tiene otra proporción (al unir clips distintos), se encaja con bandas negras.
            let (rw, rh) = ((recorte.right - recorte.left) as f64, (recorte.bottom - recorte.top) as f64);
            let (ow, oh) = (f.ancho as f64, f.alto as f64);
            let encaje = if ((rw / rh) / (ow / oh) - 1.0).abs() < 0.01 {
                todo
            } else {
                let e = (ow / rw).min(oh / rh);
                let (w, h) = ((rw * e).round() as i32 & !1, (rh * e).round() as i32 & !1);
                let (x, y) = (((f.ancho as i32 - w) / 2) & !1, ((f.alto as i32 - h) / 2) & !1);
                RECT { left: x, top: y, right: x + w, bottom: y + h }
            };
            let negro = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
            ctx.VideoProcessorSetOutputBackgroundColor(&proc_, false, &negro);
            for (i, zona, dest, color) in [(0, recorte, encaje, 4 | 1 << 4), (1, todo, todo, 0)] {
                ctx.VideoProcessorSetStreamFrameFormat(&proc_, i, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                ctx.VideoProcessorSetStreamAutoProcessingMode(&proc_, i, false);
                ctx.VideoProcessorSetStreamSourceRect(&proc_, i, true, Some(&zona));
                ctx.VideoProcessorSetStreamDestRect(&proc_, i, true, Some(&dest));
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

/// Sonido de un trozo. `ini` dice dónde cae en el resultado: la muestra del instante `t` del
/// original va en la posición `(t - ini) * HZ / SEG`; `total` es dónde termina el trozo (en muestras).
struct Tramo {
    r: Option<Sonido>,
    ini: i64,
    total: i64,
}

/// Los sonidos de todos los trozos, uno detrás de otro, sin huecos ni solapes.
struct Sonidos {
    vol: [f32; 2],
    lista: std::collections::VecDeque<Tramo>,
    escrito: i64, // muestras ya entregadas
}
impl Sonidos {
    fn escribir(&mut self, w: &mut Escritor, hasta: i64) -> Result<()> {
        while self.escrito < hasta {
            let Some(s) = self.lista.front_mut() else { break };
            if self.escrito >= s.total {
                self.lista.pop_front();
                continue;
            }
            let tope = hasta.min(s.total);
            let sig = match &mut s.r {
                Some(r) => r.siguiente(self.vol)?,
                None => None,
            };
            let Some(b) = sig else {
                // Sin sonido (o se acabó antes que la imagen): silencio hasta completar.
                s.r = None;
                let n = (tope - self.escrito).min(HZ / 5);
                let nada = vec![0; n as usize * 2];
                w.audio([&nada, &nada, &nada])?;
                self.escrito += n;
                continue;
            };
            let largo = b.mezcla.len() as i64 / 2;
            let pos = b.pos - s.ini * HZ / SEG;
            let quitar = (self.escrito - pos).clamp(0, largo);
            let n = (largo - quitar).min(s.total - self.escrito);
            if n > 0 {
                let parte = quitar as usize * 2..(quitar + n) as usize * 2;
                w.audio([&b.mezcla[parte.clone()], &b.juego[parte.clone()], &b.voz[parte]])?;
                self.escrito += n;
            }
        }
        Ok(())
    }
}

fn codificar(p: &Pedido, pr: &Progreso, ruta: &Path, f: Formato) -> Result<()> {
    unsafe {
        let (dev, ctx) = crear_gpu()?;
        let gestor = crear_gestor(&dev)?;
        let mut cod = Codificador::nuevo(&gestor, &f)?;
        let reserva = crear_reserva(&gestor, &f)?;
        let e = p.encuadre;
        let mut comp: Option<(Compositor, (u32, u32))> = None;
        let mut capa = None;
        let mut pintados: Vec<usize> = vec![];
        let mut sonidos = Sonidos { vol: p.vol, lista: Default::default(), escrito: 0 };
        let mut escritor: Option<Escritor> = None;
        let mut listos: Vec<Paquete> = vec![];
        let cuadro = SEG / f.fps.max(1) as i64;
        let total = p.duracion().max(1);
        let mut hecho_antes = 0i64; // duración de los trozos ya terminados
        let mut acum = 0i64; // dónde empieza el trozo actual en el resultado

        for trozo in &p.trozos {
            let r = lector(&trozo.origen, VIDEO, Some(&gestor), false)?;
            let info = informacion(&r)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            r.SetCurrentMediaType(VIDEO, None, &t)?;
            let (w, h) = (info.ancho as f32, info.alto as f32);
            let recorte = RECT {
                left: (e.x * w).round() as i32 & !1,
                top: (e.y * h).round() as i32 & !1,
                right: (((e.x + e.w) * w).round()).min(w) as i32,
                bottom: (((e.y + e.h) * h).round()).min(h) as i32,
            };
            let fin = trozo.fin.min(info.dur);
            ir_a(&r, trozo.ini)?;
            let mut primero = None;
            let mut fin_trozo = acum;
            loop {
                if pr.cancelar.load(Relaxed) {
                    return Err(error("Cancelado"));
                }
                let fuente = siguiente(&r, VIDEO)?.filter(|(t, _)| *t < fin);
                if let Some((t, _)) = &fuente
                    && *t + cuadro / 2 < trozo.ini
                {
                    continue;
                }
                let Some((t, m)) = &fuente else { break };
                let base = *primero.get_or_insert_with(|| {
                    // El sonido de este trozo arranca justo con su primera imagen.
                    let mut a = Sonido::abrir(&trozo.origen);
                    if let Some(a) = &mut a {
                        let _ = a.ir(*t);
                    }
                    sonidos.lista.push_back(Tramo { r: a, ini: *t - acum, total: (acum + fin - *t) * HZ / SEG });
                    *t
                });
                let mut td = D3D11_TEXTURE2D_DESC::default();
                textura_de(m)?.0.GetDesc(&mut td);
                if comp.as_ref().is_none_or(|(_, tam)| *tam != (td.Width, td.Height)) {
                    comp = Some((Compositor::nuevo(&dev, &ctx, (td.Width, td.Height), recorte, &f)?, (td.Width, td.Height)));
                    pintados.clear();
                    capa = None;
                }
                let Some((c, _)) = &comp else { return Err(error("sin compositor")) };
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
                cod.enviar(&destino, acum + *t - base, cuadro)?;
                fin_trozo = acum + *t - base + cuadro;
                let hecho = (hecho_antes + *t - trozo.ini) as f64 / total as f64;
                pr.mil.store((hecho * 1000.0).clamp(0.0, 999.0) as u32, Relaxed);
                escribir(&mut listos, &mut escritor, &mut sonidos, ruta, &f, cuadro, p.separar)?;
            }
            // El sonido de este trozo acaba donde acabó su imagen.
            if primero.is_some()
                && let Some(s) = sonidos.lista.back_mut()
            {
                s.total = fin_trozo * HZ / SEG;
            }
            acum = fin_trozo;
            hecho_antes += trozo.fin - trozo.ini;
        }
        cod.vaciar(|p| listos.push(p))?;
        escribir(&mut listos, &mut escritor, &mut sonidos, ruta, &f, cuadro, p.separar)?;
        let mut w = escritor.ok_or_else(|| error("El trozo elegido no tiene imágenes"))?;
        sonidos.escribir(&mut w, acum * HZ / SEG)?;
        w.terminar()
    }
}

/// Escribe los fotogramas ya comprimidos y el sonido que les corresponde.
fn escribir(
    listos: &mut Vec<Paquete>,
    escritor: &mut Option<Escritor>,
    sonidos: &mut Sonidos,
    ruta: &Path,
    f: &Formato,
    cuadro: i64,
    separar: bool,
) -> Result<()> {
    for mut q in listos.drain(..) {
        q.dur = cuadro;
        if escritor.is_none() {
            *escritor = Some(Escritor::abrir(ruta, f, &q, separar, false)?);
        }
        if let Some(w) = escritor {
            w.video(&q)?;
            sonidos.escribir(w, q.t * HZ / SEG)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod pruebas {
    use super::*;
    fn pedido(alto: u32, megas: u32, encuadre: Encuadre) -> Pedido {
        let trozos = vec![Trozo { origen: "".into(), ini: 0, fin: 30 * SEG }];
        Pedido { trozos, carpeta: "".into(), encuadre, alto, megas, trazos: vec![], vol: [1.0; 2], separar: false }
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
