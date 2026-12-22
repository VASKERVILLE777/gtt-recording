//! Captura la pantalla y la comprime en H.264 con la tarjeta gráfica.
use crate::config::Config;
use crate::motor::{Estado, Formato, Paquete, SEG, bloquear};
use crate::sistema::{self, ahora, iniciar_com};
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{E_FAIL, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Error, GUID, Interface, Result, factory};

pub fn hilo(est: Arc<Estado>) {
    iniciar_com();
    unsafe {
        timeBeginPeriod(1);
    }
    while !est.salir.load(Relaxed) {
        let generacion = est.gen_video.load(Relaxed);
        if !est.grabando.load(Relaxed) {
            bloquear(&est.video).paquetes.clear();
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let cfg = est.config();
        if let Err(e) = capturar(&est, &cfg, generacion) {
            *bloquear(&est.error_video) = e.message();
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

pub fn error(m: &str) -> Error {
    Error::new(E_FAIL, m)
}

pub fn par(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

/// Tipo de vídeo de Media Foundation (también lo usa el guardado del clip).
pub fn tipo_video(subtipo: &GUID, f: &Formato) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtipo)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, par(f.ancho, f.alto))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, par(f.fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, par(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        if *subtipo == MFVideoFormat_H264 {
            t.SetUINT32(&MF_MT_AVG_BITRATE, f.bitrate)?;
            t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        Ok(t)
    }
}

pub fn crear_gpu() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let (mut d, mut c) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d),
            None,
            Some(&mut c),
        )?;
        let (d, c) = (d.ok_or_else(|| error("sin GPU"))?, c.ok_or_else(|| error("sin GPU"))?);
        let _ = c.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        Ok((d, c))
    }
}

pub fn crear_gestor(dev: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    unsafe {
        let (mut token, mut g) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut g)?;
        let g = g.ok_or_else(|| error("sin gestor de GPU"))?;
        g.ResetDevice(dev, token)?;
        Ok(g)
    }
}

/// Reserva de imágenes NV12: cada una vuelve sola cuando el codificador termina con ella.
pub fn crear_reserva(gestor: &IMFDXGIDeviceManager, f: &Formato) -> Result<IMFVideoSampleAllocatorEx> {
    unsafe {
        let mut p = std::ptr::null_mut();
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut p)?;
        let reserva = IMFVideoSampleAllocatorEx::from_raw(p);
        reserva.SetDirectXManager(gestor)?;
        let mut at = None;
        MFCreateAttributes(&mut at, 2)?;
        let at = at.ok_or_else(|| error("sin atributos"))?;
        at.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)?;
        at.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
        reserva.InitializeSampleAllocatorEx(4, 16, &at, &tipo_video(&MFVideoFormat_NV12, f)?)?;
        Ok(reserva)
    }
}

/// Textura de la tarjeta gráfica que hay dentro de una muestra, y su posición en ella.
pub fn textura_de(muestra: &IMFSample) -> Result<(ID3D11Texture2D, u32)> {
    unsafe {
        let buf: IMFDXGIBuffer = muestra.GetBufferByIndex(0)?.cast()?;
        let mut p = std::ptr::null_mut();
        buf.GetResource(&ID3D11Texture2D::IID, &mut p)?;
        Ok((ID3D11Texture2D::from_raw(p), buf.GetSubresourceIndex()?))
    }
}

/// Prepara una muestra como destino del procesador de vídeo.
pub fn vista_salida(
    dev: &ID3D11VideoDevice,
    lista: &ID3D11VideoProcessorEnumerator,
    muestra: &IMFSample,
) -> Result<ID3D11VideoProcessorOutputView> {
    unsafe {
        let (tex, sub) = textura_de(muestra)?;
        let mut desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC::default();
        let mut td = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut td);
        if td.ArraySize > 1 {
            desc.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2DARRAY;
            desc.Anonymous.Texture2DArray = D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: sub, ArraySize: 1 };
        } else {
            desc.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
        }
        let mut salida = None;
        dev.CreateVideoProcessorOutputView(&tex, lista, &desc, Some(&mut salida))?;
        salida.ok_or_else(|| error("sin vista de salida"))
    }
}

/// Vista previa: la tarjeta gráfica reduce la imagen con mipmaps y solo se lee una miniatura
/// de unos 480 píxeles de ancho, unas cuatro veces por segundo y solo mientras se está mirando.
struct Previa {
    grande: ID3D11Texture2D,
    vista: ID3D11ShaderResourceView,
    lectura: ID3D11Texture2D,
    nivel: u32,
    tam: (usize, usize),
    ultima: Instant,
    copiada: bool, // la copia de la GPU está hecha y falta leerla
    numero: u64,
}

impl Previa {
    fn nueva(dev: &ID3D11Device, (w, h): (u32, u32)) -> Result<Self> {
        let mut nivel = 0;
        while (w >> nivel) > 480 || (h >> nivel) > 320 {
            nivel += 1;
        }
        let tam = (((w >> nivel).max(1)) as usize, ((h >> nivel).max(1)) as usize);
        unsafe {
            let mut grande = None;
            dev.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: nivel + 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut grande),
            )?;
            let grande = grande.ok_or_else(|| error("sin textura"))?;
            let mut vista = None;
            dev.CreateShaderResourceView(&grande, None, Some(&mut vista))?;
            let mut lectura = None;
            dev.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: tam.0 as u32,
                    Height: tam.1 as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut lectura),
            )?;
            Ok(Previa {
                grande,
                vista: vista.ok_or_else(|| error("sin vista"))?,
                lectura: lectura.ok_or_else(|| error("sin textura"))?,
                nivel,
                tam,
                ultima: Instant::now(),
                copiada: false,
                numero: 0,
            })
        }
    }

    /// Se lee lo que la GPU copió la vez anterior (así nunca hay que esperarla) y se pide la siguiente copia.
    fn atender(&mut self, est: &Estado, ctx: &ID3D11DeviceContext, pantalla: &ID3D11Texture2D) {
        if self.ultima.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.ultima = Instant::now();
        unsafe {
            if self.copiada {
                self.copiada = false;
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                if ctx.Map(&self.lectura, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_ok() {
                    let (w, h) = self.tam;
                    let mut rgba = vec![0u8; w * h * 4];
                    for y in 0..h {
                        let fila = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * 4);
                        for (d, o) in rgba[y * w * 4..(y + 1) * w * 4].chunks_exact_mut(4).zip(fila.chunks_exact(4)) {
                            d.copy_from_slice(&[o[2], o[1], o[0], 255]);
                        }
                    }
                    ctx.Unmap(&self.lectura, 0);
                    self.numero += 1;
                    *bloquear(&est.vista) = crate::motor::Vista { ancho: w, alto: h, rgba, numero: self.numero };
                }
            }
            // Solo se trabaja si la ventana está enseñando la vista previa.
            if est.vista_pedida.swap(false, Relaxed) {
                ctx.CopySubresourceRegion(&self.grande, 0, 0, 0, 0, pantalla, 0, None);
                ctx.GenerateMips(&self.vista);
                ctx.CopySubresourceRegion(&self.lectura, 0, 0, 0, 0, &self.grande, self.nivel, None);
                self.copiada = true;
            }
        }
    }
}

/// Convierte los fotogramas de la pantalla (BGRA) a NV12, que es lo que entiende el codificador.
struct Conversor {
    dev: ID3D11VideoDevice,
    ctx: ID3D11VideoContext,
    lista: ID3D11VideoProcessorEnumerator,
    proc_: ID3D11VideoProcessor,
    entrada: ID3D11VideoProcessorInputView,
}
impl Conversor {
    fn nuevo(
        d: &ID3D11Device,
        c: &ID3D11DeviceContext,
        pantalla: &ID3D11Texture2D,
        (w, h): (u32, u32),
        f: &Formato,
    ) -> Result<Self> {
        unsafe {
            let (dev, ctx): (ID3D11VideoDevice, ID3D11VideoContext) = (d.cast()?, c.cast()?);
            let r = DXGI_RATIONAL { Numerator: f.fps, Denominator: 1 };
            let lista = dev.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: r,
                InputWidth: w,
                InputHeight: h,
                OutputFrameRate: r,
                OutputWidth: f.ancho,
                OutputHeight: f.alto,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
            let proc_ = dev.CreateVideoProcessor(&lista, 0)?;
            let mut entrada = None;
            let desc =
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            dev.CreateVideoProcessorInputView(pantalla, &lista, &desc, Some(&mut entrada))?;
            ctx.VideoProcessorSetStreamFrameFormat(&proc_, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            ctx.VideoProcessorSetStreamAutoProcessingMode(&proc_, 0, false);
            let todo = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            ctx.VideoProcessorSetStreamSourceRect(&proc_, 0, true, Some(&todo));
            // Entrada: RGB de rango completo. Salida: BT.709 de 16 a 235 (bit 2 y bits 4-5).
            ctx.VideoProcessorSetStreamColorSpace(&proc_, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            ctx.VideoProcessorSetOutputColorSpace(&proc_, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 4 | 1 << 4 });
            Ok(Self { dev, ctx, lista, proc_, entrada: entrada.ok_or_else(|| error("sin vista de entrada"))? })
        }
    }
    fn convertir(&self, muestra: &IMFSample) -> Result<()> {
        unsafe {
            let salida = vista_salida(&self.dev, &self.lista, muestra)?;
            let mut s = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.entrada.clone())),
                ..Default::default()
            }];
            let r = self.ctx.VideoProcessorBlt(&self.proc_, &salida, 0, &s);
            ManuallyDrop::drop(&mut s[0].pInputSurface);
            r
        }
    }
}

/// Codificador H.264 por hardware (NVENC, AMF o Quick Sync) a través de Media Foundation.
pub struct Codificador {
    activador: IMFActivate,
    mft: IMFTransform,
    eventos: IMFMediaEventGenerator,
    ent: u32,
    sal: u32,
    da_muestras: bool,
    tam: u32,
    pub pedidos: u32, // fotogramas que el codificador está esperando
    vacio: bool,      // ya entregó todo tras pedirle que termine
}
impl Codificador {
    pub fn nuevo(gestor: &IMFDXGIDeviceManager, f: &Formato) -> Result<Self> {
        unsafe {
            let e = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
            let s = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
            let (mut v, mut n) = (std::ptr::null_mut(), 0);
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&e),
                Some(&s),
                &mut v,
                &mut n,
            )?;
            let lista: Vec<IMFActivate> = (0..n as usize).filter_map(|i| std::ptr::read(v.add(i))).collect();
            CoTaskMemFree(Some(v as _));
            let mut ultimo = error("Tu tarjeta gráfica no tiene codificador H.264");
            for a in lista {
                match Self::configurar(&a, gestor, f) {
                    Ok(c) => return Ok(c),
                    Err(e) => {
                        ultimo = e;
                        let _ = a.ShutdownObject();
                    }
                }
            }
            Err(ultimo)
        }
    }
    fn configurar(a: &IMFActivate, gestor: &IMFDXGIDeviceManager, f: &Formato) -> Result<Self> {
        unsafe {
            let mft: IMFTransform = a.ActivateObject()?;
            mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gestor.as_raw() as usize)?;
            if let Ok(api) = mft.cast::<ICodecAPI>() {
                // Cada ajuste es opcional: si la tarjeta no lo admite, usa su valor normal.
                let pon = |id: &GUID, v: u32| {
                    let _ = api.SetValue(id, &VARIANT::from(v));
                };
                pon(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
                pon(&CODECAPI_AVEncCommonMeanBitRate, f.bitrate);
                pon(&CODECAPI_AVEncCommonMaxBitRate, f.bitrate + f.bitrate / 2);
                pon(&CODECAPI_AVEncMPVGOPSize, f.fps); // un fotograma clave por segundo
                pon(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);
            }
            let (mut e, mut s) = ([0u32], [0u32]);
            let _ = mft.GetStreamIDs(&mut e, &mut s);
            let (ent, sal) = (e[0], s[0]);
            mft.SetOutputType(sal, &tipo_video(&MFVideoFormat_H264, f)?, 0)?;
            mft.SetInputType(ent, &tipo_video(&MFVideoFormat_NV12, f)?, 0)?;
            let info = mft.GetOutputStreamInfo(sal)?;
            let da = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                activador: a.clone(),
                eventos: mft.cast()?,
                ent,
                sal,
                da_muestras: info.dwFlags & da as u32 != 0,
                tam: info.cbSize.max(f.ancho * f.alto * 3 / 2),
                pedidos: 0,
                vacio: false,
                mft,
            })
        }
    }
    fn salida(&self) -> Result<Option<Paquete>> {
        unsafe {
            let propia = if self.da_muestras {
                None
            } else {
                let m = MFCreateSample()?;
                m.AddBuffer(&MFCreateMemoryBuffer(self.tam)?)?;
                Some(m)
            };
            let mut b =
                [MFT_OUTPUT_DATA_BUFFER { dwStreamID: self.sal, pSample: ManuallyDrop::new(propia), ..Default::default() }];
            let mut st = 0;
            let r = self.mft.ProcessOutput(0, &mut b, &mut st);
            let m = ManuallyDrop::take(&mut b[0].pSample);
            drop(ManuallyDrop::take(&mut b[0].pEvents));
            if let Err(e) = r {
                if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    self.mft.SetOutputType(self.sal, &self.mft.GetOutputAvailableType(self.sal, 0)?, 0)?;
                    return Ok(None);
                }
                if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                    return Ok(None);
                }
                return Err(e);
            }
            let Some(m) = m else { return Ok(None) };
            let buf = m.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            buf.Lock(&mut p, None, Some(&mut n))?;
            let datos: Arc<[u8]> = std::slice::from_raw_parts(p, n as usize).into();
            buf.Unlock()?;
            let clave = m.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            // Algunas tarjetas dan la cabecera aparte en vez de repetirla en cada fotograma clave.
            let datos = if clave && !crate::mp4::tiene_cabecera(&datos) { self.con_cabecera(datos) } else { datos };
            Ok(Some(Paquete { t: m.GetSampleTime()?, dur: m.GetSampleDuration().unwrap_or(0), clave, datos }))
        }
    }
    fn con_cabecera(&self, datos: Arc<[u8]>) -> Arc<[u8]> {
        unsafe {
            let Ok(t) = self.mft.GetOutputCurrentType(self.sal) else { return datos };
            let mut cab = vec![0u8; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0) as usize];
            if cab.is_empty() || t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut cab, None).is_err() {
                return datos;
            }
            cab.extend_from_slice(&datos);
            cab.into()
        }
    }
    /// Atiende lo que el codificador tenga pendiente y entrega los fotogramas ya comprimidos.
    pub fn atender(&mut self, mut f: impl FnMut(Paquete)) -> Result<()> {
        unsafe {
            loop {
                let ev = match self.eventos.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                    Err(e) => return Err(e),
                };
                ev.GetStatus()?.ok()?;
                let tipo = ev.GetType()? as i32;
                if tipo == METransformNeedInput.0 {
                    self.pedidos += 1;
                } else if tipo == METransformDrainComplete.0 {
                    self.vacio = true;
                } else if tipo == METransformHaveOutput.0
                    && let Some(p) = self.salida()?
                {
                    f(p);
                }
            }
        }
    }
}
impl Codificador {
    /// Entrega una imagen. Solo se puede llamar si `pedidos` es mayor que cero.
    pub fn enviar(&mut self, m: &IMFSample, t: i64, dur: i64) -> Result<()> {
        unsafe {
            m.SetSampleTime(t)?;
            m.SetSampleDuration(dur)?;
            self.mft.ProcessInput(self.ent, m, 0)?;
        }
        self.pedidos -= 1;
        Ok(())
    }
    /// No hay más imágenes: espera a que salgan las que quedan dentro.
    pub fn vaciar(&mut self, mut f: impl FnMut(Paquete)) -> Result<()> {
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        let inicio = std::time::Instant::now();
        while !self.vacio {
            self.atender(&mut f)?;
            if inicio.elapsed() > Duration::from_secs(10) {
                return Err(error("el codificador no responde"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }
}
impl Drop for Codificador {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.activador.ShutdownObject();
        }
    }
}

/// Cierra la captura pase lo que pase (también si hay un error a mitad).
struct Captura(Direct3D11CaptureFramePool, GraphicsCaptureSession);
impl Drop for Captura {
    fn drop(&mut self) {
        let _ = self.1.Close();
        let _ = self.0.Close();
    }
}

/// Lo que se graba: una pantalla entera o una sola ventana.
enum Origen {
    Pantalla(String),
    Ventana,
}

/// Comprueba cada segundo que la pantalla (o la ventana) que se graba sigue igual.
struct Vigia {
    cambio: Arc<AtomicBool>,
    fin: Arc<AtomicBool>,
}
impl Vigia {
    fn nuevo(origen: Origen, handle: isize, tam: (u32, u32)) -> Vigia {
        let (cambio, fin) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (c, f) = (cambio.clone(), fin.clone());
        std::thread::spawn(move || {
            while !f.load(Relaxed) {
                std::thread::sleep(Duration::from_secs(1));
                let igual = match &origen {
                    Origen::Pantalla(id) => sistema::monitor(id)
                        .is_some_and(|m| m.handle == handle && sistema::resolucion(&m.id).is_none_or(|r| r == tam)),
                    Origen::Ventana => sistema::existe_ventana(handle),
                };
                if !igual {
                    c.store(true, Relaxed);
                    return;
                }
            }
        });
        Vigia { cambio, fin }
    }
}
impl Drop for Vigia {
    fn drop(&mut self) {
        self.fin.store(true, Relaxed);
    }
}

fn capturar(est: &Estado, cfg: &Config, generacion: u64) -> Result<()> {
    unsafe {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // Una ventana concreta, si se eligió; si no, la pantalla entera.
        let (item, origen, handle): (GraphicsCaptureItem, _, _) = if cfg.ventana.is_empty() {
            let mon = sistema::monitor(&cfg.monitor).ok_or_else(|| error("No encuentro ninguna pantalla"))?;
            (interop.CreateForMonitor(HMONITOR(mon.handle as _))?, Origen::Pantalla(cfg.monitor.clone()), mon.handle)
        } else {
            let v = sistema::ventana(&cfg.ventana, &cfg.ventana_exe)
                .ok_or_else(|| error(&format!("No encuentro la ventana «{}». ¿Está abierta?", cfg.ventana)))?;
            (interop.CreateForWindow(HWND(v.handle as _))?, Origen::Ventana, v.handle)
        };
        let (dev, ctx) = crear_gpu()?;
        let dxgi: IDXGIDevice = dev.cast()?;
        let dispositivo: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
        let tam = item.Size()?;
        if tam.Width < 2 || tam.Height < 2 {
            return Err(error("La ventana elegida está minimizada o no tiene tamaño"));
        }
        let (w, h) = (tam.Width as u32, tam.Height as u32);

        // El codificador necesita medidas pares y como mucho 4096 de lado.
        let mut escala = if cfg.alto > 0 && cfg.alto < h { cfg.alto as f64 / h as f64 } else { 1.0 };
        escala = escala.min(4096.0 / w as f64).min(4096.0 / h as f64);
        let pares = |x: u32| ((x as f64 * escala).round() as u32) & !1;
        let f = Formato { ancho: pares(w), alto: pares(h), fps: cfg.fps, bitrate: cfg.mbps * 1_000_000 };

        // Copia propia de la última imagen: si la pantalla no cambia, se repite.
        let mut pantalla = None;
        dev.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            },
            None,
            Some(&mut pantalla),
        )?;
        let pantalla = pantalla.ok_or_else(|| error("sin textura"))?;
        let conversor = Conversor::nuevo(&dev, &ctx, &pantalla, (w, h), &f)?;
        let mut vista = Previa::nueva(&dev, (w, h))?;

        let gestor = crear_gestor(&dev)?;
        let mut cod = Codificador::nuevo(&gestor, &f)?;

        let reserva = crear_reserva(&gestor, &f)?;

        let cola = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &dispositivo,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            3,
            tam,
        )?;
        let sesion = cola.CreateCaptureSession(&item)?;
        let _ = sesion.SetIsBorderRequired(false); // sin el borde amarillo (Windows 11)
        let _ = sesion.SetMinUpdateInterval(TimeSpan { Duration: SEG / 1000 });
        let captura = Captura(cola, sesion);
        captura.1.StartCapture()?;

        {
            let mut v = bloquear(&est.video);
            v.paquetes.clear();
            v.serie += 1;
            v.formato = f;
        }
        bloquear(&est.error_video).clear();

        let paso = SEG / f.fps as i64;
        let inicio = ahora();
        let (mut n, mut hay_imagen) = (0i64, false);
        // Si la pantalla se desconecta, vuelve o cambia de resolución, se empieza de nuevo con la actual.
        // Se vigila en otro hilo porque preguntarlo a Windows tarda y daría tirones al vídeo.
        let vigia = Vigia::nuevo(origen, handle, (tam.Width as u32, tam.Height as u32));
        while est.gen_video.load(Relaxed) == generacion && !est.salir.load(Relaxed) {
            if vigia.cambio.load(Relaxed) {
                return Err(error(if cfg.ventana.is_empty() {
                    "La pantalla cambió; reiniciando la captura"
                } else {
                    "La ventana que grabas se cerró; esperando a que vuelva"
                }));
            }
            cod.atender(|mut p| {
                p.t += inicio;
                p.dur = paso;
                let segundos = bloquear(&est.cfg).segundos;
                bloquear(&est.video).meter(p, segundos);
            })?;
            let t = ahora() - inicio;
            if t < n * paso {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            // Se queda con la imagen más reciente.
            let mut ultima = None;
            while let Ok(fr) = captura.0.TryGetNextFrame() {
                ultima = Some(fr);
            }
            if let Some(fr) = ultima {
                let c = fr.ContentSize()?;
                if c.Width != tam.Width || c.Height != tam.Height {
                    return Err(error(if cfg.ventana.is_empty() {
                        "La pantalla cambió de resolución; reiniciando"
                    } else {
                        "La ventana cambió de tamaño; reiniciando"
                    }));
                }
                let tex: ID3D11Texture2D = fr.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
                ctx.CopyResource(&pantalla, &tex);
                hay_imagen = true;
            }
            if hay_imagen {
                vista.atender(est, &ctx, &pantalla);
            }
            n = n.max(t / paso); // si el PC va justo se saltan fotogramas, sin acumular retraso
            if hay_imagen
                && cod.pedidos > 0
                && let Ok(m) = reserva.AllocateSample()
            {
                conversor.convertir(&m)?;
                cod.enviar(&m, n * paso, paso)?;
            }
            n += 1;
        }
        Ok(())
    }
}
