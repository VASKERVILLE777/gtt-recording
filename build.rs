//! Mete el icono y el nombre dentro del .exe
fn main() {
    println!("cargo:rerun-if-changed=assets/icono.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icono.ico").set("ProductName", "GTT RECORDING").set("FileDescription", "GTT RECORDING");
    r.compile().expect("no se pudo añadir el icono");
}
