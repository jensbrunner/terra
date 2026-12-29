//! Every shader entry file must expand and validate without a GPU, and the structs that both
//! sides declare must lie the same way in memory.

use crate::gpu::{MODULES, Shaders};

fn parse(name: &str) -> wgpu::naga::Module {
    let source = Shaders::embedded().source(name);
    wgpu::naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)))
}

/// `name` as `shader` declares it: `size` bytes, with the given members where given.
pub fn layout(shader: &str, name: &str, size: usize, members: &[(&str, usize)]) {
    let module = parse(shader);
    let found = module
        .types
        .iter()
        .find(|(_, t)| t.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("{shader} has no {name}"));
    let wgpu::naga::TypeInner::Struct {
        members: theirs,
        span,
    } = &found.1.inner
    else {
        panic!("{name} is no struct");
    };
    assert_eq!(*span as usize, size, "size of {name}");
    for &(member, offset) in members {
        let there = theirs
            .iter()
            .find(|m| m.name.as_deref() == Some(member))
            .unwrap_or_else(|| panic!("{name} has no {member}"));
        assert_eq!(there.offset as usize, offset, "{name}.{member}");
    }
}

#[test]
fn shaders_are_valid() {
    for name in MODULES {
        let module = parse(name);
        wgpu::naga::valid::Validator::new(
            Default::default(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| {
            panic!(
                "{name}: {}",
                e.emit_to_string(&Shaders::embedded().source(name))
            )
        });
    }
}
