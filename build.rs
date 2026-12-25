use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=LUA_DIR");
    println!("cargo:rerun-if-changed=src/lua.c");
    let mut build = cc::Build::new();
    let prefix = env::var_os("LUA_DIR").map(PathBuf::from).or_else(|| {
        ["/opt/homebrew/opt/lua", "/usr/local/opt/lua"]
            .map(PathBuf::from)
            .into_iter()
            .find(|path| path.join("include").is_dir())
    });
    let mut link = "cargo:rustc-link-lib=lua".to_owned();
    if let Some(path) = prefix {
        build
            .include(path.join("include"))
            .include(path.join("include/lua"));
        println!(
            "cargo:rustc-link-search=native={}",
            path.join("lib").display()
        );
        // On macOS a plain -llua can still select the adjacent dylib.
        let archive = path.join("lib/liblua.a");
        if archive.is_file() {
            link = format!("cargo:rustc-link-arg={}", archive.display());
        }
    } else {
        // Debian and Ubuntu install versioned headers and libraries.
        for version in ["5.5", "5.4"] {
            let dir = PathBuf::from(format!("/usr/include/lua{version}"));
            if dir.join("lua.h").is_file() {
                build.include(dir);
                link = format!("cargo:rustc-link-lib=lua{version}");
                break;
            }
        }
    }
    build.file("src/lua.c").compile("cenacle_native");
    println!("{link}");
}
