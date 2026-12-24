use std::env;
use std::path::PathBuf;

fn main() {
    let mut build = cc::Build::new();
    let mut links = Vec::new();
    for (package, library, key) in [
        ("libyaml", "yaml", "LIBYAML_DIR"),
        ("lua", "lua", "LUA_DIR"),
    ] {
        println!("cargo:rerun-if-env-changed={key}");
        let prefix = env::var_os(key).map(PathBuf::from).or_else(|| {
            ["/opt/homebrew/opt", "/usr/local/opt"]
                .map(|dir| PathBuf::from(dir).join(package))
                .into_iter()
                .find(|path| path.join("include").is_dir())
        });
        let mut name = library.to_owned();
        if let Some(path) = prefix {
            build.include(path.join("include"));
            if package == "lua" {
                build.include(path.join("include/lua"));
            }
            println!(
                "cargo:rustc-link-search=native={}",
                path.join("lib").display()
            );
            let archive = path.join(format!("lib/lib{library}.a"));
            if archive.is_file() {
                links.push(format!("cargo:rustc-link-arg={}", archive.display()));
                continue;
            }
        } else if package == "lua" {
            // Debian and Ubuntu install versioned headers and libraries.
            for version in ["5.5", "5.4"] {
                let dir = PathBuf::from(format!("/usr/include/lua{version}"));
                if dir.join("lua.h").is_file() {
                    build.include(dir);
                    name = format!("lua{version}");
                    break;
                }
            }
        }
        links.push(format!("cargo:rustc-link-lib={name}"));
    }
    for file in ["src/yaml.c", "src/lua.c"] {
        println!("cargo:rerun-if-changed={file}");
        build.file(file);
    }
    build.compile("cenacle_native");
    for link in links {
        println!("{link}");
    }
}
