//! Grabación manual: empieza y termina cuando el usuario quiere.
//!
//! Aprovecha lo que ya captura la repetición, pero lo va escribiendo en el disco, así que puede durar
//! horas sin gastar memoria.
use crate::guardar::{Escritor, a_i16, duracion, nombre_libre};
use crate::motor::{Estado, Fuente, HZ, Paquete, SEG, bloquear};
use crate::sistema::{ahora, espacio_libre, iniciar_com};
use crate::{etiquetas, galeria, juego, mp4};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

const BLOQUE: usize = HZ as usize / 10; // 0,1 s de audio
const TECHO: f32 = 0.891; // -1 dB
const ESPACIO_MINIMO: u64 = 1 << 30; // 1 GB

/// Empieza una grabación o detiene la que haya.
pub fn alternar(est: &Arc<Estado>) {
    if est.libre_activa.load(Relaxed) {
        est.libre.store(false, Relaxed);
        return;
    }
    if !est.grabando.load(Relaxed) {
        est.avisar("Reanuda la captura para poder grabar");
        return;
    }
    if est.libre_activa.swap(true, Relaxed) {
        return;
    }
    est.libre.store(true, Relaxed);
    est.libre_segundos.store(0, Relaxed);
    est.libre_bytes.store(0, Relaxed);
    let est = est.clone();
    std::thread::spawn(move || {
        iniciar_com();
        // Si la pantalla cambia de resolución a mitad, se cierra el archivo y se sigue en otro.
        loop {
            match grabar(&est) {
                Ok(Fin::Cambio) if est.libre.load(Relaxed) && est.grabando.load(Relaxed) => continue,
                Ok(Fin::SinEspacio(s)) => est.avisar(format!("Disco casi lleno: grabación guardada ({})", duracion(s))),
                Ok(Fin::Parada(s)) => est.avisar(format!("Grabación guardada ({})", duracion(s))),
                Ok(Fin::Cambio) => est.avisar("Grabación guardada"),
                Err(e) => est.avisar(format!("Error en la grabación: {e}")),
            }
            break;
        }
        est.libre.store(false, Relaxed);
        est.libre_activa.store(false, Relaxed);
        galeria::avisar_espacio(&est);
    });
}

const A_MEDIAS: &str = ".guardando.mp4";

/// Grabaciones y clips que se quedaron a medias porque se apagó el PC o se cerró el programa de golpe.
/// Hay que mirarlo antes de poder empezar otra grabación, para no confundirlas.
pub fn a_medias(carpeta: &Path) -> Vec<PathBuf> {
    let lista = std::fs::read_dir(carpeta).into_iter().flatten().flatten();
    lista
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.ends_with(A_MEDIAS) && (n.starts_with("Grabación ") || n.starts_with("Clip "))
        })
        .map(|e| e.path())
        .collect()
}

/// Las convierte en vídeos normales, con su nombre y su fecha.
pub fn recuperar(est: &Estado, rutas: Vec<PathBuf>) {
    let mut salvadas = vec![];
    for r in rutas {
        let fecha = r.metadata().and_then(|m| m.modified());
        let Ok(Some(s)) = mp4::recuperar(&r) else { continue };
        let nombre = r.file_name().unwrap_or_default().to_string_lossy().to_string();
        let base = nombre.trim_end_matches(A_MEDIAS);
        let mut destino = r.with_file_name(format!("{base}.mp4"));
        let mut n = 2;
        while destino.exists() {
            destino = r.with_file_name(format!("{base} ({n}).mp4"));
            n += 1;
        }
        if let (Ok(t), Ok(f)) = (fecha, std::fs::OpenOptions::new().write(true).open(&r)) {
            let _ = f.set_modified(t);
        }
        if std::fs::rename(&r, &destino).is_ok() {
            salvadas.push(s.round() as u32);
        }
    }
    match salvadas[..] {
        [] => {}
        [s] => est.avisar(format!("Recuperada una grabación que se cortó ({})", duracion(s))),
        _ => est.avisar(format!("Recuperadas {} grabaciones que se cortaron", salvadas.len())),
    }
}

enum Fin {
    Parada(u32),
    SinEspacio(u32),
    Cambio,
}

/// Junta el micrófono y el PC según van llegando y entrega bloques listos para guardar.
struct Mezcla {
    ini: i64,
    origen: i64,             // muestra que ocupa el principio de `partes`
    partes: [Vec<f32>; 2],   // voz y juego
    ultimo: [i64; 2],        // hora del último trozo leído de cada fuente
    sigue: [Option<i64>; 2], // muestra donde debería empezar el siguiente trozo
    ganancia: Option<f32>,
}
impl Mezcla {
    fn nueva(ini: i64) -> Self {
        Mezcla { ini, origen: 0, partes: Default::default(), ultimo: [ini - SEG; 2], sigue: [None; 2], ganancia: None }
    }
    fn leer(&mut self, n: usize, f: &Fuente, vol: f32) {
        let nuevos: Vec<_> = {
            let a = bloquear(&f.anillo);
            let i = a.trozos.partition_point(|t| t.t <= self.ultimo[n]);
            a.trozos.iter().skip(i).cloned().collect()
        };
        for t in nuevos {
            self.ultimo[n] = t.t;
            let pos = ((t.t - self.ini) as i128 * HZ as i128 / SEG as i128) as i64;
            let pos = match self.sigue[n] {
                Some(s) if (s - pos).abs() < HZ / 50 => s,
                _ => pos,
            };
            let largo = t.datos.len() as i64 / 2;
            self.sigue[n] = Some(pos + largo);
            let a = pos.max(self.origen);
            if a >= pos + largo {
                continue;
            }
            let (d, fin) = ((a - self.origen) as usize * 2, (pos + largo - self.origen) as usize * 2);
            let parte = &mut self.partes[n];
            if parte.len() < fin {
                parte.resize(fin, 0.0);
            }
            for (x, s) in parte[d..fin].iter_mut().zip(&t.datos[(a - pos) as usize * 2..]) {
                *x += *s as f32 / 32768.0 * vol;
            }
        }
    }
    /// Saca `n` muestras: la mezcla, el juego y la voz. Si algo se va a pasar de volumen, baja antes y
    /// con suavidad, y se recupera muy despacio (1 dB por segundo): no satura ni se nota el cambio.
    /// Las tres pistas llevan la misma bajada, así que el juego más la voz suenan igual que la mezcla.
    fn sacar(&mut self, n: usize) -> [Vec<i16>; 3] {
        for p in &mut self.partes {
            if p.len() < (n + BLOQUE) * 2 {
                p.resize((n + BLOQUE) * 2, 0.0);
            }
        }
        let [voz, juego] = &mut self.partes;
        let cabe = |de: usize, a: usize| TECHO / voz[de..a].iter().zip(&juego[de..a]).fold(TECHO, |m, (v, j)| m.max((v + j).abs()));
        let limite = cabe(0, n * 2).min(cabe(n * 2, (n + BLOQUE) * 2));
        let g0 = self.ganancia.unwrap_or(limite); // el primer bloque ya empieza con el volumen correcto
        let g1 = limite.min(g0 * 1.0116).min(1.0);
        self.ganancia = Some(g1);
        self.origen += n as i64;
        let mut sal: [Vec<i16>; 3] = Default::default();
        for (i, (v, j)) in voz.drain(..n * 2).zip(juego.drain(..n * 2)).enumerate() {
            let g = g0 + (g1 - g0) * (i / 2) as f32 / n as f32;
            for (s, x) in sal.iter_mut().zip([v + j, j, v]) {
                s.push(a_i16(x * g));
            }
        }
        sal
    }
}

fn grabar(est: &Estado) -> Result<Fin, String> {
    // Espera al primer fotograma clave (tras un cambio de resolución puede tardar un poco).
    let espera = Instant::now();
    let (serie, formato, primero) = loop {
        {
            let v = bloquear(&est.video);
            if let Some(p) = v.paquetes.iter().rev().find(|p| p.clave) {
                break (v.serie, v.formato, p.clone());
            }
        }
        if espera.elapsed() > Duration::from_secs(10) || !est.libre.load(Relaxed) {
            return Err("no llega imagen de la pantalla".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let carpeta = est.config().carpeta;
    let destino = nombre_libre(&carpeta, "Grabación")?;
    let temporal = destino.with_extension("guardando.mp4");
    let mut w = Escritor::abrir(&temporal, &formato, &primero, est.config().separar(), true).map_err(|e| e.message())?;
    est.avisar("Grabación empezada");

    let ini = primero.t;
    let mut m = Mezcla::nueva(ini);
    let (mut ultimo, mut fin_video) = (ini - 1, ini);
    let mut revision = Instant::now();
    let mut lleno = false;
    let mut parar: Option<i64> = None;
    let mut fallo = None;
    let cambio = loop {
        std::thread::sleep(Duration::from_millis(50));
        if parar.is_none() && (lleno || !est.libre.load(Relaxed)) {
            parar = Some(ahora());
        }
        // Se escribe con medio segundo de retraso, cuando ya llegó todo el audio de ese momento.
        let hasta = parar.unwrap_or(i64::MAX).min(ahora() - SEG / 2);
        let (cambio, nuevos): (bool, Vec<Paquete>) = {
            let v = bloquear(&est.video);
            let i = v.paquetes.partition_point(|p| p.t <= ultimo);
            let n = v.paquetes.iter().skip(i).take_while(|p| p.t < hasta).cloned().collect();
            (v.serie != serie, n)
        };
        if cambio {
            break true;
        }
        let c = est.config();
        m.leer(0, &est.mic, c.vol_mic);
        m.leer(1, &est.pc, c.vol_pc);
        let r = (|| {
            for p in &nuevos {
                w.video(p)?;
                (ultimo, fin_video) = (p.t, p.t + p.dur);
                est.libre_bytes.fetch_add(p.datos.len() as u64, Relaxed);
            }
            while ini + (m.origen + BLOQUE as i64) * SEG / HZ < hasta.min(fin_video) {
                let [mezcla, juego, voz] = m.sacar(BLOQUE);
                w.audio([&mezcla, &juego, &voz])?;
            }
            windows::core::Result::Ok(())
        })();
        if let Err(e) = r {
            fallo = Some(e.message());
            break false;
        }
        est.libre_segundos.store(((fin_video - ini) / SEG) as u32, Relaxed);
        if parar.is_some_and(|p| ahora() - SEG / 2 >= p) {
            break false;
        }
        if revision.elapsed() > Duration::from_secs(3) {
            revision = Instant::now();
            lleno = espacio_libre(&carpeta).is_some_and(|b| b < ESPACIO_MINIMO);
            // Se apunta ya con el nombre final: si se va la luz, la grabación recuperada conserva su juego.
            if let Some(j) = juego::entre(est, ini, fin_video) {
                etiquetas::poner_juego(std::slice::from_ref(&destino), &j);
            }
        }
    };
    // El audio que falta hasta el último fotograma.
    let total = (fin_video - ini) * HZ / SEG;
    while fallo.is_none() && m.origen < total {
        let n = ((total - m.origen) as usize).min(BLOQUE);
        let [mezcla, juego, voz] = m.sacar(n);
        if let Err(e) = w.audio([&mezcla, &juego, &voz]) {
            fallo = Some(e.message());
        }
    }
    let cierre = w.terminar().map_err(|e| e.message());
    if let Err(e) = cierre {
        // No se borra: lo que llegó al disco se recupera la próxima vez que se abra el programa.
        return Err(format!("{}. Al volver a abrir GTT se recuperará lo grabado", fallo.unwrap_or(e)));
    }
    if let Some(j) = juego::entre(est, ini, fin_video) {
        etiquetas::poner_juego(std::slice::from_ref(&destino), &j);
    }
    std::fs::rename(&temporal, &destino).map_err(|e| e.to_string())?;
    if let Some(e) = fallo {
        return Err(format!("{e} (se guardó lo grabado hasta ese momento)"));
    }
    let s = ((fin_video - ini) as f64 / SEG as f64).round() as u32;
    Ok(if cambio {
        Fin::Cambio
    } else if lleno {
        Fin::SinEspacio(s)
    } else {
        Fin::Parada(s)
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn limita_sin_saturar_y_conserva_lo_bajo() {
        // Señal baja: sale igual que entra, y cada parte en su pista.
        let mut m = Mezcla::nueva(0);
        m.partes = [vec![0.25; BLOQUE * 6], vec![0.125; BLOQUE * 6]];
        let [mezcla, juego, voz] = m.sacar(BLOQUE);
        assert!(mezcla.iter().all(|x| (*x - 12288).abs() <= 1));
        assert!(juego.iter().all(|x| (*x - 4096).abs() <= 1) && voz.iter().all(|x| (*x - 8192).abs() <= 1));
        // Un golpe al doble del máximo: nunca pasa del techo, ni en la bajada.
        let mut m = Mezcla::nueva(0);
        m.partes[0] = vec![0.5; BLOQUE * 2 * 5];
        m.partes[0][BLOQUE * 2 * 2..BLOQUE * 2 * 3].fill(2.0);
        let max = (TECHO * 32767.0) as i32 + 2;
        for _ in 0..5 {
            assert!(m.sacar(BLOQUE)[0].iter().all(|x| (*x as i32).abs() <= max));
        }
        assert_eq!(m.origen, 5 * BLOQUE as i64);
        // Si empieza fuerte desde el primer instante, tampoco.
        let mut m = Mezcla::nueva(0);
        m.partes[1] = vec![3.0; BLOQUE * 2 * 3];
        assert!(m.sacar(BLOQUE)[0].iter().all(|x| (*x as i32).abs() <= max));
    }
}
