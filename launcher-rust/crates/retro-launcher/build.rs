fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico");
        res.set("ProductName", "Retro Launcher");
        res.set("FileDescription", "Retro Launcher");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icône de l'exécutable non intégrée : {e}");
        }
    }
}
