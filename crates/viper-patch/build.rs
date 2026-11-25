// Embeds the example trainer mod when it has been built (build.sh does that first), so
// `viper-patch <exe> -o <out>` works without `--mod`. Point VIPER_DEFAULT_MOD at another DLL to
// embed that instead.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let path = std::env::var("VIPER_DEFAULT_MOD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/trainer/target/x86_64-pc-windows-msvc/release/viper_trainer.dll"));
    println!("cargo::rerun-if-env-changed=VIPER_DEFAULT_MOD");
    println!("cargo::rerun-if-changed={}", path.display());
    println!("cargo::rustc-check-cfg=cfg(viper_default_mod)");
    if path.exists() {
        println!("cargo::rustc-cfg=viper_default_mod");
        println!("cargo::rustc-env=VIPER_DEFAULT_MOD_PATH={}", path.canonicalize().unwrap().display());
    }
}
