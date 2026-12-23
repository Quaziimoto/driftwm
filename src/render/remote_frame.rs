//! The frame around every output while a program may control the pointer and
//! keyboard: orange while it can, gray while the user has it paused. Above
//! everything but the cursor, so no window can hide it.

use smithay::backend::renderer::Color32F;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::utils::CommitCounter;
use smithay::output::Output;
use smithay::utils::{Physical, Rectangle, Size};

use driftwm::remote_input::RemoteInputState;

use super::OutputRenderElements;
use super::renderer::DriftRenderer;

/// Logical pixels.
const THICKNESS: f64 = 4.0;
const ACTIVE: Color32F = Color32F::new(1.0, 0.45, 0.0, 1.0);
const PAUSED: Color32F = Color32F::new(0.55, 0.55, 0.55, 1.0);

pub(super) fn build_remote_frame_elements<R: DriftRenderer>(
    state: &crate::state::DriftWm,
    output: &Output,
) -> Vec<OutputRenderElements<R>> {
    let (color, ids) = match state.remote_input.state() {
        RemoteInputState::Off => return Vec::new(),
        RemoteInputState::Active => (ACTIVE, &state.render.remote_frame_ids[..4]),
        RemoteInputState::Paused => (PAUSED, &state.render.remote_frame_ids[4..]),
    };
    let Some(mode) = output.current_mode() else {
        return Vec::new();
    };
    let size = output.current_transform().transform_size(mode.size);
    let thickness = (THICKNESS * output.current_scale().fractional_scale()).round() as i32;
    ids.iter()
        .zip(strips(size, thickness))
        .map(|(id, geometry)| {
            OutputRenderElements::Solid(SolidColorRenderElement::new(
                id.clone(),
                geometry,
                CommitCounter::default(),
                color,
                Kind::Unspecified,
            ))
        })
        .collect()
}

/// Top, bottom, left and right, without overlap.
fn strips(size: Size<i32, Physical>, thickness: i32) -> [Rectangle<i32, Physical>; 4] {
    let (w, h, t) = (size.w, size.h, thickness);
    let rect = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
    [
        rect(0, 0, w, t),
        rect(0, h - t, w, t),
        rect(0, t, t, h - 2 * t),
        rect(w - t, t, t, h - 2 * t),
    ]
}
