#[cfg(feature = "native")]
include!("build_native.rs");
#[cfg(not(feature = "native"))]
fn main() { println!("cargo:rerun-if-changed=midi/"); }
