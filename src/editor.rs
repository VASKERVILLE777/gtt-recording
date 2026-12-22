//! El editor que se abre con doble clic en un clip: dibujar, recortar y cambiar el tamaño.
use crate::dibujo::{Encuadre, Forma, Trazo};
use crate::exportar::{self, Pedido, Progreso, Trozo, plan};
use crate::motor::{SEG, bloquear};
use crate::reproductor::{Info, Reproductor};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, pos2, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

const AMBAR: Color32 = Color32::from_rgb(251, 160, 36); // ámbar, como el resto de la ventana
const TINTA: Color32 = Color32::from_rgb(30, 18, 4); // texto sobre el ámbar

/// Título de sección en Inter Bold y ámbar.
fn titulo(ui: &mut egui::Ui, t: &str) {
    ui.label(RichText::new(t).family(egui::FontFamily::Name("negrita".into())).size(13.5).color(AMBAR));
}
const COLORES: [[u8; 3]; 8] = [
    [255, 45, 45],
    [255, 150, 0],
    [255, 225, 0],
    [60, 220, 90],
    [40, 170, 255],
    [190, 90, 255],
    [255, 255, 255],
    [0, 0, 0],
];
const MINIMO: i64 = SEG / 2; // duración mínima de un recorte

#[derive(Clone, Copy, PartialEq)]
enum Herramienta {
    Dibujar(Forma),
    Encuadre,
}

/// Todo lo que se puede deshacer.
#[derive(Clone, PartialEq)]
struct Edicion {
    ini: i64,
    fin: i64,
    cortes: Vec<i64>,
    quitados: Vec<i64>,
    trazos: Vec<Trazo>,
    encuadre: Encuadre,
    aspecto: Option<f32>,
    alto: u32,
    megas: u32,
    vol: [f32; 2],
}

/// Lo que se está arrastrando en la línea de tiempo.
#[derive(Clone, Copy, PartialEq)]
enum Asa {
    Inicio,
    Fin,
    Cursor,
    Seleccion(i64), // Mayús + arrastrar: desde dónde se empezó a elegir
    /// Un bloque de dibujo: cuál, qué parte, y dónde estaba al empezar (en la línea, sin huecos).
    Dibujo { i: usize, parte: Parte, desde: i64, hasta: i64, x: f32 },
}

/// Qué parte de un bloque de dibujo se arrastra.
#[derive(Clone, Copy, PartialEq)]
enum Parte {
    Mover,
    Inicio,
    Fin,
}

pub struct Editor {
    ruta: PathBuf,
    nombre: String,
    carpeta: PathBuf,
    bytes: u64,
    rep: Reproductor,
    textura: Option<TextureHandle>,
    ini: i64,
    fin: i64, // 0 hasta que se conoce la duración
    dur: i64,
    cortes: Vec<i64>,   // dónde se dividió el vídeo, ordenados
    quitados: Vec<i64>, // principio de cada trozo quitado
    historial: Vec<Edicion>,
    rehechos: Vec<Edicion>,
    ultimo: Option<Edicion>, // estado ya guardado en el historial
    seleccion: Option<(i64, i64)>, // parte elegida en la línea de tiempo
    elegido: Option<usize>,        // dibujo elegido en su pista
    asa: Option<Asa>,
    herramienta: Herramienta,
    color: [u8; 3],
    grosor: f32,
    todo_el_video: bool,
    segundos: f32, // cuánto se ve cada dibujo
    trazos: Vec<Trazo>,
    actual: Option<Trazo>,
    encuadre: Encuadre,
    aspecto: Option<f32>, // proporción fija del encuadre
    agarre: Option<(u8, Pos2, Encuadre)>,
    alto: u32,
    megas: u32,
    silencio: bool,
    separado: bool, // el clip lleva el juego y la voz en pistas distintas
    vol: [f32; 2],  // volumen del juego y de la voz
    juego: String,  // se copia al clip editado
    progreso: Option<Arc<Progreso>>,
    mensaje: Option<(bool, String)>,
    salir_sin_guardar: bool,
    cambios: bool,
    /// Cuántos clips elegidos quedan por editar después de este.
    pub restantes: usize,
    /// Al cerrar: `true` si se dejan también los que quedaban.
    pub terminar_todo: bool,
}

/// Posición en la línea de tiempo (sin los trozos eliminados) del instante `t` del vídeo.
fn a_linea(vis: &[(i64, i64)], t: i64) -> i64 {
    let mut antes = 0;
    for (a, b) in vis {
        if t < *a {
            return antes;
        }
        if t < *b {
            return antes + t - a;
        }
        antes += b - a;
    }
    antes
}

/// Instante del vídeo que cae en la posición `v` de la línea de tiempo.
fn a_video(vis: &[(i64, i64)], v: i64) -> i64 {
    let mut antes = 0;
    for (a, b) in vis {
        if v < antes + (b - a) {
            return a + (v - antes).max(0);
        }
        antes += b - a;
    }
    vis.last().map_or(0, |u| u.1)
}

/// «0:07.3»
fn reloj(t: i64) -> String {
    let d = t.max(0) / (SEG / 10);
    format!("{}:{:02}.{}", d / 600, d / 10 % 60, d % 10)
}

impl Drop for Editor {
    /// Al cerrar el programa a mitad de un guardado, se cancela y se borra el archivo incompleto.
    fn drop(&mut self) {
        if let Some(p) = &self.progreso {
            p.cancelar.store(true, Relaxed);
            for _ in 0..150 {
                if bloquear(&p.resultado).is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// Mientras se reproduce, salta lo que no está en `trozos` y para al acabar el último.
pub fn seguir(rep: &Reproductor, trozos: &[(i64, i64)]) {
    let pos = rep.pos();
    match trozos.iter().find(|(_, b)| *b > pos + SEG / 50) {
        Some((a, _)) if pos < *a => rep.ir(*a),
        Some(_) => {}
        None => rep.pausar(),
    }
}

impl Editor {
    pub fn abrir(ruta: &Path, nombre: String, juego: String, carpeta: PathBuf, ctx: &egui::Context) -> Self {
        Self {
            ruta: ruta.into(),
            nombre,
            carpeta,
            bytes: std::fs::metadata(ruta).map_or(0, |m| m.len()),
            rep: Reproductor::abrir(ruta.into(), ctx.clone()),
            textura: None,
            ini: 0,
            fin: 0,
            dur: 0,
            cortes: vec![],
            quitados: vec![],
            historial: vec![],
            rehechos: vec![],
            ultimo: None,
            seleccion: None,
            elegido: None,
            asa: None,
            herramienta: Herramienta::Dibujar(Forma::Lapiz),
            color: COLORES[0],
            grosor: 0.012,
            todo_el_video: false,
            segundos: 3.0,
            trazos: vec![],
            actual: None,
            encuadre: Encuadre::TODO,
            aspecto: None,
            agarre: None,
            alto: 0,
            megas: 0,
            silencio: false,
            separado: crate::mp4::separado(ruta),
            vol: [1.0; 2],
            juego,
            progreso: None,
            mensaje: None,
            salir_sin_guardar: false,
            cambios: false,
            restantes: 0,
            terminar_todo: false,
        }
    }

    pub fn guardando(&self) -> bool {
        self.progreso.is_some()
    }

    fn edicion(&self) -> Edicion {
        Edicion {
            ini: self.ini,
            fin: self.fin,
            cortes: self.cortes.clone(),
            quitados: self.quitados.clone(),
            trazos: self.trazos.clone(),
            encuadre: self.encuadre,
            aspecto: self.aspecto,
            alto: self.alto,
            megas: self.megas,
            vol: self.vol,
        }
    }

    fn poner(&mut self, e: Edicion) {
        (self.ini, self.fin, self.cortes, self.quitados) = (e.ini, e.fin, e.cortes, e.quitados);
        (self.trazos, self.encuadre, self.aspecto, self.alto, self.megas) = (e.trazos, e.encuadre, e.aspecto, e.alto, e.megas);
        self.vol = e.vol;
        self.rep.volumen(self.vol);
        self.rep.fijar_fin(self.fin);
        self.cambios = true;
        self.seleccion = None;
        self.elegido = None;
    }

    /// Guarda en el historial lo que cambió, cuando se termina de arrastrar o de pulsar.
    fn apuntar(&mut self, ui: &egui::Ui) {
        if ui.input(|i| i.pointer.any_down()) || self.actual.is_some() || self.asa.is_some() {
            return;
        }
        let ahora = self.edicion();
        match &self.ultimo {
            None => self.ultimo = Some(ahora),
            Some(u) if *u != ahora => {
                if let Some(u) = self.ultimo.replace(ahora) {
                    self.historial.push(u);
                }
                if self.historial.len() > 300 {
                    self.historial.remove(0);
                }
                self.rehechos.clear();
            }
            Some(_) => {}
        }
    }

    fn deshacer(&mut self) {
        if let Some(e) = self.historial.pop() {
            if let Some(u) = self.ultimo.replace(e.clone()) {
                self.rehechos.push(u);
            }
            self.poner(e);
        }
    }

    fn rehacer(&mut self) {
        if let Some(e) = self.rehechos.pop() {
            if let Some(u) = self.ultimo.replace(e.clone()) {
                self.historial.push(u);
            }
            self.poner(e);
        }
    }

    /// Trozos entre los cortes: (principio, fin, quitado).
    fn tramos(&self) -> Vec<(i64, i64, bool)> {
        let mut bordes = vec![0];
        bordes.extend(self.cortes.iter().copied());
        bordes.push(self.dur);
        bordes.windows(2).map(|b| (b[0], b[1], self.quitados.contains(&b[0]))).collect()
    }

    /// Lo que queda del vídeo: los trozos no quitados, dentro del recorte, y juntos si se tocan.
    fn trozos(&self) -> Vec<(i64, i64)> {
        let mut v: Vec<(i64, i64)> = vec![];
        for (a, b, fuera) in self.tramos() {
            let (a, b) = (a.max(self.ini), b.min(self.fin));
            if fuera || b <= a {
                continue;
            }
            match v.last_mut() {
                Some(u) if u.1 == a => u.1 = b,
                _ => v.push((a, b)),
            }
        }
        v
    }

    /// Trozos que no se han eliminado (sin tener en cuenta el recorte).
    fn visibles(&self) -> Vec<(i64, i64)> {
        self.tramos().into_iter().filter(|(_, _, q)| !q).map(|(a, b, _)| (a, b)).collect()
    }

    fn duracion_final(&self) -> i64 {
        self.trozos().iter().map(|(a, b)| b - a).sum()
    }

    fn borrar_dibujo(&mut self, i: usize) {
        if i < self.trazos.len() {
            self.trazos.remove(i);
            self.cambios = true;
        }
        self.elegido = None;
    }

    /// Divide el vídeo donde está el cursor.
    fn dividir(&mut self) {
        let t = self.rep.pos();
        if !self.se_puede_dividir(t) {
            return;
        }
        // Si el trozo estaba quitado, sus dos mitades siguen quitadas.
        if let Some((a, _, true)) = self.tramos().into_iter().find(|(a, b, _)| (*a..*b).contains(&t)) {
            let _ = a;
            self.quitados.push(t);
        }
        self.cortes.push(t);
        self.cortes.sort_unstable();
        self.cambios = true;
    }

    fn se_puede_dividir(&self, t: i64) -> bool {
        let lejos = |x: i64| (t - x).abs() >= SEG / 5;
        t > 0 && t < self.dur && lejos(0) && lejos(self.dur) && self.cortes.iter().all(|c| lejos(*c))
    }

    /// Elimina la parte elegida: se corta en sus bordes y se quitan los trozos de dentro.
    fn eliminar_seleccion(&mut self) {
        let Some((a, b)) = self.seleccion.take() else { return };
        let mut corte = |x: i64| -> i64 {
            if x <= SEG / 50 {
                return 0;
            }
            if x >= self.dur - SEG / 50 {
                return self.dur;
            }
            // Si ya hay un corte muy cerca, se usa ese.
            if let Some(c) = self.cortes.iter().find(|c| (**c - x).abs() < SEG / 50) {
                return *c;
            }
            // Una parte quitada que se divide sigue quitada a los dos lados.
            if self.tramos().iter().any(|(i, f, q)| *q && (*i..*f).contains(&x)) {
                self.quitados.push(x);
            }
            self.cortes.push(x);
            self.cortes.sort_unstable();
            x
        };
        let (a, b) = (corte(a), corte(b));
        for (i, f, q) in self.tramos() {
            if !q && i >= a && f <= b {
                self.quitados.push(i);
            }
        }
        self.cambios = true;
    }

    fn pedido(&self) -> Pedido {
        let trozos = self.trozos().into_iter().map(|(ini, fin)| Trozo { origen: self.ruta.clone(), ini, fin }).collect();
        Pedido {
            trozos,
            carpeta: self.carpeta.clone(),
            encuadre: self.encuadre,
            alto: self.alto,
            megas: self.megas,
            trazos: self.trazos.clone(),
            vol: self.vol,
            separar: false,
        }
    }

    /// Detiene la reproducción (al esconder la ventana).
    pub fn pausar(&self) {
        self.rep.pausar();
    }

    /// Dibuja el editor. Devuelve `true` cuando hay que cerrarlo.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        if let Some(i) = self.rep.imagen() {
            match &mut self.textura {
                Some(t) => t.set(i, egui::TextureOptions::LINEAR),
                None => self.textura = Some(ui.ctx().load_texture("editor", i, egui::TextureOptions::LINEAR)),
            }
        }
        let info = self.rep.info();
        if let Some(i) = &info
            && self.fin == 0
        {
            self.fin = i.dur;
            self.dur = i.dur;
            self.ultimo = Some(self.edicion());
        }
        // Al reproducir se saltan los trozos quitados.
        if self.rep.en_marcha() && self.dur > 0 {
            seguir(&self.rep, &self.trozos());
        }
        self.revisar_guardado();
        if self.rep.en_marcha() {
            ui.ctx().request_repaint();
        }
        if info.is_some() && !self.guardando() {
            self.atajos(ui);
        }

        let mut cerrar = false;
        let marco = egui::Frame::central_panel(ui.style()).inner_margin(12.0);
        egui::Panel::top("editor_barra").frame(marco).show(ui, |ui| {
            ui.horizontal(|ui| {
                // Con varios clips elegidos hay dos salidas: pasar al siguiente o dejarlos todos.
                let mut pulsado = None;
                if self.salir_sin_guardar {
                    if ui.add_enabled(!self.guardando(), egui::Button::new("¿Salir sin guardar?")).clicked() {
                        pulsado = Some(self.terminar_todo);
                    }
                    if ui.button("Seguir editando").clicked() {
                        self.salir_sin_guardar = false;
                    }
                } else {
                    if self.restantes > 0 {
                        if ui.add_enabled(!self.guardando(), egui::Button::new("Terminar")).clicked() {
                            pulsado = Some(true);
                        }
                        let texto = format!("Siguiente clip ({} más)", self.restantes);
                        if ui.add_enabled(!self.guardando(), egui::Button::new(texto)).clicked() {
                            pulsado = Some(false);
                        }
                    } else if ui.add_enabled(!self.guardando(), egui::Button::new("Volver")).clicked() {
                        pulsado = Some(false);
                    }
                }
                if let Some(todo) = pulsado {
                    self.terminar_todo = todo;
                    if self.cambios && !self.salir_sin_guardar {
                        self.salir_sin_guardar = true;
                    } else {
                        cerrar = true;
                    }
                }
                ui.label(RichText::new(format!("Editar · {}", self.nombre)).size(16.0).strong());
            });
        });
        if let Some(e) = self.rep.error() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.label(format!("No se pudo abrir este vídeo: {e}")));
            });
            return cerrar;
        }
        let Some(info) = info else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.label("Abriendo…"));
            });
            return cerrar;
        };
        let libre = !self.guardando();
        egui::Panel::bottom("editor_tiempo").frame(marco).show(ui, |ui| {
            ui.add_enabled_ui(libre, |ui| self.tiempo(ui, &info));
        });
        // El panel de opciones se coloca antes que el vídeo y el vídeo se ajusta al sitio que queda.
        // Su ancho se adapta a la ventana y, si no cabe a lo alto, se desplaza.
        let ancho = (ui.available_width() * 0.3).clamp(270.0, 340.0);
        egui::Panel::right("editor_opciones").exact_size(ancho).resizable(false).frame(marco).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let w = ui.available_width();
                ui.set_max_width(w);
                ui.spacing_mut().slider_width = (w - 120.0).max(80.0);
                self.opciones(ui, &info)
            });
        });
        egui::CentralPanel::default().frame(marco).show(ui, |ui| self.lienzo(ui, &info));
        self.apuntar(ui);
        cerrar
    }

    fn revisar_guardado(&mut self) {
        let Some(p) = &self.progreso else { return };
        let Some(r) = bloquear(&p.resultado).take() else { return };
        self.mensaje = Some(match r {
            Ok(ruta) => {
                self.cambios = false;
                crate::etiquetas::poner_juego(std::slice::from_ref(&ruta), &self.juego);
                let mb = std::fs::metadata(&ruta).map_or(0.0, |m| m.len() as f64 / 1e6);
                (true, format!("Guardado ({mb:.1} MB). Ya está en «Tus clips»."))
            }
            Err(e) => (false, e),
        });
        self.progreso = None;
    }

    fn atajos(&mut self, ui: &egui::Ui) {
        let (espacio, izq, der, deshacer, rehacer, dividir) = ui.input(|i| {
            let z = i.modifiers.command && i.key_pressed(Key::Z);
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                z && !i.modifiers.shift,
                (z && i.modifiers.shift) || (i.modifiers.command && i.key_pressed(Key::Y)),
                !i.modifiers.command && i.key_pressed(Key::S),
            )
        });
        let (suprimir, escape) = ui.input(|i| (i.key_pressed(Key::Delete), i.key_pressed(Key::Escape)));
        if suprimir && !ui.ctx().text_edit_focused() {
            if let Some(i) = self.elegido.take() {
                self.borrar_dibujo(i);
            } else {
                self.eliminar_seleccion();
            }
        }
        if escape {
            self.seleccion = None;
            self.elegido = None;
        }
        if ui.ctx().text_edit_focused() {
            return;
        }
        if espacio {
            self.alternar();
        }
        if izq || der {
            self.rep.pausar();
            let paso = if izq { -SEG / 10 } else { SEG / 10 };
            let vis = self.visibles();
            let t = a_video(&vis, a_linea(&vis, self.rep.pos()) + paso);
            self.rep.ir(t.clamp(self.ini, (self.fin - 1).max(self.ini)));
        }
        if deshacer {
            self.deshacer();
        }
        if rehacer {
            self.rehacer();
        }
        if dividir {
            self.dividir();
        }
    }

    fn alternar(&mut self) {
        if self.rep.en_marcha() { self.rep.pausar() } else { self.rep.reproducir(self.ini, self.fin) }
    }

    // ---------- Línea de tiempo ----------

    fn tiempo(&mut self, ui: &mut egui::Ui, info: &Info) {
        ui.horizontal(|ui| {
            let b = egui::Button::new(if self.rep.en_marcha() { "Pausa" } else { "Reproducir" });
            if ui.add_sized([110.0, 28.0], b).clicked() {
                self.alternar();
            }
            if ui.checkbox(&mut self.silencio, "Sin sonido").changed() {
                self.rep.silenciar(self.silencio);
            }
            let vis = self.visibles();
            ui.label(RichText::new(reloj(a_linea(&vis, self.rep.pos()))).strong().monospace());
            ui.separator();
            let atras = egui::Button::new(RichText::new("↶").monospace().size(18.0)).min_size(vec2(32.0, 28.0));
            if ui.add_enabled(!self.historial.is_empty(), atras).on_hover_text("Deshacer el último cambio (Ctrl + Z)").clicked() {
                self.deshacer();
            }
            let alante = egui::Button::new(RichText::new("↷").monospace().size(18.0)).min_size(vec2(32.0, 28.0));
            if ui.add_enabled(!self.rehechos.is_empty(), alante).on_hover_text("Rehacer (Ctrl + Y)").clicked() {
                self.rehacer();
            }
            // Dividir: el icono ⌶ se dibuja a mano porque no está en las fuentes.
            let r = ui
                .add_enabled(self.se_puede_dividir(self.rep.pos()), egui::Button::new("").min_size(vec2(32.0, 28.0)))
                .on_hover_text("Dividir el clip donde está el cursor (S)");
            let c = if r.enabled() { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
            let z = r.rect.center();
            let trazo = Stroke::new(2.0, c);
            ui.painter().line_segment([z + vec2(0.0, -8.0), z + vec2(0.0, 8.0)], trazo);
            ui.painter().line_segment([z + vec2(-6.0, -8.0), z + vec2(6.0, -8.0)], trazo);
            ui.painter().line_segment([z + vec2(-6.0, 8.0), z + vec2(6.0, 8.0)], trazo);
            if r.clicked() {
                self.dividir();
            }
            let hay = self.seleccion.is_some() || self.elegido.is_some();
            let color = if hay { Color32::from_rgb(255, 120, 120) } else { ui.visuals().weak_text_color() };
            let b = egui::Button::new(RichText::new("🗑").size(16.0).color(color)).min_size(vec2(32.0, 28.0));
            let ayuda = "Eliminar lo elegido (Supr o clic derecho): un dibujo, un trozo entre cortes o una parte elegida con Mayús + arrastrar.";
            if ui.add_enabled(hay, b).on_hover_text(ayuda).on_disabled_hover_text(ayuda).clicked() {
                if let Some(i) = self.elegido.take() {
                    self.borrar_dibujo(i);
                } else {
                    self.eliminar_seleccion();
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let entero = self.ini == 0 && self.fin == info.dur;
                if ui.add_enabled(!entero, egui::Button::new("Quitar recorte")).clicked() {
                    (self.ini, self.fin) = (0, info.dur);
                    self.rep.fijar_fin(self.fin);
                }
                let (a, b) = (a_linea(&vis, self.ini), a_linea(&vis, self.fin));
                ui.label(format!("{} – {}  ({})", reloj(a), reloj(b), reloj(self.duracion_final())));
            });
        });
        ui.add_space(4.0);
        // Pistas: arriba la regla de tiempo, luego los dibujos (cada uno es un bloque) y abajo el vídeo.
        // La línea muestra solo lo que queda: los trozos eliminados desaparecen y el resto se junta.
        let vis = self.visibles();
        let total = vis.iter().map(|(a, b)| b - a).sum::<i64>().max(1);
        let lin = |t: i64| a_linea(&vis, t.clamp(0, info.dur));
        // Cada dibujo va en el primer carril libre, para que los que coinciden en el tiempo no se tapen.
        let mut orden: Vec<usize> = (0..self.trazos.len()).collect();
        orden.sort_by_key(|i| lin(self.trazos[*i].desde));
        let mut carril = vec![0usize; self.trazos.len()];
        let mut ocupado: Vec<i64> = vec![];
        for i in orden {
            let (d, h) = (lin(self.trazos[i].desde), lin(self.trazos[i].hasta));
            let c = ocupado.iter().position(|fin| *fin <= d).unwrap_or(ocupado.len());
            if c == ocupado.len() {
                ocupado.push(h);
            } else {
                ocupado[c] = h;
            }
            carril[i] = c;
        }
        let carriles = ocupado.len().clamp(1, 6);
        let (alto_regla, alto_dibujo, alto_video) = (16.0, 24.0, 46.0);
        let alto = alto_regla + carriles as f32 * alto_dibujo + 6.0 + alto_video;
        let (zona, r) = ui.allocate_exact_size(vec2(ui.available_width(), alto), Sense::click_and_drag());
        let ancho = zona.shrink2(vec2(9.0, 0.0)).x_range();
        let pista = Rect::from_x_y_ranges(ancho, (zona.bottom() - alto_video + 2.0)..=(zona.bottom() - 2.0));
        let dibujos = Rect::from_x_y_ranges(ancho, (zona.top() + alto_regla)..=(pista.top() - 6.0));
        let px_linea = |v: i64| pista.left() + pista.width() * (v as f64 / total as f64) as f32;
        let x = |t: i64| px_linea(lin(t));
        let linea_de = |px: f32| ((((px - pista.left()) / pista.width()).clamp(0.0, 1.0)) as f64 * total as f64) as i64;
        let t = |px: f32| a_video(&vis, linea_de(px));
        let bloque = |d: &Trazo, c: usize| -> Rect {
            let y = dibujos.top() + c.min(carriles - 1) as f32 * alto_dibujo;
            let (a, b) = (x(d.desde), x(d.hasta).max(x(d.desde) + 6.0));
            Rect::from_x_y_ranges(a..=b, (y + 2.0)..=(y + alto_dibujo - 2.0))
        };
        let rects: Vec<Rect> = self.trazos.iter().zip(&carril).map(|(d, c)| bloque(d, *c)).collect();
        let bajo = |p: Pos2| -> Option<(usize, Parte)> {
            (0..rects.len()).rev().find(|i| rects[*i].expand2(vec2(4.0, 0.0)).contains(p)).map(|i| {
                let b = rects[i];
                let parte = if (p.x - b.left()).abs() < 6.0 {
                    Parte::Inicio
                } else if (p.x - b.right()).abs() < 6.0 {
                    Parte::Fin
                } else {
                    Parte::Mover
                };
                (i, parte)
            })
        };
        let cerca = |p: Pos2| {
            if p.y < pista.top() {
                return Asa::Cursor;
            }
            let (a, b) = ((p.x - x(self.ini)).abs(), (p.x - x(self.fin)).abs());
            if a.min(b) > 12.0 {
                Asa::Cursor
            } else if a < b {
                Asa::Inicio
            } else {
                Asa::Fin
            }
        };
        if let Some(p) = r.hover_pos() {
            let icono = match self.asa {
                Some(Asa::Dibujo { parte: Parte::Mover, .. }) => CursorIcon::Grabbing,
                Some(Asa::Dibujo { .. } | Asa::Inicio | Asa::Fin) => CursorIcon::ResizeHorizontal,
                Some(_) => CursorIcon::PointingHand,
                None => match bajo(p) {
                    Some((_, Parte::Mover)) => CursorIcon::Grab,
                    Some(_) => CursorIcon::ResizeHorizontal,
                    None if cerca(p) == Asa::Cursor => CursorIcon::PointingHand,
                    None => CursorIcon::ResizeHorizontal,
                },
            };
            ui.ctx().set_cursor_icon(icono);
        }
        let pulsado = ui.input(|i| i.pointer.press_origin());
        if (r.drag_started() || r.is_pointer_button_down_on())
            && self.asa.is_none()
            && ui.input(|i| i.pointer.primary_down())
            && let Some(o) = pulsado
        {
            let mayus = ui.input(|i| i.modifiers.shift);
            self.asa = Some(if let Some((i, parte)) = bajo(o) {
                self.elegido = Some(i);
                self.seleccion = None;
                let d = &self.trazos[i];
                Asa::Dibujo { i, parte, desde: lin(d.desde), hasta: lin(d.hasta), x: o.x }
            } else if mayus && o.y >= pista.top() {
                Asa::Seleccion(t(o.x))
            } else {
                if o.y < pista.top() {
                    self.elegido = None;
                }
                cerca(o)
            });
            self.rep.pausar();
        }
        if let (Some(asa), Some(p)) = (self.asa, r.interact_pointer_pos()) {
            let v = t(p.x);
            let minimo = MINIMO.min(info.dur);
            match asa {
                Asa::Inicio => self.ini = v.clamp(0, self.fin - minimo),
                Asa::Fin => self.fin = v.clamp(self.ini + minimo, info.dur),
                Asa::Cursor => {}
                Asa::Seleccion(desde) => {
                    let (a, b) = (desde.min(v), desde.max(v));
                    self.seleccion = (b - a >= SEG / 10).then_some((a, b));
                }
                Asa::Dibujo { i, parte, desde, hasta, x: x0 } => {
                    // Se mueve en la línea sin huecos y se pasa al tiempo del vídeo.
                    let dv = ((p.x - x0) / pista.width()) as f64 * total as f64;
                    let dv = dv as i64;
                    let corto = (SEG / 5).min(total);
                    let (mut d, mut h) = (desde, hasta.min(total));
                    match parte {
                        Parte::Mover => {
                            let largo = h - d;
                            d = (desde + dv).clamp(0, total - largo);
                            h = d + largo;
                        }
                        Parte::Inicio => d = (desde + dv).clamp(0, h - corto),
                        Parte::Fin => h = (hasta.min(total) + dv).clamp(d + corto, total),
                    }
                    if let Some(tr) = self.trazos.get_mut(i) {
                        tr.desde = a_video(&vis, d);
                        // Al final del todo se deja abierto para que se vea hasta el último fotograma.
                        tr.hasta = if h >= total { info.dur + 1 } else { a_video(&vis, h) };
                        self.cambios = true;
                    }
                }
            }
            self.cambios |= matches!(asa, Asa::Inicio | Asa::Fin);
            let ir = match asa {
                Asa::Inicio => Some(self.ini),
                Asa::Fin => Some(self.fin - SEG / 30),
                Asa::Cursor | Asa::Seleccion(_) => Some(v.clamp(self.ini, self.fin - 1)),
                Asa::Dibujo { i, parte, .. } => self.trazos.get(i).map(|d| match parte {
                    Parte::Fin => (d.hasta - SEG / 30).min(info.dur - 1),
                    _ => d.desde,
                }),
            };
            if let Some(ir) = ir
                && ir != self.rep.pos()
            {
                self.rep.ir(ir.max(0));
            }
            self.rep.fijar_fin(self.fin);
        }
        // Un clic (sin arrastrar) en el vídeo elige el trozo entre cortes donde cae.
        if r.clicked()
            && self.asa == Some(Asa::Cursor)
            && let Some(p) = r.interact_pointer_pos()
            && p.y >= pista.top()
        {
            let v = t(p.x);
            self.elegido = None;
            self.seleccion = if self.cortes.is_empty() {
                None
            } else {
                self.tramos().into_iter().find(|(a, b, q)| !q && (*a..*b).contains(&v)).map(|(a, b, _)| (a, b))
            };
        }
        // Clic derecho: sobre un dibujo lo borra; dentro de lo elegido, lo elimina; sobre un trozo entre cortes, lo elimina.
        if r.secondary_clicked()
            && let Some(p) = r.interact_pointer_pos()
        {
            let v = t(p.x);
            if let Some((i, _)) = bajo(p) {
                self.borrar_dibujo(i);
            } else if p.y >= pista.top() {
                match self.seleccion {
                    Some((a, b)) if (a..=b).contains(&v) => self.eliminar_seleccion(),
                    _ if !self.cortes.is_empty() => {
                        self.seleccion = self.visibles().into_iter().find(|(a, b)| (*a..*b).contains(&v));
                        self.eliminar_seleccion();
                    }
                    _ => {}
                }
            }
        }
        if !r.is_pointer_button_down_on() && !r.dragged() {
            self.asa = None;
        }
        // Tras borrar, las posiciones calculadas arriba ya no valen: se dibuja en el siguiente fotograma.
        if self.trazos.len() != carril.len() || self.visibles() != vis {
            ui.ctx().request_repaint();
            return;
        }

        let p = ui.painter();
        // Regla con marcas de tiempo cada 1, 2, 5, 10… segundos, según el sitio que haya.
        let paso = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600]
            .into_iter()
            .map(|s| s * SEG)
            .find(|s| pista.width() * (*s as f64 / total as f64) as f32 >= 70.0)
            .unwrap_or(600 * SEG);
        let mut m = 0;
        while m <= total {
            let px = px_linea(m);
            p.line_segment([pos2(px, zona.top() + 10.0), pos2(px, zona.top() + alto_regla)], Stroke::new(1.0, Color32::from_gray(90)));
            p.text(pos2(px + 3.0, zona.top()), Align2::LEFT_TOP, reloj(m), FontId::proportional(10.0), Color32::from_gray(130));
            m += paso;
        }
        // Carriles de los dibujos.
        for c in 0..carriles {
            let y = dibujos.top() + c as f32 * alto_dibujo;
            let fila = Rect::from_x_y_ranges(dibujos.x_range(), (y + 1.0)..=(y + alto_dibujo - 1.0));
            p.rect_filled(fila, 3.0, Color32::from_gray(26));
        }
        if self.trazos.is_empty() {
            p.text(dibujos.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, "Los dibujos aparecerán aquí", FontId::proportional(11.0), Color32::from_gray(100));
        }
        for (i, d) in self.trazos.iter().enumerate() {
            let b = bloque(d, carril[i]);
            let [cr, cg, cb] = d.color;
            let color = Color32::from_rgb(cr, cg, cb);
            let claro = (cr as u32 * 3 + cg as u32 * 6 + cb as u32) / 10 > 140;
            p.rect_filled(b, 4.0, if claro { color.gamma_multiply(0.85) } else { color.lerp_to_gamma(Color32::from_gray(70), 0.25) });
            let nombre = match d.forma {
                Forma::Lapiz => "✏ Lápiz",
                Forma::Flecha => "➡ Flecha",
                Forma::Rectangulo => "⬜ Cuadro",
                Forma::Circulo => "⭕ Círculo",
            };
            if b.width() > 40.0 {
                let txt = if claro { Color32::from_gray(20) } else { Color32::WHITE };
                p.with_clip_rect(b.shrink(2.0)).text(b.left_center() + vec2(7.0, 0.0), Align2::LEFT_CENTER, nombre, FontId::proportional(11.0), txt);
            }
            if self.elegido == Some(i) {
                p.rect_stroke(b, 4.0, Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Outside);
                for lado in [b.left() + 3.0, b.right() - 3.0] {
                    p.line_segment([pos2(lado, b.top() + 5.0), pos2(lado, b.bottom() - 5.0)], Stroke::new(2.0, Color32::from_gray(30)));
                }
            }
        }
        // Pista del vídeo: cada trozo entre cortes es un bloque.
        p.rect_filled(pista, 5.0, Color32::from_gray(38));
        for (n, (a, b)) in vis.iter().enumerate() {
            let z = Rect::from_x_y_ranges((x(*a) + 1.0)..=(x(*b) - 1.0), pista.y_range());
            p.rect_filled(z, 4.0, Color32::from_gray(52));
            let (ia, ib) = ((*a).max(self.ini), (*b).min(self.fin));
            if ib > ia {
                let dentro = Rect::from_x_y_ranges((x(ia) + 1.0)..=(x(ib) - 1.0), pista.y_range());
                p.rect_filled(dentro, 4.0, AMBAR.gamma_multiply(0.45));
            }
            if z.width() > 70.0 {
                let txt = format!("{} {}", if vis.len() > 1 { format!("Trozo {} ·", n + 1) } else { "Vídeo ·".into() }, reloj(b - a));
                p.with_clip_rect(z.shrink(2.0)).text(z.left_top() + vec2(7.0, 5.0), Align2::LEFT_TOP, txt, FontId::proportional(11.0), Color32::from_rgb(240, 234, 226));
            }
        }
        let dentro = Rect::from_x_y_ranges(x(self.ini)..=x(self.fin), pista.y_range());
        p.rect_stroke(dentro, 5.0, Stroke::new(2.0, AMBAR), egui::StrokeKind::Inside);
        // Parte elegida.
        if let Some((a, b)) = self.seleccion {
            let z = Rect::from_x_y_ranges(x(a)..=x(b), pista.y_range()).expand2(vec2(0.0, 2.0));
            p.rect_filled(z, 4.0, Color32::from_white_alpha(50));
            p.rect_stroke(z, 4.0, Stroke::new(2.0, Color32::from_rgb(255, 120, 120)), egui::StrokeKind::Outside);
        }
        for (px, lado) in [(x(self.ini), 1.0), (x(self.fin), -1.0)] {
            let asa = Rect::from_center_size(pos2(px, pista.center().y), vec2(10.0, pista.height() + 6.0));
            p.rect_filled(asa, 3.0, Color32::WHITE);
            let c = asa.center();
            p.line_segment([c + vec2(lado, -5.0), c + vec2(lado, 5.0)], Stroke::new(1.5, Color32::from_gray(90)));
        }
        let cx = x(self.rep.pos());
        p.line_segment([pos2(cx, zona.top() + 10.0), pos2(cx, zona.bottom())], Stroke::new(2.0, Color32::from_rgb(255, 70, 70)));
        p.circle_filled(pos2(cx, zona.top() + 10.0), 4.0, Color32::from_rgb(255, 70, 70));
        ui.label(
            RichText::new("Arrastra un dibujo para moverlo y sus bordes para cambiar cuánto dura. Barras blancas: recortar. Clic en un trozo o Mayús + arrastrar: elegir. Supr o clic derecho: eliminar. S: dividir. Ctrl + Z: deshacer.")
                .weak()
                .size(12.0),
        );
    }

    // ---------- Opciones ----------

    fn opciones(&mut self, ui: &mut egui::Ui, info: &Info) {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_enabled_ui(!self.guardando(), |ui| {
            titulo(ui, "Dibujar");
            ui.horizontal_wrapped(|ui| {
                for (f, n) in [
                    (Forma::Lapiz, "Lápiz"),
                    (Forma::Flecha, "Flecha"),
                    (Forma::Rectangulo, "Cuadro"),
                    (Forma::Circulo, "Círculo"),
                ] {
                    ui.selectable_value(&mut self.herramienta, Herramienta::Dibujar(f), n);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for c in COLORES {
                    let (z, r) = ui.allocate_exact_size(vec2(23.0, 23.0), Sense::click());
                    ui.painter().circle_filled(z.center(), 9.0, Color32::from_rgb(c[0], c[1], c[2]));
                    let borde = if self.color == c { Stroke::new(2.5, AMBAR) } else { Stroke::new(1.0, Color32::from_gray(110)) };
                    ui.painter().circle_stroke(z.center(), if self.color == c { 11.0 } else { 9.0 }, borde);
                    if r.clicked() {
                        self.color = c;
                        if self.herramienta == Herramienta::Encuadre {
                            self.herramienta = Herramienta::Dibujar(Forma::Lapiz);
                        }
                    }
                }
            });
            let pct = |n: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0}", n * 1000.0);
            ui.add(egui::Slider::new(&mut self.grosor, 0.003..=0.05).text("Grosor").custom_formatter(pct));
            ui.checkbox(&mut self.todo_el_video, "Visible todo el vídeo");
            if !self.todo_el_video {
                let s = egui::Slider::new(&mut self.segundos, 0.5..=15.0).step_by(0.5).suffix(" s").text("Visible");
                ui.add(s).on_hover_text("Cada dibujo aparece en el momento en que lo haces y se quita después de este tiempo.");
            }
            ui.horizontal(|ui| {
                let hay = !self.trazos.is_empty();
                if ui.add_enabled(hay, egui::Button::new("Quitar el último")).clicked() {
                    self.trazos.pop();
                }
                if ui.add_enabled(hay, egui::Button::new("Borrar todo")).clicked() {
                    self.trazos.clear();
                }
            });
            ui.separator();

            titulo(ui, "Sonido");
            if self.separado {
                let antes = self.vol;
                let pct = |n: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0} %", n * 100.0);
                for (v, n) in self.vol.iter_mut().zip(["Juego", "Mi voz"]) {
                    ui.horizontal(|ui| {
                        let mut suena = *v > 0.0;
                        if ui.checkbox(&mut suena, "").on_hover_text("Quitar o poner").changed() {
                            *v = if suena { 1.0 } else { 0.0 };
                        }
                        ui.spacing_mut().slider_width = (ui.available_width() - 115.0).max(60.0);
                        ui.add(egui::Slider::new(v, 0.0..=2.0).text(n).custom_formatter(pct));
                    });
                }
                if antes != self.vol {
                    self.rep.volumen(self.vol);
                    self.cambios = true;
                }
            } else {
                ui.label(RichText::new("En este clip la voz y el juego van juntos. En los que grabes desde la 1.0.10 podrás ajustarlos por separado.").weak().size(12.0));
            }
            ui.separator();

            titulo(ui, "Encuadre");
            let original = info.ancho as f32 / info.alto as f32;
            ui.horizontal_wrapped(|ui| {
                for (n, a) in [("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0), ("1:1", 1.0), ("4:5", 0.8)] {
                    let puesto = self.aspecto == Some(a) && self.encuadre != Encuadre::TODO;
                    if ui.selectable_label(puesto, n).clicked() {
                        self.aspecto = Some(a);
                        self.encuadre = mayor(a, original);
                        self.herramienta = Herramienta::Encuadre;
                        self.cambios = true;
                    }
                }
                let libre = self.aspecto.is_none() && self.herramienta == Herramienta::Encuadre;
                if ui.selectable_label(libre, "Libre").clicked() {
                    self.aspecto = None;
                    self.herramienta = Herramienta::Encuadre;
                }
            });
            ui.horizontal(|ui| {
                let puesto = self.encuadre != Encuadre::TODO;
                if puesto && self.herramienta != Herramienta::Encuadre && ui.button("Mover").clicked() {
                    self.herramienta = Herramienta::Encuadre;
                }
                if ui.add_enabled(puesto, egui::Button::new("Imagen completa")).clicked() {
                    (self.encuadre, self.aspecto) = (Encuadre::TODO, None);
                }
            });
            ui.separator();

            titulo(ui, "Tamaño");
            let antes = (self.alto, self.megas);
            ui.horizontal_wrapped(|ui| {
                for (n, a) in [("Original", 0), ("1080p", 1080), ("720p", 720), ("480p", 480)] {
                    ui.selectable_value(&mut self.alto, a, n);
                }
            });
            ui.label("Peso máximo");
            ui.horizontal_wrapped(|ui| {
                for (n, m) in [("Sin límite", 0), ("10 MB", 10), ("25 MB", 25), ("50 MB", 50), ("100 MB", 100)] {
                    ui.selectable_value(&mut self.megas, m, n);
                }
            });
            self.cambios |= antes != (self.alto, self.megas);
        });

        let f = plan(&self.pedido(), info, self.bytes);
        let seg = self.duracion_final() as f64 / SEG as f64;
        let peso = (f.bitrate as f64 + 192e3) * seg / 8e6;
        let cuanto = if self.megas > 0 { format!("hasta {} MB", self.megas) } else { format!("unos {peso:.0} MB") };
        ui.label(RichText::new(format!("Quedará en {}×{}, {cuanto}.", f.ancho, f.alto)).weak());
        if self.megas > 0 && f.bitrate < 700_000 {
            ui.label(RichText::new("Es muy largo para ese peso: se verá borroso.").color(Color32::from_rgb(255, 190, 80)));
        }
        ui.separator();

        if let Some(p) = self.progreso.clone() {
            let v = p.mil.load(Relaxed) as f32 / 1000.0;
            ui.add(egui::ProgressBar::new(v).text(format!("Guardando… {:.0} %", v * 100.0)));
            if ui.button("Cancelar").clicked() {
                p.cancelar.store(true, Relaxed);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            let b = egui::Button::new(RichText::new("Guardar copia").family(egui::FontFamily::Name("negrita".into())).size(16.0).color(TINTA))
                .fill(AMBAR)
                .min_size(vec2(ui.available_width(), 38.0));
            let hay = self.duracion_final() > 0;
            if ui.add_enabled(hay, b).on_disabled_hover_text("Has quitado todos los trozos").clicked() {
                self.rep.pausar();
                self.mensaje = None;
                self.salir_sin_guardar = false;
                self.progreso = Some(exportar::lanzar(self.pedido()));
            }
            ui.label(RichText::new("El clip original no cambia.").weak().size(12.0));
        }
        if let Some((bien, m)) = &self.mensaje {
            let c = if *bien { Color32::from_rgb(110, 220, 130) } else { Color32::from_rgb(240, 100, 100) };
            ui.colored_label(c, m);
        }
    }

    // ---------- Imagen ----------

    fn lienzo(&mut self, ui: &mut egui::Ui, info: &Info) {
        let aspecto = info.ancho as f32 / info.alto as f32;
        let (libre, r) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let hueco = libre.shrink(6.0);
        let alto = hueco.height().min(hueco.width() / aspecto);
        let v = Rect::from_center_size(hueco.center(), vec2(alto * aspecto, alto));
        let p = ui.painter_at(libre);
        p.rect_filled(v, 0.0, Color32::BLACK);
        if let Some(t) = &self.textura {
            p.image(t.id(), v, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        let norma = |q: Pos2| [(q.x - v.left()) / v.width(), (q.y - v.top()) / v.height()];

        if !self.guardando() {
            match self.herramienta {
                Herramienta::Dibujar(forma) => self.dibujar(ui, &r, v, forma, info, norma),
                Herramienta::Encuadre => self.encuadrar(ui, &r, v, aspecto),
            }
        }
        // Dibujos que se ven en este instante (y el que se está haciendo).
        let t = self.rep.pos();
        let dibujos = ui.painter_at(v);
        for d in self.trazos.iter().filter(|d| d.visible(t)).chain(&self.actual) {
            let c = Color32::from_rgb(d.color[0], d.color[1], d.color[2]);
            let ancho = (d.grosor * v.height()).max(1.5);
            for linea in d.lineas(aspecto) {
                let q: Vec<Pos2> = linea.iter().map(|k| v.min + vec2(k[0], k[1]) * v.height()).collect();
                for extremo in [q.first(), q.last()].into_iter().flatten() {
                    dibujos.circle_filled(*extremo, ancho / 2.0, c);
                }
                // Redondea también las esquinas, como en el vídeo final.
                if d.forma != Forma::Lapiz && d.forma != Forma::Circulo {
                    for e in &q {
                        dibujos.circle_filled(*e, ancho / 2.0, c);
                    }
                }
                dibujos.add(egui::Shape::line(q, Stroke::new(ancho, c)));
            }
        }
        if self.encuadre != Encuadre::TODO || self.herramienta == Herramienta::Encuadre {
            let e = zona(&self.encuadre, v);
            let sombra = Color32::from_black_alpha(165);
            for s in [
                Rect::from_min_max(v.min, pos2(v.right(), e.top())),
                Rect::from_min_max(pos2(v.left(), e.bottom()), v.max),
                Rect::from_min_max(pos2(v.left(), e.top()), pos2(e.left(), e.bottom())),
                Rect::from_min_max(pos2(e.right(), e.top()), pos2(v.right(), e.bottom())),
            ] {
                p.rect_filled(s, 0.0, sombra);
            }
            p.rect_stroke(e, 0.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Middle);
            if self.herramienta == Herramienta::Encuadre {
                for q in esquinas(e) {
                    p.rect_filled(Rect::from_center_size(q, vec2(12.0, 12.0)), 2.0, Color32::WHITE);
                }
            }
        }
        if self.guardando() {
            p.rect_filled(v, 0.0, Color32::from_black_alpha(120));
            p.text(v.center(), Align2::CENTER_CENTER, "Guardando la copia…", FontId::proportional(20.0), Color32::WHITE);
        }
    }

    fn dibujar(
        &mut self,
        ui: &egui::Ui,
        r: &egui::Response,
        v: Rect,
        forma: Forma,
        info: &Info,
        norma: impl Fn(Pos2) -> [f32; 2],
    ) {
        if r.hover_pos().is_some_and(|p| v.contains(p)) {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let origen = ui.input(|i| i.pointer.press_origin());
        if r.is_pointer_button_down_on()
            && self.actual.is_none()
            && let Some(o) = origen
            && v.contains(o)
        {
            self.rep.pausar();
            let t = self.rep.pos();
            let (desde, hasta) = if self.todo_el_video {
                (0, i64::MAX)
            } else {
                (t, (t + (self.segundos as f64 * SEG as f64) as i64).min(info.dur + 1))
            };
            let puntos = vec![norma(o)];
            self.actual = Some(Trazo { forma, puntos, color: self.color, grosor: self.grosor, desde, hasta });
        }
        if let (Some(a), Some(q)) = (&mut self.actual, r.interact_pointer_pos()) {
            let n = norma(v.clamp(q));
            match a.forma {
                Forma::Lapiz => {
                    let u = a.puntos[a.puntos.len() - 1];
                    if ((n[0] - u[0]) * v.width()).hypot((n[1] - u[1]) * v.height()) > 1.5 {
                        a.puntos.push(n);
                    }
                }
                _ => {
                    a.puntos.truncate(1);
                    a.puntos.push(n);
                }
            }
        }
        if !r.is_pointer_button_down_on()
            && !r.dragged()
            && let Some(a) = self.actual.take()
        {
            // Un clic suelto deja un punto con el lápiz, pero no una flecha o un cuadro vacíos.
            let (p, q) = (a.puntos[0], a.puntos[a.puntos.len() - 1]);
            if a.forma == Forma::Lapiz || (p[0] - q[0]).abs() + (p[1] - q[1]).abs() > 0.01 {
                self.trazos.push(a);
                self.cambios = true;
            }
        }
    }

    fn encuadrar(&mut self, ui: &egui::Ui, r: &egui::Response, v: Rect, aspecto: f32) {
        let e = zona(&self.encuadre, v);
        let toca = |q: Pos2| {
            esquinas(e).iter().position(|c| c.distance(q) < 18.0).map(|i| i as u8).or(e.contains(q).then_some(4))
        };
        if let Some(q) = r.hover_pos() {
            ui.ctx().set_cursor_icon(match self.agarre.map(|a| a.0).or_else(|| toca(q)) {
                Some(0 | 3) => CursorIcon::ResizeNwSe,
                Some(1 | 2) => CursorIcon::ResizeNeSw,
                Some(_) => CursorIcon::Move,
                None => CursorIcon::Default,
            });
        }
        if r.is_pointer_button_down_on()
            && self.agarre.is_none()
            && let Some(o) = ui.input(|i| i.pointer.press_origin())
            && let Some(q) = toca(o)
        {
            self.agarre = Some((q, o, self.encuadre));
        }
        if let (Some((que, o, e0)), Some(q)) = (self.agarre, r.interact_pointer_pos()) {
            let d = [(q.x - o.x) / v.width(), (q.y - o.y) / v.height()];
            self.encuadre = mover(&e0, que, d, self.aspecto.map(|a| a / aspecto));
            self.cambios |= self.encuadre != e0;
        }
        if !r.is_pointer_button_down_on() && !r.dragged() {
            self.agarre = None;
        }
    }
}

fn zona(e: &Encuadre, v: Rect) -> Rect {
    Rect::from_min_size(v.min + vec2(e.x * v.width(), e.y * v.height()), vec2(e.w * v.width(), e.h * v.height()))
}

/// Arriba izquierda, arriba derecha, abajo izquierda, abajo derecha.
fn esquinas(e: Rect) -> [Pos2; 4] {
    [e.left_top(), e.right_top(), e.left_bottom(), e.right_bottom()]
}

/// El encuadre centrado más grande con esa proporción.
fn mayor(aspecto: f32, original: f32) -> Encuadre {
    let (w, h) = if aspecto < original { (aspecto / original, 1.0) } else { (1.0, original / aspecto) };
    Encuadre { x: (1.0 - w) / 2.0, y: (1.0 - h) / 2.0, w, h }
}

/// Mueve el encuadre entero (`que` = 4) o una esquina. `razon` = ancho/alto fijo, en fracciones de la imagen.
fn mover(e: &Encuadre, que: u8, d: [f32; 2], razon: Option<f32>) -> Encuadre {
    const MIN: f32 = 0.1;
    if que == 4 {
        return Encuadre { x: (e.x + d[0]).clamp(0.0, 1.0 - e.w), y: (e.y + d[1]).clamp(0.0, 1.0 - e.h), ..*e };
    }
    let (izq, arr) = (que % 2 == 0, que < 2);
    // La esquina contraria se queda quieta.
    let fx = if izq { e.x + e.w } else { e.x };
    let fy = if arr { e.y + e.h } else { e.y };
    let (max_w, max_h) = (if izq { fx } else { 1.0 - fx }, if arr { fy } else { 1.0 - fy });
    let mut w = (e.w + if izq { -d[0] } else { d[0] }).clamp(MIN.min(max_w), max_w);
    let mut h = (e.h + if arr { -d[1] } else { d[1] }).clamp(MIN.min(max_h), max_h);
    if let Some(k) = razon {
        w = w.max(h * k).min(max_w).min(max_h * k);
        h = w / k;
    }
    Encuadre { x: if izq { fx - w } else { fx }, y: if arr { fy - h } else { fy }, w, h }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    fn cabe(e: &Encuadre) -> bool {
        e.x >= -1e-5 && e.y >= -1e-5 && e.x + e.w <= 1.00001 && e.y + e.h <= 1.00001 && e.w > 0.0 && e.h > 0.0
    }
    #[test]
    fn encuadre_dentro_de_la_imagen() {
        let o = 2580.0 / 1080.0;
        for a in [16.0 / 9.0, 9.0 / 16.0, 1.0, 0.8, 3.0] {
            let e = mayor(a, o);
            assert!(cabe(&e) && (e.w * o / e.h - a).abs() < 1e-4);
            for que in 0..5 {
                for d in [[0.9, 0.9], [-0.9, 0.3], [0.05, -0.8], [-0.02, -0.01]] {
                    let m = mover(&e, que, d, Some(a / o));
                    assert!(cabe(&m) && (m.w * o / m.h - a).abs() < 1e-3, "{que} {d:?} {m:?}");
                    assert!(cabe(&mover(&e, que, d, None)));
                }
            }
        }
    }
    #[test]
    fn tiempos() {
        assert_eq!(reloj(73 * SEG / 10), "0:07.3");
        assert_eq!(reloj(83 * SEG), "1:23.0");
    }
}
