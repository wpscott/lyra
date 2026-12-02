//! Decrypt a QRC payload, for checking the algorithm against a captured sample.
//!
//! ```text
//! qrc-probe <hex-file>      print the decrypted document
//! qrc-probe <hex-file> -q   print the parsed lines instead
//! ```

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: qrc-probe <hex-file> [-q]");
        std::process::exit(2);
    };
    let hex = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("cannot read {path}: {error}");
            std::process::exit(1);
        }
    };
    let is_krc = args.iter().any(|a| a == "--krc");
    let decrypted = if is_krc {
        lyra_parse::krc::decrypt(&hex)
    } else {
        lyra_parse::qrc::decrypt(&hex)
    };
    let text = match decrypted {
        Ok(text) => text,
        Err(message) => {
            eprintln!("decrypt failed: {message}");
            std::process::exit(1);
        }
    };

    if args.iter().any(|a| a == "-q") {
        let parsed = if is_krc {
            lyra_parse::krc::parse_with(&text, lyra_parse::ParseOptions::default())
        } else {
            lyra_parse::qrc::parse_with(&text, lyra_parse::ParseOptions::default())
        };
        match parsed {
            Ok(lyrics) => {
                println!("{} lines, sync={:?}", lyrics.lines.len(), lyrics.sync);
                for line in lyrics.lines.iter().take(5) {
                    println!(
                        "  {:>7}ms {:>3} syllables  {}",
                        line.start_ms,
                        line.syllables.len(),
                        line.text
                    );
                }
            }
            Err(error) => {
                eprintln!("parse failed: {error}");
                std::process::exit(1);
            }
        }
    } else {
        print!("{text}");
    }
}
