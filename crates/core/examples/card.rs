fn main() {
    let t = std::time::Instant::now();
    println!("{:?} in {:?}", meetingai_core::card::memory(), t.elapsed());
}
