#![windows_subsystem = "windows"]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    nami::gui::run()
}
