use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    // Without the `ui` feature there is no Qt code to generate.
    if std::env::var_os("CARGO_FEATURE_UI").is_none() {
        return;
    }
    CxxQtBuilder::new_qml_module(QmlModule::new("com.vamora.welcome"))
        .file("src/welcome_bridge.rs")
        .qrc("src/qml/qml.qrc")
        .qrc("src/qml/assets.qrc")
        .build();
}
