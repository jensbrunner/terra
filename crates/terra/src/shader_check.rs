//! Every shader entry file must expand and validate without a GPU.

#[test]
fn shaders_are_valid() {
    let shaders = crate::gpu::Shaders::embedded();
    for name in crate::gpu::MODULES {
        let source = shaders.source(name);
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
        naga::valid::Validator::new(Default::default(), naga::valid::Capabilities::all())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
    }
}
