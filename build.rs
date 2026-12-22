// Icône et nom affichés par Windows.
fn main() {
    println!("cargo:rerun-if-changed=assets/icone.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icone.ico").set("ProductName", "Medal Rust").set("FileDescription", "Medal Rust");
    r.compile().expect("icône");
}
