//! Saca los clips del programa como archivos: arrastrándolos con el ratón, copiándolos para pegarlos
//! o mandándolos a la papelera.
use crate::motor::bloquear;
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, OleFlushClipboard, OleSetClipboard};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetCapture};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

const ARRASTRAR: u32 = WM_APP + 1;
static RUTAS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Último fallo, para enseñarlo en la ventana.
pub static FALLO: Mutex<Option<String>> = Mutex::new(None);

thread_local! {
    static OCULTA: Cell<Option<HWND>> = const { Cell::new(None) };
}

/// Los clips como «archivos copiados», igual que lo hace el Explorador.
fn como_archivos(rutas: &[PathBuf]) -> Result<IDataObject> {
    unsafe {
        let listas: Vec<*mut ITEMIDLIST> = rutas.iter().map(|r| ILCreateFromPathW(&HSTRING::from(r.as_os_str()))).collect();
        let r = if listas.iter().any(|l| l.is_null()) {
            Err(windows::core::Error::from(ERROR_FILE_NOT_FOUND))
        } else {
            let punteros: Vec<*const ITEMIDLIST> = listas.iter().map(|l| *l as *const _).collect();
            SHCreateShellItemArrayFromIDLists(&punteros).and_then(|a| a.BindToHandler(None, &BHID_DataObject))
        };
        for l in listas {
            if !l.is_null() {
                CoTaskMemFree(Some(l as _));
            }
        }
        r
    }
}

/// Copia los clips para pegarlos con Ctrl+V en Discord, el Explorador, WhatsApp…
pub fn copiar(rutas: &[PathBuf]) -> Result<()> {
    unsafe {
        OleSetClipboard(&como_archivos(rutas)?)?;
        OleFlushClipboard() // sigue en el portapapeles aunque se cierre el programa
    }
}

/// Manda los clips a la papelera de reciclaje (se pueden recuperar desde allí).
pub fn a_la_papelera(rutas: &[PathBuf]) -> Result<()> {
    unsafe {
        let op: IFileOperation =
            windows::Win32::System::Com::CoCreateInstance(&FileOperation, None, windows::Win32::System::Com::CLSCTX_ALL)?;
        op.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOFX_RECYCLEONDELETE)?;
        for r in rutas {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(r.as_os_str()), None)?;
            op.DeleteItem(&item, None)?;
        }
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::from(ERROR_CANCELLED));
        }
        Ok(())
    }
}

/// Empieza a arrastrar. Se llama desde la ventana con el botón del ratón pulsado.
///
/// Windows no devuelve el control hasta que sueltas los clips. Por eso se hace desde una ventana
/// oculta: así el resto del programa sigue vivo mientras arrastras.
pub fn empezar(rutas: &[PathBuf]) {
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
        *bloquear(&RUTAS) = rutas.to_vec();
        let _ = PostMessageW(h, ARRASTRAR, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn proceso(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m != ARRASTRAR {
            return DefWindowProcW(h, m, wp, lp);
        }
        let rutas = std::mem::take(&mut *bloquear(&RUTAS));
        if rutas.is_empty() {
            return LRESULT(0);
        }
        let captura = GetCapture();
        let principal = if captura.is_invalid() { GetActiveWindow() } else { captura };
        let r = como_archivos(&rutas).and_then(|d| SHDoDragDrop(Some(principal), &d, None, DROPEFFECT_COPY));
        if let Err(e) = r {
            *bloquear(&FALLO) = Some(format!("No se pudo arrastrar: {}", e.message()));
        }
        // Windows se queda con el «soltar botón»; se lo contamos a la ventana para que no crea que sigue
        // pulsado. Si el puntero está fuera lo ignora, así que antes lo «entramos» por una esquina vacía.
        let esquina = LPARAM(2 << 16 | 2);
        let _ = PostMessageW(Some(principal), WM_MOUSEMOVE, WPARAM(0), esquina);
        let _ = PostMessageW(Some(principal), WM_LBUTTONUP, WPARAM(0), esquina);
        LRESULT(0)
    }
}
