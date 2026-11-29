// Stops release builds on Windows opening a console window beside the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    mosspit_lib::run()
}
