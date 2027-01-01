fn main() {
    let mut r = winresource::WindowsResource::new();
    r.set_icon_with_id("assets/on.ico", "1").set_icon_with_id("assets/off.ico", "2");
    r.set("FileDescription", "RustDrop").set("ProductName", "RustDrop");
    r.compile().unwrap();
}
