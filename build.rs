#[cfg(not(feature = "vulkan"))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}

#[cfg(feature = "vulkan")]
fn main() {
    for name in ["solid", "texture", "rounded", "panel_gradient", "backdrop_crop", "gaussian", "kawase", "wave", "refraction", "panel_effect"] {
        compile(name);
    }
}

#[cfg(feature = "vulkan")]
fn compile(name: &str) {
    use naga::{back::spv, valid};
    let path = format!("src/vulkan/{name}.wgsl");
    println!("cargo:rerun-if-changed={path}");
    let mut source = std::fs::read_to_string(&path).unwrap();
    if matches!(name, "panel_effect" | "kawase") {
        println!("cargo:rerun-if-changed=src/vulkan/corner_mask.wgsl");
        source.push_str(include_str!("src/vulkan/corner_mask.wgsl"));
    }
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
        .validate(&module)
        .unwrap();
    let mut options = spv::Options::default();
    // Instance bounds already use Vulkan coordinates with the top edge at -1.
    options
        .flags
        .remove(spv::WriterFlags::ADJUST_COORDINATE_SPACE);
    let words = spv::write_vec(&module, &info, &options, None).unwrap();
    let bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join(format!("{name}.spv")), bytes).unwrap();
}
