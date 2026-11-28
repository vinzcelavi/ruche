//! The embedded fonts are known to the real macOS text system once registered.
//! Runs without the test harness: GPUI wants the main thread.

use gpui::Application;

fn main() {
    Application::headless().run(|cx| {
        ruche::fonts::register(cx).expect("fonts register");
        let names = cx.text_system().all_font_names();
        for family in ["Lilex", "IBM Plex Sans"] {
            if !names.iter().any(|name| name == family) {
                eprintln!("font family missing after registration: {family}");
                std::process::exit(1);
            }
        }
        println!("test embedded_fonts_are_registered ... ok");
        std::process::exit(0);
    });
}
