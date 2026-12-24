use std::os::unix::fs::PermissionsExt;

use super::*;

#[test]
fn a_folder_nobody_may_read_offers_nothing() {
    let folder = folder("denied");
    fs::write(folder.join("secret.txt"), "").unwrap();
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    let mut cache = FileCache::default();
    let mut arrivals = cache.read_aside();
    cache.begin(Ask::Typing);
    cache.look(&folder);
    arrives(&mut arrivals);
    let found = cache.list(&folder).len();
    allow(0o700);
    assert_eq!(found, 0);
    fs::remove_dir_all(&folder).unwrap();
}
