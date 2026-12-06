use std::path::Path;
use std::sync::atomic::AtomicBool;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let start = std::time::Instant::now();
    let records = retro_core::extract::extract_7z(Path::new(&args[1]), Path::new(&args[2]), "", &|_| false, &AtomicBool::new(false), &mut |_, _| {}).expect("extract");
    let mut tops: std::collections::BTreeMap<String, (usize, u64)> = Default::default();
    for r in &records {
        let top = r.path.split('/').next().unwrap().to_string();
        let e = tops.entry(top).or_default();
        e.0 += 1;
        e.1 += r.size;
    }
    println!("{} fichiers en {:?}", records.len(), start.elapsed());
    for (k, v) in tops.iter().take(40) { println!("  {k}: {} fichiers, {} Mo", v.0, v.1 / 1_048_576); }
}
