use anyhow::{Result, bail};
use std::{env, path::Path};

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, name] if cmd == "new" => motif_dev::scaffold(name)?,
        [cmd, dir] if cmd == "inspect" => println!(
            "{}",
            serde_json::to_string_pretty(&motif_dev::inspect(Path::new(dir))?)?
        ),
        [cmd, dir, flag, out] if cmd == "pack" && flag == "--out" => println!(
            "sha256 {}",
            motif_dev::pack(Path::new(dir), Path::new(out))?
        ),
        [cmd, dir] if cmd == "test" => {
            motif_dev::conformance(Path::new(dir))?;
            println!(
                "PASS manifest, imports, bounded reads, determinism, expected records, malformed and truncated inputs"
            );
        }
        _ => bail!(
            "usage: motif-dev new <name> | inspect <dir> | pack <dir> --out <archive> | test <dir>"
        ),
    }
    Ok(())
}
