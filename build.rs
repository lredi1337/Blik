fn main() {
    println!("cargo:rerun-if-changed=assets");
    // Системные библиотеки берём только из папки Windows: чужая dll рядом с blik.exe не загрузится.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    let mut r = winresource::WindowsResource::new();
    r.set_icon_with_id("assets/blik.ico", "1");
    // Значки файлов, см. register.rs.
    r.set_icon_with_id("assets/video.ico", "2");
    r.set_icon_with_id("assets/photo.ico", "3");
    r.set_icon_with_id("assets/music.ico", "4");
    r.append_rc_content("10 CURSOR \"assets/grab.cur\"\n11 CURSOR \"assets/grabbing.cur\"\n");
    r.set("FileDescription", "Blik");
    r.set("ProductName", "Blik");
    r.set("LegalCopyright", "Copyright 2026 lredi1337, MIT License");
    r.compile().expect("resource compile");
}
