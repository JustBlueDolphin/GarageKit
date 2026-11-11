//! Resource-level issue tally: `cargo run --release --example res_issues -- <folder>`
fn main() {
    let root = std::env::args().nth(1).expect("root");
    let all = garagekit_meta::resource::load_all(std::path::Path::new(&root));
    let mut n = 0;
    for r in &all {
        for i in garagekit_meta::checks::resource_issues(r) {
            n += 1;
            if n <= 25 { println!("{:?} {}", i.level, i.text.chars().take(200).collect::<String>()); }
        }
    }
    println!("{n} resource issues over {} resources", all.len());
}
