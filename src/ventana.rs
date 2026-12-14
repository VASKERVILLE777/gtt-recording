//! La ventana: ajustes a la izquierda y clips guardados a la derecha.
use crate::arrastre;
use crate::config::{self, Config, DURACION_MAX, DURACION_MIN, SIN_MIC, TECLAS};
use crate::editor::Editor;
use crate::galeria::{self, Clip, Lista};
use crate::grabacion;
use crate::guardar::{self, duracion};
use crate::motor::{Estado, Fuente, bloquear};
use crate::sistema::{self, Microfono, Monitor};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, RichText, Sense, TextureHandle, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
};
use windows::core::PCWSTR;

const ROJO: Color32 = Color32::from_rgb(235, 70, 70);

struct Ventana {
    est: Arc<Estado>,
    cfg: Config,
    monitores: Vec<Monitor>,
    mics: Vec<Microfono>,
    revisado: Instant, // última vez que se buscaron pantallas y micrófonos nuevos
    clips: Lista,
    miniaturas: HashMap<PathBuf, TextureHandle>,
    elegidos: Vec<PathBuf>,  // clips seleccionados (Ctrl/Mayús + clic para varios)
    ancla: Option<PathBuf>,  // desde dónde se cuenta Mayús + clic
    editor: Option<Editor>,  // abierto con doble clic en un clip
    cola: Vec<Arc<Clip>>,    // clips que faltan por editar cuando se editan varios
    borrar: Vec<PathBuf>,    // clips pendientes de confirmar que se eliminan
}

pub fn abrir(est: Arc<Estado>) {
    let op = eframe::NativeOptions {
        // Sin el icono de egui: el nuestro se pone en «vestir_ventana».
        viewport: egui::ViewportBuilder::default().with_icon(egui::IconData::default()).with_inner_size([900.0, 850.0]).with_min_inner_size([680.0, 420.0]),
        ..Default::default()
    };
    let e = est.clone();
    let r = eframe::run_native(
        "GTT RECORDING",
        op,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            vestir_ventana(cc);
            let clips = galeria::arrancar(e.clone());
            let mut v = Ventana {
                cfg: e.config(),
                est: e,
                monitores: vec![],
                mics: vec![],
                clips,
                miniaturas: HashMap::new(),
                elegidos: vec![],
                ancla: None,
                editor: None,
                cola: vec![],
                borrar: vec![],
                revisado: Instant::now(),
            };
            v.releer();
            Ok(Box::new(v))
        }),
    );
    if let Err(e) = r {
        eprintln!("No se pudo abrir la ventana: {e}");
    }
    // Si se está escribiendo un clip o una grabación, se termina bien antes de cerrar.
    est.libre.store(false, Relaxed);
    while est.guardando.load(Relaxed) || est.libre_activa.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    est.salir.store(true, Relaxed);
    std::thread::sleep(Duration::from_millis(250));
}

/// Barra de título oscura con el nombre legible, y el icono del .exe en su tamaño exacto.
fn vestir_ventana(cc: &eframe::CreationContext<'_>) {
    let Ok(RawWindowHandle::Win32(w)) = cc.window_handle().map(|h| h.as_raw()) else { return };
    let ventana = HWND(w.hwnd.get() as _);
    unsafe {
        // Sin esto Windows puede pintarla clara y el nombre, que es blanco, no se ve.
        for (que, color) in [(DWMWA_CAPTION_COLOR, 0x001B1B1Bu32), (DWMWA_TEXT_COLOR, 0x00FFFFFF), (DWMWA_BORDER_COLOR, 0x003C3C3C)] {
            let _ = DwmSetWindowAttribute(ventana, que, &color as *const _ as _, 4);
        }
        let Ok(modulo) = GetModuleHandleW(None) else { return };
        for (tipo, ancho) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let n = GetSystemMetrics(ancho);
            if let Ok(i) = LoadImageW(Some(modulo.into()), PCWSTR(1 as _), IMAGE_ICON, n, n, LR_DEFAULTCOLOR) {
                SendMessageW(ventana, WM_SETICON, Some(WPARAM(tipo as usize)), Some(LPARAM(i.0 as isize)));
            }
        }
    }
}

impl eframe::App for Ventana {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        if let Some(e) = &mut self.editor {
            if e.ui(ui) {
                let todo = e.terminar_todo;
                self.editor = None;
                if todo {
                    self.cola.clear();
                }
                // Si se eligieron varios, se pasa al siguiente.
                if !self.cola.is_empty() {
                    let c = self.cola.remove(0);
                    self.editar(&c, ui.ctx());
                }
            }
            return;
        }
        let marco = egui::Frame::central_panel(ui.style()).inner_margin(18.0);
        egui::Panel::left("ajustes").exact_size(440.0).resizable(false).frame(marco).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.contenido(ui));
        });
        egui::CentralPanel::default().frame(marco).show(ui, |ui| self.galeria(ui));
        // Si se conecta o desconecta algo, las listas se ponen al día solas.
        if self.revisado.elapsed() > Duration::from_secs(3) {
            self.releer();
        }
        // Mientras se arrastra un control se espera a soltarlo.
        if !ui.ctx().input(|i| i.pointer.any_down()) {
            self.aplicar();
        }
    }
}

fn medidor(ui: &mut egui::Ui, f: &Fuente) {
    let v = f32::from_bits(f.nivel.load(Relaxed));
    let db = if v > 0.001 { (20.0 * v.log10() + 60.0) / 60.0 } else { 0.0 };
    ui.add(egui::ProgressBar::new(db.clamp(0.0, 1.0)).desired_height(6.0));
    let e = bloquear(&f.error);
    if !e.is_empty() {
        ui.colored_label(ROJO, e.as_str());
    }
}

impl Ventana {
    fn releer(&mut self) {
        self.revisado = Instant::now();
        self.monitores = sistema::monitores();
        self.mics = std::thread::spawn(|| {
            sistema::iniciar_com();
            sistema::microfonos()
        })
        .join()
        .unwrap_or_default();
        // Al desconectar y volver a conectar un micrófono Windows puede darle otro id: se busca por el nombre.
        let c = &mut self.cfg;
        if !c.mic.is_empty()
            && c.mic != SIN_MIC
            && !c.mic_nombre.is_empty()
            && !self.mics.iter().any(|m| m.id == c.mic)
            && let Some(m) = self.mics.iter().find(|m| m.nombre == c.mic_nombre)
        {
            c.mic = m.id.clone();
        }
    }

    /// Aplica los cambios y reinicia solo lo que haga falta.
    fn aplicar(&mut self) {
        let antes = self.est.config();
        if let Some(m) = self.mics.iter().find(|m| m.id == self.cfg.mic) {
            self.cfg.mic_nombre = m.nombre.clone();
        }
        let c = &self.cfg;
        if antes == *c {
            return;
        }
        *bloquear(&self.est.cfg) = c.clone();
        if (&antes.monitor, antes.fps, antes.alto, antes.mbps) != (&c.monitor, c.fps, c.alto, c.mbps) {
            self.est.gen_video.fetch_add(1, Relaxed);
        }
        if (&antes.mic, antes.grabar_pc) != (&c.mic, c.grabar_pc) {
            self.est.gen_audio.fetch_add(1, Relaxed);
        }
        if (antes.tecla, antes.ctrl, antes.alt, antes.shift, antes.tecla_libre) != (c.tecla, c.ctrl, c.alt, c.shift, c.tecla_libre)
        {
            self.est.gen_tecla.fetch_add(1, Relaxed);
        }
        if let Err(e) = c.guardar() {
            *bloquear(&self.est.mensaje) = format!("No pude guardar los ajustes: {e}");
        }
    }

    fn contenido(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let est = self.est.clone();
        let grabando = est.grabando.load(Relaxed);
        let libre = est.libre_activa.load(Relaxed);
        let (seg, megas) = {
            let v = bloquear(&est.video);
            (v.segundos(), v.paquetes.iter().map(|p| p.datos.len()).sum::<usize>() / 1_048_576)
        };

        ui.horizontal(|ui| {
            if grabando {
                let (r, _) = ui.allocate_exact_size([14.0, 14.0].into(), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 6.0, ROJO);
                ui.label(RichText::new("Repetición activa").size(20.0).strong());
            } else {
                ui.label(RichText::new("En pausa").size(20.0).strong());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let b = egui::Button::new(if grabando { "Pausar" } else { "Reanudar" });
                if ui.add_enabled(!libre, b).clicked() {
                    est.cambiar_grabacion(!grabando);
                }
            });
        });
        let total = self.cfg.segundos;
        ui.add(egui::ProgressBar::new((seg / total as f32).min(1.0)).text(format!(
            "{} de {} en memoria · {megas} MB",
            duracion((seg as u32).min(total)),
            duracion(total)
        )));
        let e = bloquear(&est.error_video).clone();
        if grabando && !e.is_empty() {
            ui.colored_label(ROJO, e);
        }

        let guardando = est.guardando.load(Relaxed);
        let texto = if guardando { "Guardando…".into() } else { format!("Guardar clip ({})", self.cfg.nombre_tecla()) };
        let b = egui::Button::new(RichText::new(texto).size(18.0).strong()).min_size([ui.available_width(), 46.0].into());
        if ui.add_enabled(grabando && !guardando, b).clicked() {
            guardar::lanzar(&est);
        }
        let m = bloquear(&est.mensaje).clone();
        if !m.is_empty() {
            ui.label(m);
        }
        ui.separator();

        let c = &mut self.cfg;
        ui.strong("Duración del clip");
        ui.add(
            egui::Slider::new(&mut c.segundos, DURACION_MIN..=DURACION_MAX)
                .step_by(5.0)
                .custom_formatter(|n, _| duracion(n as u32)),
        );
        ui.horizontal_wrapped(|ui| {
            for s in [30, 60, 120, 180, 300] {
                ui.selectable_value(&mut c.segundos, s, duracion(s));
            }
        });

        ui.strong("Tecla para guardar");
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut c.ctrl, "Ctrl");
            ui.checkbox(&mut c.alt, "Alt");
            ui.checkbox(&mut c.shift, "Shift");
            let n = TECLAS.iter().find(|t| t.1 == c.tecla).map_or("?", |t| t.0);
            egui::ComboBox::from_id_salt("tecla").selected_text(n).show_ui(ui, |ui| {
                for (n, k) in TECLAS {
                    ui.selectable_value(&mut c.tecla, *k, *n);
                }
            });
        });
        let e = bloquear(&est.error_tecla).clone();
        if !e.is_empty() {
            ui.colored_label(ROJO, e);
        }
        ui.separator();

        ui.strong("Grabación manual");
        let parando = libre && !est.libre.load(Relaxed);
        let tecla = config::nombre(c.tecla_libre);
        let texto = match (libre, parando) {
            (_, true) => "Guardando…".to_string(),
            (true, _) => format!("Detener y guardar ({tecla})"),
            _ => format!("Empezar a grabar ({tecla})"),
        };
        let mut b = egui::Button::new(RichText::new(texto).size(16.0).strong()).min_size([ui.available_width(), 38.0].into());
        if libre {
            b = b.fill(Color32::from_rgb(150, 35, 35));
        }
        if ui.add_enabled(grabando && !parando, b).clicked() {
            grabacion::alternar(&est);
        }
        ui.horizontal(|ui| {
            if libre {
                let (r, _) = ui.allocate_exact_size([12.0, 12.0].into(), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, ROJO);
                let (s, mb) = (est.libre_segundos.load(Relaxed), est.libre_bytes.load(Relaxed) / 1_048_576);
                ui.label(RichText::new(format!("Grabando {} · {mb} MB", duracion(s))).strong());
            } else {
                ui.label("Tecla");
                egui::ComboBox::from_id_salt("tecla_libre").selected_text(tecla).show_ui(ui, |ui| {
                    for (n, k) in TECLAS {
                        ui.selectable_value(&mut c.tecla_libre, *k, *n);
                    }
                });
            }
        });
        let e = bloquear(&est.error_tecla_libre).clone();
        if !e.is_empty() {
            ui.colored_label(ROJO, e);
        }
        ui.separator();

        let porcentaje = |n: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0} %", n * 100.0);
        ui.strong("Tu voz");
        let nombre = match c.mic.as_str() {
            "" => "Micrófono predeterminado".to_string(),
            SIN_MIC => "No grabar mi voz".to_string(),
            id => match self.mics.iter().find(|m| m.id == id) {
                Some(m) => m.nombre.clone(),
                // Mientras no vuelva, se graba con el que lo sustituye (ver audio.rs).
                None => format!("{} (desconectado)", if c.mic_nombre.is_empty() { "Micrófono" } else { &c.mic_nombre }),
            },
        };
        egui::ComboBox::from_id_salt("mic").selected_text(nombre).width(ui.available_width()).show_ui(ui, |ui| {
            ui.selectable_value(&mut c.mic, String::new(), "Micrófono predeterminado");
            for m in &self.mics {
                ui.selectable_value(&mut c.mic, m.id.clone(), &m.nombre);
            }
            ui.selectable_value(&mut c.mic, SIN_MIC.into(), "No grabar mi voz");
        });
        ui.add(egui::Slider::new(&mut c.vol_mic, 0.0..=2.0).text("Volumen").custom_formatter(porcentaje));
        medidor(ui, &est.mic);

        ui.checkbox(&mut c.grabar_pc, RichText::new("Sonido del PC").strong());
        ui.add(egui::Slider::new(&mut c.vol_pc, 0.0..=2.0).text("Volumen").custom_formatter(porcentaje));
        medidor(ui, &est.pc);
        ui.separator();

        ui.strong("Vídeo");
        if libre {
            ui.label(RichText::new("No se puede cambiar mientras grabas.").weak());
        }
        let actual = self.monitores.iter().find(|m| m.id == c.monitor).or(self.monitores.iter().find(|m| m.principal));
        ui.add_enabled_ui(!libre, |ui| {
            egui::ComboBox::from_id_salt("monitor")
                .selected_text(actual.map_or("Pantalla principal".into(), |m| m.texto()))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for m in &self.monitores {
                        ui.selectable_value(&mut c.monitor, m.id.clone(), m.texto());
                    }
                });
            ui.horizontal_wrapped(|ui| {
                for (n, a) in [("Original", 0), ("1080p", 1080), ("720p", 720)] {
                    ui.selectable_value(&mut c.alto, a, n);
                }
                ui.separator();
                for f in [30, 60] {
                    ui.selectable_value(&mut c.fps, f, format!("{f} FPS"));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Calidad");
                for (n, b) in [("Normal", 10), ("Alta", 20), ("Muy alta", 35)] {
                    ui.selectable_value(&mut c.mbps, b, n);
                }
            });
        });
        ui.separator();

        ui.strong("Carpeta de los clips");
        ui.label(c.carpeta.display().to_string());
        let carpeta = c.carpeta.clone();
        ui.horizontal(|ui| {
            if ui.button("Abrir carpeta").clicked() {
                let _ = std::fs::create_dir_all(&carpeta);
                let _ = Command::new("explorer").arg(&carpeta).spawn();
            }
            if ui.button("Actualizar dispositivos").clicked() {
                self.releer();
            }
        });
    }
}

/// Abre el clip con el reproductor de Windows.
fn abrir_clip(r: &Path) {
    let _ = Command::new("explorer").arg(r).spawn();
}

/// Acorta un texto para que quepa en el ancho de la tarjeta.
fn acortar(t: &str, max: usize) -> String {
    if t.chars().count() <= max { t.into() } else { t.chars().take(max - 1).chain(['…']).collect() }
}

impl Ventana {
    fn galeria(&mut self, ui: &mut egui::Ui) {
        let clips = bloquear(&self.clips).clone();
        self.miniaturas.retain(|r, _| clips.iter().any(|c| c.ruta == *r));
        self.elegidos.retain(|r| clips.iter().any(|c| c.ruta == *r));
        if let Some(e) = bloquear(&arrastre::FALLO).take() {
            *bloquear(&self.est.mensaje) = e;
        }
        let nada_escrito = !ui.ctx().egui_wants_keyboard_input();
        // Ctrl+C copia los clips elegidos; Ctrl+A los elige todos; Supr los elimina; Esc quita la selección.
        if nada_escrito && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) && !self.elegidos.is_empty() {
            self.copiar(&self.elegidos.clone());
        }
        if nada_escrito && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
            self.elegidos = clips.iter().map(|c| c.ruta.clone()).collect();
        }
        if nada_escrito && ui.input(|i| i.key_pressed(egui::Key::Delete)) && !self.elegidos.is_empty() {
            self.borrar = self.elegidos.clone();
        }
        if nada_escrito && self.borrar.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.elegidos.clear();
        }
        self.confirmar_borrado(ui.ctx());

        ui.horizontal(|ui| {
            ui.label(RichText::new("Tus clips").size(20.0).strong());
            ui.label(RichText::new(clips.len().to_string()).size(16.0).weak());
            if self.elegidos.len() > 1 {
                ui.label(RichText::new(format!("· {} seleccionados", self.elegidos.len())).size(14.0));
            }
        });
        ui.label(
            RichText::new("Doble clic para editar. Ctrl o Mayús + clic para elegir varios. Arrástralos o cópialos con Ctrl + C.")
                .weak(),
        );
        ui.add_space(6.0);
        if clips.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Todavía no hay clips").size(16.0).strong());
                ui.label(RichText::new(format!("Pulsa {} y aparecerá aquí.", self.cfg.nombre_tecla())).weak());
            });
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let hueco = 12.0;
            let libre = ui.available_width() - 10.0; // sitio para la barra de desplazamiento
            let columnas = ((libre + hueco) / (190.0 + hueco)).floor().max(1.0);
            let ancho = (libre - hueco * (columnas - 1.0)) / columnas;
            ui.spacing_mut().item_spacing = vec2(hueco, hueco);
            for fila in clips.chunks(columnas as usize) {
                ui.horizontal(|ui| {
                    for c in fila {
                        self.tarjeta(ui, c, ancho, &clips);
                    }
                });
            }
        });
    }

    fn tarjeta(&mut self, ui: &mut egui::Ui, c: &Arc<Clip>, ancho: f32, clips: &[Arc<Clip>]) {
        let alto = (ancho * 9.0 / 16.0).round();
        let (zona, r) = ui.allocate_exact_size(vec2(ancho, alto + 46.0), Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Clip {}", c.titulo)));
        if ui.is_rect_visible(zona) {
            let elegido = self.elegidos.contains(&c.ruta);
            let v = ui.visuals();
            let fondo = if r.hovered() { v.widgets.hovered.bg_fill } else { v.widgets.inactive.bg_fill };
            let (texto, suave, azul) = (v.strong_text_color(), v.weak_text_color(), v.selection.bg_fill);
            let p = ui.painter().with_clip_rect(zona.expand(2.0).intersect(ui.clip_rect()));
            p.rect_filled(zona, 6.0, fondo);
            let foto = Rect::from_min_size(zona.min, vec2(ancho, alto));
            p.rect_filled(foto, 6.0, Color32::BLACK);
            if let Some(img) = &c.imagen {
                let t = self.miniaturas.entry(c.ruta.clone()).or_insert_with(|| {
                    ui.ctx().load_texture(c.ruta.to_string_lossy(), img.clone(), egui::TextureOptions::LINEAR)
                });
                let s = t.resolution_vec2();
                let s = s * (foto.width() / s.x).min(foto.height() / s.y);
                let uv = Rect::from_min_max([0.0, 0.0].into(), [1.0, 1.0].into());
                p.image(t.id(), Rect::from_center_size(foto.center(), s), uv, Color32::WHITE);
            } else {
                p.text(foto.center(), Align2::CENTER_CENTER, "Sin vista previa", FontId::proportional(12.0), suave);
            }
            let x = zona.min.x + 10.0;
            let max = (ancho / 7.5) as usize;
            p.text([x, foto.max.y + 7.0].into(), Align2::LEFT_TOP, acortar(&c.titulo, max), FontId::proportional(13.0), texto);
            p.text([x, foto.max.y + 25.0].into(), Align2::LEFT_TOP, &c.detalle, FontId::proportional(12.0), suave);
            if elegido {
                p.rect_stroke(zona, 6.0, egui::Stroke::new(2.0, azul), egui::StrokeKind::Inside);
            }
        }
        // Arrastrar uno que ya estaba elegido se lleva todos los elegidos; si no, solo ese.
        if r.drag_started_by(egui::PointerButton::Primary) {
            if !self.elegidos.contains(&c.ruta) {
                self.elegidos = vec![c.ruta.clone()];
                self.ancla = Some(c.ruta.clone());
            }
            arrastre::empezar(&self.elegidos);
        }
        if r.clicked() {
            // Las teclas que iban con el propio clic: si se sueltan muy rápido, `i.modifiers` ya no las ve.
            let m = ui.input(|i| {
                i.events
                    .iter()
                    .rev()
                    .find_map(|e| match e {
                        egui::Event::PointerButton { button: egui::PointerButton::Primary, modifiers, .. } => Some(*modifiers),
                        _ => None,
                    })
                    .unwrap_or(i.modifiers)
            });
            let ancla = self.ancla.as_ref().and_then(|a| clips.iter().position(|x| x.ruta == *a));
            let aqui = clips.iter().position(|x| x.ruta == c.ruta);
            if m.shift
                && let (Some(a), Some(b)) = (ancla, aqui)
            {
                // Mayús + clic: todos los que hay entre el anterior y este.
                let (de, a) = (a.min(b), a.max(b));
                let tramo = clips[de..=a].iter().map(|x| x.ruta.clone());
                if m.command {
                    for t in tramo {
                        if !self.elegidos.contains(&t) {
                            self.elegidos.push(t);
                        }
                    }
                } else {
                    self.elegidos = tramo.collect();
                }
            } else if m.command {
                // Ctrl + clic: lo añade o lo quita.
                if let Some(i) = self.elegidos.iter().position(|x| *x == c.ruta) {
                    self.elegidos.remove(i);
                } else {
                    self.elegidos.push(c.ruta.clone());
                }
                self.ancla = Some(c.ruta.clone());
            } else {
                self.elegidos = vec![c.ruta.clone()];
                self.ancla = Some(c.ruta.clone());
            }
        }
        if r.double_clicked() {
            self.elegidos = vec![c.ruta.clone()];
            self.editar(c, ui.ctx());
        }
        // Clic derecho sobre uno que no estaba elegido: pasa a ser el único elegido.
        if r.secondary_clicked() && !self.elegidos.contains(&c.ruta) {
            self.elegidos = vec![c.ruta.clone()];
            self.ancla = Some(c.ruta.clone());
        }
        r.context_menu(|ui| {
            let varios = self.elegidos.len() > 1;
            if varios {
                let n = self.elegidos.len();
                ui.label(RichText::new(format!("{n} clips seleccionados")).weak());
                if ui.button(format!("Editar los {n} clips")).clicked() {
                    let mut lista: Vec<Arc<Clip>> =
                        clips.iter().filter(|x| self.elegidos.contains(&x.ruta)).cloned().collect();
                    let primero = lista.remove(0);
                    self.cola = lista;
                    self.editar(&primero, ui.ctx());
                    ui.close();
                }
                if ui.button(format!("Copiar los {n} clips")).clicked() {
                    self.copiar(&self.elegidos.clone());
                    ui.close();
                }
                ui.separator();
                if ui.button(RichText::new(format!("Eliminar los {n} clips")).color(ROJO)).clicked() {
                    self.borrar = self.elegidos.clone();
                    ui.close();
                }
            } else {
                if ui.button("Editar").clicked() {
                    self.editar(c, ui.ctx());
                    ui.close();
                }
                if ui.button("Ver en el reproductor").clicked() {
                    abrir_clip(&c.ruta);
                    ui.close();
                }
                if ui.button("Copiar").clicked() {
                    self.copiar(std::slice::from_ref(&c.ruta));
                    ui.close();
                }
                if ui.button("Mostrar en la carpeta").clicked() {
                    let _ = Command::new("explorer").raw_arg(format!("/select,\"{}\"", c.ruta.display())).spawn();
                    ui.close();
                }
                ui.separator();
                if ui.button(RichText::new("Eliminar").color(ROJO)).clicked() {
                    self.borrar = vec![c.ruta.clone()];
                    ui.close();
                }
            }
        });
        r.on_hover_cursor(CursorIcon::Grab);
    }

    fn editar(&mut self, c: &Clip, ctx: &egui::Context) {
        let mut e = Editor::abrir(&c.ruta, c.titulo.clone(), self.cfg.carpeta.clone(), ctx);
        e.restantes = self.cola.len();
        self.editor = Some(e);
    }

    fn copiar(&self, rutas: &[PathBuf]) {
        let n = rutas.len();
        *bloquear(&self.est.mensaje) = match arrastre::copiar(rutas) {
            Ok(()) if n == 1 => "Clip copiado. Pégalo con Ctrl + V.".into(),
            Ok(()) => format!("{n} clips copiados. Pégalos con Ctrl + V."),
            Err(e) => format!("No se pudo copiar: {}", e.message()),
        };
    }

    /// Pregunta antes de eliminar. Los clips van a la papelera, así que se pueden recuperar.
    fn confirmar_borrado(&mut self, ctx: &egui::Context) {
        if self.borrar.is_empty() {
            return;
        }
        let n = self.borrar.len();
        let mut respuesta = None;
        egui::Modal::new(egui::Id::unique("borrar")).show(ctx, |ui| {
            ui.set_width(340.0);
            let titulo = if n == 1 { "¿Eliminar este clip?".to_string() } else { format!("¿Eliminar {n} clips?") };
            ui.label(RichText::new(titulo).size(17.0).strong());
            ui.label("Irán a la papelera de reciclaje; desde allí puedes recuperarlos.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Eliminar").color(ROJO)).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    respuesta = Some(true);
                }
                if ui.button("Cancelar").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    respuesta = Some(false);
                }
            });
        });
        match respuesta {
            Some(true) => {
                let rutas = std::mem::take(&mut self.borrar);
                *bloquear(&self.est.mensaje) = match arrastre::a_la_papelera(&rutas) {
                    Ok(()) if n == 1 => "Clip enviado a la papelera.".into(),
                    Ok(()) => format!("{n} clips enviados a la papelera."),
                    Err(e) => format!("No se pudo eliminar: {}", e.message()),
                };
                self.elegidos.retain(|r| !rutas.contains(r));
                // Se quita de la lista ya, sin esperar a que se vuelva a leer la carpeta.
                bloquear(&self.clips).retain(|c| !rutas.contains(&c.ruta));
            }
            Some(false) => self.borrar.clear(),
            None => {}
        }
    }
}
