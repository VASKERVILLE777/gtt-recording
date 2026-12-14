//! El editor que se abre con doble clic en un clip: dibujar, recortar y cambiar el tamaño.
use crate::dibujo::{Encuadre, Forma, Trazo};
use crate::exportar::{self, Pedido, Progreso, plan};
use crate::motor::{SEG, bloquear};
use crate::reproductor::{Info, Reproductor};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, pos2, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

const AZUL: Color32 = Color32::from_rgb(0, 122, 178);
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

/// Lo que se está arrastrando en la línea de tiempo.
#[derive(Clone, Copy, PartialEq)]
enum Asa {
    Inicio,
    Fin,
    Cursor,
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
    progreso: Option<Arc<Progreso>>,
    mensaje: Option<(bool, String)>,
    salir_sin_guardar: bool,
    cambios: bool,
    /// Cuántos clips elegidos quedan por editar después de este.
    pub restantes: usize,
    /// Al cerrar: `true` si se dejan también los que quedaban.
    pub terminar_todo: bool,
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

impl Editor {
    pub fn abrir(ruta: &Path, nombre: String, carpeta: PathBuf, ctx: &egui::Context) -> Self {
        Self {
            ruta: ruta.into(),
            nombre,
            carpeta,
            bytes: std::fs::metadata(ruta).map_or(0, |m| m.len()),
            rep: Reproductor::abrir(ruta.into(), ctx.clone()),
            textura: None,
            ini: 0,
            fin: 0,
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

    fn pedido(&self) -> Pedido {
        Pedido {
            origen: self.ruta.clone(),
            carpeta: self.carpeta.clone(),
            ini: self.ini,
            fin: self.fin,
            encuadre: self.encuadre,
            alto: self.alto,
            megas: self.megas,
            trazos: self.trazos.clone(),
        }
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
        egui::Panel::right("editor_opciones").exact_size(256.0).resizable(false).frame(marco).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.opciones(ui, &info));
        });
        egui::CentralPanel::default().frame(marco).show(ui, |ui| self.lienzo(ui, &info));
        cerrar
    }

    fn revisar_guardado(&mut self) {
        let Some(p) = &self.progreso else { return };
        let Some(r) = bloquear(&p.resultado).take() else { return };
        self.mensaje = Some(match r {
            Ok(ruta) => {
                self.cambios = false;
                let mb = std::fs::metadata(&ruta).map_or(0.0, |m| m.len() as f64 / 1e6);
                (true, format!("Guardado ({mb:.1} MB). Ya está en «Tus clips»."))
            }
            Err(e) => (false, e),
        });
        self.progreso = None;
    }

    fn atajos(&mut self, ui: &egui::Ui) {
        let (espacio, izq, der, deshacer) = ui.input(|i| {
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.modifiers.command && i.key_pressed(Key::Z),
            )
        });
        if ui.ctx().text_edit_focused() {
            return;
        }
        if espacio {
            self.alternar();
        }
        if izq || der {
            self.rep.pausar();
            let paso = if izq { -SEG / 10 } else { SEG / 10 };
            self.rep.ir((self.rep.pos() + paso).clamp(self.ini, (self.fin - 1).max(self.ini)));
        }
        if deshacer && self.trazos.pop().is_some() {
            self.cambios = true;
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
            ui.label(RichText::new(reloj(self.rep.pos())).strong().monospace());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let entero = self.ini == 0 && self.fin == info.dur;
                if ui.add_enabled(!entero, egui::Button::new("Quitar recorte")).clicked() {
                    (self.ini, self.fin) = (0, info.dur);
                    self.rep.fijar_fin(self.fin);
                }
                ui.label(format!("{} – {}  ({})", reloj(self.ini), reloj(self.fin), reloj(self.fin - self.ini)));
            });
        });
        ui.add_space(4.0);
        let (zona, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click_and_drag());
        let pista = zona.shrink2(vec2(9.0, 4.0));
        let x = |t: i64| pista.left() + pista.width() * (t as f64 / info.dur.max(1) as f64) as f32;
        let t = |px: f32| ((((px - pista.left()) / pista.width()).clamp(0.0, 1.0)) as f64 * info.dur as f64) as i64;

        let cerca = |p: Pos2| {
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
            let asa = self.asa.unwrap_or_else(|| cerca(p));
            ui.ctx().set_cursor_icon(if asa == Asa::Cursor { CursorIcon::PointingHand } else { CursorIcon::ResizeHorizontal });
        }
        let pulsado = ui.input(|i| i.pointer.press_origin());
        if (r.drag_started() || r.is_pointer_button_down_on())
            && self.asa.is_none()
            && let Some(o) = pulsado
        {
            self.asa = Some(cerca(o));
            self.rep.pausar();
        }
        if let (Some(asa), Some(p)) = (self.asa, r.interact_pointer_pos()) {
            let v = t(p.x);
            let minimo = MINIMO.min(info.dur);
            match asa {
                Asa::Inicio => self.ini = v.clamp(0, self.fin - minimo),
                Asa::Fin => self.fin = v.clamp(self.ini + minimo, info.dur),
                Asa::Cursor => {}
            }
            self.cambios |= asa != Asa::Cursor;
            let ir = match asa {
                Asa::Inicio => self.ini,
                Asa::Fin => self.fin - SEG / 30,
                Asa::Cursor => v.clamp(self.ini, self.fin - 1),
            };
            if ir != self.rep.pos() {
                self.rep.ir(ir);
            }
            self.rep.fijar_fin(self.fin);
        }
        if !r.is_pointer_button_down_on() && !r.dragged() {
            self.asa = None;
        }

        let p = ui.painter();
        p.rect_filled(pista, 5.0, Color32::from_gray(38));
        let dentro = Rect::from_x_y_ranges(x(self.ini)..=x(self.fin), pista.y_range());
        p.rect_filled(dentro, 5.0, AZUL.gamma_multiply(0.45));
        // Marcas de cuándo se ve cada dibujo.
        for d in &self.trazos {
            let (a, b) = (x(d.desde.max(0)), x(d.hasta.min(info.dur)));
            let y = pista.bottom() - 4.0;
            let [cr, cg, cb] = d.color;
            p.line_segment([pos2(a, y), pos2(b, y)], Stroke::new(3.0, Color32::from_rgb(cr, cg, cb)));
        }
        p.rect_stroke(dentro, 5.0, Stroke::new(2.0, AZUL), egui::StrokeKind::Inside);
        for (px, lado) in [(x(self.ini), 1.0), (x(self.fin), -1.0)] {
            let asa = Rect::from_center_size(pos2(px, pista.center().y), vec2(10.0, pista.height() + 6.0));
            p.rect_filled(asa, 3.0, Color32::WHITE);
            let c = asa.center();
            p.line_segment([c + vec2(lado, -5.0), c + vec2(lado, 5.0)], Stroke::new(1.5, Color32::from_gray(90)));
        }
        let cx = x(self.rep.pos());
        p.line_segment([pos2(cx, zona.top()), pos2(cx, zona.bottom())], Stroke::new(2.0, Color32::from_rgb(255, 70, 70)));
        ui.label(
            RichText::new("Arrastra las barras blancas para recortar el principio y el final. Espacio: reproducir o pausar.")
                .weak()
                .size(12.0),
        );
    }

    // ---------- Opciones ----------

    fn opciones(&mut self, ui: &mut egui::Ui, info: &Info) {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_enabled_ui(!self.guardando(), |ui| {
            ui.strong("Dibujar");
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
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for c in COLORES {
                    let (z, r) = ui.allocate_exact_size(vec2(23.0, 23.0), Sense::click());
                    ui.painter().circle_filled(z.center(), 9.0, Color32::from_rgb(c[0], c[1], c[2]));
                    let borde = if self.color == c { Stroke::new(2.5, AZUL) } else { Stroke::new(1.0, Color32::from_gray(110)) };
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
                if ui.add_enabled(hay, egui::Button::new("Deshacer")).clicked() {
                    self.trazos.pop();
                }
                if ui.add_enabled(hay, egui::Button::new("Borrar todo")).clicked() {
                    self.trazos.clear();
                }
            });
            ui.separator();

            ui.strong("Encuadre");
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

            ui.strong("Tamaño");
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
        let seg = (self.fin - self.ini) as f64 / SEG as f64;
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
            let b = egui::Button::new(RichText::new("Guardar copia").size(16.0).strong())
                .fill(AZUL)
                .min_size(vec2(ui.available_width(), 38.0));
            if ui.add(b).clicked() {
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
