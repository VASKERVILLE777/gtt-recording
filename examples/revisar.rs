//! Comprueba un clip sin reproducirlo: `cargo run --example revisar -- clip.mp4 [imagen.bmp]`
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, Interface, Result};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn tipo(mayor: &GUID, sub: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, mayor)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        Ok(t)
    }
}

fn leer(r: &IMFSourceReader, s: u32, mut f: impl FnMut(i64, &[u8])) -> Result<()> {
    unsafe {
        loop {
            let (mut fl, mut t, mut m) = (0, 0, None);
            r.ReadSample(s, 0, None, Some(&mut fl), Some(&mut t), Some(&mut m))?;
            if let Some(m) = m {
                let b = m.ConvertToContiguousBuffer()?;
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n))?;
                f(t, std::slice::from_raw_parts(p, n as usize));
                b.Unlock()?;
            }
            if fl & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
        }
    }
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let mut at = None;
        MFCreateAttributes(&mut at, 1)?;
        at.as_ref().unwrap().SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let abrir = || MFCreateSourceReaderFromURL(&HSTRING::from(&a[1]), at.as_ref());

        let r = abrir()?;
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        r.SetStreamSelection(VIDEO, true)?;
        r.SetCurrentMediaType(VIDEO, None, &tipo(&MFMediaType_Video, &MFVideoFormat_RGB32)?)?;
        let t = r.GetCurrentMediaType(VIDEO)?;
        let tam = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let nativo = r.GetNativeMediaType(VIDEO, 0)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
        println!("medidas del archivo: {}x{}", nativo >> 32, nativo as u32);
        let (w, h) = ((tam >> 32) as usize, (tam & 0xffff_ffff) as usize);
        let (mut n, mut antes, mut max, mut primero, mut ultimo) = (0, None, 0, -1, 0);
        let mut imagen = Vec::new();
        leer(&r, VIDEO, |t, d| {
            if primero < 0 {
                primero = t;
            }
            if let Some(x) = antes {
                max = max.max(t - x);
            }
            (antes, ultimo) = (Some(t), t);
            n += 1;
            if n == 90 {
                imagen = d.to_vec();
            }
        })?;
        println!("video {w}x{h}: {n} fotogramas, de {:.3} a {:.3} s, hueco máximo {:.1} ms", primero as f64 / 1e7, ultimo as f64 / 1e7, max as f64 / 1e4);

        // Cómo ve Windows las pistas: posición, número en el archivo y si es de las que suenan por defecto.
        let mut p = std::ptr::null_mut();
        r.GetServiceForStream(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &GUID::zeroed(), &IMFMediaSource::IID, &mut p)?;
        let d = IMFMediaSource::from_raw(p).CreatePresentationDescriptor()?;
        for i in 0..d.GetStreamDescriptorCount()? {
            let (mut puesta, mut s) = (Default::default(), None);
            d.GetStreamDescriptorByIndex(i, &mut puesta, &mut s)?;
            println!("posición {i}: pista {}, por defecto {}", s.unwrap().GetStreamIdentifier()?, puesta.as_bool());
        }

        // Todas las pistas de sonido: la mezcla y, si las hay, el juego y la voz.
        let es_audio = |i: u32| Some(r.GetNativeMediaType(i, 0).ok()?.GetMajorType().ok()? == MFMediaType_Audio);
        for i in (0..16).map_while(|i| Some((i, es_audio(i)?))).filter(|x| x.1).map(|x| x.0) {
            let r = abrir()?;
            r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            r.SetStreamSelection(i, true)?;
            r.SetCurrentMediaType(i, None, &tipo(&MFMediaType_Audio, &MFAudioFormat_PCM)?)?;
            let (mut pico, mut suma, mut k) = (0i32, 0f64, 0u64);
            leer(&r, i, |_, d| {
                for s in d.chunks_exact(2) {
                    let x = i16::from_le_bytes([s[0], s[1]]) as i32;
                    pico = pico.max(x.abs());
                    suma += (x as f64).powi(2);
                    k += 1;
                }
            })?;
            let media = (suma / k.max(1) as f64).sqrt() / 32768.0;
            println!("audio (pista {i}): {:.3} s, pico {:.4}, media {media:.5}", k as f64 / 96000.0, pico as f64 / 32768.0);
        }

        if let (Some(dest), false) = (a.get(2), imagen.is_empty()) {
            // BMP reducido a un tercio.
            let (w2, h2) = (w / 3, h / 3);
            // Cada fila puede llevar relleno hasta un múltiplo de 16 píxeles.
            let paso = if imagen.len() == w * h * 4 { w * 4 } else { w.next_multiple_of(16) * 4 };
            let mut b = Vec::with_capacity(54 + w2 * h2 * 4);
            b.extend(b"BM");
            for x in [(54 + w2 * h2 * 4) as u32, 0, 54, 40, w2 as u32, (-(h2 as i32)) as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
                b.extend(x.to_le_bytes());
            }
            for y in 0..h2 {
                for x in 0..w2 {
                    let i = y * 3 * paso + x * 12;
                    b.extend(&imagen[i..i + 4]);
                }
            }
            std::fs::write(dest, b).expect("no pude escribir la imagen");
        }
    }
    Ok(())
}
