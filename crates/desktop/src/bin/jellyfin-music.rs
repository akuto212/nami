#![windows_subsystem = "windows"]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    audio_spike::gui::run()
}
