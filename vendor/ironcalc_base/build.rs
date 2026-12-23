// PureOffice: INFO("release") gives the engine's own version. Upstream asks git
// for the tag, which in a vendored copy is this repository's, and watches
// `.git/HEAD`, which isn't there: cargo then rebuilt the engine, and all that
// uses it, on every run.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-env=GIT_VERSION=v{}", env!("CARGO_PKG_VERSION"));
}
