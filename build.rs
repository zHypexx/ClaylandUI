// Collega le risorse Windows (icona, manifest, versione) già pronte in res/resources.o.
// Per rigenerarle: python tools/make_res.py
// Include anche l'effetto voce (apo/ → clay_voice.dll), se è già stato compilato: build.cmd lo
// compila prima del programma. Senza DLL il programma funziona lo stesso, senza cambia-voce.
use std::path::PathBuf;

fn main() {
    let obj = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("res").join("resources.o");
    println!("cargo:rerun-if-changed={}", obj.display());
    if obj.exists() {
        println!("cargo:rustc-link-arg-bins={}", obj.display());
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=CLAY_VOICE_DLL");
    // OUT_DIR = <target>/release/build/<pacchetto>[/<hash>]/out: la DLL è in <target>/release
    let release = out.ancestors().find(|d| d.file_name().is_some_and(|n| n == "build")).and_then(|b| b.parent());
    let dll = std::env::var_os("CLAY_VOICE_DLL").map(PathBuf::from).or_else(|| release.map(|d| d.join("clay_voice.dll")));
    let bytes = dll.as_ref().and_then(|p| {
        println!("cargo:rerun-if-changed={}", p.display());
        std::fs::read(p).ok()
    });
    if bytes.is_none() {
        println!("cargo:warning=clay_voice.dll non trovata: compilo senza cambia-voce");
    }
    std::fs::write(out.join("clay_voice.dll"), bytes.unwrap_or_default()).unwrap();
}
