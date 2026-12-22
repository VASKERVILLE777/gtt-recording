//! Utilidades de Windows: reloj, carpetas, monitores y micrófonos.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{BOOL, BSTR, HSTRING, Result};

/// Reloj común de vídeo y audio, en unidades de 100 ns.
pub fn ahora() -> i64 {
    static F: OnceLock<i64> = OnceLock::new();
    unsafe {
        let f = *F.get_or_init(|| {
            let mut f = 0;
            let _ = QueryPerformanceFrequency(&mut f);
            f.max(1)
        });
        let mut c = 0;
        let _ = QueryPerformanceCounter(&mut c);
        (c as i128 * 10_000_000 / f as i128) as i64
    }
}

pub fn iniciar_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

pub fn carpeta_videos() -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let s = p.to_string();
            CoTaskMemFree(Some(p.0 as _));
            if let Ok(s) = s {
                return s.into();
            }
        }
    }
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Videos")
}

/// Bytes libres en el disco de esa carpeta.
pub fn espacio_libre(carpeta: &Path) -> Option<u64> {
    let mut n = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(carpeta.as_os_str()), Some(&mut n), None, None).ok()? };
    Some(n)
}

/// «2026-12-10 13-45-07», apto para nombres de archivo.
pub fn fecha_hora() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[derive(Clone)]
pub struct Monitor {
    pub id: String,
    pub handle: isize,
    pub rect: RECT,
    pub principal: bool,
}
impl Monitor {
    pub fn texto(&self) -> String {
        let (w, h) = (self.rect.right - self.rect.left, self.rect.bottom - self.rect.top);
        let n = self.id.trim_start_matches(r"\\.\DISPLAY");
        format!("Pantalla {n} · {w}×{h}{}", if self.principal { " (principal)" } else { "" })
    }
}

pub fn monitores() -> Vec<Monitor> {
    unsafe extern "system" fn cb(h: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(l.0 as *mut Vec<Monitor>);
            let mut i = MONITORINFOEXW::default();
            i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(h, &mut i as *mut _ as *mut MONITORINFO).as_bool() {
                let fin = i.szDevice.iter().position(|c| *c == 0).unwrap_or(i.szDevice.len());
                v.push(Monitor {
                    id: String::from_utf16_lossy(&i.szDevice[..fin]),
                    handle: h.0 as isize,
                    rect: i.monitorInfo.rcMonitor,
                    principal: i.monitorInfo.dwFlags & 1 != 0,
                });
            }
        }
        true.into()
    }
    let mut v: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

pub fn monitor(id: &str) -> Option<Monitor> {
    let v = monitores();
    v.iter().find(|m| m.id == id).or_else(|| v.iter().find(|m| m.principal)).or(v.first()).cloned()
}

/// Resolución real (en píxeles físicos, sin la escala de Windows) del monitor `id`, p. ej. «\\.\DISPLAY1».
pub fn resolucion(id: &str) -> Option<(u32, u32)> {
    let mut m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(&HSTRING::from(id), ENUM_CURRENT_SETTINGS, &mut m) }
        .as_bool()
        .then_some((m.dmPelsWidth, m.dmPelsHeight))
}

pub struct Microfono {
    pub id: String,
    pub nombre: String,
}

pub fn id_dispositivo(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p = d.GetId()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        Ok(s)
    }
}

pub fn microfonos() -> Vec<Microfono> {
    fn leer() -> Result<Vec<Microfono>> {
        unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let c = e.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let mut v = Vec::new();
            for i in 0..c.GetCount()? {
                let d = c.Item(i)?;
                let pv = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
                let nombre = BSTR::try_from(&pv).map(|b| b.to_string()).unwrap_or_default();
                v.push(Microfono { id: id_dispositivo(&d)?, nombre });
            }
            Ok(v)
        }
    }
    leer().unwrap_or_default()
}

/// Prefiere un micrófono físico a uno virtual, para que la voz llegue sin procesar.
pub fn mic_recomendado() -> String {
    const VIRTUALES: [&str; 5] = ["voicemod", "cable", "virtual", "camo", "stereo mix"];
    microfonos()
        .into_iter()
        .find(|m| {
            let n = m.nombre.to_lowercase();
            !VIRTUALES.iter().any(|v| n.contains(v))
        })
        .map(|m| m.id)
        .unwrap_or_default()
}

/// Una ventana abierta en el escritorio que se puede grabar.
#[derive(Clone)]
pub struct VentanaAbierta {
    pub handle: isize,
    pub titulo: String,
    pub exe: String, // p. ej. «RobloxPlayerBeta.exe»: sirve para encontrarla si cambia el título
}
impl VentanaAbierta {
    pub fn texto(&self) -> String {
        let t: String = if self.titulo.chars().count() > 48 {
            self.titulo.chars().take(47).chain(['…']).collect()
        } else {
            self.titulo.clone()
        };
        if self.exe.is_empty() { t } else { format!("{t} · {}", self.exe) }
    }
}

/// Ventanas visibles del escritorio, como las que salen en Alt + Tab (sin la de este programa).
pub fn ventanas() -> Vec<VentanaAbierta> {
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::PWSTR;

    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(l.0 as *mut Vec<VentanaAbierta>);
            if !IsWindowVisible(h).as_bool() || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
                return true.into();
            }
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 != 0 {
                return true.into();
            }
            // Las ventanas «ocultas» por Windows (otras aplicaciones de la tienda, otros escritorios).
            let mut oculta = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut oculta as *mut _ as _, 4);
            if oculta != 0 {
                return true.into();
            }
            let mut t = [0u16; 512];
            let n = GetWindowTextW(h, &mut t) as usize;
            if n == 0 {
                return true.into();
            }
            let titulo = String::from_utf16_lossy(&t[..n]);
            if titulo == "Program Manager" {
                return true.into();
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == GetCurrentProcessId() {
                return true.into();
            }
            let mut exe = String::new();
            if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut b = [0u16; 1024];
                let mut len = b.len() as u32;
                if QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut len).is_ok() {
                    let ruta = String::from_utf16_lossy(&b[..len as usize]);
                    exe = ruta.rsplit('\\').next().unwrap_or_default().to_string();
                }
                let _ = CloseHandle(p);
            }
            v.push(VentanaAbierta { handle: h.0 as isize, titulo, exe });
        }
        true.into()
    }
    let mut v: Vec<VentanaAbierta> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// Busca la ventana elegida: primero por el título exacto y, si cambió, por el programa.
pub fn ventana(titulo: &str, exe: &str) -> Option<VentanaAbierta> {
    let v = ventanas();
    v.iter().find(|x| x.titulo == titulo).or_else(|| v.iter().find(|x| !exe.is_empty() && x.exe == exe)).cloned()
}

/// ¿Sigue abierta esa ventana?
pub fn existe_ventana(handle: isize) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(windows::Win32::Foundation::HWND(handle as _))).as_bool() }
}

/// Hace que el programa se abra (o no) al iniciar sesión en Windows, junto al reloj.
pub fn iniciar_con_windows(si: bool) -> std::result::Result<(), String> {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    use windows::core::w;
    let (clave, nombre) = (w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), w!("GTT RECORDING"));
    let r = if si {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let orden: Vec<u16> = format!("\"{}\" --bandeja\0", exe.display()).encode_utf16().collect();
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, clave, nombre, REG_SZ.0, Some(orden.as_ptr() as _), orden.len() as u32 * 2) }
    } else {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, clave, nombre) } {
            ERROR_FILE_NOT_FOUND => return Ok(()),
            r => r,
        }
    };
    r.ok().map_err(|e| e.message())
}

/// Zona útil de la pantalla principal (sin la barra de tareas), en píxeles, y su escala (1.0 = 100 %).
pub fn zona_util() -> Option<(RECT, f32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(m, &mut i).as_bool() {
            return None;
        }
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        Some((i.rcWork, x as f32 / 96.0))
    }
}
