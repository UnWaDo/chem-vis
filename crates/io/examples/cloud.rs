//! Opens a Nextcloud public link as a project: lists it, finds the formats, groups the data sets
//! and reads the first one, with the cache in the given folder.
//!
//! cargo run --release -p molviz-io --example cloud -- <link> <cache folder>

use std::time::Instant;

use molviz_io::project::{self, IndexCache};
use molviz_vfs::{Remote, Vfs, WebDav};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let link = args.next().ok_or("give a link")?;
    let cache = args.next().ok_or("give a cache folder")?;
    let remote =
        Remote::from_share_link(&link, "").unwrap_or_else(|| Remote::folder(&link, "", ""));
    let start = Instant::now();
    let source = WebDav::connect(remote, Some(cache.into()))?;
    println!(
        "listed {} files in {:?}{}",
        source.list()?.len(),
        start.elapsed(),
        if source.is_offline() {
            " (offline)"
        } else {
            ""
        }
    );
    let start = Instant::now();
    let files = project::scan(&source, &mut IndexCache::new())?;
    println!("formats of {} files in {:?}", files.len(), start.elapsed());
    for (entry, format) in &files {
        println!("  {} {} {:?}", entry.path, entry.size, format);
    }
    let datasets = project::group(&files);
    for dataset in &datasets {
        println!(
            "data set {} ({:?}): {:?}",
            dataset.name, dataset.format, dataset.members
        );
    }
    let first = datasets.first().ok_or("no data sets")?;
    let start = Instant::now();
    let result = molviz_io::open_with_neighbors(&source, &first.main)?;
    println!(
        "opened {} in {:?}: {} atoms, {} sections",
        first.main,
        start.elapsed(),
        result.topology.elements.len(),
        result.sections.len()
    );
    Ok(())
}
