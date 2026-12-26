//! Checks a downloaded release's proof of origin: `check <marfa|plugins> <version> <proof> <file the proof names>`.
//! Exits 1 when the proof is refused, and 2 when it could not be judged at all.

use std::path::Path;
use std::process::ExitCode;

use marfa_proof::{MARFA_RELEASES, PLUGINS_RELEASES};
use sha2::{Digest, Sha256};

fn main() -> ExitCode {
    let given: Vec<String> = std::env::args().skip(1).collect();
    match checked(&given) {
        Ok(Ok(files)) => {
            println!("The proof holds, and names {files} files.");
            ExitCode::SUCCESS
        }
        Ok(Err(refused)) => {
            println!("{refused}");
            ExitCode::from(1)
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::from(2)
        }
    }
}

fn checked(given: &[String]) -> Result<Result<usize, marfa_proof::Refused>, String> {
    let [source, version, proof, file] = given else {
        return Err("usage: check <marfa|plugins> <version> <proof> <file>".to_string());
    };
    let signer = match source.as_str() {
        "marfa" => &MARFA_RELEASES,
        "plugins" => &PLUGINS_RELEASES,
        other => return Err(format!("{other} is not marfa or plugins")),
    };
    let read = |path: &str| {
        std::fs::read(path).map_err(|error| format!("{path} could not be read: {error}"))
    };
    let name = Path::new(file)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{file} names no file"))?;
    let sha256 = hex::encode(Sha256::digest(read(file)?));
    let proven = marfa_proof::check(&read(proof)?, signer, version, name, &sha256);
    Ok(proven.map(|files| files.len()))
}
