use super::*;
use crate::host::transition;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

// Exercise the presentation shader itself. A float target keeps quantization
// out of the transfer-function comparison. Never install the WARP pass in
// the process-wide cache used by the real presenter.
#[test]
fn color_filter_sdr_and_hdr10_pixels() -> windows::core::Result<()> {
    // SAFETY: all command resources live through the blocking fence wait.
    unsafe {
        let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
        let device = device.unwrap();
        let pass = Pass::new(&device)?;
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
        let rtvs: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })?;
        let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
        let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let make = |format, width, height| -> windows::core::Result<ID3D12Resource> {
            let mut texture = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: width,
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    ..Default::default()
                },
                rt,
                None,
                &mut texture,
            )?;
            Ok(texture.unwrap())
        };

        let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let mut signal = 0;
        let mut pixel =
            |source: [f32; 4], layer: Layer, hdr: bool| -> windows::core::Result<[f32; 4]> {
                allocator.Reset()?;
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, kind, &allocator, None)?;
                let panel = make(format, 1, 1)?;
                let back = make(format, 1, 1)?;
                device.CreateRenderTargetView(&panel, None, rtv);
                list.ClearRenderTargetView(rtv, &source, None);
                list.ResourceBarrier(&[transition(
                    &panel,
                    rt,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                )]);
                device.CreateRenderTargetView(&back, None, rtv);
                list.ClearRenderTargetView(rtv, &[0.0; 4], None);
                let pipeline = pass.pipeline(&device, format, layer.kind()).unwrap();
                draw(
                    &pass,
                    &device,
                    &list,
                    &pipeline,
                    rtv,
                    [1, 1],
                    &panel,
                    format,
                    layer,
                    hdr,
                );
                list.ResourceBarrier(&[transition(&back, rt, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                let mut bytes = 0;
                device.GetCopyableFootprints(
                    &back.GetDesc(),
                    0,
                    1,
                    0,
                    Some(&mut footprint),
                    None,
                    None,
                    Some(&mut bytes),
                );
                let mut readback: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Flags: D3D12_RESOURCE_FLAG_NONE,
                        ..crate::poolheap::buffer_desc(bytes)
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut readback,
                )?;
                let readback = readback.unwrap();
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&readback),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: footprint,
                    },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&back),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                list.Close()?;
                queue.ExecuteCommandLists(&[Some(list.cast()?)]);
                signal += 1;
                queue.Signal(&fence, signal)?;
                fence.SetEventOnCompletion(signal, Default::default())?;
                assert_eq!(fence.GetCompletedValue(), signal);
                let mut data = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut data))?;
                let result = *data.cast::<[f32; 4]>();
                readback.Unmap(0, Some(&D3D12_RANGE::default()));
                Ok(result)
            };

        // Encode independently of the shader, from linear BT.709 or BT.2020 nits.
        for hdr in [false, true] {
            let encode = |v: f64| -> f32 {
                if hdr {
                    let y = (v / 10000.0).powf(2610.0 / 16384.0);
                    ((3424.0 + 2413.0 * 32.0 * y) / (4096.0 + 2392.0 * 32.0 * y))
                        .powf(2523.0 / 32.0) as f32
                } else if v <= 0.0031308 {
                    (12.92 * v) as f32
                } else {
                    (1.055 * v.powf(1.0 / 2.4) - 0.055) as f32
                }
            };
            let scale = if hdr { 1000.0 } else { 1.0 };
            let source = [
                encode(0.9 * scale),
                encode(0.8 * scale),
                encode(0.4 * scale),
                1.0,
            ];
            let overlay = pixel(source, Layer::Overlay, hdr)?;
            assert_eq!(pixel(source, Layer::Scene, hdr)?, source);
            assert_eq!(pixel(source, Layer::Corrected(0.0), hdr)?, source);
            for grey_or_yellow in [[0.5, 0.5, 0.5, 1.0], [1.0, 1.0, 0.0, 1.0]] {
                assert_eq!(
                    pixel(grey_or_yellow, Layer::Corrected(1.0), hdr)?,
                    grey_or_yellow
                );
            }
            for strength in [0.25, 0.5, 0.75, 1.0] {
                let got = pixel(source, Layer::Corrected(strength), hdr)?;
                let lift = 0.12 * f64::from(strength);
                let loss = lift * if hdr { 0.0593 } else { 0.0722 };
                for (channel, linear) in [0.9 - loss, 0.8 - loss, 0.4 + lift - loss]
                    .into_iter()
                    .enumerate()
                {
                    let expected = encode(linear * scale);
                    assert!(
                        (got[channel] - expected).abs() < 0.0001,
                        "HDR {hdr}, {strength}, {got:?}, channel {channel}: {expected}"
                    );
                }
                assert_eq!(got[3], 1.0);
            }
            assert_eq!(pixel(source, Layer::Overlay, hdr)?, overlay);
        }
    }
    Ok(())
}


// Compare the actual presentation shader/RTV quantization in the plain
// back-buffer route against the original intermediate + CopyResource route.
// The separate UI is composited after correction in both cases.
#[test]
fn direct_sdr_correction_matches_intermediate_copy_and_ui() -> windows::core::Result<()> {
    const SIDE: u32 = 64;
    const SIZE: [u32; 2] = [SIDE, SIDE];
    // SAFETY: the fixture retains each resource and descriptor until its
    // blocking fence wait, using only a private WARP device and local pass.
    unsafe {
        let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
        let device = device.unwrap();
        let pass = Pass::new(&device)?;
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
        let rtvs: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 5,
            ..Default::default()
        })?;
        let base = rtvs.GetCPUDescriptorHandleForHeapStart().ptr;
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
        let rtv = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base + i * step };
        let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let copy_src = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let copy_dest = D3D12_RESOURCE_STATE_COPY_DEST;
        let make = |format, state| -> windows::core::Result<ID3D12Resource> {
            let mut texture = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(SIDE), Height: SIDE,
                    DepthOrArraySize: 1, MipLevels: 1, Format: format,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                },
                state, None, &mut texture,
            )?;
            Ok(texture.unwrap())
        };
        let mut signal = 0;
        for (resource, output, scene_rtv) in [
            (DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM),
            (DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM),
            (DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
            (DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM),
            (DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM),
            (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB),
        ] {
            allocator.Reset()?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, kind, &allocator, None)?;
            let scene = make(resource, rt)?;
            let ui = make(DXGI_FORMAT_R8G8B8A8_UNORM, rt)?;
            let direct = make(output, rt)?;
            let intermediate = make(output, rt)?;
            let copied = make(output, copy_dest)?;
            let viewed = crate::color_filter::direct_view(
                &scene.GetDesc(), SIZE, output, 75, false, Default::default(),
            ).expect("supported plain SDR route");
            let scene_rtv = D3D12_RENDER_TARGET_VIEW_DESC {
                Format: scene_rtv,
                ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_RTV { MipSlice: 0, PlaneSlice: 0 },
                },
            };
            device.CreateRenderTargetView(&scene, Some(&scene_rtv), rtv(0));
            for (texture, i) in [(&ui, 1), (&direct, 2), (&intermediate, 3), (&copied, 4)] {
                device.CreateRenderTargetView(texture, None, rtv(i));
            }
            list.ClearRenderTargetView(rtv(0), &[0.80, 0.72, 0.40, 1.0], None);
            list.ClearRenderTargetView(rtv(0), &[0.5, 0.5, 0.5, 1.0], Some(&[RECT {
                left: 0, top: 0, right: 32, bottom: 32,
            }]));
            list.ClearRenderTargetView(rtv(0), &[1.0, 1.0, 0.0, 1.0], Some(&[RECT {
                left: 32, top: 32, right: 64, bottom: 64,
            }]));
            list.ClearRenderTargetView(rtv(1), &[0.10, 0.02, 0.03, 0.25], None);
            list.ResourceBarrier(&[transition(&scene, rt, read), transition(&ui, rt, read)]);
            let corrected = pass.pipeline(&device, output, PassKind::Corrected).unwrap();
            for target in [rtv(2), rtv(3)] {
                draw(&pass, &device, &list, &corrected, target, SIZE, &scene, viewed, Layer::Corrected(0.75), false);
            }
            list.ResourceBarrier(&[transition(&intermediate, rt, copy_src)]);
            list.CopyResource(&copied, &intermediate);
            list.ResourceBarrier(&[transition(&copied, copy_dest, rt)]);
            let overlay = pass.pipeline(&device, output, PassKind::Overlay).unwrap();
            for target in [rtv(2), rtv(4)] {
                draw(&pass, &device, &list, &overlay, target, SIZE, &ui, DXGI_FORMAT_R8G8B8A8_UNORM, Layer::Overlay, false);
            }
            list.ResourceBarrier(&[transition(&direct, rt, copy_src), transition(&copied, rt, copy_src)]);
            let copy_out = |texture: &ID3D12Resource| -> windows::core::Result<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
                let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                let mut bytes = 0;
                device.GetCopyableFootprints(&texture.GetDesc(), 0, 1, 0, Some(&mut footprint), None, None, Some(&mut bytes));
                let mut readback: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Flags: D3D12_RESOURCE_FLAG_NONE,
                        ..crate::poolheap::buffer_desc(bytes)
                    },
                    copy_dest, None, &mut readback,
                )?;
                let readback = readback.unwrap();
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&readback),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                Ok((readback, footprint))
            };
            let a = copy_out(&direct)?;
            let b = copy_out(&copied)?;
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            signal += 1;
            queue.Signal(&fence, signal)?;
            fence.SetEventOnCompletion(signal, Default::default())?;
            assert_eq!(fence.GetCompletedValue(), signal);

            let pixels = |(buffer, footprint): &(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)| -> windows::core::Result<Vec<u8>> {
                let mut data = std::ptr::null_mut();
                buffer.Map(0, None, Some(&mut data))?;
                let mut bytes = Vec::new();
                for y in 0..SIDE as usize {
                    let offset = footprint.Offset as usize + y * footprint.Footprint.RowPitch as usize;
                    bytes.extend_from_slice(std::slice::from_raw_parts(data.cast::<u8>().add(offset), SIDE as usize * 4));
                }
                buffer.Unmap(0, Some(&D3D12_RANGE::default()));
                Ok(bytes)
            };
            let a = pixels(&a)?;
            let b = pixels(&b)?;
            assert!(a.chunks_exact(4).all(|p| p[3] == 255));
            assert_ne!(&a[0..4], &a[a.len() - 4..], "pattern/UI must actually render");
            assert_eq!(a, b, "direct/intermediate format {}", resource.0);
        }
    }
    Ok(())
}
