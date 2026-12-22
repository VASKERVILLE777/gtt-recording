//! Averigua a qué juego pertenece cada clip: cada segundo se apunta qué programa está delante.
use crate::motor::{Estado, SEG, bloquear};
use crate::sistema::ahora;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};
use windows::core::{HSTRING, PWSTR};

const MEMORIA: usize = 12 * 3600; // apuntes que se conservan: 12 horas

/// Partes de Windows que pueden estar delante un momento y no son ningún juego.
const SISTEMA: [&str; 11] = [
    "explorer", "searchhost", "startmenuexperiencehost", "shellexperiencehost", "shellhost", "lockapp", "textinputhost", "taskmgr",
    "snippingtool", "gamebar", "consent",
];
/// Juegos cuyo programa tiene un nombre poco claro.
const CONOCIDOS: [(&str, &str); 14] = [
    ("robloxplayerbeta", "Roblox"),
    ("valorant-win64-shipping", "VALORANT"),
    ("fortniteclient-win64-shipping", "Fortnite"),
    ("cs2", "Counter-Strike 2"),
    ("gta5", "Grand Theft Auto V"),
    ("gta5_enhanced", "Grand Theft Auto V"),
    ("fivem_gtaprocess", "FiveM"),
    ("league of legends", "League of Legends"),
    ("rocketleague", "Rocket League"),
    ("r5apex", "Apex Legends"),
    ("r5apex_dx12", "Apex Legends"),
    ("rainbowsix", "Rainbow Six Siege"),
    ("minecraft.windows", "Minecraft"),
    ("overwatch", "Overwatch"),
];

pub fn hilo(est: Arc<Estado>) {
    let mut vistos: HashMap<(isize, u32), Option<Arc<str>>> = HashMap::new();
    while !est.salir.load(Relaxed) {
        std::thread::sleep(Duration::from_secs(1));
        if !est.grabando.load(Relaxed) {
            continue;
        }
        // Si solo se graba una ventana, el juego es ese aunque ahora haya otra delante.
        let c = est.config();
        let elegida = if c.ventana.is_empty() { None } else { crate::sistema::ventana(&c.ventana, &c.ventana_exe) };
        let h = elegida.map_or_else(|| unsafe { GetForegroundWindow() }, |v| HWND(v.handle as _));
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            continue;
        }
        if vistos.len() > 200 {
            vistos.clear();
        }
        if let Some(n) = vistos.entry((h.0 as isize, pid)).or_insert_with(|| de_ventana(h, pid).map(Into::into)) {
            let mut j = bloquear(&est.juegos);
            j.push_back((ahora(), n.clone()));
            if j.len() > MEMORIA {
                j.pop_front();
            }
        }
    }
}

/// El juego que más tiempo estuvo delante entre esos dos momentos.
pub fn entre(est: &Estado, ini: i64, fin: i64) -> Option<String> {
    let j = bloquear(&est.juegos);
    // En un clip muy corto puede no haber ningún apunte dentro: vale el último de justo antes.
    mas_visto(j.iter().rev().skip_while(|x| x.0 > fin).take_while(|x| x.0 >= ini - 5 * SEG).map(|x| &x.1))
}

fn mas_visto<'a>(nombres: impl Iterator<Item = &'a Arc<str>>) -> Option<String> {
    let mut veces: HashMap<&str, u32> = HashMap::new();
    for n in nombres {
        *veces.entry(n).or_default() += 1;
    }
    veces.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map(|x| x.0.to_string())
}

fn de_ventana(h: HWND, pid: u32) -> Option<String> {
    let ruta = unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        String::from_utf16_lossy(&b[..n as usize])
    };
    let mut t = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut t) } as usize;
    let exe = Path::new(&ruta).file_stem()?.to_string_lossy().to_string();
    nombre(&exe, &String::from_utf16_lossy(&t[..n]), || producto(&ruta))
}

/// Nombre para enseñar, a partir del programa, el título de su ventana y lo que diga el propio .exe.
fn nombre(exe: &str, titulo: &str, producto: impl FnOnce() -> Option<String>) -> Option<String> {
    let bajo = exe.to_lowercase();
    if SISTEMA.contains(&bajo.as_str()) {
        return None;
    }
    if let Some(c) = CONOCIDOS.iter().find(|c| c.0 == bajo) {
        return Some(c.1.into());
    }
    // Minecraft es un programa de Java, y las aplicaciones de la Tienda comparten el mismo .exe.
    if matches!(bajo.as_str(), "javaw" | "java") && titulo.starts_with("Minecraft") {
        return Some("Minecraft".into());
    }
    if bajo == "applicationframehost" {
        return Some(titulo.trim().to_string()).filter(|t| !t.is_empty());
    }
    let limpio = |p: String| p.chars().filter(|c| !matches!(c, '®' | '™' | '©') && !c.is_control()).collect::<String>().trim().to_string();
    let p = producto().map(limpio).filter(|p| !p.is_empty() && p.chars().count() <= 40 && !p.contains("Operating System"));
    Some(p.unwrap_or_else(|| exe.trim_end_matches("-Win64-Shipping").to_string()))
}

/// «Nombre del producto» de las propiedades del .exe.
fn producto(ruta: &str) -> Option<String> {
    unsafe {
        let r = HSTRING::from(ruta);
        let n = GetFileVersionInfoSizeW(&r, None);
        if n == 0 {
            return None;
        }
        let mut d = vec![0u8; n as usize];
        GetFileVersionInfoW(&r, None, n, d.as_mut_ptr() as _).ok()?;
        let leer = |que: &str| {
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            let ok = VerQueryValueW(d.as_ptr() as _, &HSTRING::from(que), &mut p, &mut n).as_bool() && n > 0 && !p.is_null();
            ok.then_some((p as *const u16, n as usize))
        };
        let (p, bytes) = leer(r"\VarFileInfo\Translation")?;
        if bytes < 4 {
            return None;
        }
        let (idioma, codigo) = (p.read_unaligned(), p.add(1).read_unaligned());
        let (p, n) = leer(&format!(r"\StringFileInfo\{idioma:04x}{codigo:04x}\ProductName"))?;
        let t = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        Some(t.trim_end_matches('\0').to_string())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn nombres() {
        let n = |e: &str, t: &str, p: Option<&str>| nombre(e, t, || p.map(Into::into));
        assert_eq!(n("RobloxPlayerBeta", "Roblox", None).as_deref(), Some("Roblox"));
        assert_eq!(n("javaw", "Minecraft 1.21", Some("OpenJDK")).as_deref(), Some("Minecraft"));
        assert_eq!(n("explorer", "Descargas", None), None);
        assert_eq!(n("eldenring", "", Some("ELDEN RING™")).as_deref(), Some("ELDEN RING"));
        assert_eq!(n("Juego-Win64-Shipping", "", Some(" ")).as_deref(), Some("Juego"));
    }
    #[test]
    fn gana_el_que_mas_tiempo_estuvo() {
        let v: Vec<Arc<str>> = ["Discord", "Roblox", "Roblox"].map(Into::into).into();
        assert_eq!(mas_visto(v.iter()).as_deref(), Some("Roblox"));
        assert_eq!(mas_visto([].iter()), None);
    }
}
