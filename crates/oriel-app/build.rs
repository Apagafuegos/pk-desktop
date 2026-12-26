//! Puts the icon and the name into the program for Windows.

// How a build script talks to Cargo.
#![allow(clippy::print_stdout)]

fn main() -> std::io::Result<()> {
    println!("cargo::rerun-if-changed=../../packaging/windows/oriel.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("../../packaging/windows/oriel.ico")
        .set("ProductName", "Oriel")
        .set("FileDescription", "Oriel")
        .compile()?;
    Ok(())
}
