//! Saca los clips del programa como archivos: arrastrándolos con el ratón o copiándolos para pegarlos.
use crate::motor::bloquear;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, OleFlushClipboard, OleSetClipboard};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetCapture};
use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

const ARRASTRAR: u32 = WM_APP + 1;
static RUTA: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Último fallo, para enseñarlo en la ventana.
pub static FALLO: Mutex<Option<String>> = Mutex::new(None);

thread_local! {
    static OCULTA: Cell<Option<HWND>> = const { Cell::new(None) };
}

/// El clip como «archivo copiado», igual que lo hace el Explorador.
fn como_archivo(ruta: &Path) -> Result<IDataObject> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(ruta.as_os_str()), None)?;
        item.BindToHandler(None, &BHID_DataObject)
    }
}

/// Copia el clip para pegarlo con Ctrl+V en Discord, el Explorador, WhatsApp…
pub fn copiar(ruta: &Path) -> Result<()> {
    unsafe {
        OleSetClipboard(&como_archivo(ruta)?)?;
        OleFlushClipboard() // sigue en el portapapeles aunque se cierre el programa
    }
}

/// Empieza a arrastrar. Se llama desde la ventana con el botón del ratón pulsado.
///
/// Windows no devuelve el control hasta que sueltas el clip. Por eso se hace desde una ventana
/// oculta: así el resto del programa sigue vivo mientras arrastras.
pub fn empezar(ruta: &Path) {
    unsafe {
        let h = OCULTA.get().or_else(|| {
            let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let nombre = w!("GttArrastre");
            let c = WNDCLASSW { lpfnWndProc: Some(proceso), hInstance: inst, lpszClassName: nombre, ..Default::default() };
            RegisterClassW(&c);
            let cero = WINDOW_EX_STYLE(0);
            let padre = Some(HWND_MESSAGE);
            CreateWindowExW(cero, nombre, None, WS_POPUP, 0, 0, 0, 0, padre, None, Some(inst), None).ok()
        });
        OCULTA.set(h);
        *bloquear(&RUTA) = Some(ruta.to_path_buf());
        let _ = PostMessageW(h, ARRASTRAR, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn proceso(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m != ARRASTRAR {
            return DefWindowProcW(h, m, wp, lp);
        }
        let Some(ruta) = bloquear(&RUTA).take() else { return LRESULT(0) };
        let captura = GetCapture();
        let principal = if captura.is_invalid() { GetActiveWindow() } else { captura };
        let r = como_archivo(&ruta).and_then(|d| SHDoDragDrop(Some(principal), &d, None, DROPEFFECT_COPY));
        if let Err(e) = r {
            *bloquear(&FALLO) = Some(format!("No se pudo arrastrar el clip: {}", e.message()));
        }
        // Windows se queda con el «soltar botón»; se lo contamos a la ventana para que no crea que sigue
        // pulsado. Si el puntero está fuera lo ignora, así que antes lo «entramos» por una esquina vacía.
        let esquina = LPARAM(2 << 16 | 2);
        let _ = PostMessageW(Some(principal), WM_MOUSEMOVE, WPARAM(0), esquina);
        let _ = PostMessageW(Some(principal), WM_LBUTTONUP, WPARAM(0), esquina);
        LRESULT(0)
    }
}
