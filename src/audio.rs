//! Captura del micrófono y del sonido del PC con WASAPI.
use crate::config::SIN_MIC;
use crate::motor::{Estado, Fuente, HZ, SEG, Trozo, bloquear};
use crate::sistema::{ahora, id_dispositivo, iniciar_com};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::{HSTRING, Interface, Result};

pub fn hilo(est: Arc<Estado>, es_pc: bool) {
    iniciar_com();
    let fuente = if es_pc { &est.pc } else { &est.mic };
    while !est.salir.load(Relaxed) {
        let generacion = est.gen_audio.load(Relaxed);
        let cfg = est.config();
        let activa = est.grabando.load(Relaxed) && if es_pc { cfg.grabar_pc } else { cfg.mic != SIN_MIC };
        fuente.nivel.store(0, Relaxed);
        if !activa {
            bloquear(&fuente.error).clear();
            bloquear(&fuente.anillo).trozos.clear();
            while est.gen_audio.load(Relaxed) == generacion && !est.salir.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
            continue;
        }
        if let Err(e) = capturar(&est, fuente, es_pc, &cfg.mic, generacion) {
            *bloquear(&fuente.error) = e.message();
            std::thread::sleep(Duration::from_secs(1)); // p. ej. se desconectó: se reintenta
        }
    }
}

fn capturar(est: &Estado, fuente: &Fuente, es_pc: bool, mic: &str, generacion: u64) -> Result<()> {
    unsafe {
        let lista: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let flujo = if es_pc { eRender } else { eCapture };
        let predeterminado = es_pc || mic.is_empty();
        let disp = if predeterminado {
            lista.GetDefaultAudioEndpoint(flujo, eConsole)?
        } else {
            lista.GetDevice(&HSTRING::from(mic))?
        };
        let id = id_dispositivo(&disp)?;

        // 48 kHz estéreo de 16 bits; Windows convierte si el dispositivo usa otro formato.
        let fmt = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 2,
            nSamplesPerSec: HZ as u32,
            nAvgBytesPerSec: HZ as u32 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut banderas = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if es_pc {
            banderas |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        let abrir = |crudo: bool| -> Result<IAudioClient> {
            let c: IAudioClient = disp.Activate(CLSCTX_ALL, None)?;
            if crudo {
                // Modo «raw»: sin filtros del sistema, la voz queda natural.
                c.cast::<IAudioClient2>()?.SetClientProperties(&AudioClientProperties {
                    cbSize: size_of::<AudioClientProperties>() as u32,
                    bIsOffload: false.into(),
                    eCategory: AudioCategory_Other,
                    Options: AUDCLNT_STREAMOPTIONS_RAW,
                })?;
            }
            c.Initialize(AUDCLNT_SHAREMODE_SHARED, banderas, 5_000_000, 0, &fmt, None)?;
            Ok(c)
        };
        let cliente = if es_pc { abrir(false)? } else { abrir(true).or_else(|_| abrir(false))? };
        let captura: IAudioCaptureClient = cliente.GetService()?;
        cliente.Start()?;
        bloquear(&fuente.error).clear();

        let mut revision = Instant::now();
        let mut nivel = 0f32;
        while est.gen_audio.load(Relaxed) == generacion && !est.salir.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            nivel *= 0.85;
            while captura.GetNextPacketSize()? > 0 {
                let (mut datos, mut n, mut flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                captura.GetBuffer(&mut datos, &mut n, &mut flags, None, Some(&mut qpc))?;
                let silencio = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let v: Arc<[i16]> = if silencio || datos.is_null() {
                    vec![0; n as usize * 2].into()
                } else {
                    std::slice::from_raw_parts(datos as *const i16, n as usize * 2).into()
                };
                captura.ReleaseBuffer(n)?;
                let sin_hora = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || qpc == 0;
                let t = if sin_hora { ahora() - n as i64 * SEG / HZ } else { qpc as i64 };
                let pico = v.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0;
                nivel = nivel.max(pico);
                let segundos = bloquear(&est.cfg).segundos;
                bloquear(&fuente.anillo).meter(Trozo { t, datos: v }, segundos);
            }
            fuente.nivel.store(nivel.to_bits(), Relaxed);
            // Si cambias de altavoces o de micrófono predeterminado, se pasa al nuevo.
            if predeterminado && revision.elapsed() > Duration::from_secs(1) {
                revision = Instant::now();
                if id_dispositivo(&lista.GetDefaultAudioEndpoint(flujo, eConsole)?)? != id {
                    break;
                }
            }
        }
        let _ = cliente.Stop();
        Ok(())
    }
}
