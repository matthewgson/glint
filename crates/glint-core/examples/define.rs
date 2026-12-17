//! Look a word up in the Mac's dictionaries, as Glint formats it:
//! `cargo run -p glint-core --example define -- liquidity`
use glint_core::dictionary::{self, Sty};

fn main() {
    let word = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let t = std::time::Instant::now();
    let entries = dictionary::lookup(&word, 3);
    let took = t.elapsed();
    for e in &entries {
        println!("\n=== {} ({})", e.dictionary, dictionary::gist(e));
        for line in dictionary::format(e) {
            let text: String = line
                .spans
                .iter()
                .map(|(s, st)| match st {
                    Sty::Headword | Sty::Section | Sty::PartOfSpeech => format!("\x1b[1m{s}\x1b[0m"),
                    Sty::Example | Sty::Pronunciation | Sty::Label => format!("\x1b[2m{s}\x1b[0m"),
                    Sty::SenseNumber => format!("\x1b[33m{s}\x1b[0m"),
                    Sty::Body => s.clone(),
                })
                .collect();
            println!("{}{text}", "  ".repeat(line.indent as usize));
        }
    }
    println!("\n{} entries in {took:?}", entries.len());
}
