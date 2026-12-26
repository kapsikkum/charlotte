fn main() {
    // Slint picks a widget style per operating system by default. Pinning one
    // keeps scroll bars the same everywhere, and dark whatever the system uses.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".to_owned());
    slint_build::compile_with_config("ui/main.slint", config).expect("compile ui/main.slint");
}
