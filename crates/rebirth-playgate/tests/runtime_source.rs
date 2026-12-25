#[test]
fn internal_refuses_unknown_image_before_mapping_or_cache() {
    let src = include_str!("../../../apps/larp/src/run.rs");
    let body = src.split("pub fn run(").nth(1).unwrap();
    let refuse = body
        .find("Unknown title build refused by internal playtest")
        .expect("pinned-title gate");
    assert!(refuse < body.find("larp_loader::prepare(").unwrap());
    assert!(refuse < body.find("cfg.cache_subdir(").unwrap());
}
