pub mod boot;
pub mod cli;

pub const VERSION: &str = env!("BUILD_VERSION");

#[cfg(feature = "gui")]
pub fn build_ui(application: &gtk4::Application) {
    use gtk4::prelude::*;

    let window = gtk4::ApplicationWindow::new(application);
    window.set_title(Some(&format!("cork {VERSION}")));
    window.set_default_size(350, 70);

    let button = gtk4::Button::with_label("Click me!");
    window.set_child(Some(&button));
    window.present();
}
