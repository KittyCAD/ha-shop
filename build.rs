fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=migrations");
    ha_app_ui::build_app_assets("web")
}
