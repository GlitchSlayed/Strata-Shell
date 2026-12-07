//! Read-only output geometry and semantic trees shared by shell consumers.
use super::semantics::Node;
use crate::Smallvil;
use serde::Serialize;

#[derive(Serialize)]
pub struct Output {
    pub name: String,
    pub origin: (i32, i32),
    pub size: (i32, i32),
    pub scale: f64,
    pub surfaces: Vec<Node>,
}

#[derive(Serialize)]
pub struct Snapshot {
    version: u8,
    pub locked: bool,
    pub outputs: Vec<Output>,
}

impl Snapshot {
    pub fn capture(state: &Smallvil) -> Self {
        let locked = state.lock.active;
        let outputs = state
            .space
            .outputs()
            .filter_map(|output| {
                let geometry = state.space.output_geometry(output)?;
                let size = (geometry.size.w, geometry.size.h);
                Some(Output {
                    name: output.name(),
                    origin: (geometry.loc.x, geometry.loc.y),
                    size,
                    scale: output.current_scale().fractional_scale(),
                    surfaces: if locked || !state.has_shell_controls(output) {
                        Vec::new()
                    } else {
                        state.shell.semantic_surfaces(size)
                    },
                })
            })
            .collect();
        Self {
            version: 1,
            locked,
            outputs,
        }
    }
}
