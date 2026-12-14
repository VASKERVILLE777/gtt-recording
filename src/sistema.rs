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
