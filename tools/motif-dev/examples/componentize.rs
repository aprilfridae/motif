use std::{env, fs};
fn main() -> anyhow::Result<()> {
    let mut args = env::args_os().skip(1);
    let module = fs::read(args.next().expect("expected core wasm path"))?;
    let component = wit_component::ComponentEncoder::default()
        .module(&module)?
        .validate(true)
        .encode()?;
    fs::write(args.next().expect("expected output path"), component)?;
    Ok(())
}
