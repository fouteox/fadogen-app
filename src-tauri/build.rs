fn main() {
    println!("cargo:rerun-if-changed=migrations");
    // The Ansible bundle is embedded via `include_dir!`, which doesn't track its
    // files on stable; rebuild when any playbook/role changes.
    println!("cargo:rerun-if-changed=ansible");
    tauri_build::build()
}
