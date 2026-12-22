//! fill <GB> <seconds>: holds that much of the graphics card and keeps
//! writing to all of it, like a game (to try the app with a full card).
#[cfg(windows)]
fn main() {
    use std::time::{Duration, Instant};
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(n: *const u8) -> *mut u8;
        fn GetProcAddress(l: *mut u8, n: *const u8) -> *const u8;
    }
    let a: Vec<f64> = std::env::args().skip(1).map(|x| x.parse().unwrap()).collect();
    // SAFETY: signatures from cuda.h
    unsafe {
        let l = LoadLibraryA(c"nvcuda.dll".as_ptr().cast());
        let f = |n: &std::ffi::CStr| GetProcAddress(l, n.as_ptr().cast());
        let init: extern "C" fn(u32) -> i32 = std::mem::transmute(f(c"cuInit"));
        let ctx: extern "C" fn(*mut *mut u8, u32, i32) -> i32 = std::mem::transmute(f(c"cuCtxCreate_v2"));
        let alloc: extern "C" fn(*mut u64, usize) -> i32 = std::mem::transmute(f(c"cuMemAlloc_v2"));
        let set: extern "C" fn(u64, u8, usize) -> i32 = std::mem::transmute(f(c"cuMemsetD8_v2"));
        let sync: extern "C" fn() -> i32 = std::mem::transmute(f(c"cuCtxSynchronize"));
        let mut c = std::ptr::null_mut();
        assert_eq!((init(0), ctx(&mut c, 0, 0)), (0, 0));
        const PART: usize = 256 << 20;
        let mut parts = Vec::new();
        for _ in 0..(a[0] * 4.0) as usize {
            let mut p = 0;
            assert_eq!(alloc(&mut p, PART), 0, "card full");
            parts.push(p);
        }
        println!("holding {} GB", parts.len() as f64 / 4.0);
        let t = Instant::now();
        let mut i = 0u8;
        while t.elapsed() < Duration::from_secs_f64(a[1]) {
            // sixty times a second, like the frames of a game
            let f = Instant::now();
            i = i.wrapping_add(1);
            parts.iter().for_each(|p| assert_eq!(set(*p, i, PART), 0));
            sync();
            std::thread::sleep(Duration::from_millis(16).saturating_sub(f.elapsed()));
        }
    }
}
#[cfg(not(windows))]
fn main() {}
