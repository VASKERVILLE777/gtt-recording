//! El icono junto al reloj: el programa sigue grabando con la ventana cerrada.
use crate::motor::{Estado, bloquear};
use crate::{grabacion, guardar};
use eframe::egui::Context;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Órdenes para la ventana principal, que las atiende en su propio hilo.
pub static ABRIR: AtomicBool = AtomicBool::new(false);
pub static SALIR: AtomicBool = AtomicBool::new(false);
/// Para despertar a la ventana cuando está escondida.
pub static VENTANA: OnceLock<Context> = OnceLock::new();

static ESTADO: OnceLock<Arc<Estado>> = OnceLock::new();
static ASA: AtomicIsize = AtomicIsize::new(0);
const CLASE: PCWSTR = w!("GttRecordingBandeja");
const ICONO: u32 = WM_APP + 1; // clics en el icono
const MOSTRAR: u32 = WM_APP + 2; // otra copia del programa pide que se abra esta
const TERMINAR: u32 = WM_APP + 3; // …o que se cierre del todo

const M_ABRIR: usize = 1;
const M_CLIP: usize = 2;
const M_GRABAR: usize = 3;
const M_PAUSA: usize = 4;
const M_SALIR: usize = 5;

/// Si ya hay un GTT abierto (quizá escondido junto al reloj), le pide que se muestre.
pub fn mostrar_el_abierto() -> bool {
    mandar(MOSTRAR)
}
/// Si ya hay un GTT abierto, le pide que guarde lo que esté grabando y se cierre.
pub fn cerrar_el_abierto() -> bool {
    mandar(TERMINAR)
}
fn mandar(orden: u32) -> bool {
    unsafe {
        let Ok(h) = FindWindowW(CLASE, None) else { return false };
        // Windows solo deja ponerse delante a quien se lo permite el programa que se acaba de abrir.
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(h), orden, WPARAM(0), LPARAM(0)).is_ok()
    }
}

fn pedir(orden: &AtomicBool) {
    orden.store(true, Relaxed);
    if let Some(c) = VENTANA.get() {
        c.request_repaint();
    }
}

pub fn hilo(est: Arc<Estado>) {
    let _ = ESTADO.set(est);
    unsafe {
        let Ok(inst) = GetModuleHandleW(None) else { return };
        let clase = WNDCLASSW { lpfnWndProc: Some(atender), hInstance: inst.into(), lpszClassName: CLASE, ..Default::default() };
        RegisterClassW(&clase);
        // Una ventana normal que nunca se enseña: las «solo de mensajes» no se enteran de que la barra vuelve.
        let Ok(h) = CreateWindowExW(WS_EX_TOOLWINDOW, CLASE, w!("GTT RECORDING"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)
        else {
            return;
        };
        ASA.store(h.0 as isize, Relaxed);
        poner(h);
        SetTimer(Some(h), 1, 1000, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

/// Quita el icono al cerrar el programa (si no, se queda pintado hasta pasar el ratón por encima).
pub fn quitar() {
    let h = ASA.swap(0, Relaxed);
    if h != 0 {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &datos(HWND(h as _)));
        }
    }
}

/// Aviso de Windows que sale junto al reloj.
pub fn globo(titulo: &str, texto: &str) {
    let h = ASA.load(Relaxed);
    if h == 0 {
        return;
    }
    let mut d = datos(HWND(h as _));
    d.uFlags = NIF_INFO;
    d.dwInfoFlags = NIIF_USER | NIIF_RESPECT_QUIET_TIME;
    copiar(&mut d.szInfoTitle, titulo);
    copiar(&mut d.szInfo, texto);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

fn copiar(destino: &mut [u16], t: &str) {
    let max = destino.len() - 1;
    for (d, c) in destino[..max].iter_mut().zip(t.encode_utf16()) {
        *d = c;
    }
}

fn datos(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
}

fn texto() -> String {
    let Some(e) = ESTADO.get() else { return String::new() };
    let que = if e.libre_activa.load(Relaxed) {
        "grabando".into()
    } else if !e.grabando.load(Relaxed) {
        "en pausa".into()
    } else if !bloquear(&e.error_video).is_empty() {
        "esperando a la pantalla".into()
    } else {
        format!("repetición activa{}", e.config().atajo_clip().tras(" · "))
    };
    format!("GTT RECORDING · {que}")
}

fn poner(h: HWND) {
    unsafe {
        let mut d = datos(h);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = ICONO;
        copiar(&mut d.szTip, &texto());
        let n = GetSystemMetrics(SM_CXSMICON);
        if let Ok(m) = GetModuleHandleW(None)
            && let Ok(i) = LoadImageW(Some(m.into()), PCWSTR(1 as _), IMAGE_ICON, n, n, LR_SHARED)
        {
            d.hIcon = HICON(i.0);
        }
        // Al arrancar con Windows la barra puede tardar en estar lista: el temporizador lo reintenta.
        if !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
        }
    }
}

unsafe fn menu(h: HWND) {
    let Some(est) = ESTADO.get() else { return };
    let (libre, on) = (est.libre_activa.load(Relaxed), est.grabando.load(Relaxed));
    let c = est.config();
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let gris = |si: bool| if si { MF_STRING } else { MF_STRING | MF_GRAYED };
        let grabar = if libre { "Detener la grabación" } else { "Grabar" };
        for (id, estilo, t) in [
            (M_ABRIR, MF_STRING, "Abrir GTT RECORDING".to_string()),
            (0, MF_SEPARATOR, String::new()),
            (M_CLIP, gris(on), format!("Guardar clip{}", c.atajo_clip().tras("\t"))),
            (M_GRABAR, gris(on), format!("{grabar}{}", c.atajo_grabar().tras("\t"))),
            (M_PAUSA, gris(!libre), if on { "Pausar la repetición" } else { "Reanudar la repetición" }.to_string()),
            (0, MF_SEPARATOR, String::new()),
            (M_SALIR, MF_STRING, "Salir".to_string()),
        ] {
            let _ = AppendMenuW(m, estilo, id, &HSTRING::from(t));
        }
        let _ = SetMenuDefaultItem(m, M_ABRIR as u32, 0);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Sin esto el menú no se cierra al hacer clic fuera.
        let _ = SetForegroundWindow(h);
        let que = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match que.0 as usize {
            M_ABRIR => pedir(&ABRIR),
            M_CLIP => guardar::lanzar(est),
            M_GRABAR => grabacion::alternar(est),
            M_PAUSA if !est.libre_activa.load(Relaxed) => est.cambiar_grabacion(!on),
            M_SALIR => pedir(&SALIR),
            _ => {}
        }
    }
}

unsafe extern "system" fn atender(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    static BARRA: OnceLock<u32> = OnceLock::new();
    let barra = *BARRA.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    match m {
        ICONO => match lp.0 as u32 {
            WM_LBUTTONUP | NIN_BALLOONUSERCLICK => pedir(&ABRIR),
            WM_RBUTTONUP => unsafe { menu(h) },
            _ => {}
        },
        MOSTRAR => pedir(&ABRIR),
        TERMINAR => pedir(&SALIR),
        WM_CLOSE => {} // si otro programa cierra las ventanas de GTT, el icono sigue
        WM_TIMER => {
            // `quitar` ya se llevó el icono: no hay que volver a ponerlo.
            if ASA.load(Relaxed) != 0 {
                poner(h);
            }
        }
        _ if m == barra && barra != 0 => poner(h),
        _ => return unsafe { DefWindowProcW(h, m, wp, lp) },
    }
    LRESULT(0)
}
