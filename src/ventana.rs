//! La ventana: ajustes a la izquierda y clips guardados a la derecha.
use crate::actualizar::{self, Fase};
use crate::arrastre;
use crate::bandeja;
use crate::config::{Atajo, Config, DURACION_MAX, DURACION_MIN, SIN_MIC};
use crate::editor::Editor;
use crate::etiquetas;
use crate::exportar;
use crate::galeria::{self, Clip, Lista};
use crate::grabacion;
use crate::guardar::{self, duracion};
use crate::motor::{Captura, Estado, Fuente, bloquear};
use crate::sistema::{self, Microfono, Monitor, VentanaAbierta};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontFamily, FontId, Rect, RichText, Sense, Stroke, TextureHandle, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_CLOAK, DWMWA_TEXT_COLOR, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
};
use windows::core::PCWSTR;

// Colores del diseño «Estudio ámbar».
const ROJO: Color32 = Color32::from_rgb(244, 63, 94);
const AMBAR: Color32 = Color32::from_rgb(251, 160, 36);
const TINTA: Color32 = Color32::from_rgb(30, 18, 4); // texto sobre el ámbar
const FONDO: Color32 = Color32::from_rgb(19, 18, 17);
const PANEL: Color32 = Color32::from_rgb(27, 25, 23);
const BORDE: Color32 = Color32::from_rgb(50, 46, 41);
const CREMA: Color32 = Color32::from_rgb(240, 234, 226);
const SUAVE: Color32 = Color32::from_rgb(160, 150, 138);
const PISTA: Color32 = Color32::from_rgb(48, 43, 38);
const BOTON: Color32 = Color32::from_rgb(44, 40, 36);
const ENCIMA: Color32 = Color32::from_rgb(58, 53, 47);

fn negrita() -> FontFamily {
    FontFamily::Name("negrita".into())
}

/// Texto en Inter Bold.
fn fuerte(t: impl Into<String>, tam: f32) -> RichText {
    RichText::new(t).family(negrita()).size(tam)
}

/// Fuente Inter, iconos y colores del diseño «Estudio ámbar».
fn tema(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    let normal = egui::FontData::from_static(include_bytes!("../assets/fuentes/Inter-Medium.otf"));
    let gruesa = egui::FontData::from_static(include_bytes!("../assets/fuentes/Inter-Bold.otf"));
    f.font_data.insert("inter".into(), Arc::new(normal));
    f.font_data.insert("inter_negrita".into(), Arc::new(gruesa));
    let lista = f.families.entry(FontFamily::Proportional).or_default();
    lista.insert(0, "inter".into());
    let mut lista_negrita = lista.clone();
    lista_negrita[0] = "inter_negrita".into();
    f.families.insert(negrita(), lista_negrita);
    ctx.set_fonts(f);

    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(20, 19, 18);
    v.faint_bg_color = FONDO;
    v.selection.bg_fill = AMBAR;
    v.selection.stroke = Stroke::new(1.0, TINTA);
    v.slider_trailing_fill = true;
    v.hyperlink_color = AMBAR;
    let w = &mut v.widgets;
    for (e, f) in [(&mut w.noninteractive, PANEL), (&mut w.inactive, BOTON), (&mut w.hovered, ENCIMA), (&mut w.active, ENCIMA), (&mut w.open, ENCIMA)] {
        e.corner_radius = egui::CornerRadius::same(6);
        e.bg_fill = f;
        e.weak_bg_fill = f;
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, CREMA);
    w.inactive.bg_stroke = Stroke::new(1.0, BORDE);
    w.inactive.fg_stroke = Stroke::new(1.0, CREMA);
    w.hovered.bg_stroke = Stroke::new(1.0, AMBAR);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.spacing.slider_width = 170.0;
    });
}

/// Barra fina con los bordes redondos.
fn barra_progreso(ui: &mut egui::Ui, v: f32, alto: f32, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), alto), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, alto / 2.0, PISTA);
    let mut lleno = r;
    lleno.set_width(r.width() * v.clamp(0.0, 1.0));
    p.rect_filled(lleno, alto / 2.0, color);
}

/// Punto de estado con un halo suave.
fn punto(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 7.5, c.gamma_multiply(0.25));
    ui.painter().circle_filled(r.center(), 4.5, c);
}

/// Barra deslizante que se encoge para caber, con su número y su nombre, en el ancho que haya.
fn deslizador(ui: &mut egui::Ui, s: egui::Slider<'_>, nombre: &str) -> egui::Response {
    let texto = ui.fonts_mut(|f| f.layout_no_wrap(nombre.to_string(), FontId::proportional(14.0), Color32::WHITE).size().x);
    let resto = texto + 70.0 + ui.spacing().item_spacing.x * 2.0; // nombre + casilla del número
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - resto).clamp(60.0, 170.0);
        ui.add(s.text(nombre))
    })
    .inner
}

fn titulo(ui: &mut egui::Ui, t: &str) {
    ui.add_space(6.0);
    ui.label(fuerte(t, 13.5).color(AMBAR));
}

/// Botón de la columna de iconos de la izquierda.
fn boton_riel(ui: &mut egui::Ui, icono: &str, texto: &str, activo: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(52.0, 56.0), if activo { Sense::hover() } else { Sense::click() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, texto));
    let p = ui.painter();
    if activo {
        p.rect_filled(r, 10.0, AMBAR.gamma_multiply(0.16));
    } else if resp.hovered() {
        p.rect_filled(r, 10.0, BOTON);
    }
    let c = if activo { AMBAR } else if resp.hovered() { CREMA } else { SUAVE };
    p.text(r.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, icono, FontId::proportional(20.0), c);
    p.text(r.center() + vec2(0.0, 15.0), Align2::CENTER_CENTER, texto, FontId::proportional(10.5), c);
    ui.add_space(6.0);
    if activo { resp } else { resp.on_hover_cursor(CursorIcon::PointingHand) }
}

/// Qué clips se enseñan y en qué orden.
#[derive(Default)]
struct Filtro {
    texto: String,
    juego: Option<String>, // vacío = los que no tienen juego
    favoritos: bool,
    por_peso: bool,
}

/// Los dos atajos que se pueden cambiar.
#[derive(Clone, Copy, PartialEq)]
enum Cual {
    Clip,
    Grabar,
}

/// Ventanita para cambiar los atajos.
#[derive(Default)]
struct EditorAtajos {
    eligiendo: Option<Cual>,       // esperando a que se pulse el nuevo
    error: Option<(Cual, String)>, // por qué no vale el último que se pulsó
}

struct Ventana {
    est: Arc<Estado>,
    cfg: Config,
    monitores: Vec<Monitor>,
    ventanas: Vec<VentanaAbierta>, // ventanas abiertas que se pueden grabar
    mics: Vec<Microfono>,
    revisado: Instant, // última vez que se buscaron pantallas y micrófonos nuevos
    clips: Lista,
    miniaturas: HashMap<PathBuf, TextureHandle>,
    elegidos: Vec<PathBuf>,  // clips seleccionados (Ctrl/Mayús + clic para varios)
    ancla: Option<PathBuf>,  // desde dónde se cuenta Mayús + clic
    editor: Option<Editor>,  // abierto con doble clic en un clip
    union: Option<(Arc<exportar::Progreso>, usize)>, // clips que se están uniendo para editarlos juntos
    temporal: Option<PathBuf>, // vídeo unido que se está editando; se borra al cerrar el editor
    borrar: Vec<PathBuf>,    // clips pendientes de confirmar que se eliminan
    pestana: usize,          // pestaña de ajustes abierta: Clip, Audio o Vídeo
    vista: Option<(TextureHandle, u64)>, // vista previa y el número de su miniatura
    actualizacion: actualizar::Compartido, // versión nueva en GitHub, si la hay
    filtro: Filtro,
    poner_juego: Option<(Vec<PathBuf>, String)>, // clips a los que se les está escribiendo el juego
    atajos: Option<EditorAtajos>, // abierto con el botón «Atajos»
    escondida: bool, // cerrada: el programa sigue junto al reloj
    tapada: Option<HWND>, // recién abierta por Windows: invisible hasta que se esconda de verdad
    luego: bool,                           // se eligió «Más tarde»: no se vuelve a preguntar hasta reabrir
}

/// Tamaño con el que se abre la ventana: el último que se usó (o 900×850 la primera vez),
/// recortado para que quepa entero en la pantalla principal con su escala.
fn tam_inicial(guardado: Option<[f32; 2]>) -> [f32; 2] {
    let [mut w, mut h] = guardado.unwrap_or([900.0, 850.0]);
    if let Some((r, escala)) = sistema::zona_util() {
        // Puntos lógicos que caben, dejando sitio para la barra de título y el borde.
        let max_w = (r.right - r.left) as f32 / escala - 16.0;
        let max_h = (r.bottom - r.top) as f32 / escala - 40.0;
        w = w.min(max_w);
        h = h.min(max_h);
    }
    [w.max(MIN_W), h.max(MIN_H)]
}
const MIN_W: f32 = 820.0;
const MIN_H: f32 = 420.0;

/// `escondido`: sin enseñar la ventana, solo el icono junto al reloj.
pub fn abrir(est: Arc<Estado>, escondido: bool) {
    let tam = tam_inicial(est.config().tam_ventana);
    let op = eframe::NativeOptions {
        // Sin el icono de egui: el nuestro se pone en «vestir_ventana».
        viewport: egui::ViewportBuilder::default()
            .with_icon(egui::IconData::default())
            .with_title(concat!("GTT RECORDING v", env!("CARGO_PKG_VERSION")))
            .with_inner_size(tam)
            .with_min_inner_size([MIN_W, MIN_H]),
        centered: true,
        ..Default::default()
    };
    let e = est.clone();
    let r = eframe::run_native(
        "GTT RECORDING",
        op,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            tema(&cc.egui_ctx);
            let asa = vestir_ventana(cc);
            let _ = bandeja::VENTANA.set(cc.egui_ctx.clone());
            // eframe siempre enseña la ventana al empezar: se tapa para que no se vea ni un parpadeo.
            let tapada = asa.filter(|_| escondido);
            if let Some(h) = tapada {
                tapar(h, true);
            }
            let clips = galeria::arrancar(e.clone());
            let mut v = Ventana {
                cfg: e.config(),
                est: e,
                monitores: vec![],
                ventanas: vec![],
                mics: vec![],
                clips,
                miniaturas: HashMap::new(),
                elegidos: vec![],
                ancla: None,
                editor: None,
                union: None,
                temporal: None,
                borrar: vec![],
                revisado: Instant::now(),
                pestana: 0,
                vista: None,
                actualizacion: actualizar::buscar(),
                luego: false,
                filtro: Filtro::default(),
                poner_juego: None,
                atajos: None,
                escondida: false,
                tapada,
            };
            v.releer();
            limpiar_temporales();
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
fn vestir_ventana(cc: &eframe::CreationContext<'_>) -> Option<HWND> {
    let Ok(RawWindowHandle::Win32(w)) = cc.window_handle().map(|h| h.as_raw()) else { return None };
    let ventana = HWND(w.hwnd.get() as _);
    unsafe {
        // Sin esto Windows puede pintarla clara y el nombre, que es blanco, no se ve.
        for (que, color) in [(DWMWA_CAPTION_COLOR, 0x0017191Bu32), (DWMWA_TEXT_COLOR, 0x00E2EAF0), (DWMWA_BORDER_COLOR, 0x00292E32)] {
            let _ = DwmSetWindowAttribute(ventana, que, &color as *const _ as _, 4);
        }
        let Ok(modulo) = GetModuleHandleW(None) else { return Some(ventana) };
        for (tipo, ancho) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let n = GetSystemMetrics(ancho);
            if let Ok(i) = LoadImageW(Some(modulo.into()), PCWSTR(1 as _), IMAGE_ICON, n, n, LR_DEFAULTCOLOR) {
                SendMessageW(ventana, WM_SETICON, Some(WPARAM(tipo as usize)), Some(LPARAM(i.0 as isize)));
            }
        }
    }
    Some(ventana)
}

fn tapar(ventana: HWND, si: bool) {
    let v = si as i32;
    unsafe {
        let _ = DwmSetWindowAttribute(ventana, DWMWA_CLOAK, &v as *const _ as _, 4);
    }
}

impl eframe::App for Ventana {
    /// Se llama también con la ventana escondida.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        use egui::ViewportCommand as Orden;
        if bandeja::SALIR.load(Relaxed) {
            ctx.send_viewport_cmd(Orden::Close);
            return;
        }
        let actualizando = actualizar::REINICIAR.load(Relaxed);
        let cerrar = ctx.input(|i| i.viewport().close_requested());
        if cerrar && !actualizando && self.cfg.bandeja && !self.escondida {
            ctx.send_viewport_cmd(Orden::CancelClose);
            self.esconder(ctx);
            if !self.cfg.bandeja_vista {
                self.cfg.bandeja_vista = true;
                bandeja::globo("GTT sigue grabando", "Está aquí, junto al reloj. Para cerrarlo del todo: clic derecho y Salir.");
            }
            self.aplicar();
        }
        if bandeja::ABRIR.swap(false, Relaxed) {
            if let Some(h) = self.tapada.take() {
                tapar(h, false);
            }
            self.escondida = false;
            self.releer();
            ctx.send_viewport_cmd(Orden::Visible(true));
            ctx.send_viewport_cmd(Orden::Minimized(false));
            ctx.send_viewport_cmd(Orden::Focus);
            ctx.request_repaint();
        } else if self.tapada.is_some() && !self.escondida && ctx.cumulative_frame_nr() > 0 {
            self.esconder(ctx); // primer fotograma ya pintado: ahora sí se puede esconder
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        // Escondida no se dibuja nada ni se pide otro fotograma: así no gasta mientras juegas.
        if self.escondida {
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        if let Some(e) = &mut self.editor {
            if e.ui(ui) {
                self.editor = None;
                if let Some(t) = self.temporal.take() {
                    borrar_temporal(t);
                }
            }
            return;
        }
        if self.union.is_some() {
            self.uniendo(ui);
            return;
        }
        self.preguntar_actualizacion(ui.ctx());
        self.preguntar_inicio(ui.ctx());
        self.cambiar_atajos(ui.ctx());
        // Se recuerda el tamaño de la ventana para abrirla igual la próxima vez.
        if let Some(r) = ui.ctx().input(|i| i.viewport().inner_rect) {
            let t = [r.width().round(), r.height().round()];
            let minimizada = ui.ctx().input(|i| i.viewport().minimized.unwrap_or(false));
            if !minimizada && t[0] >= MIN_W && t[1] >= MIN_H && self.cfg.tam_ventana != Some(t) {
                self.cfg.tam_ventana = Some(t);
            }
        }
        // Arriba el estado y las acciones; a la izquierda los iconos; a la derecha los ajustes; en medio los clips.
        let linea = Stroke::new(1.0, BORDE);
        egui::Panel::top("barra")
            .exact_size(84.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(18, 0)).stroke(linea))
            .show(ui, |ui| self.barra(ui));
        egui::Panel::left("riel")
            .exact_size(72.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(10, 16)).stroke(linea))
            .show(ui, |ui| self.riel(ui));
        // En pantallas pequeñas los ajustes ocupan menos, para que los clips sigan viéndose.
        let ancho_ajustes = (ui.available_width() * 0.3).clamp(300.0, 380.0);
        egui::Panel::right("ajustes")
            .exact_size(ancho_ajustes)
            .resizable(false)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::same(16)).stroke(linea))
            .show(ui, |ui| {
                // El contenido va en un hueco fijo: si algo no cabe se recorta, pero el panel no
                // crece ni empuja su borde hacia los clips (eso los tapaba en la 1.0.7).
                let hueco = ui.available_rect_before_wrap();
                let mut dentro = ui.new_child(egui::UiBuilder::new().max_rect(hueco).layout(egui::Layout::top_down(egui::Align::Min)));
                dentro.shrink_clip_rect(hueco);
                self.ajustes(&mut dentro);
                ui.advance_cursor_after_rect(hueco);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(FONDO).inner_margin(egui::Margin::same(20)))
            .show(ui, |ui| self.galeria(ui));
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
    fn esconder(&mut self, ctx: &egui::Context) {
        self.escondida = true;
        self.cerrar_atajos();
        if let Some(e) = &self.editor {
            e.pausar();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn releer(&mut self) {
        self.revisado = Instant::now();
        self.monitores = sistema::monitores();
        self.ventanas = sistema::ventanas();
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
        if (&antes.monitor, &antes.ventana, antes.fps, antes.alto, antes.mbps) != (&c.monitor, &c.ventana, c.fps, c.alto, c.mbps) {
            self.est.gen_video.fetch_add(1, Relaxed);
        }
        if (&antes.mic, antes.grabar_pc) != (&c.mic, c.grabar_pc) {
            self.est.gen_audio.fetch_add(1, Relaxed);
        }
        if (antes.atajo_clip(), antes.atajo_grabar()) != (c.atajo_clip(), c.atajo_grabar()) {
            self.est.gen_tecla.fetch_add(1, Relaxed);
        }
        if let Err(e) = c.guardar() {
            *bloquear(&self.est.mensaje) = format!("No pude guardar los ajustes: {e}");
        }
    }

    /// Barra de arriba: estado de la repetición, pausa, grabación manual y guardar clip.
    fn barra(&mut self, ui: &mut egui::Ui) {
        let est = self.est.clone();
        let grabando = est.grabando.load(Relaxed);
        let libre = est.libre_activa.load(Relaxed);
        let guardando = est.guardando.load(Relaxed);
        let parando = libre && !est.libre.load(Relaxed);
        let (seg, megas) = {
            let v = bloquear(&est.video);
            (v.segundos(), v.paquetes.iter().map(|p| p.datos.len()).sum::<usize>() / 1_048_576)
        };
        let total = self.cfg.segundos;
        let error = bloquear(&est.error_video).clone();
        ui.horizontal_centered(|ui| {
            ui.vertical(|ui| {
                ui.add_space(18.0);
                ui.label(fuerte("GTT", 24.0).color(AMBAR));
                ui.add_space(-8.0);
                ui.label(RichText::new(concat!("RECORDING  v", env!("CARGO_PKG_VERSION"))).size(10.5).color(SUAVE));
            });
            ui.add_space(14.0);
            // Un atajo largo ensancha los botones; si no caben, el atajo se deja solo en la ayuda.
            let texto_grabar = format!("●  Grabar{}", self.cfg.atajo_grabar().tras("  "));
            let texto_clip = format!("💾  Guardar clip{}", self.cfg.atajo_clip().tras("  "));
            let mide = |ui: &mut egui::Ui, t: &str, tam: f32, min: f32| {
                let w = ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), FontId::new(tam, negrita()), CREMA).size().x);
                (w + 2.0 * ui.spacing().button_padding.x).max(min)
            };
            let botones = mide(ui, &texto_grabar, 15.0, 150.0) + mide(ui, &texto_clip, 16.0, 190.0);
            let caben = botones <= 340.0 || ui.available_width() - botones - 80.0 >= 330.0;
            let (texto_grabar, texto_clip) = if caben { (texto_grabar, texto_clip) } else { ("●  Grabar".into(), "💾  Guardar clip".into()) };
            let botones = if caben { botones } else { 340.0 };
            let ancho = (ui.available_width() - botones - 80.0).clamp(160.0, 460.0);
            ui.allocate_ui_with_layout(vec2(ancho, 52.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::Frame::new()
                    .fill(FONDO)
                    .corner_radius(10)
                    .stroke(Stroke::new(1.0, BORDE))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (texto, color) = if grabando { ("REPETICIÓN ACTIVA", ROJO) } else { ("EN PAUSA", SUAVE) };
                            punto(ui, color);
                            ui.label(fuerte(texto, 13.0).color(CREMA));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if grabando && !error.is_empty() {
                                    ui.label(RichText::new(acortar(&error, 34)).size(12.0).color(ROJO)).on_hover_text(&error);
                                } else {
                                    let t = format!("{} / {} · {megas} MB", duracion((seg as u32).min(total)), duracion(total));
                                    ui.label(RichText::new(t).size(12.0).color(SUAVE));
                                }
                            });
                        });
                        barra_progreso(ui, seg / total as f32, 6.0, if grabando { AMBAR } else { SUAVE });
                    });
            });
            let pausa = egui::Button::new(RichText::new(if grabando { "⏸" } else { "▶" }).size(18.0))
                .min_size(vec2(40.0, 40.0))
                .corner_radius(10);
            let ayuda = if grabando { "Pausar la repetición" } else { "Reanudar la repetición" };
            if ui.add_enabled(!libre, pausa).on_hover_text(ayuda).clicked() {
                est.cambiar_grabacion(!grabando);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let texto = if guardando { "Guardando…".into() } else { texto_clip };
                let b = egui::Button::new(fuerte(texto, 16.0).color(TINTA))
                    .fill(AMBAR)
                    .stroke(Stroke::NONE)
                    .corner_radius(10)
                    .min_size(vec2(190.0, 44.0));
                let ayuda = format!("Guarda lo que acaba de pasar{}", self.cfg.atajo_clip().tras(": "));
                if ui.add_enabled(grabando && !guardando, b).on_hover_text(ayuda).clicked() {
                    guardar::lanzar(&est);
                }
                // Grabación manual: el mismo botón empieza y termina.
                let b = if parando {
                    egui::Button::new(fuerte("Guardando…", 15.0).color(CREMA)).fill(Color32::from_rgb(120, 30, 45))
                } else if libre {
                    let (s, mb) = (est.libre_segundos.load(Relaxed), est.libre_bytes.load(Relaxed) / 1_048_576);
                    egui::Button::new(fuerte(format!("■  Detener  {} · {mb} MB", duracion(s)), 15.0).color(Color32::WHITE)).fill(ROJO)
                } else {
                    egui::Button::new(fuerte(texto_grabar, 15.0).color(ROJO))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.5, ROJO))
                };
                let b = b.corner_radius(10).min_size(vec2(150.0, 44.0));
                let ayuda = format!("Grabación manual: empieza y termina{}", self.cfg.atajo_grabar().tras(" con "));
                if ui.add_enabled(grabando && !parando, b).on_hover_text(ayuda).clicked() {
                    grabacion::alternar(&est);
                }
            });
        });
    }

    /// Columna de iconos: clips, abrir carpeta, buscar dispositivos, atajos y Discord.
    fn riel(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            boton_riel(ui, "🎞", "Clips", true).on_hover_text("Tus clips");
            if boton_riel(ui, "📂", "Carpeta", false).on_hover_text("Abrir la carpeta de los clips").clicked() {
                let carpeta = self.cfg.carpeta.clone();
                let _ = std::fs::create_dir_all(&carpeta);
                let _ = Command::new("explorer").arg(&carpeta).spawn();
            }
            if boton_riel(ui, "🔄", "Detectar", false).on_hover_text("Buscar pantallas, ventanas y micrófonos nuevos").clicked() {
                self.releer();
            }
            let b = boton_riel(ui, "⌨", "Atajos", false);
            let fallo = [&self.est.error_tecla, &self.est.error_tecla_libre].into_iter().map(|e| bloquear(e).clone()).find(|e| !e.is_empty());
            if fallo.is_some() {
                ui.painter().circle_filled(b.rect.right_top() + vec2(-9.0, 10.0), 4.5, ROJO);
            }
            if b.on_hover_text(fallo.as_deref().unwrap_or("Cambiar las teclas de Grabar y Guardar clip")).clicked() {
                self.atajos = Some(EditorAtajos::default());
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.label(RichText::new("Discord").size(10.5).color(SUAVE));
                if boton_discord(ui).clicked() {
                    abrir_web(DISCORD);
                }
            });
        });
    }

    /// Panel de la derecha con los ajustes en tres pestañas.
    fn ajustes(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(FONDO).corner_radius(9).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let ancho = ((ui.available_width() - 4.0) / 3.0).floor();
                for (i, n) in ["⏱ Clip", "🎤 Audio", "🎬 Vídeo"].into_iter().enumerate() {
                    let puesta = self.pestana == i;
                    let txt = if puesta { fuerte(n, 13.0).color(TINTA) } else { RichText::new(n).size(13.0).color(SUAVE) };
                    let b = egui::Button::new(txt)
                        .fill(if puesta { AMBAR } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(7)
                        .min_size(vec2(ancho, 30.0));
                    if ui.add(b).clicked() {
                        self.pestana = i;
                    }
                }
            });
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.pestana {
            0 => self.pestana_clip(ui),
            1 => self.pestana_audio(ui),
            _ => {
                self.pestana_video(ui);
                self.vista_previa(ui);
            }
        });
    }

    fn pestana_clip(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.cfg;
        titulo(ui, "Duración del clip");
        deslizador(
            ui,
            egui::Slider::new(&mut c.segundos, DURACION_MIN..=DURACION_MAX)
                .step_by(5.0)
                .custom_formatter(|n, _| duracion(n as u32)),
            "en memoria",
        );
        ui.horizontal_wrapped(|ui| {
            for s in [30, 60, 120, 180, 300] {
                ui.selectable_value(&mut c.segundos, s, duracion(s));
            }
        });

        titulo(ui, "Carpeta de los clips");
        ui.label(RichText::new(c.carpeta.display().to_string()).size(12.5).color(SUAVE));
        let carpeta = c.carpeta.clone();
        ui.horizontal_wrapped(|ui| {
            if ui.button("📂  Abrir carpeta").clicked() {
                let _ = std::fs::create_dir_all(&carpeta);
                let _ = Command::new("explorer").arg(&carpeta).spawn();
            }
            if ui.button("🔄  Actualizar dispositivos").clicked() {
                self.releer();
            }
        });
        let c = &mut self.cfg;
        ui.horizontal(|ui| {
            ui.label("Avisar si ocupan más de");
            let texto = |g: u32| if g == 0 { "No avisar".to_string() } else { format!("{g} GB") };
            egui::ComboBox::from_id_salt("aviso_gb").selected_text(texto(c.aviso_gb)).width(90.0).show_ui(ui, |ui| {
                for g in [10, 25, 50, 100, 200, 500, 0] {
                    ui.selectable_value(&mut c.aviso_gb, g, texto(g));
                }
            });
        });

        titulo(ui, "Siempre listo");
        let mut inicio = c.inicio == Some(true);
        if ui.checkbox(&mut inicio, "Iniciar con Windows").on_hover_text("Se abre junto al reloj, sin enseñar la ventana").changed() {
            self.elegir_inicio(inicio);
        }
        ui.checkbox(&mut self.cfg.bandeja, "Al cerrar, seguir junto al reloj")
            .on_hover_text("La repetición sigue activa. Para cerrar del todo: clic derecho en el icono y Salir.");
    }

    fn pestana_audio(&mut self, ui: &mut egui::Ui) {
        let est = self.est.clone();
        let c = &mut self.cfg;
        let porcentaje = |n: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0} %", n * 100.0);
        titulo(ui, "Tu voz");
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
        deslizador(ui, egui::Slider::new(&mut c.vol_mic, 0.0..=2.0).custom_formatter(porcentaje), "Volumen");
        medidor(ui, &est.mic);

        titulo(ui, "Sonido del PC");
        ui.checkbox(&mut c.grabar_pc, "Grabar el sonido del PC");
        deslizador(ui, egui::Slider::new(&mut c.vol_pc, 0.0..=2.0).custom_formatter(porcentaje), "Volumen");
        medidor(ui, &est.pc);
    }

    /// Miniatura en directo de lo que se está grabando.
    fn vista_previa(&mut self, ui: &mut egui::Ui) {
        titulo(ui, "Vista previa");
        let grabando = self.est.grabando.load(Relaxed);
        self.est.vista_pedida.store(true, Relaxed);
        {
            let v = bloquear(&self.est.vista);
            if v.numero > 0 && self.vista.as_ref().is_none_or(|(_, n)| *n != v.numero) {
                let img = egui::ColorImage::from_rgba_unmultiplied([v.ancho, v.alto], &v.rgba);
                match &mut self.vista {
                    Some((t, n)) => {
                        t.set(img, egui::TextureOptions::LINEAR);
                        *n = v.numero;
                    }
                    None => self.vista = Some((ui.ctx().load_texture("vista_previa", img, egui::TextureOptions::LINEAR), v.numero)),
                }
            }
        }
        let ancho = ui.available_width();
        let (zona, _) = ui.allocate_exact_size(vec2(ancho, (ancho * 9.0 / 16.0).round()), Sense::hover());
        let p = ui.painter();
        p.rect_filled(zona, 8.0, Color32::BLACK);
        p.rect_stroke(zona, 8.0, Stroke::new(1.0, BORDE), egui::StrokeKind::Outside);
        match &self.vista {
            Some((t, _)) => {
                let s = t.resolution_vec2();
                let s = s * (zona.width() / s.x).min(zona.height() / s.y);
                let uv = Rect::from_min_max([0.0, 0.0].into(), [1.0, 1.0].into());
                let dentro = Rect::from_center_size(zona.center(), s);
                p.add(egui::epaint::RectShape::filled(dentro, 8.0, Color32::WHITE).with_texture(t.id(), uv));
                if !grabando {
                    p.rect_filled(zona, 8.0, Color32::from_black_alpha(150));
                    p.text(zona.center(), Align2::CENTER_CENTER, "En pausa", FontId::new(14.0, negrita()), CREMA);
                } else {
                    let r = Rect::from_min_size(zona.min + vec2(8.0, 8.0), vec2(52.0, 20.0));
                    p.rect_filled(r, 5.0, Color32::from_black_alpha(170));
                    p.circle_filled(r.left_center() + vec2(10.0, 0.0), 3.5, ROJO);
                    p.text(r.left_center() + vec2(18.0, 0.0), Align2::LEFT_CENTER, "VIVO", FontId::new(11.0, negrita()), CREMA);
                }
            }
            None => {
                let t = if grabando { "Esperando imagen…" } else { "En pausa" };
                p.text(zona.center(), Align2::CENTER_CENTER, t, FontId::proportional(13.0), SUAVE);
            }
        }
    }

    fn pestana_video(&mut self, ui: &mut egui::Ui) {
        let libre = self.est.libre_activa.load(Relaxed);
        let c = &mut self.cfg;
        titulo(ui, "Qué se graba");
        if libre {
            ui.label(RichText::new("No se puede cambiar mientras grabas.").color(SUAVE));
        }
        let actual = self.monitores.iter().find(|m| m.id == c.monitor).or(self.monitores.iter().find(|m| m.principal));
        let texto = if c.ventana.is_empty() {
            actual.map_or("Pantalla principal".into(), |m| format!("🖥  {}", m.texto()))
        } else {
            format!("🗔  Ventana: {}", c.ventana)
        };
        ui.add_enabled_ui(!libre, |ui| {
            egui::ComboBox::from_id_salt("monitor")
                .selected_text(texto)
                .width(ui.available_width())
                .height(420.0)
                .show_ui(ui, |ui| {
                    ui.label(RichText::new("Pantalla entera").weak());
                    for m in &self.monitores {
                        let puesto = c.ventana.is_empty() && actual.is_some_and(|a| a.id == m.id);
                        if ui.selectable_label(puesto, m.texto()).clicked() {
                            c.monitor = m.id.clone();
                            c.ventana.clear();
                            c.ventana_exe.clear();
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Una ventana").weak());
                    if self.ventanas.is_empty() {
                        ui.label("No hay ventanas abiertas");
                    }
                    for v in &self.ventanas {
                        let puesto = c.ventana == v.titulo;
                        if ui.selectable_label(puesto, v.texto()).clicked() {
                            c.ventana = v.titulo.clone();
                            c.ventana_exe = v.exe.clone();
                        }
                    }
                });
            if !c.ventana.is_empty() {
                ui.label(RichText::new("Solo se graba esa ventana. Si la cierras, se espera a que vuelva a abrirse.").color(SUAVE));
            }
            titulo(ui, "Imagen");
            let fila = |ui: &mut egui::Ui, nombre: &str| {
                ui.add_sized([62.0, 20.0], egui::Label::new(RichText::new(nombre).color(SUAVE)));
            };
            ui.horizontal(|ui| {
                fila(ui, "Tamaño");
                for (n, a) in [("Original", 0), ("1080p", 1080), ("720p", 720)] {
                    ui.selectable_value(&mut c.alto, a, n);
                }
            });
            ui.horizontal(|ui| {
                fila(ui, "Fluidez");
                for f in [30, 60] {
                    ui.selectable_value(&mut c.fps, f, format!("{f} FPS"));
                }
            });
            ui.horizontal(|ui| {
                fila(ui, "Calidad");
                for (n, b) in [("Normal", 10), ("Alta", 20), ("Muy alta", 35)] {
                    ui.selectable_value(&mut c.mbps, b, n);
                }
            });
        });
    }
}

/// Borra el vídeo unido en cuanto el reproductor lo suelta.
fn borrar_temporal(t: PathBuf) {
    std::thread::spawn(move || {
        for _ in 0..50 {
            if std::fs::remove_file(&t).is_ok() || !t.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

/// Borra los vídeos unidos que quedaran de otras veces (por ejemplo, si se cerró el programa editándolos).
fn limpiar_temporales() {
    let Ok(lista) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in lista.flatten() {
        let nombre = e.file_name().to_string_lossy().into_owned();
        if nombre.starts_with("gtt-unido-") && nombre.ends_with(".mp4") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Invitación permanente al servidor de Discord.
const DISCORD: &str = "https://discord.gg/7cBdjf9uHn";
const BLURPLE: Color32 = Color32::from_rgb(88, 101, 242);

/// Abre una dirección web con el navegador predeterminado.
fn abrir_web(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::HSTRING;
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}

/// Botón cuadrado con el icono de Discord dibujado (sin imágenes).
fn boton_discord(ui: &mut egui::Ui) -> egui::Response {
    let (zona, r) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Únete a mi Discord"));
    let r = r.on_hover_text("Únete a mi canal de Discord").on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let fondo = if r.is_pointer_button_down_on() {
        Color32::from_rgb(71, 82, 196)
    } else if r.hovered() {
        Color32::from_rgb(103, 115, 245)
    } else {
        BLURPLE
    };
    p.rect_filled(zona, 12.0, fondo);
    // Logo oficial de Discord (Clyde), blanco, de los recursos de marca de Discord.
    let logo = ui.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(egui::Id::unique("logo_discord"))).unwrap_or_else(|| {
        const LADO: usize = 96;
        let alfa = include_bytes!("../assets/discord.alfa");
        let rgba: Vec<u8> = alfa.iter().flat_map(|a| [255, 255, 255, *a]).collect();
        let img = egui::ColorImage::from_rgba_unmultiplied([LADO, LADO], &rgba);
        let t = ui.ctx().load_texture("logo_discord", img, egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("logo_discord"), t.clone()));
        t
    });
    let uv = Rect::from_min_max([0.0, 0.0].into(), [1.0, 1.0].into());
    p.image(logo.id(), Rect::from_center_size(zona.center(), vec2(28.0, 28.0)), uv, Color32::WHITE);
    r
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
        let todos = bloquear(&self.clips).clone();
        self.miniaturas.retain(|r, _| todos.iter().any(|c| c.ruta == *r));
        // Solo cuentan los que se ven: así nunca se borra algo elegido que esté oculto por el filtro.
        let clips = self.filtrar(&todos);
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
        self.escribir_juego(ui.ctx());

        ui.horizontal(|ui| {
            ui.label(fuerte("Tus clips", 24.0).color(CREMA));
            let cuantos = if clips.len() == todos.len() { clips.len().to_string() } else { format!("{} de {}", clips.len(), todos.len()) };
            ui.label(RichText::new(cuantos).size(16.0).color(SUAVE));
            ui.label(RichText::new(format!("· {}", galeria::tam_texto(clips.iter().map(|c| c.bytes).sum()))).size(13.0).color(SUAVE));
            match self.elegidos.len() {
                0 => {}
                1 => drop(ui.label(RichText::new("· 1 seleccionado").size(13.0).color(AMBAR))),
                n => drop(ui.label(RichText::new(format!("· {n} seleccionados")).size(13.0).color(AMBAR))),
            }
        });
        ui.label(
            RichText::new("Doble clic para editar · Ctrl o Mayús + clic para elegir varios · Arrástralos o cópialos con Ctrl + C")
                .size(12.0)
                .color(SUAVE),
        );
        let m = bloquear(&self.est.mensaje).clone();
        if !m.is_empty() {
            ui.label(RichText::new(m).size(12.5).color(AMBAR));
        }
        let bytes: u64 = todos.iter().map(|c| c.bytes).sum();
        if galeria::demasiado(bytes, self.cfg.aviso_gb) {
            ui.horizontal_wrapped(|ui| {
                let t = format!("⚠  Tus clips ocupan {} (avisar desde {} GB).", galeria::tam_texto(bytes), self.cfg.aviso_gb);
                ui.label(RichText::new(t).size(12.5).color(ROJO));
                if !self.filtro.por_peso && ui.button("Ver los más pesados").clicked() {
                    self.filtro = Filtro { por_peso: true, ..Default::default() };
                }
            });
        }
        if !todos.is_empty() {
            self.barra_filtro(ui, &todos);
        }
        ui.add_space(8.0);
        if clips.is_empty() && !todos.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Ningún clip coincide").size(16.0).strong());
                if ui.button("Ver todos").clicked() {
                    self.filtro = Filtro::default();
                }
            });
            return;
        }
        if clips.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Todavía no hay clips").size(16.0).strong());
                let atajo = self.cfg.atajo_clip();
                let que = if atajo == Atajo::NINGUNO { "Guardar clip".to_string() } else { atajo.to_string() };
                ui.label(RichText::new(format!("Pulsa {que} y aparecerá aquí.")).weak());
            });
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let hueco = 14.0;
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
        let (zona, r) = ui.allocate_exact_size(vec2(ancho, alto + 48.0), Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Clip {}", c.titulo)));
        let estrella = Rect::from_center_size([zona.max.x - 16.0, zona.min.y + 16.0].into(), vec2(26.0, 26.0));
        if ui.is_rect_visible(zona) {
            let elegido = self.elegidos.contains(&c.ruta);
            let p = ui.painter().with_clip_rect(zona.expand(4.0).intersect(ui.clip_rect()));
            if r.hovered() && !elegido {
                p.rect_filled(zona.expand(3.0), 10.0, Color32::from_rgb(34, 31, 28));
            }
            let foto = Rect::from_min_size(zona.min, vec2(ancho, alto));
            p.rect_filled(foto, 8.0, Color32::BLACK);
            if let Some(img) = &c.imagen {
                let t = self.miniaturas.entry(c.ruta.clone()).or_insert_with(|| {
                    ui.ctx().load_texture(c.ruta.to_string_lossy(), img.clone(), egui::TextureOptions::LINEAR)
                });
                let s = t.resolution_vec2();
                let s = s * (foto.width() / s.x).min(foto.height() / s.y);
                let uv = Rect::from_min_max([0.0, 0.0].into(), [1.0, 1.0].into());
                let dentro = Rect::from_center_size(foto.center(), s);
                p.add(egui::epaint::RectShape::filled(dentro, 8.0, Color32::WHITE).with_texture(t.id(), uv));
            } else {
                p.text(foto.center(), Align2::CENTER_CENTER, "Sin vista previa", FontId::proportional(12.0), SUAVE);
            }
            if elegido {
                p.rect_stroke(foto.expand(3.0), 10.0, Stroke::new(2.0, AMBAR), egui::StrokeKind::Inside);
                let ok = foto.left_top() + vec2(14.0, 14.0);
                p.circle_filled(ok, 9.0, AMBAR);
                p.text(ok, Align2::CENTER_CENTER, "✔", FontId::proportional(11.0), TINTA);
            }
            let x = zona.min.x + 2.0;
            let max = (ancho / 7.5) as usize;
            p.text([x, foto.max.y + 9.0].into(), Align2::LEFT_TOP, acortar(&c.titulo, max), FontId::new(13.5, negrita()), CREMA);
            let e = etiquetas::de(&c.ruta);
            let detalle = if e.juego.is_empty() { c.detalle.clone() } else { format!("{} · {}", e.juego, c.detalle) };
            p.text([x, foto.max.y + 28.0].into(), Align2::LEFT_TOP, acortar(&detalle, (ancho / 6.2) as usize), FontId::proportional(12.0), SUAVE);
            // Estrella de favorito: siempre visible si lo es; si no, al pasar por encima.
            let s = ui.interact(estrella, r.id.with("favorito"), Sense::click());
            if e.favorito || r.hovered() || s.hovered() {
                p.circle_filled(estrella.center(), 12.0, Color32::from_black_alpha(150));
                let color = if e.favorito { AMBAR } else { Color32::from_white_alpha(if s.hovered() { 230 } else { 140 }) };
                p.text(estrella.center(), Align2::CENTER_CENTER, "★", FontId::proportional(15.0), color);
            }
            let ayuda = if e.favorito { "Quitar de favoritos" } else { "Añadir a favoritos" };
            if s.on_hover_text(ayuda).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                etiquetas::poner_favorito(std::slice::from_ref(&c.ruta), !e.favorito);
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
                if ui.button(format!("Unir y editar los {n} clips")).clicked() {
                    // Del más antiguo al más nuevo (la lista va al revés).
                    let rutas: Vec<PathBuf> =
                        clips.iter().rev().filter(|x| self.elegidos.contains(&x.ruta)).map(|x| x.ruta.clone()).collect();
                    let n = rutas.len();
                    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
                    let destino = std::env::temp_dir().join(format!("gtt-unido-{nanos}.mp4"));
                    let juego = etiquetas::de(&rutas[0]).juego;
                    etiquetas::poner_juego(std::slice::from_ref(&destino), &juego);
                    self.union = Some((exportar::unir(rutas, destino), n));
                    ui.close();
                }
                if ui.button(format!("Copiar los {n} clips")).clicked() {
                    self.copiar(&self.elegidos.clone());
                    ui.close();
                }
                self.menu_etiquetas(ui, &self.elegidos.clone());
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
                self.menu_etiquetas(ui, std::slice::from_ref(&c.ruta));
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

    /// Pantalla mientras se unen los clips elegidos; al terminar se abre el editor con el resultado.
    fn uniendo(&mut self, ui: &mut egui::Ui) {
        let Some((p, n)) = self.union.clone() else { return };
        if let Some(r) = bloquear(&p.resultado).take() {
            self.union = None;
            match r {
                Ok(ruta) => {
                    let juego = etiquetas::de(&ruta).juego;
                    etiquetas::poner_juego(std::slice::from_ref(&ruta), ""); // era solo para llegar hasta aquí
                    let e = Editor::abrir(&ruta, format!("{n} clips unidos"), juego, self.cfg.carpeta.clone(), ui.ctx());
                    self.editor = Some(e);
                    self.temporal = Some(ruta);
                }
                Err(e) => *bloquear(&self.est.mensaje) = format!("No se pudieron unir los clips: {e}"),
            }
            return;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(FONDO)).show(ui, |ui| {
            ui.add_space((ui.available_height() / 2.0 - 70.0).max(0.0));
            ui.vertical_centered(|ui| {
                ui.set_max_width(420.0);
                let v = p.mil.load(Relaxed) as f32 / 1000.0;
                ui.label(fuerte(format!("Uniendo {n} clips…"), 20.0).color(CREMA));
                ui.label(RichText::new("Se ponen uno detrás de otro, del más antiguo al más nuevo.").color(SUAVE));
                ui.add_space(8.0);
                barra_progreso(ui, v, 8.0, AMBAR);
                ui.label(RichText::new(format!("{:.0} %", v * 100.0)).color(SUAVE));
                ui.add_space(6.0);
                if ui.button("Cancelar").clicked() {
                    p.cancelar.store(true, Relaxed);
                }
            });
        });
    }

    fn editar(&mut self, c: &Clip, ctx: &egui::Context) {
        let e = Editor::abrir(&c.ruta, c.titulo.clone(), etiquetas::de(&c.ruta).juego, self.cfg.carpeta.clone(), ctx);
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

impl Ventana {
    /// Si hay una versión nueva, pregunta antes de instalarla y muestra cómo va la descarga.
    fn preguntar_actualizacion(&mut self, ctx: &egui::Context) {
        let fase = bloquear(&self.actualizacion).clone();
        match fase {
            Fase::Nada => {}
            Fase::Hay(_) if self.luego => {}
            Fase::Hay(n) => {
                let mut respuesta = None;
                egui::Modal::new(egui::Id::unique("actualizar")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(fuerte("¡Hay una versión nueva!", 18.0).color(AMBAR));
                    ui.label(format!("GTT RECORDING v{} ya está disponible (tienes la v{}).", n.version, actualizar::ACTUAL));
                    if !n.notas.is_empty() {
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.label(RichText::new(&n.notas).size(12.5).color(SUAVE));
                        });
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new("Se descargará y el programa se reiniciará solo. Si estás grabando, se guarda antes.").size(12.0).color(SUAVE));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let b = egui::Button::new(fuerte("Actualizar ahora", 14.0).color(TINTA)).fill(AMBAR).stroke(Stroke::NONE);
                        if ui.add(b).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            respuesta = Some(true);
                        }
                        if ui.button("Más tarde").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            respuesta = Some(false);
                        }
                    });
                });
                match respuesta {
                    Some(true) => actualizar::instalar(&self.actualizacion, n),
                    Some(false) => self.luego = true,
                    None => {}
                }
            }
            Fase::Bajando { version, hecho, total } => {
                egui::Modal::new(egui::Id::unique("actualizar")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(fuerte(format!("Descargando la v{version}…"), 16.0));
                    ui.add_space(6.0);
                    let v = if total > 0 { hecho as f32 / total as f32 } else { 0.0 };
                    barra_progreso(ui, v, 8.0, AMBAR);
                    ui.label(RichText::new(format!("{:.1} / {:.1} MB", hecho as f64 / 1_048_576.0, total as f64 / 1_048_576.0)).size(12.0).color(SUAVE));
                });
            }
            Fase::Lista => {
                egui::Modal::new(egui::Id::unique("actualizar")).show(ctx, |ui| {
                    ui.label(fuerte("Actualización lista. Reiniciando…", 16.0));
                });
                // Al cerrarse, la ventana termina bien lo que esté guardando y abre la versión nueva.
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Fase::Error(e) => {
                let mut cerrar = false;
                egui::Modal::new(egui::Id::unique("actualizar")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(fuerte("No se pudo actualizar", 17.0).color(ROJO));
                    ui.label(&e);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Descargar desde la web").clicked() {
                            abrir_web(actualizar::PAGINA);
                            cerrar = true;
                        }
                        if ui.button("Cerrar").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            cerrar = true;
                        }
                    });
                });
                if cerrar {
                    *bloquear(&self.actualizacion) = Fase::Nada;
                }
            }
        }
    }
}

impl Ventana {
    /// La primera vez que se abre: ¿que se inicie solo? Graba la pantalla, así que se pregunta antes.
    fn preguntar_inicio(&mut self, ctx: &egui::Context) {
        if self.cfg.inicio.is_some() || (!self.luego && !matches!(*bloquear(&self.actualizacion), Fase::Nada)) {
            return;
        }
        let mut respuesta = None;
        egui::Modal::new(egui::Id::unique("inicio")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(fuerte("¿Abrir GTT al iniciar Windows?", 18.0).color(AMBAR));
            ui.label("Se quedará junto al reloj con la repetición activa, para que no pierdas una jugada por olvidar abrirlo.");
            ui.add_space(4.0);
            ui.label(RichText::new("Grabará la pantalla en memoria desde que enciendas el PC. Puedes cambiarlo cuando quieras en la pestaña Clip.").size(12.0).color(SUAVE));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let b = egui::Button::new(fuerte("Sí, iniciar con Windows", 14.0).color(TINTA)).fill(AMBAR).stroke(Stroke::NONE);
                if ui.add(b).clicked() {
                    respuesta = Some(true);
                }
                if ui.button("No, gracias").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    respuesta = Some(false);
                }
            });
        });
        if let Some(si) = respuesta {
            self.elegir_inicio(si);
        }
    }

    fn cerrar_atajos(&mut self) {
        self.atajos = None;
        *bloquear(&self.est.captura) = Captura::Nada;
    }

    /// Ventanita del botón «Atajos»: clic en uno y se pulsa el nuevo.
    fn cambiar_atajos(&mut self, ctx: &egui::Context) {
        let est = self.est.clone();
        let Some(ed) = &mut self.atajos else { return };
        let c = &mut self.cfg;
        let captura = *bloquear(&est.captura);
        if let (Some(cual), Captura::Lista(a)) = (ed.eligiendo, captura) {
            *bloquear(&est.captura) = Captura::Nada;
            ed.eligiendo = None;
            let a = if a == Atajo::SUPR { Atajo::NINGUNO } else { a };
            let (otro, nombre) = match cual {
                Cual::Clip => (c.atajo_grabar(), "Grabar"),
                Cual::Grabar => (c.atajo_clip(), "Guardar clip"),
            };
            let problema = a.problema().or_else(|| (a == otro && a != Atajo::NINGUNO).then(|| format!("{a} ya es el atajo de {nombre}. Elige otro.")));
            match (problema, cual) {
                (Some(p), _) => ed.error = Some((cual, p)),
                (None, Cual::Clip) => c.poner_atajo_clip(a),
                (None, Cual::Grabar) => c.poner_atajo_grabar(a),
            }
        }
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        // Fuera de la ventana las teclas son para otro programa: se deja de esperar.
        if ed.eligiendo.is_some() && (escape || (captura == Captura::Esperando && !ctx.input(|i| i.focused))) {
            ed.eligiendo = None;
            *bloquear(&est.captura) = Captura::Nada;
        } else if escape {
            self.cerrar_atajos();
            return;
        }
        let mut cerrar = false;
        let r = egui::Modal::new(egui::Id::unique("atajos")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(fuerte("Atajos", 18.0).color(AMBAR));
            ui.label(RichText::new("Haz clic en un atajo y pulsa el nuevo: una tecla sola o con Ctrl, Alt o Shift. Para dejarlo sin atajo, pulsa Suprimir.").size(12.5).color(SUAVE));
            ui.add_space(4.0);
            let filas = [
                (Cual::Clip, "Guardar clip", "Guarda lo que acaba de pasar", c.atajo_clip(), &est.error_tecla),
                (Cual::Grabar, "Grabar", "Empieza y termina la grabación", c.atajo_grabar(), &est.error_tecla_libre),
            ];
            for (cual, nombre, ayuda, atajo, ocupado) in filas {
                let esperando = ed.eligiendo == Some(cual);
                let ayuda = if esperando { "Supr para quitarlo · Esc para cancelar" } else { ayuda };
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(fuerte(nombre, 14.0));
                        ui.label(RichText::new(ayuda).size(12.0).color(SUAVE));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let texto = if esperando { fuerte("Pulsa el atajo…", 14.0).color(AMBAR) } else { fuerte(atajo.to_string(), 14.0).color(if atajo == Atajo::NINGUNO { SUAVE } else { CREMA }) };
                        let mut b = egui::Button::new(texto).min_size(vec2(180.0, 36.0));
                        if esperando {
                            b = b.fill(FONDO).stroke(Stroke::new(1.5, AMBAR));
                        }
                        let b = ui.add(b);
                        b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{nombre}: {atajo}")));
                        if b.clicked() {
                            // Sin el foco del teclado: Espacio o Intro no deben volver a pulsar el botón.
                            b.surrender_focus();
                            ed.error = None;
                            ed.eligiendo = (!esperando).then_some(cual);
                            *bloquear(&est.captura) = if esperando { Captura::Nada } else { Captura::Esperando };
                        }
                    });
                });
                let ocupado = bloquear(ocupado).clone();
                match &ed.error {
                    Some((de, e)) if *de == cual => {
                        ui.colored_label(ROJO, e);
                    }
                    _ if !esperando && !ocupado.is_empty() => {
                        ui.colored_label(ROJO, ocupado);
                    }
                    _ => {}
                }
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                let (clip, grabar) = (Atajo::CLIP, Atajo::GRABAR);
                let cambiados = (c.atajo_clip(), c.atajo_grabar()) != (clip, grabar);
                if ui.add_enabled(cambiados, egui::Button::new(format!("Volver a {clip} y {grabar}"))).clicked() {
                    c.poner_atajo_clip(clip);
                    c.poner_atajo_grabar(grabar);
                    *ed = EditorAtajos::default();
                    *bloquear(&est.captura) = Captura::Nada;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = egui::Button::new(fuerte("Listo", 14.0).color(TINTA)).fill(AMBAR).stroke(Stroke::NONE);
                    cerrar = ui.add(b).clicked();
                });
            });
        });
        if cerrar || r.backdrop_response.clicked() {
            self.cerrar_atajos();
        }
    }

    fn elegir_inicio(&mut self, si: bool) {
        match sistema::iniciar_con_windows(si) {
            Ok(()) => self.cfg.inicio = Some(si),
            Err(e) => {
                self.cfg.inicio = Some(self.cfg.inicio.unwrap_or(false));
                *bloquear(&self.est.mensaje) = format!("No se pudo cambiar el inicio con Windows: {e}");
            }
        }
    }

    fn filtrar(&self, todos: &[Arc<Clip>]) -> Vec<Arc<Clip>> {
        let f = &self.filtro;
        let busca = simple(&f.texto);
        let mut v: Vec<Arc<Clip>> = todos
            .iter()
            .filter(|c| {
                let e = etiquetas::de(&c.ruta);
                let nombre = c.ruta.file_stem().unwrap_or_default().to_string_lossy();
                let texto = simple(&format!("{} {} {} {nombre}", c.titulo, e.juego, c.detalle));
                (!f.favoritos || e.favorito)
                    && f.juego.as_ref().is_none_or(|j| *j == e.juego)
                    && busca.split_whitespace().all(|p| texto.contains(p))
            })
            .cloned()
            .collect();
        if f.por_peso {
            v.sort_by_key(|c| std::cmp::Reverse(c.bytes));
        }
        v
    }

    /// Buscador, juego, favoritos y orden.
    fn barra_filtro(&mut self, ui: &mut egui::Ui, todos: &[Arc<Clip>]) {
        let juegos = juegos_de(todos);
        // Si se borró el último clip de ese juego, se vuelve a enseñar todo.
        if self.filtro.juego.as_ref().is_some_and(|j| !juegos.iter().any(|x| x.0 == *j)) {
            self.filtro.juego = None;
        }
        let f = &mut self.filtro;
        let nombre = |j: &str| if j.is_empty() { "Sin juego".to_string() } else { acortar(j, 24) };
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut f.texto).hint_text("🔍  Buscar").desired_width(130.0));
            let puesto = f.juego.as_ref().map_or("Todos los juegos".into(), |j| nombre(j));
            egui::ComboBox::from_id_salt("juego").selected_text(puesto).show_ui(ui, |ui| {
                ui.selectable_value(&mut f.juego, None, format!("Todos los juegos ({})", todos.len()));
                for (j, n) in &juegos {
                    ui.selectable_value(&mut f.juego, Some(j.clone()), format!("{} ({n})", nombre(j)));
                }
            });
            ui.toggle_value(&mut f.favoritos, "★ Favoritos");
            let orden = if f.por_peso { "Más pesados" } else { "Recientes" };
            egui::ComboBox::from_id_salt("orden").selected_text(orden).width(100.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut f.por_peso, false, "Recientes");
                ui.selectable_value(&mut f.por_peso, true, "Más pesados");
            });
        });
    }

    /// Favorito y juego, en el menú del clic derecho.
    fn menu_etiquetas(&mut self, ui: &mut egui::Ui, rutas: &[PathBuf]) {
        let todos = rutas.iter().all(|r| etiquetas::de(r).favorito);
        if ui.button(if todos { "Quitar de favoritos" } else { "Añadir a favoritos" }).clicked() {
            etiquetas::poner_favorito(rutas, !todos);
            ui.close();
        }
        ui.menu_button("Juego", |ui| {
            let clips = bloquear(&self.clips).clone();
            let actual = etiquetas::de(&rutas[0]).juego;
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (j, _) in juegos_de(&clips).iter().filter(|j| !j.0.is_empty()) {
                    if ui.selectable_label(*j == actual, j).clicked() {
                        etiquetas::poner_juego(rutas, j);
                        ui.close();
                    }
                }
            });
            if ui.button("Otro…").clicked() {
                self.poner_juego = Some((rutas.to_vec(), actual));
                ui.close();
            }
        });
    }

    /// Cuadro para escribir a mano el juego de los clips elegidos.
    fn escribir_juego(&mut self, ctx: &egui::Context) {
        let Some((rutas, texto)) = &mut self.poner_juego else { return };
        let mut cerrar = false;
        egui::Modal::new(egui::Id::unique("escribir_juego")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.label(fuerte("¿De qué juego es?", 17.0).color(AMBAR));
            let r = ui.add(egui::TextEdit::singleline(texto).hint_text("Déjalo vacío para quitarlo").char_limit(40).desired_width(f32::INFINITY));
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Guardar").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    etiquetas::poner_juego(rutas, texto);
                    cerrar = true;
                }
                cerrar |= ui.button("Cancelar").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        if cerrar {
            self.poner_juego = None;
        }
    }
}

/// Juegos que hay entre esos clips y cuántos tiene cada uno, de más a menos.
fn juegos_de(clips: &[Arc<Clip>]) -> Vec<(String, usize)> {
    let mut n: HashMap<String, usize> = HashMap::new();
    for c in clips {
        *n.entry(etiquetas::de(&c.ruta).juego).or_default() += 1;
    }
    let mut v: Vec<_> = n.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Minúsculas y sin acentos, para buscar.
fn simple(t: &str) -> String {
    let sin = |c: char| match c {
        'á' => 'a',
        'é' => 'e',
        'í' => 'i',
        'ó' => 'o',
        'ú' | 'ü' => 'u',
        c => c,
    };
    t.to_lowercase().chars().map(sin).collect()
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn busca_sin_acentos() {
        assert_eq!(super::simple("Grabación ÚTIL"), "grabacion util");
    }
}
