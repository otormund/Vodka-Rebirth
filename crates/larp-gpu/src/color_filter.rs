//! Live scene correction, before frame generation, frame warp and separate UI planes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
};

use crate::dlss::nr;
use crate::host::{Host, HostList, transition};
use crate::resource::HostTexture;

static REDUCTION: AtomicU8 = AtomicU8::new(0);
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

pub fn ask(value: Option<f64>) {
    let percent = value.unwrap_or(0.0).clamp(0.0, 100.0).round() as u8;
    REDUCTION.store(percent, Ordering::Relaxed);
}

pub fn reduction_percent() -> u8 {
    REDUCTION.load(Ordering::Relaxed)
}

pub fn status() -> String {
    if reduction_percent() != 0 && UNAVAILABLE.load(Ordering::Relaxed) {
        "Colour filter unavailable for this picture.".into()
    } else {
        String::new()
    }
}

fn unavailable(reason: impl std::fmt::Display) {
    if !UNAVAILABLE.swap(true, Ordering::Relaxed) {
        tracing::warn!(%reason, "colour filter: showing the unmodified picture");
    }
}

/// Owned by the presenter. Each list keeps both pictures until its fence passes.
#[derive(Default)]
pub(crate) struct Filter {
    output: Option<Arc<HostTexture>>,
    fence: Option<ID3D12Fence>,
    sent: u64,
    lists: Vec<(HostList, u64)>,
}

fn completed(fence: &ID3D12Fence) -> u64 {
    // SAFETY: our fence, signalled only after each draw.
    let finished = unsafe { fence.GetCompletedValue() };
    if finished == u64::MAX {
        crate::host::fail(format_args!(
            "colour filter: device removed while checking the submission fence"
        ));
    }
    finished
}

impl Filter {
    pub(crate) fn resize(&mut self) {
        self.output = None;
    }

    /// No intermediate is needed on this frame (disabled or drawn directly).
    /// Old lists, and the output they retain, live until their fence passes.
    pub(crate) fn retire(&mut self) {
        if self.fence.as_ref().is_some_and(|fence| completed(fence) >= self.sent) {
            *self = Self::default();
        }
    }

    pub(crate) fn present(
        &mut self,
        host: &Host,
        scene: &HostTexture,
        size: [u32; 2],
        format: DXGI_FORMAT,
        percent: u8,
    ) -> Option<Arc<HostTexture>> {
        if percent == 0 {
            self.retire();
            return None;
        }
        if self.fence.is_none() {
            // SAFETY: a fence for our own lists on the graphics queue.
            match unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) } {
                Ok(fence) => self.fence = Some(fence),
                Err(error) => {
                    unavailable(error);
                    return None;
                }
            }
        }
        let fence = self.fence.as_ref()?;
        let finished = completed(fence);
        // Release every completed recording, even when a shallower queue
        // means some slots will never be chosen again after a resize.
        for (work, sent) in &mut self.lists {
            if *sent != 0 && *sent <= finished {
                work.release();
                *sent = 0;
            }
        }
        // SAFETY: the scene belongs to this present. Reject invalid inputs
        // before allocating a command list or creating any resource views.
        let desc = unsafe { scene.texture.GetDesc() };
        let Some(view) = scene_view(&desc, size, format, crate::hdr::hdr_active()) else {
            self.output = None;
            unavailable("unsupported scene format or dimensions");
            return None;
        };
        let index = match self.lists.iter().position(|(_, sent)| *sent == 0) {
            Some(index) => index,
            None => match host.new_closed_list_for(false) {
                Ok(work) => {
                    self.lists.push((work, 0));
                    self.lists.len() - 1
                }
                Err(error) => {
                    unavailable(error);
                    return None;
                }
            },
        };
        let (work, sent) = &mut self.lists[index];
        let target = record(
            host,
            work,
            scene,
            size,
            format,
            view,
            &mut self.output,
            percent,
        )?;
        // Like NR, read after the title's compute work and before it reuses the picture.
        if let Err(error) = host.run_own_over_picture(&work.list, fence, self.sent + 1) {
            crate::host::fail(format_args!(
                "colour filter: a submitted list could not be tracked ({error})"
            ));
        }
        self.sent += 1;
        *sent = self.sent;
        UNAVAILABLE.store(false, Ordering::Relaxed);
        Some(target)
    }
}

fn record(
    host: &Host,
    work: &HostList,
    scene: &HostTexture,
    size: [u32; 2],
    format: DXGI_FORMAT,
    view: DXGI_FORMAT,
    output: &mut Option<Arc<HostTexture>>,
    percent: u8,
) -> Option<Arc<HostTexture>> {
    if output.is_none() {
        let target = match nr::texture(
            host,
            size,
            format,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            D3D12_RESOURCE_STATE_COMMON,
        ) {
            Ok(target) => target,
            Err(error) => {
                unavailable(error);
                return None;
            }
        };
        *output = Some(Arc::new(HostTexture::own(
            target,
            D3D12_RESOURCE_STATE_COMMON.0 as u32,
        )));
    }
    let target = output.as_ref()?;
    let list = &work.list;
    let (read, unread) = crate::barriers::bracket(scene, crate::barriers::ACCESS_SHADER_RESOURCE);
    let common = D3D12_RESOURCE_STATE_COMMON;
    let render = D3D12_RESOURCE_STATE_RENDER_TARGET;
    if work.released() {
        work.open();
    } else {
        work.reset();
    }
    work.note_gpu_work();
    crate::barriers::record_textures(list, &read);
    // SAFETY: our private render target rests in COMMON between uses. The
    // presenter submits all its readers before the next draw on this queue.
    unsafe { list.ResourceBarrier(&[transition(&target.texture, common, render)]) };
    let drawn = crate::planes::record(
        host,
        list,
        &target.texture,
        size,
        format,
        &scene.texture,
        view,
        crate::planes::Layer::Corrected(f32::from(percent) / 100.0),
    );
    // SAFETY: the list is still open and the pass leaves the target in RENDER_TARGET.
    unsafe { list.ResourceBarrier(&[transition(&target.texture, render, common)]) };
    crate::barriers::record_textures(list, &unread);
    work.close();
    if !drawn {
        unavailable("scene draw could not be recorded");
        return None;
    }
    work.hold(Box::new((
        nr::Held(Some(scene.texture.clone())),
        target.clone(),
    )));
    Some(target.clone())
}

// Consumers of the corrected scene before/aside from the plain back-buffer
// draw. Keep their original intermediate path.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PresentNeeds {
    pub(crate) generation: bool,
    pub(crate) warp: bool,
    pub(crate) enhancement: bool,
    pub(crate) readback: bool,
    pub(crate) diagnostics: bool,
}

fn scene_view(
    desc: &D3D12_RESOURCE_DESC,
    size: [u32; 2],
    format: DXGI_FORMAT,
    hdr: bool,
) -> Option<DXGI_FORMAT> {
    nr::picture(desc.Format, hdr)
        .filter(|p| nr::valid_surface(desc, size, format, *p))
        .map(|p| p.view)
}

/// Use the same source view, corrected shader and output format as the
/// intermediate, only for the plain SDR8 present. Other consumers keep the
/// corrected texture, and invalid surfaces take the existing fallback.
pub(crate) fn direct_view(
    desc: &D3D12_RESOURCE_DESC,
    size: [u32; 2],
    format: DXGI_FORMAT,
    percent: u8,
    hdr: bool,
    needs: PresentNeeds,
) -> Option<DXGI_FORMAT> {
    if percent == 0 || hdr
        || !matches!(format, DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM)
        || needs.generation || needs.warp || needs.enhancement || needs.readback || needs.diagnostics
    {
        return None;
    }
    scene_view(desc, size, format, hdr)
}

/// Draw the correction into the present's own render target, before its UI
/// planes. The caller orders the list over both title queues, and may copy
/// the original scene if no corrected draw was recorded. Restore the title's
/// source layout in either case and hold it through this list's completion.
pub(crate) fn record_direct(
    host: &Host,
    work: &HostList,
    back: &ID3D12Resource,
    scene: &HostTexture,
    size: [u32; 2],
    format: DXGI_FORMAT,
    view: DXGI_FORMAT,
    percent: u8,
) -> bool {
    let list = &work.list;
    let (read, unread) = crate::barriers::bracket(scene, crate::barriers::ACCESS_SHADER_RESOURCE);
    crate::barriers::record_textures(list, &read);
    let drawn = crate::planes::record(
        host, list, back, size, format, &scene.texture, view,
        crate::planes::Layer::Corrected(f32::from(percent) / 100.0),
    );
    crate::barriers::record_textures(list, &unread);
    work.hold(Box::new(nr::Held(Some(scene.texture.clone()))));
    if drawn {
        UNAVAILABLE.store(false, Ordering::Relaxed);
    } else {
        unavailable("scene draw could not be recorded");
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    fn surface(format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1280,
            Height: 720,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        }
    }

    #[test]
    fn plain_sdr_filter_can_draw_to_backbuffer_without_intermediate() {
        for (resource, output, view) in [
            (DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM),
            (DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM),
            (DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
            (DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM),
            (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB),
        ] {
            assert_eq!(direct_view(&surface(resource), [1280, 720], output, 50, false, PresentNeeds::default()), Some(view));
        }
    }

    #[test]
    fn downstream_consumers_and_unsupported_surfaces_keep_intermediate() {
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let valid = surface(format);
        let need = PresentNeeds::default();
        for needs in [
            PresentNeeds { generation: true, ..need },
            PresentNeeds { warp: true, ..need },
            PresentNeeds { enhancement: true, ..need },
            PresentNeeds { readback: true, ..need },
            PresentNeeds { diagnostics: true, ..need },
        ] {
            assert_eq!(direct_view(&valid, [1280, 720], format, 50, false, needs), None);
        }
        assert_eq!(direct_view(&valid, [1280, 720], format, 0, false, need), None);
        assert_eq!(direct_view(&valid, [1280, 720], format, 50, true, need), None);
        let ten = DXGI_FORMAT_R10G10B10A2_UNORM;
        assert_eq!(direct_view(&surface(ten), [1280, 720], ten, 50, false, need), None);
        assert_eq!(direct_view(&surface(ten), [1280, 720], ten, 50, true, need), None);
        assert_eq!(direct_view(&valid, [1920, 1080], format, 50, false, need), None);
        assert_eq!(direct_view(&valid, [1280, 720], DXGI_FORMAT_B8G8R8A8_UNORM, 50, false, need), None);
        for malformed in [
            D3D12_RESOURCE_DESC { MipLevels: 2, ..valid },
            D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..valid },
            D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 2, Quality: 0 }, ..valid },
            D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, ..valid },
        ] {
            assert_eq!(direct_view(&malformed, [1280, 720], format, 50, false, need), None);
        }
    }

    // The real Host queues cannot be created in a CPU fixture: check the
    // integration seam as well as the route. A raw present flight alone
    // would not preserve the old private colour pass's cross-queue order.
    #[test]
    fn direct_present_keeps_picture_order_and_one_generator_snapshot() {
        let host = include_str!("host.rs");
        let submit = host.split_once("fn execute_own(").unwrap().1.split_once("\n    }").unwrap().0;
        let at = |needle: &str| submit.find(needle).unwrap_or_else(|| panic!("missing {needle}"));
        assert!(at("SubmissionGuard::lock") < at("graphics_send(crate::queues::SEND_LAYER_PASSES"));
        assert!(at("graphics_send(crate::queues::SEND_LAYER_PASSES") < at("self.submit("));
        assert!(at("self.submit(") < at("self.sends_made.store(true"));
        assert!(at("self.sends_made.store(true") < at("drop(submitted)"));

        let present = host.split_once("pub(crate) fn present(\n").unwrap().1.split_once("\n    }").unwrap().0;
        let at = |needle: &str| present.find(needle).unwrap_or_else(|| panic!("missing {needle}"));
        assert!(at("let target = crate::dlssfg::wanted()") < at("crate::color_filter::direct_view("));
        assert!(at("crate::color_filter::direct_view(") < at("format, read_now, target)"));
        assert!(present.contains("if direct.is_some() {\n            p.filter.retire();\n            None"));
        assert!(present.contains("if !direct_drawn {\n                list.CopyResource(&back, copy_src);"));
        assert!(present.contains("self.execute_own(copy, direct.is_some())"));
        let generation = include_str!("dlssfg.rs").split_once("pub(crate) fn present(\n").unwrap().1;
        let before_selection = generation.split_once("let next = selected(target);").unwrap().0;
        assert!(!before_selection.contains("wanted()"));
    }

}
