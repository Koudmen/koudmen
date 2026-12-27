//! Windows : embarque l'icône dans `koudmen.exe`. Explorateur, barre des tâches et raccourcis
//! lisent celle de l'exécutable, et GPUI charge la ressource n° 1 pour la fenêtre.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/windows/koudmen.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("../../assets/windows/koudmen.ico", "1");
        res.set("ProductName", "Koudmen");
        res.set("FileDescription", "Koudmen");
        if let Err(e) = res.compile() {
            panic!("icône de koudmen.exe : {e}");
        }
    }
}
