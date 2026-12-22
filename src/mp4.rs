//! Escribe los MP4 de forma que un apagón no se lleve la grabación.
//!
//! Mientras se graba, el vídeo se guarda en fragmentos de un segundo y cada uno lleva su propio índice.
//! Al terminar se añade al final el índice completo y todo lo anterior pasa a ser un solo bloque de
//! datos: queda un MP4 normal, sin copiar nada. Si el PC se apaga a mitad, `recuperar` hace lo mismo
//! con los fragmentos que llegaron al disco.
use std::fs::{File, OpenOptions};
use std::io::{Error, Read, Result, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const ESCALA_VIDEO: u32 = 90_000;
const ESCALA_AUDIO: u32 = 48_000;
const MUESTRAS_AAC: u32 = 1024; // muestras de sonido que lleva cada trama AAC
const MARCA: &[u8; 8] = b"GTTREC01"; // 16 bytes reservados que al final se convierten en la cabecera de los datos
const SINCRONIZAR: Duration = Duration::from_secs(2);
/// Nombres de las pistas de sonido. La primera lleva todo mezclado y es la que suena en cualquier reproductor.
pub const MEZCLA: &str = "Mezcla";
pub const JUEGO: &str = "Juego";
pub const VOZ: &str = "Voz";

#[derive(Clone, Copy, PartialEq, Debug)]
struct Muestra {
    dur: u32,
    bytes: u32,
    clave: bool,
}

#[derive(Default)]
struct Pista {
    video: bool,
    nombre: String,
    escala: u32,
    tam: (u16, u16),
    stsd: Vec<u8>, // descripción del formato, tal cual va en el archivo
    muestras: Vec<Muestra>,
    trozos: Vec<(u64, u32)>, // dónde empieza cada grupo seguido de muestras y cuántas lleva
    dur: u64,
    datos: Vec<u8>, // lo que falta por escribir
    nuevas: Vec<Muestra>,
}

// ---------- Cajas ----------

fn caja(tipo: &[u8; 4], dentro: &[&[u8]]) -> Vec<u8> {
    let n = 8 + dentro.iter().map(|d| d.len()).sum::<usize>();
    let mut v = Vec::with_capacity(n);
    v.extend((n as u32).to_be_bytes());
    v.extend(tipo);
    dentro.iter().for_each(|d| v.extend(*d));
    v
}
/// Números seguidos de 32 bits, como los guarda el MP4.
fn n32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}
fn u32_en(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?))
}
/// Cajas que hay dentro de `d`, con su contenido.
fn cajas(d: &[u8]) -> Vec<(&[u8], &[u8])> {
    let (mut v, mut i) = (vec![], 0);
    while let Some(n) = u32_en(d, i) {
        let Some(c) = d.get(i + 8..i + n as usize) else { break };
        v.push((&d[i + 4..i + 8], c));
        i += n as usize;
    }
    v
}
fn buscar<'a>(d: &'a [u8], camino: &[&[u8; 4]]) -> Option<&'a [u8]> {
    camino.iter().try_fold(d, |d, t| cajas(d).into_iter().find(|c| c.0 == *t).map(|c| c.1))
}

const MATRIZ: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

impl Pista {
    fn trak(&self, id: u32) -> Vec<u8> {
        let ms = (self.dur * 1000 / self.escala as u64) as u32;
        // Solo la primera pista de sonido está activada; las demás son alternativas.
        let activa = if id <= 2 { 7 } else { 6 };
        let mut tkhd = n32(&[activa, 0, 0, id, 0, ms, 0, 0]);
        tkhd.extend(if self.video { [0; 8] } else { [0, 0, 0, 1, 1, 0, 0, 0] }); // capa, grupo, volumen
        tkhd.extend(n32(&MATRIZ));
        tkhd.extend(n32(&[(self.tam.0 as u32) << 16, (self.tam.1 as u32) << 16]));
        let idioma = 0x55C4_0000u32; // sin idioma
        let mdhd = if let Ok(d) = u32::try_from(self.dur) {
            n32(&[0, 0, 0, self.escala, d, idioma])
        } else {
            n32(&[1 << 24, 0, 0, 0, 0, self.escala, (self.dur >> 32) as u32, self.dur as u32, idioma])
        };
        let mut hdlr = n32(&[0, 0]);
        hdlr.extend(if self.video { b"vide" } else { b"soun" });
        hdlr.extend([0; 12]);
        hdlr.extend(self.nombre.as_bytes());
        hdlr.push(0);
        let cabeza = if self.video { caja(b"vmhd", &[&n32(&[1, 0, 0])]) } else { caja(b"smhd", &[&n32(&[0, 0])]) };
        let dinf = caja(b"dinf", &[&caja(b"dref", &[&n32(&[0, 1]), &caja(b"url ", &[&n32(&[1])])])]);
        let minf = caja(b"minf", &[&cabeza, &dinf, &self.stbl()]);
        let mdia = caja(b"mdia", &[&caja(b"mdhd", &[&mdhd]), &caja(b"hdlr", &[&hdlr]), &minf]);
        caja(b"trak", &[&caja(b"tkhd", &[&tkhd]), &mdia])
    }

    fn stbl(&self) -> Vec<u8> {
        /// Agrupa los valores iguales seguidos: (cuántos, valor).
        fn grupos(v: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
            let mut g: Vec<(u32, u32)> = vec![];
            for x in v {
                match g.last_mut() {
                    Some(u) if u.1 == x => u.0 += 1,
                    _ => g.push((1, x)),
                }
            }
            g
        }
        let tiempos = grupos(self.muestras.iter().map(|m| m.dur));
        let mut stts = vec![0, tiempos.len() as u32];
        tiempos.iter().for_each(|(n, d)| stts.extend([*n, *d]));
        let mut stsc = vec![0, 0];
        let mut trozo = 1;
        for (veces, n) in grupos(self.trozos.iter().map(|t| t.1)) {
            stsc.extend([trozo, n, 1]);
            trozo += veces;
        }
        stsc[1] = (stsc.len() as u32 - 2) / 3;
        let mut stsz = vec![0, 0, self.muestras.len() as u32];
        stsz.extend(self.muestras.iter().map(|m| m.bytes));
        let n = self.trozos.len() as u32;
        let sitios = if self.trozos.last().is_none_or(|t| t.0 <= u32::MAX as u64) {
            let mut v = vec![0, n];
            v.extend(self.trozos.iter().map(|t| t.0 as u32));
            caja(b"stco", &[&n32(&v)])
        } else {
            let mut v = vec![0, n];
            v.extend(self.trozos.iter().flat_map(|t| [(t.0 >> 32) as u32, t.0 as u32]));
            caja(b"co64", &[&n32(&v)])
        };
        let mut claves = vec![0, 0];
        if self.video {
            claves.extend(self.muestras.iter().enumerate().filter(|(_, m)| m.clave).map(|(i, _)| i as u32 + 1));
            claves[1] = claves.len() as u32 - 2;
        }
        let stss = if self.video { caja(b"stss", &[&n32(&claves)]) } else { vec![] };
        let [stts, stsc, stsz] = [(b"stts", stts), (b"stsc", stsc), (b"stsz", stsz)].map(|(t, v)| caja(t, &[&n32(&v)]));
        caja(b"stbl", &[&caja(b"stsd", &[&self.stsd]), &stts, &stss, &stsc, &stsz, &sitios])
    }

    /// Da por escritas en `sitio` las muestras nuevas.
    fn anotar(&mut self, sitio: u64) {
        if !self.nuevas.is_empty() {
            self.trozos.push((sitio, self.nuevas.len() as u32));
            self.dur += self.nuevas.iter().map(|m| m.dur as u64).sum::<u64>();
            self.muestras.append(&mut self.nuevas);
        }
        self.datos.clear();
    }
}

fn moov(pistas: &[Pista], fragmentado: bool) -> Vec<u8> {
    let ms = pistas.iter().map(|p| p.dur * 1000 / p.escala as u64).max().unwrap_or(0) as u32;
    let mut mvhd = n32(&[0, 0, 0, 1000, ms, 0x10000, 0x0100_0000, 0, 0]);
    mvhd.extend(n32(&MATRIZ));
    mvhd.extend([0; 24]);
    // Unos reproductores usan la primera pista de sonido y otros, como los de Windows, la última: si hay
    // varias, la mezcla se anuncia en los dos sitios. Son los mismos datos, no ocupa más.
    let repetida = !fragmentado && pistas.len() > 2;
    let n = (pistas.len() + repetida as usize) as u32;
    mvhd.extend(n32(&[n + 1]));
    let mut dentro = caja(b"mvhd", &[&mvhd]);
    for (i, p) in pistas.iter().enumerate() {
        dentro.extend(p.trak(i as u32 + 1));
    }
    if repetida {
        dentro.extend(pistas[1].trak(n));
    }
    if fragmentado {
        let trex: Vec<u8> = (1..=pistas.len() as u32).flat_map(|i| caja(b"trex", &[&n32(&[0, i, 1, 0, 0, 0])])).collect();
        dentro.extend(caja(b"mvex", &[&trex]));
    }
    caja(b"moov", &[&dentro])
}

// ---------- H.264 ----------

/// Unidades NAL de un fotograma con códigos de inicio (00 00 01).
fn unidades(d: &[u8]) -> Vec<&[u8]> {
    let (mut inicios, mut i) = (vec![], 0);
    while i + 3 <= d.len() {
        if d[i + 2] > 1 {
            i += 3;
        } else if d[i..i + 3] == [0, 0, 1] {
            inicios.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let fin = |k: usize| inicios.get(k + 1).map_or(d.len(), |x| x - 3);
    inicios
        .iter()
        .enumerate()
        .map(|(k, &a)| {
            let mut u = &d[a..fin(k)];
            while let [r @ .., 0] = u {
                u = r;
            }
            u
        })
        .filter(|u| !u.is_empty())
        .collect()
}

/// ¿Lleva el fotograma la cabecera (SPS y PPS) que necesitan los reproductores?
pub fn tiene_cabecera(d: &[u8]) -> bool {
    let u = unidades(d);
    [7, 8].iter().all(|t| u.iter().any(|n| n[0] & 31 == *t))
}

fn stsd_video(primero: &[u8], (w, h): (u16, u16)) -> Option<Vec<u8>> {
    let u = unidades(primero);
    let sps = u.iter().find(|n| n[0] & 31 == 7 && n.len() > 4)?;
    let pps = u.iter().find(|n| n[0] & 31 == 8)?;
    let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    avcc.extend((sps.len() as u16).to_be_bytes());
    avcc.extend(*sps);
    avcc.push(1);
    avcc.extend((pps.len() as u16).to_be_bytes());
    avcc.extend(*pps);
    if matches!(sps[1], 100 | 110 | 122 | 144) {
        avcc.extend([0xFD, 0xF8, 0xF8, 0]); // 4:2:0 de 8 bits
    }
    let mut e = vec![0, 0, 0, 0, 0, 0, 0, 1];
    e.extend([0; 16]);
    e.extend(w.to_be_bytes());
    e.extend(h.to_be_bytes());
    e.extend(n32(&[0x0048_0000, 0x0048_0000, 0]));
    e.extend([0, 1]);
    e.extend([0; 32]);
    e.extend([0, 24, 0xFF, 0xFF]);
    let color = [b'n', b'c', b'l', b'x', 0, 1, 0, 1, 0, 1, 0]; // BT.709 de rango limitado
    let avc1 = caja(b"avc1", &[&e, &caja(b"avcC", &[&avcc]), &caja(b"colr", &[&color])]);
    Some([n32(&[0, 1]), avc1].concat())
}

/// AAC-LC, 48 kHz, estéreo, 192 kb/s.
fn stsd_audio() -> Vec<u8> {
    let mut dec = vec![0x40, 0x15, 0, 0, 0];
    dec.extend(n32(&[192_000, 192_000]));
    dec.extend([5, 2, 0x11, 0x90]);
    let mut es = vec![3, (3 + 2 + dec.len() + 3) as u8, 0, 0, 0, 4, dec.len() as u8];
    es.extend(dec);
    es.extend([6, 1, 2]);
    let mut e = vec![0, 0, 0, 0, 0, 0, 0, 1];
    e.extend([0; 8]);
    e.extend([0, 2, 0, 16, 0, 0, 0, 0]);
    e.extend(n32(&[ESCALA_AUDIO << 16]));
    let mp4a = caja(b"mp4a", &[&e, &caja(b"esds", &[&n32(&[0]), &es])]);
    [n32(&[0, 1]), mp4a].concat()
}

// ---------- Escribir ----------

pub struct Mp4 {
    f: File,
    pos: u64,
    hueco: u64, // dónde están los 16 bytes reservados
    pistas: Vec<Pista>, // la primera es el vídeo
    numero: u32,
    ultimo: Option<(u64, u32)>, // cuándo empieza el último fotograma y cuánto dura si no hay más
    seguro: bool,               // obliga a Windows a llevar los datos al disco cada poco
    sincronizado: Instant,
}

impl Mp4 {
    /// `primero` es el fotograma clave con el que empieza. `seguro`: para las grabaciones largas.
    pub fn crear(ruta: &Path, tam: (u32, u32), primero: &[u8], audios: &[&str], seguro: bool) -> Result<Self> {
        let tam = (tam.0 as u16, tam.1 as u16);
        let stsd = stsd_video(primero, tam).ok_or_else(|| Error::other("el vídeo llegó sin cabecera"))?;
        let mut pistas = vec![Pista { video: true, nombre: "Video".into(), escala: ESCALA_VIDEO, tam, stsd, ..Default::default() }];
        for a in audios {
            pistas.push(Pista { nombre: a.to_string(), escala: ESCALA_AUDIO, stsd: stsd_audio(), ..Default::default() });
        }
        let ftyp = caja(b"ftyp", &[b"mp42", &n32(&[0]), b"mp42isomiso6avc1"]);
        let cabeza = [&ftyp[..], &caja(b"free", &[MARCA]), &moov(&pistas, true)].concat();
        let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(ruta)?;
        f.write_all(&cabeza)?;
        let (pos, hueco) = (cabeza.len() as u64, ftyp.len() as u64);
        Ok(Self { f, pos, hueco, pistas, numero: 0, ultimo: None, seguro, sincronizado: Instant::now() })
    }

    /// Añade un fotograma. `t` y `dur` en unidades de 100 ns, contando desde el principio del vídeo.
    pub fn video(&mut self, datos: &[u8], t: i64, dur: i64, clave: bool) -> Result<()> {
        let marcas = |x: i64| ((x.max(0) as u64) * 9 + 500) / 1000;
        let t = marcas(t);
        if let Some((antes, _)) = self.ultimo {
            // Cada fotograma dura hasta que empieza el siguiente.
            let p = &mut self.pistas[0];
            if let Some(m) = p.nuevas.last_mut() {
                m.dur = t.saturating_sub(antes).clamp(1, u32::MAX as u64) as u32;
            }
            let espera: u64 = p.nuevas.iter().map(|m| m.dur as u64).sum();
            let s = ESCALA_VIDEO as u64;
            if (clave && espera >= s * 9 / 10) || espera >= s * 4 {
                self.fragmento()?;
            }
        }
        let p = &mut self.pistas[0];
        let antes = p.datos.len();
        for u in unidades(datos) {
            if !matches!(u[0] & 31, 7..=9) {
                p.datos.extend((u.len() as u32).to_be_bytes());
                p.datos.extend(u);
            }
        }
        let bytes = (p.datos.len() - antes) as u32;
        let dur = marcas(dur).max(1) as u32;
        p.nuevas.push(Muestra { dur, bytes, clave });
        self.ultimo = Some((t, dur));
        Ok(())
    }

    /// Añade una trama AAC a la pista de sonido `n`. Las tramas van seguidas, sin huecos.
    pub fn audio(&mut self, n: usize, trama: &[u8]) {
        let p = &mut self.pistas[n + 1];
        p.datos.extend(trama);
        p.nuevas.push(Muestra { dur: MUESTRAS_AAC, bytes: trama.len() as u32, clave: true });
    }

    /// Escribe lo pendiente como un fragmento que ya se puede recuperar.
    fn fragmento(&mut self) -> Result<()> {
        if self.pistas.iter().all(|p| p.nuevas.is_empty()) {
            return Ok(());
        }
        self.numero += 1;
        let montar = |sitios: &[u32]| {
            let mut v = caja(b"mfhd", &[&n32(&[0, self.numero])]);
            for (i, p) in self.pistas.iter().enumerate().filter(|(_, p)| !p.nuevas.is_empty()) {
                let tfhd = caja(b"tfhd", &[&n32(&[0x02_0000, i as u32 + 1])]);
                let tfdt = caja(b"tfdt", &[&n32(&[1 << 24, (p.dur >> 32) as u32, p.dur as u32])]);
                // Por muestra: duración, tamaño y si es un fotograma completo.
                let mut trun = vec![0x701, p.nuevas.len() as u32, sitios[i]];
                for m in &p.nuevas {
                    trun.extend([m.dur, m.bytes, if m.clave { 0x0200_0000 } else { 0x0101_0000 }]);
                }
                v.extend(caja(b"traf", &[&tfhd, &tfdt, &caja(b"trun", &[&n32(&trun)])]));
            }
            caja(b"moof", &[&v])
        };
        let mut sitios = vec![0; self.pistas.len()];
        let largo = montar(&sitios).len() as u32;
        let mut x = largo + 8;
        for (s, p) in sitios.iter_mut().zip(&self.pistas) {
            *s = x;
            x += p.datos.len() as u32;
        }
        let mut bloque = montar(&sitios);
        bloque.reserve(x as usize);
        bloque.extend(n32(&[x - largo]));
        bloque.extend(b"mdat");
        self.pistas.iter().for_each(|p| bloque.extend(&p.datos));
        self.f.seek(SeekFrom::Start(self.pos))?;
        self.f.write_all(&bloque)?;
        for (p, s) in self.pistas.iter_mut().zip(&sitios) {
            p.anotar(self.pos + *s as u64);
        }
        self.pos += bloque.len() as u64;
        if self.seguro && self.sincronizado.elapsed() >= SINCRONIZAR {
            self.f.sync_data()?;
            self.sincronizado = Instant::now();
        }
        Ok(())
    }

    /// Cierra el archivo como un MP4 normal.
    pub fn terminar(mut self) -> Result<()> {
        let r = self.fragmento();
        // Aunque falle lo último (p. ej. disco lleno), se cierra con lo que ya estaba escrito.
        cerrar(&mut self.f, self.pos, self.hueco, &self.pistas)?;
        r
    }
}

/// Pone el índice completo al final y convierte todo lo anterior en datos. Primero se asegura el índice:
/// si se va la luz justo aquí, los fragmentos siguen valiendo.
fn cerrar(f: &mut File, pos: u64, hueco: u64, pistas: &[Pista]) -> Result<()> {
    f.set_len(pos)?;
    f.seek(SeekFrom::Start(pos))?;
    f.write_all(&moov(pistas, false))?;
    f.sync_data()?;
    let mut mdat = n32(&[1]);
    mdat.extend(b"mdat");
    mdat.extend((pos - hueco).to_be_bytes());
    f.seek(SeekFrom::Start(hueco))?;
    f.write_all(&mdat)?;
    f.sync_data()
}

// ---------- Leer ----------

/// Cabecera de la caja que empieza en `pos`: tipo, dónde empieza su contenido y dónde acaba.
fn cabecera(f: &mut File, pos: u64) -> Result<([u8; 4], u64, u64)> {
    let mut c = [0; 16];
    f.seek(SeekFrom::Start(pos))?;
    f.read_exact(&mut c[..8])?;
    let tipo = [c[4], c[5], c[6], c[7]];
    let (n, dentro) = match u32_en(&c, 0) {
        Some(1) => {
            f.read_exact(&mut c[8..])?;
            (u64::from_be_bytes(c[8..].try_into().map_err(Error::other)?), 16)
        }
        n => (n.unwrap_or(0) as u64, 8),
    };
    if n < dentro {
        return Err(Error::other("caja no válida"));
    }
    Ok((tipo, pos + dentro, pos.saturating_add(n)))
}

fn leer(f: &mut File, a: u64, b: u64) -> Result<Vec<u8>> {
    if b.saturating_sub(a) > 256 << 20 {
        return Err(Error::other("caja demasiado grande"));
    }
    let mut v = vec![0; (b - a) as usize];
    f.seek(SeekFrom::Start(a))?;
    f.read_exact(&mut v)?;
    Ok(v)
}

fn nombre_pista(trak: &[u8]) -> Option<String> {
    let h = buscar(trak, &[b"mdia", b"hdlr"])?.get(24..)?;
    Some(String::from_utf8_lossy(h).trim_end_matches('\0').to_string())
}

fn leer_pista(trak: &[u8]) -> Option<Pista> {
    let tkhd = buscar(trak, &[b"tkhd"])?;
    Some(Pista {
        video: buscar(trak, &[b"mdia", b"hdlr"])?.get(8..12)? == b"vide",
        nombre: nombre_pista(trak)?,
        escala: u32_en(buscar(trak, &[b"mdia", b"mdhd"])?, 12)?.max(1),
        tam: ((u32_en(tkhd, 76)? >> 16) as u16, (u32_en(tkhd, 80)? >> 16) as u16),
        stsd: buscar(trak, &[b"mdia", b"minf", b"stbl", b"stsd"])?.to_vec(),
        ..Default::default()
    })
}

/// Muestras que anuncia un fragmento: (pista, dónde empiezan, cuáles).
fn leer_fragmento(moof: &[u8], pos: u64, pistas: usize) -> Option<Vec<(usize, u64, Vec<Muestra>)>> {
    let mut v = vec![];
    for (_, traf) in cajas(moof).into_iter().filter(|c| c.0 == b"traf") {
        let i = u32_en(buscar(traf, &[b"tfhd"])?, 4)? as usize;
        let trun = buscar(traf, &[b"trun"])?;
        let n = u32_en(trun, 4)? as usize;
        if !(1..=pistas).contains(&i) || u32_en(trun, 0)? != 0x701 || trun.len() != 12 + n * 12 {
            return None;
        }
        let m = trun[12..].chunks_exact(12).map(|c| Muestra {
            dur: u32_en(c, 0).unwrap_or(0),
            bytes: u32_en(c, 4).unwrap_or(0),
            clave: u32_en(c, 8) == Some(0x0200_0000),
        });
        v.push((i - 1, pos + u32_en(trun, 8)? as u64, m.collect()));
    }
    (!v.is_empty()).then_some(v)
}

/// Un corte de luz puede dejar un trozo de archivo reservado pero sin escribir: se comprueba que
/// los fotogramas estén de verdad.
fn sano(f: &mut File, sitio: u64, muestras: &[Muestra], video: bool) -> bool {
    let total: u64 = muestras.iter().map(|m| m.bytes as u64).sum();
    let Ok(d) = leer(f, sitio, sitio + total) else { return false };
    let mut i = 0;
    muestras.iter().all(|m| {
        let fin = i + m.bytes as usize;
        if !video {
            // Una trama AAC nunca empieza por un byte a cero.
            let bien = d.get(i).is_some_and(|x| *x != 0);
            i = fin;
            return bien;
        }
        while i < fin {
            match u32_en(&d, i) {
                Some(n) if n > 0 && i + 4 + n as usize <= fin && d[i + 4] != 0 => i += 4 + n as usize,
                _ => return false,
            }
        }
        true
    })
}

/// Convierte en un MP4 normal una grabación que se quedó a medias. Devuelve los segundos que se
/// salvaron, o `None` si no hay nada que salvar o el archivo no es de los que se pueden recuperar.
pub fn recuperar(ruta: &Path) -> Result<Option<f64>> {
    let mut f = OpenOptions::new().read(true).write(true).open(ruta)?;
    let total = f.metadata()?.len();
    let Ok((tipo, _, hueco)) = cabecera(&mut f, 0) else { return Ok(None) };
    if &tipo != b"ftyp" {
        return Ok(None);
    }
    let segundos = |p: &[Pista]| p.first().map(|p| p.dur as f64 / p.escala as f64).filter(|s| *s > 0.0);
    let Ok((tipo, a, b)) = cabecera(&mut f, hueco) else { return Ok(None) };
    if &tipo == b"mdat" {
        // Ya estaba cerrado: solo faltaba cambiarle el nombre.
        let Ok((tipo, a, b)) = cabecera(&mut f, b) else { return Ok(None) };
        let Ok(m) = leer(&mut f, a, b) else { return Ok(None) };
        let mvhd = buscar(&m, &[b"mvhd"]).and_then(|d| u32_en(d, 16));
        return Ok(mvhd.filter(|_| &tipo == b"moov").map(|ms| ms as f64 / 1000.0));
    }
    if &tipo != b"free" || leer(&mut f, a, b)? != MARCA {
        return Ok(None);
    }
    let Ok((tipo, a, mut pos)) = cabecera(&mut f, b) else { return Ok(None) };
    let Ok(m) = leer(&mut f, a, pos) else { return Ok(None) };
    let pistas: Option<Vec<Pista>> = cajas(&m).into_iter().filter(|c| c.0 == b"trak").map(|c| leer_pista(c.1)).collect();
    let Some(mut pistas) = pistas.filter(|p| &tipo == b"moov" && p.first().is_some_and(|p| p.video)) else { return Ok(None) };

    let mut fragmentos = vec![];
    while let Ok((tipo, a, b)) = cabecera(&mut f, pos)
        && &tipo == b"moof"
        && let Ok(d) = leer(&mut f, a, b)
        && let Some(v) = leer_fragmento(&d, pos, pistas.len())
        && let Ok((tipo, dentro, fin)) = cabecera(&mut f, b)
        && &tipo == b"mdat"
        && fin <= total
        && v.iter().all(|(_, s, m)| *s >= dentro && s + m.iter().map(|m| m.bytes as u64).sum::<u64>() <= fin)
    {
        fragmentos.push((pos, v));
        pos = fin;
    }
    // Solo lo escrito en los últimos segundos puede estar dañado.
    for i in fragmentos.len().saturating_sub(8)..fragmentos.len() {
        if !fragmentos[i].1.iter().all(|(p, s, m)| sano(&mut f, *s, m, *p == 0)) {
            pos = fragmentos[i].0;
            fragmentos.truncate(i);
            break;
        }
    }
    for (_, v) in fragmentos {
        for (i, sitio, m) in v {
            pistas[i].nuevas = m;
            pistas[i].anotar(sitio);
        }
    }
    let Some(s) = segundos(&pistas) else { return Ok(None) };
    cerrar(&mut f, pos, hueco, &pistas)?;
    Ok(Some(s))
}

/// ¿Lleva este vídeo la voz y el juego en pistas separadas?
pub fn separado(ruta: &Path) -> bool {
    let nombres = || -> Result<Vec<String>> {
        let mut f = File::open(ruta)?;
        let mut pos = 0;
        loop {
            let (tipo, a, b) = cabecera(&mut f, pos)?;
            if &tipo == b"moov" {
                let m = leer(&mut f, a, b)?;
                return Ok(cajas(&m).into_iter().filter(|c| c.0 == b"trak").filter_map(|c| nombre_pista(c.1)).skip(1).collect());
            }
            pos = b;
        }
    };
    nombres().is_ok_and(|n| n == [MEZCLA, JUEGO, VOZ, MEZCLA])
}
