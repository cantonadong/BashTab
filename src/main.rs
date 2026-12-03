#![windows_subsystem = "windows"]

mod dialogs;
mod favorites;
mod terminal;
mod ui;

fn main() {
    if let Err(error) = ui::run() {
        ui::error(std::ptr::null_mut(), &error.to_string());
    }
}
