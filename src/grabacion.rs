//! Grabación manual: empieza y termina cuando el usuario quiere.
//!
//! Aprovecha lo que ya captura la repetición, pero lo va escribiendo en el disco, así que puede durar
//! horas sin gastar memoria.
use crate::guardar::{Escritor, duracion, nombre_libre};
use crate::motor::{Estado, Fuente, HZ, Paquete, SEG, bloquear};
use crate::sistema::{ahora, espacio_libre, iniciar_com};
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
    });
}

enum Fin {
    Parada(u32),
    SinEspacio(u32),
    Cambio,
}

/// Suma el micrófono y el PC según van llegando y entrega bloques listos para guardar.
struct Mezcla {
    ini: i64,
    origen: i64, // muestra que ocupa el principio de `suma`
    suma: Vec<f32>,
    ultimo: [i64; 2],        // hora del último trozo leído de cada fuente
    sigue: [Option<i64>; 2], // muestra donde debería empezar el siguiente trozo
    ganancia: Option<f32>,
}
impl Mezcla {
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
            if self.suma.len() < fin {
                self.suma.resize(fin, 0.0);
            }
            for (x, s) in self.suma[d..fin].iter_mut().zip(&t.datos[(a - pos) as usize * 2..]) {
                *x += *s as f32 / 32768.0 * vol;
            }
        }
    }
    /// Saca `n` muestras. Si algo se va a pasar de volumen, baja antes y con suavidad, y se recupera
    /// muy despacio (1 dB por segundo): no satura ni se nota el cambio.
    fn sacar(&mut self, n: usize) -> Vec<i16> {
        if self.suma.len() < (n + BLOQUE) * 2 {
            self.suma.resize((n + BLOQUE) * 2, 0.0);
        }
        let cabe = |v: &[f32]| TECHO / v.iter().fold(TECHO, |a, x| a.max(x.abs()));
        let limite = cabe(&self.suma[..n * 2]).min(cabe(&self.suma[n * 2..(n + BLOQUE) * 2]));
        let g0 = self.ganancia.unwrap_or(limite); // el primer bloque ya empieza con el volumen correcto
        let g1 = limite.min(g0 * 1.0116).min(1.0);
        self.ganancia = Some(g1);
        self.origen += n as i64;
        self.suma
            .drain(..n * 2)
            .enumerate()
            .map(|(i, x)| {
                let g = g0 + (g1 - g0) * (i / 2) as f32 / n as f32;
                (x * g * 32767.0).round().clamp(-32767.0, 32767.0) as i16
            })
            .collect()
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
    let w = Escritor::abrir(&temporal, &formato, &primero).map_err(|e| e.message())?;
    est.avisar("Grabación empezada");

    let ini = primero.t;
    let mut m = Mezcla { ini, origen: 0, suma: vec![], ultimo: [ini - SEG; 2], sigue: [None; 2], ganancia: None };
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
                let t = m.origen;
                w.audio(&m.sacar(BLOQUE), t)?;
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
        }
    };
    // El audio que falta hasta el último fotograma.
    let total = (fin_video - ini) * HZ / SEG;
    while fallo.is_none() && m.origen < total {
        let n = ((total - m.origen) as usize).min(BLOQUE);
        let t = m.origen;
        if let Err(e) = w.audio(&m.sacar(n), t) {
            fallo = Some(e.message());
        }
    }
    let cierre = w.terminar().map_err(|e| e.message());
    if let Err(e) = cierre {
        let _ = std::fs::remove_file(&temporal);
        return Err(fallo.unwrap_or(e));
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
        let nueva = || Mezcla { ini: 0, origen: 0, suma: vec![], ultimo: [0; 2], sigue: [None; 2], ganancia: None };
        // Señal baja: sale igual que entra.
        let mut m = nueva();
        m.suma = vec![0.25; BLOQUE * 6];
        assert!(m.sacar(BLOQUE).iter().all(|x| (*x - 8192).abs() <= 1));
        // Un golpe al doble del máximo: nunca pasa del techo, ni en la bajada.
        let mut m = nueva();
        m.suma = vec![0.5; BLOQUE * 2 * 5];
        m.suma[BLOQUE * 2 * 2..BLOQUE * 2 * 3].fill(2.0);
        let max = (TECHO * 32767.0) as i32 + 2;
        for _ in 0..5 {
            assert!(m.sacar(BLOQUE).iter().all(|x| (*x as i32).abs() <= max));
        }
        assert_eq!(m.origen, 5 * BLOQUE as i64);
        // Si empieza fuerte desde el primer instante, tampoco.
        let mut m = nueva();
        m.suma = vec![3.0; BLOQUE * 2 * 3];
        assert!(m.sacar(BLOQUE).iter().all(|x| (*x as i32).abs() <= max));
    }
}
