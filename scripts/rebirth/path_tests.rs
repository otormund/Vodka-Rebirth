#[path = "../../crates/larp-core/src/rebirth.rs"]
mod rebirth;
use std::{fs, path::PathBuf};
fn fixture(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rebirth-policy-{}-{name}", std::process::id()));
    fs::create_dir(&root).unwrap();
    root
}
#[test]
fn old_installation_never_selected() {
    let tmp = fixture("legacy");
    let old = tmp.join("VODKA");
    fs::create_dir_all(old.join("data")).unwrap();
    fs::write(old.join("vodka.exe"), b"legacy").unwrap();
    fs::write(old.join("data").join("save"), b"unchanged").unwrap();
    let root = tmp.join(rebirth::ID);
    assert!(rebirth::runner(&root).unwrap().is_none());
    assert_eq!(
        rebirth::state_path(&root, "data", None).unwrap(),
        root.join("data")
    );
    assert!(rebirth::state_path(&root, "data", Some(&old.join("data"))).is_err());
    assert_eq!(fs::read(old.join("data/save")).unwrap(), b"unchanged");
    assert!(!root.exists());
    fs::remove_dir_all(tmp).unwrap();
}
#[test]
fn permits_exact_root_but_not_cache_as_data_or_traversal() {
    let tmp = fixture("paths");
    let root = tmp.join(rebirth::ID);
    let data = root.join("data");
    assert!(rebirth::state_path(&root, "data", Some(&data)).is_ok());
    assert!(rebirth::state_path(&root, "data", Some(&root.join("cache"))).is_err());
    assert!(rebirth::state_path(&root, "data", Some(&root.join("old/../data"))).is_err());
    fs::create_dir_all(root.join("install")).unwrap();
    let runner = root.join("install/vodka.exe");
    fs::write(&runner, b"fixture").unwrap();
    assert_eq!(rebirth::runner(&root).unwrap(), Some(runner));
    fs::remove_dir_all(tmp).unwrap();
}
