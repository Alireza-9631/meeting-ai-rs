//! transcribe.cpp does not say which NVIDIA libraries its graphics card
//! build needs on Windows: named here.

fn main() {
    println!("cargo:rerun-if-env-changed=CUDA_PATH");
    if std::env::var_os("CARGO_FEATURE_CUDA").is_none() || std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let cuda = std::env::var("CUDA_PATH").expect("CUDA_PATH: install the CUDA toolkit");
    println!("cargo:rustc-link-search=native={}", std::path::Path::new(&cuda).join("lib").join("x64").display());
    for lib in ["cudart_static", "cuda", "cublas", "cublasLt"] {
        println!("cargo:rustc-link-arg-bins={lib}.lib");
    }
}
