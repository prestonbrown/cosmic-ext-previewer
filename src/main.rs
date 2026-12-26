#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout))]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    cosmic_ext_previewer::main()
}
