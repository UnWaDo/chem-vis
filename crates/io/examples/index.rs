//! Indexes a folder and prints its data sets, with the time it took: `cargo run --release
//! --example index -- <folder>`.

fn main() {
    let folder = std::env::args().nth(1).expect("a folder");
    let source = molviz_vfs::LocalDir::new(&folder);
    let mut cache = molviz_io::project::IndexCache::new();
    for pass in ["first", "cached"] {
        let start = std::time::Instant::now();
        let files = molviz_io::project::scan(&source, &mut cache).expect("listing");
        let sets = molviz_io::project::group(&files);
        println!(
            "{pass}: {} files, {} data sets in {:?}",
            files.len(),
            sets.len(),
            start.elapsed()
        );
        if pass == "first" {
            for set in sets.iter().take(12) {
                println!("  {:?} {} + {:?}", set.format, set.main, set.members);
            }
        }
    }
}
