//! `openssl-static <folder>`: builds OpenSSL as static libraries in `<folder>/install`, for the
//! macOS of `MACOSX_DEPLOYMENT_TARGET`. Homebrew's own static libraries run only on the macOS
//! they were built on. Does nothing when the same build is there already.

use std::path::PathBuf;
use std::{env, fs, process};

fn main() {
    let Some(out) = env::args_os().nth(1).map(PathBuf::from).filter(|p| p.is_absolute()) else {
        eprintln!("usage: openssl-static <absolute folder>");
        process::exit(2);
    };
    let macos = env::var("MACOSX_DEPLOYMENT_TARGET").expect("MACOSX_DEPLOYMENT_TARGET is set by the caller");
    let wanted = format!("OpenSSL {} for macOS {macos}\n", openssl_src::version());
    let built = out.join("built");
    if fs::read_to_string(&built).is_ok_and(|b| b == wanted) {
        print!("{wanted}");
        return;
    }
    let jobs = std::thread::available_parallelism().map_or(1, usize::from);
    // OpenSSL writes these two folders into the library: not the ones of the Mac that builds it.
    // There are no such modules; what is compiled in is all there is.
    env::set_var(
        "MAKEFLAGS",
        format!("-j{jobs} ENGINESDIR=/usr/local/lib/engines-3 MODULESDIR=/usr/local/lib/ossl-modules"),
    );
    let target = format!("{}-apple-darwin", env::consts::ARCH);
    openssl_src::Build::new()
        .out_dir(&out)
        .target(&target)
        .host(&target)
        // Where macOS keeps its certificates (/etc/ssl/cert.pem): TLS works without Homebrew.
        .openssl_dir("/etc/ssl")
        .build();
    // The sources and objects are not needed again.
    let _ = fs::remove_dir_all(out.join("build"));
    fs::write(&built, &wanted).expect("the folder of the build can be written");
    print!("{wanted}");
}
