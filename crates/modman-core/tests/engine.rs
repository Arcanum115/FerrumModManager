use modman_core::channel::InstallStatus;
use modman_core::ops::{self, Step};
use modman_core::pack::{self, Compression, PackMeta};
use modman_core::{Channel, Progress, package, util};
use std::fs;
use std::io::Write;
use std::path::Path;

fn write(p: &Path, s: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

fn make_zip(path: &Path, files: &[(&str, &str)]) {
    let mut z = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (n, c) in files {
        z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(c.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

struct Env {
    _tmp: tempfile::TempDir,
    target: std::path::PathBuf,
    ch: Channel,
}

fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("Game");
    write(&target.join("data/a.txt"), "orig A");
    write(&target.join("data/keep.txt"), "keep");
    let ch = Channel::create(&tmp.path().join("Hub/Main"), "Main", &target).unwrap();
    let lib = ch.library_dir();
    write(&lib.join("ModA_v1.0/data/a.txt"), "A1");
    write(&lib.join("ModA_v1.0/data/new.txt"), "newA");
    make_zip(&lib.join("ModB_v2.zip"), &[("ModB_v2/data/a.txt", "B"), ("ModB_v2/other/b.txt", "B2")]);
    write(&lib.join("ModC/c.txt"), "C");
    write(&lib.join("ModC.dep"), "ModA_v1.0\n");
    let mut ch = Channel::open(&ch.dir).unwrap();
    ch.refresh().unwrap();
    Env { _tmp: tmp, target, ch }
}

fn run(ch: &mut Channel, plan: &ops::Plan) {
    let r = ops::execute(ch, plan, &Progress::new());
    assert!(r.failed.is_none(), "{:?}", r.failed);
}

#[test]
fn stacking_restack_and_restore() {
    let mut e = setup();
    let t = e.target.clone();
    assert_eq!(e.ch.packages.len(), 3);
    let b = e.ch.package("ModB_v2").unwrap();
    assert_eq!(b.root_prefix, "ModB_v2/");

    let p = ops::plan_install(&e.ch, &["ModA_v1.0".into(), "ModB_v2".into()]);
    assert_eq!(p.overlaps.len(), 1, "B overlaps A");
    run(&mut e.ch, &p);
    assert_eq!(read(&t.join("data/a.txt")), "B");
    assert_eq!(read(&t.join("data/new.txt")), "newA");
    assert_eq!(read(&t.join("other/b.txt")), "B2");

    // Uninstalling A (underneath B) must take B off and put it back.
    let p = ops::plan_uninstall(&e.ch, &["ModA_v1.0".into()]);
    assert_eq!(p.restacked, vec!["ModB_v2".to_string()]);
    assert_eq!(p.steps, vec![Step::Uninstall("ModB_v2".into()), Step::Uninstall("ModA_v1.0".into()), Step::Install("ModB_v2".into(), false)]);
    run(&mut e.ch, &p);
    assert_eq!(read(&t.join("data/a.txt")), "B");
    assert!(!t.join("data/new.txt").exists());
    assert!(e.ch.is_installed("ModB_v2") && !e.ch.is_installed("ModA_v1.0"));

    let p = ops::plan_uninstall(&e.ch, &["ModB_v2".into()]);
    run(&mut e.ch, &p);
    assert_eq!(read(&t.join("data/a.txt")), "orig A");
    assert_eq!(read(&t.join("data/keep.txt")), "keep");
    assert!(!t.join("other").exists(), "created folder removed");
    assert!(e.ch.installed.is_empty());
    assert_eq!(fs::read_dir(e.ch.backup_dir()).unwrap().count(), 0, "backup store empty");
}

#[test]
fn dependencies_install_first() {
    let e = setup();
    let p = ops::plan_install(&e.ch, &["ModC".into()]);
    assert_eq!(p.steps, vec![Step::Install("ModA_v1.0".into(), true), Step::Install("ModC".into(), false)]);
    assert_eq!(p.extra_installs, vec!["ModA_v1.0".to_string()]);
}

#[test]
fn dependents_are_removed() {
    let mut e = setup();
    { let p = ops::plan_install(&e.ch, &["ModC".into()]); run(&mut e.ch, &p); }
    let p = ops::plan_uninstall(&e.ch, &["ModA_v1.0".into()]);
    assert_eq!(p.extra_uninstalls, vec!["ModC".to_string()]);
    run(&mut e.ch, &p);
    assert!(e.ch.installed.is_empty());
}

#[test]
fn crash_during_install_is_rolled_back() {
    let mut e = setup();
    { let p = ops::plan_install(&e.ch, &["ModA_v1.0".into()]); run(&mut e.ch, &p); }
    // Pretend the program died mid-install.
    let mf = e.ch.store_dir("ModA_v1.0").join("manifest.json");
    let mut m: modman_core::InstallManifest = util::read_json(&mf).unwrap();
    m.status = InstallStatus::Installing;
    util::write_json_atomic(&mf, &m).unwrap();
    e.ch.refresh_installed().unwrap();
    let done = ops::recover(&mut e.ch, &Progress::new()).unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(read(&e.target.join("data/a.txt")), "orig A");
    assert!(!e.target.join("data/new.txt").exists());
    assert!(e.ch.installed.is_empty());
}

#[test]
fn game_update_is_not_reverted() {
    let mut e = setup();
    { let p = ops::plan_install(&e.ch, &["ModA_v1.0".into()]); run(&mut e.ch, &p); }
    std::thread::sleep(std::time::Duration::from_millis(50));
    write(&e.target.join("data/a.txt"), "patched by game update");
    let p = ops::plan_uninstall(&e.ch, &["ModA_v1.0".into()]); let r = ops::execute(&mut e.ch, &p, &Progress::new());
    assert!(r.failed.is_none());
    assert_eq!(r.kept_changed, vec!["data/a.txt".to_string()]);
    assert_eq!(read(&e.target.join("data/a.txt")), "patched by game update");
    assert!(!e.target.join("data/new.txt").exists());
}

#[test]
fn verify_detects_changes() {
    let mut e = setup();
    { let p = ops::plan_install(&e.ch, &["ModA_v1.0".into()]); run(&mut e.ch, &p); }
    assert!(modman_core::deploy::verify(&e.ch, false, &Progress::new()).is_empty());
    fs::remove_file(e.target.join("data/new.txt")).unwrap();
    let v = modman_core::deploy::verify(&e.ch, false, &Progress::new());
    assert_eq!(v.len(), 1);
}

#[test]
fn presets_switch_sets() {
    let mut e = setup();
    { let p = ops::plan_install(&e.ch, &["ModB_v2".into()]); run(&mut e.ch, &p); }
    let p = ops::plan_preset(&e.ch, &["ModC".into()]);
    run(&mut e.ch, &p);
    let mut ids: Vec<_> = e.ch.installed.iter().map(|m| m.identity.clone()).collect();
    ids.sort();
    assert_eq!(ids, vec!["ModA_v1.0".to_string(), "ModC".to_string()]);
}

#[test]
fn pack_roundtrip() {
    let e = setup();
    let src = e.ch.library_dir().join("ModA_v1.0");
    let out = e.ch.dir.join("out/ModA_v1.1.zip");
    let meta = PackMeta {
        identity: "ModA_v1.1".into(),
        description: "Hello & <world>".into(),
        category: "Textures".into(),
        dependencies: vec!["Base_v1".into()],
        thumbnail: None,
    };
    for comp in [Compression::Store, Compression::Deflate(6), Compression::Zstd(3)] {
        pack::create_package(&src, &out, &meta, comp, &Progress::new()).unwrap();
        let p = package::load_archive(&out, &e.ch.dir, None).unwrap();
        assert!(p.has_definition);
        assert_eq!(p.root_prefix, "ModA_v1.1/");
        assert_eq!(p.description, "Hello & <world>");
        assert_eq!(p.category, "Textures");
        assert_eq!(p.dependencies, vec!["Base_v1".to_string()]);
        assert_eq!(p.entries.len(), 2);
    }
}

#[test]
fn big_file_install_parallel() {
    let mut e = setup();
    // 40 MB file inside a zip plus many small ones, to exercise the parallel extractor.
    let lib = e.ch.library_dir();
    let big = "x".repeat(40 * 1024 * 1024);
    let mut files: Vec<(String, String)> = vec![("Big/huge.bin".into(), big.clone())];
    for i in 0..200 {
        files.push((format!("Big/small/{i}.txt"), format!("file {i}")));
    }
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    make_zip(&lib.join("Big.zip"), &refs);
    e.ch.refresh().unwrap();
    { let p = ops::plan_install(&e.ch, &["Big".into()]); run(&mut e.ch, &p); }
    assert_eq!(fs::metadata(e.target.join("huge.bin")).unwrap().len(), big.len() as u64);
    assert_eq!(read(&e.target.join("small/199.txt")), "file 199");
    { let p = ops::plan_uninstall(&e.ch, &["Big".into()]); run(&mut e.ch, &p); }
    assert!(!e.target.join("huge.bin").exists());
    assert!(!e.target.join("small").exists());
}

#[test]
fn symlink_mode_links_restores_and_keeps_library() {
    if !util::can_symlink() {
        eprintln!("skipped: this machine does not allow symbolic links (Developer Mode off)");
        return;
    }
    let mut e = setup();
    let t = e.target.clone();
    e.ch.cfg.deploy_mode = modman_core::DeployMode::Symlink;
    let lib = e.ch.library_dir();
    let p = ops::plan_install(&e.ch, &["ModA_v1.0".into()]);
    run(&mut e.ch, &p);
    // Replaced file and brand-new file are both links into the library.
    for f in ["data/a.txt", "data/new.txt"] {
        assert!(fs::symlink_metadata(t.join(f)).unwrap().file_type().is_symlink(), "{f} is a link");
    }
    assert_eq!(read(&t.join("data/a.txt")), "A1");
    assert_eq!(read(&t.join("data/new.txt")), "newA");
    assert!(modman_core::deploy::verify(&e.ch, false, &Progress::new()).is_empty());

    let p = ops::plan_uninstall(&e.ch, &["ModA_v1.0".into()]);
    run(&mut e.ch, &p);
    assert_eq!(read(&t.join("data/a.txt")), "orig A");
    assert!(!t.join("data/new.txt").exists());
    // The library files must be untouched.
    assert_eq!(read(&lib.join("ModA_v1.0/data/a.txt")), "A1");
    assert_eq!(read(&lib.join("ModA_v1.0/data/new.txt")), "newA");
}

#[test]
fn auto_mode_picks_method_and_restores() {
    use modman_core::DeployMode;
    let mut e = setup();
    let t = e.target.clone();
    assert_eq!(e.ch.cfg.deploy_mode, DeployMode::Auto, "new channels default to Automatic");
    // Library and game are in the same temp folder, so Automatic means hard links.
    assert_eq!(e.ch.effective_deploy(false), DeployMode::HardLink);
    assert_eq!(e.ch.effective_deploy(true), DeployMode::HardLink);
    assert_eq!(modman_core::channel::effective_deploy(DeployMode::Auto, Path::new("C:\\m"), Path::new("E:\\g"), true), DeployMode::Symlink);
    assert_eq!(modman_core::channel::effective_deploy(DeployMode::Auto, Path::new("C:\\m"), Path::new("E:\\g"), false), DeployMode::Copy);
    let lib = e.ch.library_dir();
    let p = ops::plan_install(&e.ch, &["ModA_v1.0".into()]);
    run(&mut e.ch, &p);
    assert_eq!(read(&t.join("data/a.txt")), "A1");
    assert_eq!(read(&t.join("data/new.txt")), "newA");
    let p = ops::plan_uninstall(&e.ch, &["ModA_v1.0".into()]);
    run(&mut e.ch, &p);
    assert_eq!(read(&t.join("data/a.txt")), "orig A");
    assert!(!t.join("data/new.txt").exists());
    assert_eq!(read(&lib.join("ModA_v1.0/data/a.txt")), "A1", "library untouched");
}
