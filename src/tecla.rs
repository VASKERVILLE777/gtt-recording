//! Tecla global (funciona dentro de los juegos) y el aviso que sale sobre la pantalla.
use crate::motor::{Estado, bloquear};
use crate::{config, grabacion, guardar, sistema};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

static TEXTO: Mutex<String> = Mutex::new(String::new());

pub fn hilo(est: Arc<Estado>) {
    unsafe {
        let aviso = crear_aviso();
        let (mut generacion, mut visible) = (0, false);
        while !est.salir.load(Relaxed) {
            let g = est.gen_tecla.load(Relaxed);
            if g != generacion {
                generacion = g;
                let _ = UnregisterHotKey(None, 1);
                let _ = UnregisterHotKey(None, 2);
                let c = est.config();
                let mut m = MOD_NOREPEAT;
                for (on, k) in [(c.ctrl, MOD_CONTROL), (c.alt, MOD_ALT), (c.shift, MOD_SHIFT)] {
                    if on {
                        m |= k;
                    }
                }
                *bloquear(&est.error_tecla) = match RegisterHotKey(None, 1, m, c.tecla) {
                    Ok(()) => String::new(),
                    Err(_) => format!("Otro programa ya usa {}. Elige otra tecla.", c.nombre_tecla()),
                };
                *bloquear(&est.error_tecla_libre) = match RegisterHotKey(None, 2, MOD_NOREPEAT, c.tecla_libre) {
                    Ok(()) => String::new(),
                    Err(_) => format!("{} ya está en uso. Elige otra tecla.", config::nombre(c.tecla_libre)),
                };
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_HOTKEY {
                    match msg.wParam.0 {
                        1 => guardar::lanzar(&est),
                        _ => grabacion::alternar(&est),
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Some(h) = aviso {
                let texto = {
                    let mut a = bloquear(&est.aviso);
                    if a.as_ref().is_some_and(|x| x.1 < Instant::now()) {
                        *a = None;
                    }
                    a.as_ref().map(|x| x.0.clone())
                };
                match texto {
                    Some(t) if !visible || *bloquear(&TEXTO) != t => {
                        *bloquear(&TEXTO) = t;
                        colocar(h, &est);
                        visible = true;
                    }
                    None if visible => {
                        let _ = ShowWindow(h, SW_HIDE);
                        visible = false;
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let _ = UnregisterHotKey(None, 1);
        let _ = UnregisterHotKey(None, 2);
    }
}

unsafe fn crear_aviso() -> Option<HWND> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let nombre = w!("GrabadorClipsAviso");
        let clase = WNDCLASSW { lpfnWndProc: Some(pintar), hInstance: inst, lpszClassName: nombre, ..Default::default() };
        RegisterClassW(&clase);
        // Encima de todo, sin robar el foco ni los clics al juego.
        let estilo = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let h = CreateWindowExW(estilo, nombre, w!("Aviso"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst), None).ok()?;
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 235, LWA_ALPHA);
        let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE); // el aviso no sale en los clips
        Some(h)
    }
}

unsafe fn colocar(h: HWND, est: &Estado) {
    unsafe {
        let Some(m) = sistema::monitor(&est.config().monitor) else { return };
        let letras = bloquear(&TEXTO).chars().count() as i32;
        let alto = (m.rect.bottom - m.rect.top) / 24;
        let ancho = (letras * alto / 3 + alto).min(m.rect.right - m.rect.left);
        let x = (m.rect.left + m.rect.right - ancho) / 2;
        let op = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, m.rect.top + alto / 2, ancho, alto, op);
        let _ = InvalidateRect(Some(h), None, true);
    }
}

unsafe extern "system" fn pintar(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m != WM_PAINT {
            return DefWindowProcW(h, m, wp, lp);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let mut r = RECT::default();
        let _ = GetClientRect(h, &mut r);
        let fondo = CreateSolidBrush(COLORREF(0x201818));
        FillRect(dc, &r, fondo);
        let _ = DeleteObject(fondo.into());
        let fuente = CreateFontW(
            -(r.bottom * 4 / 10),
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let anterior = SelectObject(dc, fuente.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xFFFFFF));
        let mut t: Vec<u16> = bloquear(&TEXTO).encode_utf16().collect();
        // Con un texto vacío DrawTextW lee memoria que no existe.
        if !t.is_empty() {
            DrawTextW(dc, &mut t, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        }
        SelectObject(dc, anterior);
        let _ = DeleteObject(fuente.into());
        let _ = EndPaint(h, &ps);
        LRESULT(0)
    }
}
