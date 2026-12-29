//! GPU timestamps around each pass.

use wgpu::*;

use super::read_buffer;
use crate::gpu::Gpu;

pub struct Timer {
    set: QuerySet,
    resolve: Buffer,
    read: Buffer,
    names: std::cell::RefCell<Vec<&'static str>>,
}

const MAX_PASSES: u32 = 32;

impl Timer {
    pub(super) fn new(gpu: &Gpu) -> Self {
        let size = u64::from(MAX_PASSES) * 16;
        Self {
            set: gpu.device.create_query_set(&QuerySetDescriptor {
                label: Some("passes"),
                ty: QueryType::Timestamp,
                count: MAX_PASSES * 2,
            }),
            resolve: gpu.buffer(
                "timestamps",
                size,
                BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
            ),
            read: gpu.buffer(
                "timestamp read",
                size,
                BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            ),
            names: Default::default(),
        }
    }

    pub(super) fn begin(&self) {
        self.names.borrow_mut().clear();
    }

    pub(super) fn next(&self, name: &'static str) -> u32 {
        let mut names = self.names.borrow_mut();
        names.push(name);
        names.len() as u32 * 2 - 2
    }

    pub(super) fn raster(&self, name: &'static str) -> Option<RenderPassTimestampWrites<'_>> {
        let i = self.next(name);
        Some(RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(i),
            end_of_pass_write_index: Some(i + 1),
        })
    }

    pub(super) fn compute(&self, name: &'static str) -> Option<ComputePassTimestampWrites<'_>> {
        let i = self.next(name);
        Some(ComputePassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(i),
            end_of_pass_write_index: Some(i + 1),
        })
    }

    pub(super) fn resolve(&self, encoder: &mut CommandEncoder) {
        let count = self.names.borrow().len() as u32 * 2;
        encoder.resolve_query_set(&self.set, 0..count, &self.resolve, 0);
    }

    pub(super) fn read(&self, gpu: &Gpu) -> Vec<(&'static str, f32)> {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, u64::from(MAX_PASSES) * 16);
        gpu.queue.submit([encoder.finish()]);
        let raw = read_buffer(gpu, &self.read);
        let ticks: &[u64] = bytemuck::cast_slice(&raw);
        let period = gpu.queue.get_timestamp_period() / 1e6;
        let mut passes: Vec<(&'static str, f32)> = Vec::new();
        for (i, name) in self.names.borrow().iter().enumerate() {
            let span = ticks[i * 2 + 1].saturating_sub(ticks[i * 2]) as f32 * period;
            match passes.last_mut() {
                Some(last) if last.0 == *name => last.1 += span,
                _ => passes.push((name, span)),
            }
        }
        passes
    }
}
