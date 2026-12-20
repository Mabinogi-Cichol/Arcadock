fn main() {
    let _ = std::fs::create_dir_all("../web/dist");
    println!("cargo:rerun-if-changed=../web/dist");
    let _ = std::fs::create_dir_all("../plugins");
    println!("cargo:rerun-if-changed=../plugins");
}
