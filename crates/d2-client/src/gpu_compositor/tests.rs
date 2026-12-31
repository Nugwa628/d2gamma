//! CI half of the GPU compositor (no GPU): buffer layouts, little-endian
//! packing, shader validity (naga), and the shader's algorithm run on the
//! packed bytes against the CPU reference, with perturbations (M08). The
//! byte-exact GPU run is the ignored `gpu_*` tests (local, needs a GPU).

use wgpu::naga;

use super::harness::{self, cases, diff, perturb, prepare, Case};
use super::pack::{self, emulate, GpuItem, Params, BASE_WIDE_WORD, ITEM_SIZE, PARAMS_SIZE};
use super::*;
use crate::frames::AtlasSlot;
use crate::scene::{self, DrawItem, FrameImage, MapTable, Rect};

fn module() -> naga::Module {
    naga::front::wgsl::parse_str(SHADER).expect("WGSL parses")
}

fn cpu(case: &Case) -> Vec<u8> {
    case.reference().expect("valid case")
}

fn case_named(name: &str) -> Case {
    cases()
        .into_iter()
        .find(|c| c.name == name)
        .expect("case exists")
}

// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
fn shader_validates_with_naga() {
    let module = module();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .expect("WGSL validates");
    let entries: Vec<(&str, [u32; 3])> = module
        .entry_points
        .iter()
        .map(|e| (e.name.as_str(), e.workgroup_size))
        .collect();
    assert_eq!(
        entries,
        [
            ("compose", [WORKGROUP, WORKGROUP, 1]),
            ("to_rgba", [WORKGROUP, WORKGROUP, 1])
        ]
    );
    const { assert!(WORKGROUP * WORKGROUP <= 256, "default invocation limit") };
    const { assert!(scene::BIN_SIZE.is_multiple_of(WORKGROUP)) };
}

/// The WGSL structs have exactly the byte layout `pack` writes.
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
fn shader_struct_layouts_match_packing() {
    let module = module();
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(module.to_ctx()).expect("layout");
    let layout = |name: &str| {
        let (handle, ty) = module
            .types
            .iter()
            .find(|(_, t)| t.name.as_deref() == Some(name))
            .expect("struct exists");
        let naga::TypeInner::Struct { members, span } = &ty.inner else {
            panic!("{name} is a struct");
        };
        assert_eq!(layouter[handle].size, *span);
        let offsets: Vec<(String, u32)> = members
            .iter()
            .map(|m| (m.name.clone().unwrap_or_default(), m.offset))
            .collect();
        (*span, offsets)
    };
    let owned = |v: &[(&str, u32)]| -> Vec<(String, u32)> {
        v.iter().map(|&(n, o)| (n.to_string(), o)).collect()
    };
    assert_eq!(
        layout("Item"),
        (
            ITEM_SIZE as u32,
            owned(&[
                ("area", 0),
                ("texel", 16),
                ("shade", 32),
                ("blend", 48),
                ("light", 64)
            ])
        )
    );
    assert_eq!(
        layout("Params"),
        (
            PARAMS_SIZE as u32,
            owned(&[
                ("size", 0),
                ("bins", 8),
                ("item_count", 16),
                ("map_rows", 20),
                ("pages", 24),
                ("clear_rows", 28),
                ("clear_after", 32),
                ("native_ui", 36),
                ("base_wide", (BASE_WIDE_WORD * 4) as u32),
                ("pad2", 44)
            ])
        )
    );
}

/// Bindings in the shader are the ones `device.rs` binds and `pack.rs`
/// documents.
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
fn shader_bindings() {
    let module = module();
    let mut globals: Vec<(u32, u32, String)> = module
        .global_variables
        .iter()
        .filter_map(|(_, g)| {
            let b = g.binding.as_ref()?;
            Some((b.group, b.binding, g.name.clone().unwrap_or_default()))
        })
        .collect();
    globals.sort();
    let names: Vec<(u32, u32, &str)> = globals
        .iter()
        .map(|(g, b, n)| (*g, *b, n.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (0, 0, "params"),
            (0, 1, "items"),
            (0, 2, "bin_ranges"),
            (0, 3, "bin_items"),
            (0, 4, "maps"),
            (0, 5, "atlas"),
            (0, 6, "indices"),
            (0, 7, "palette"),
            (0, 8, "rgba"),
            (0, 9, "base"),
            (0, 10, "scene_indices"),
        ]
    );
}

// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
fn item_and_params_bytes_are_little_endian() {
    let item = GpuItem {
        area: [1, 2, 3, 0x0102_0304],
        texel: [5, 6],
        page: 7,
        shade_len: 2,
        shade: [8, 9, 0, 0],
        blend: 1,
        blend_base: 0xAABB_CCDD,
        light: [2, 0x0000_0300, 0x0403_0201, 0x0005_0006],
        ui: 1,
    };
    let b = item.to_le_bytes();
    assert_eq!(&b[0..4], &[1, 0, 0, 0]);
    assert_eq!(&b[12..16], &[4, 3, 2, 1]);
    assert_eq!(
        &b[16..32],
        &[5, 0, 0, 0, 6, 0, 0, 0, 7, 0, 0, 0, 2, 0, 0, 0]
    );
    assert_eq!(&b[32..36], &[8, 0, 0, 0]);
    assert_eq!(&b[48..56], &[1, 0, 0, 0, 0xDD, 0xCC, 0xBB, 0xAA]);
    assert_eq!(&b[56..64], &[1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        &b[64..80],
        &[2, 0, 0, 0, 0, 3, 0, 0, 1, 2, 3, 4, 6, 0, 5, 0]
    );
    assert_eq!(GpuItem::from_le_bytes(&b), item);

    let params = Params {
        width: 800,
        height: 600,
        cols: 25,
        rows: 19,
        item_count: 3,
        map_rows: 513,
        pages: 2,
        clear_rows: 553,
        clear_after: 1,
        native_ui: 0,
    };
    let b = params.to_le_bytes();
    assert_eq!(
        b,
        [
            0x20, 3, 0, 0, 0x58, 2, 0, 0, 25, 0, 0, 0, 19, 0, 0, 0, 3, 0, 0, 0, 1, 2, 0, 0, 2, 0,
            0, 0, 0x29, 2, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
    assert_eq!(Params::from_le_bytes(&b), params);
}

/// Exact packed buffers of a small list: areas in view coordinates, atlas
/// texels of the area's corner, bin prefix sums, map bytes unchanged.
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
fn pack_vector() {
    let frames = vec![FrameImage {
        width: 40,
        height: 3,
        pixels: vec![1; 120],
    }];
    let mut maps = MapTable::new();
    let m = maps.push(harness::map_with(&[(1, 2)]));
    let view = Rect::new(-10, 0, 64, 40);
    let mut a = DrawItem::new(scene::FrameId(0), -20, 30);
    a.shade = scene::ShadeChain::new(&[m]).unwrap();
    a.clip = Rect::new(-100, -100, 1000, 1000);
    let b = DrawItem::new(scene::FrameId(0), 500, 0); // off the view
    let items = vec![a, b];
    let slots = vec![AtlasSlot {
        page: 0,
        x: 100,
        y: 200,
        w: 40,
        h: 3,
    }];
    let bins = scene::bin(&items, &frames, &maps, view).unwrap();
    let p = pack(&items, &bins, &frames, &slots, &maps, 1).unwrap();
    // Item a: image x −20..20, clip wider, view x −10..54 → area x 0..30, y 30..33;
    // texel x = 100 + (−10 − −20) = 110.
    assert_eq!(
        p.items[0],
        GpuItem {
            area: [0, 30, 30, 33],
            texel: [110, 200],
            page: 0,
            shade_len: 1,
            shade: [0, 0, 0, 0],
            blend: pack::BLEND_OPAQUE,
            blend_base: 0,
            light: [0; 4],
            ui: 0,
        }
    );
    assert_eq!(p.items[1].area, [0; 4]);
    // 2 × 2 bins; a touches bin (0, 0) (y 30..32) and (0, 1) (y 32..33).
    assert_eq!(p.bin_ranges, [0, 1, 1, 2, 2]);
    assert_eq!(p.bin_items, [0, 0]);
    assert_eq!(p.maps_bytes(), maps.rows()[0].to_vec());
    assert_eq!(p.params.map_rows, 1);
    assert_eq!(p.items_bytes().len(), 2 * ITEM_SIZE);
    assert_eq!(p.bin_ranges_bytes().len(), 5 * 4);
    // No frame given: a zero base of the view, no clears.
    assert_eq!(p.base, vec![0; 64 * 40]);
    assert_eq!(p.plan(), scene::FramePlan::NONE);
}

/// The base is one byte per view pixel, four per word, little-endian,
/// zero-padded; the plan goes into the params; bad sizes are rejected.
// Covers: specs/render/composition.md §3 text, §6
#[test]
fn pack_frame_base_and_plan() {
    let frames = vec![FrameImage {
        width: 1,
        height: 1,
        pixels: vec![1],
    }];
    let items = vec![DrawItem::new(scene::FrameId(0), 0, 0)];
    let maps = MapTable::new();
    let view = Rect::new(0, 0, 3, 2);
    let slots = vec![AtlasSlot {
        page: 0,
        x: 0,
        y: 0,
        w: 1,
        h: 1,
    }];
    let bins = scene::bin(&items, &frames, &maps, view).unwrap();
    let p = pack(&items, &bins, &frames, &slots, &maps, 1).unwrap();
    let plan = scene::FramePlan {
        clear_rows: 1,
        clear_after: true,
    };
    let p = p.with_frame(&[1, 2, 3, 4, 5, 6], plan).unwrap();
    assert_eq!(p.base_bytes(), [1, 2, 3, 4, 5, 6, 0, 0]);
    assert_eq!((p.params.clear_rows, p.params.clear_after), (1, 1));
    assert_eq!(p.plan(), plan);
    assert!(matches!(
        p.clone().with_frame(&[0; 5], plan),
        Err(GpuError::Scene(scene::SceneError::BaseSize { .. }))
    ));
    let rows = scene::FramePlan {
        clear_rows: 3,
        clear_after: false,
    };
    assert!(matches!(
        p.with_frame(&[0; 6], rows),
        Err(GpuError::Scene(scene::SceneError::FramePlan(_)))
    ));
}

/// Storage buffers are never empty.
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
fn empty_list_pads_buffers() {
    let case = case_named("empty");
    let (atlas, p) = prepare(&case).unwrap();
    assert_eq!(atlas.page_count(), 0);
    assert_eq!(p.items_bytes(), vec![0; ITEM_SIZE]);
    assert_eq!(p.bin_items_bytes(), vec![0; 4]);
    assert_eq!(p.maps_bytes(), vec![0; 256]);
    assert_eq!(p.base_bytes(), vec![0; 800 * 600]);
    assert_eq!(p.bin_ranges, vec![0; 25 * 19 + 1]);
    assert_eq!(emulate(&p, atlas.pages()).unwrap(), vec![0; 800 * 600]);
}

/// The shader's algorithm on the packed bytes equals the CPU reference
/// (and the binned CPU model) on every synthetic case, the frame-cycle and
/// blend-op cases of `composition.md` included.
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor, §a8-cpu-reference-compositor
// Covers: specs/render/composition.md §3 text, §5
// Covers: specs/render/shading.md §4 r4; specs/render/blend-modes.md §2; specs/client/render-pipeline.md §a5-blend-ops
// Covers: specs/render/blend-modes.md §8 r1, §8 r2
#[test]
fn emulated_shader_matches_cpu_on_all_cases() {
    let all = cases();
    assert_eq!(all.len(), 21);
    for case in &all {
        let reference = cpu(case);
        let bins = scene::bin(&case.items, &case.frames, &case.maps, case.view).unwrap();
        let binned = scene::compose_binned_frame(
            &case.items,
            &bins,
            &case.frames,
            &case.maps,
            case.view,
            &case.base(),
            case.plan,
        )
        .unwrap();
        assert_eq!(binned, reference, "{}", case.name);
        let (atlas, packed) = prepare(case).unwrap();
        let out = emulate(&packed, atlas.pages()).unwrap();
        let d = diff(&reference, &out, case.view.width, 1);
        assert_eq!(d.differing, 0, "{}: {d:?}", case.name);
    }
}

/// The cases exercise what they claim: something drawn, two pages, every
/// blend op, chains up to 4, off-screen and empty items.
#[test]
fn cases_are_not_trivial() {
    for case in cases() {
        let drawn = cpu(&case).iter().filter(|&&i| i != 0).count();
        let black = matches!(case.name, "empty" | "frame-post-clear");
        assert_eq!(drawn == 0, black, "{}", case.name);
    }
    // The frame cases start from a non-zero base, and use both clears.
    let frame = |n| case_named(n).plan;
    assert!(frame("frame-blank-screen").clear_rows == 553);
    assert!(frame("frame-no-clear") == scene::FramePlan::NONE);
    assert!(frame("frame-post-clear").clear_after);
    assert!(case_named("frame-stress").base.is_some());
    assert_eq!(prepare(&case_named("two-pages")).unwrap().0.page_count(), 2);
    let stress = case_named("stress");
    let (_, p) = prepare(&stress).unwrap();
    assert!(p.items.iter().any(|i| i.blend == pack::BLEND_INDEX_TABLE));
    assert!(p.items.iter().any(|i| i.shade_len == 4));
    assert!(p.items.iter().any(|i| i.area == [0; 4]));
    assert!(stress.items.iter().any(|i| i.frame == scene::FrameId(0)));
    // The shading cases use both gradient kinds, both table orientations
    // and areas that start inside their block.
    let (_, p) = prepare(&case_named("shading-stress")).unwrap();
    for code in [1, 2] {
        assert!(p.items.iter().any(|i| i.light[0] == code));
    }
    assert!(p.items.iter().any(|i| i.light[0] == 0));
    assert!(p.items.iter().any(|i| i.blend == pack::BLEND_INDEX_TABLE));
    assert!(p
        .items
        .iter()
        .any(|i| i.blend == pack::BLEND_INDEX_TABLE_SRC_ROW));
    assert!(p
        .items
        .iter()
        .any(|i| i.light[0] != 0 && i.light[3] != 0 && i.area != [0; 4]));
}

/// M08: the comparison reports exactly the bytes changed, in the CPU
/// reference (what `--perturb N` does) or in the packed GPU input.
// Covers: specs/client/render-pipeline.md §a10-verify-harness-extension
#[test]
fn perturbations_are_reported_exactly() {
    let case = case_named("stress");
    let reference = cpu(&case);
    let (atlas, mut packed) = prepare(&case).unwrap();
    let out = emulate(&packed, atlas.pages()).unwrap();
    for n in [1, 7, 1000] {
        let mut bad = reference.clone();
        assert_eq!(perturb(&mut bad, n), n);
        let d = diff(&bad, &out, case.view.width, 1);
        assert_eq!(d.differing, n as u64);
        assert_eq!(d.first.map(|f| (f.0, f.1)), Some((0, 0)));
        let rgba = diff(
            &scene::to_rgba(&bad, &case.palette),
            &scene::to_rgba(&out, &case.palette),
            case.view.width,
            4,
        );
        assert_eq!(rgba.differing, n as u64);
    }
    // A wrong shade row in the packed table must show in the image.
    let row = packed.items.iter().find(|i| i.shade_len > 0).unwrap().shade[0] as usize;
    for b in &mut packed.maps[row * 256..(row + 1) * 256] {
        *b = b.wrapping_add(1);
    }
    let broken = emulate(&packed, atlas.pages()).unwrap();
    assert!(diff(&reference, &broken, case.view.width, 1).differing > 0);
}

// Covers: specs/client/render-pipeline.md §a10-verify-harness-extension
#[test]
fn diff_counts_length_mismatch_and_first() {
    let d = diff(&[1, 2, 3, 4], &[1, 9, 3], 2, 1);
    assert_eq!(d.differing, 2);
    assert_eq!(d.first, Some((1, 0, 2, 9)));
    assert_eq!(perturb(&mut [0u8; 3], 10), 3);
    assert_eq!(perturb(&mut [], 1), 0);
}

/// Strict inputs (M07): everything the CPU rejects, `pack` rejects, plus
/// missing, mis-sized and out-of-atlas slots and foreign bins.
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor, §edge-cases-original-bugs
#[test]
fn pack_rejects_bad_input() {
    let case = case_named("vector-key-order");
    let atlas = AtlasFrames::from_images(&case.frames, 1).unwrap();
    let bins = scene::bin(&case.items, &case.frames, &case.maps, case.view).unwrap();
    let ok = |slots: &Vec<AtlasSlot>, pages| {
        pack(&case.items, &bins, &case.frames, slots, &case.maps, pages)
    };
    assert!(ok(&atlas.slots, 1).is_ok());
    assert!(matches!(
        ok(&atlas.slots[..1].to_vec(), 1),
        Err(GpuError::SlotMissing { .. })
    ));
    let mut wrong = atlas.slots.clone();
    wrong[1].w += 1;
    assert!(matches!(ok(&wrong, 1), Err(GpuError::SlotSize { .. })));
    assert!(matches!(
        ok(&atlas.slots, 0),
        Err(GpuError::SlotPage { .. })
    ));
    let mut edge = atlas.slots.clone();
    edge[0].x = crate::frames::PAGE_SIZE - 2;
    assert!(matches!(ok(&edge, 1), Err(GpuError::SlotPage { .. })));

    // Bins carry their view: bins of another view pack that view.
    let other = scene::bin(&case.items, &case.frames, &case.maps, Rect::FRAME).unwrap();
    let p = pack(
        &case.items,
        &other,
        &case.frames,
        &atlas.slots,
        &case.maps,
        1,
    )
    .unwrap();
    assert_eq!(
        (p.view, p.params.cols, p.params.rows),
        (Rect::FRAME, 25, 19)
    );
    // Bins of another list of the same length.
    let mut moved = case.items.clone();
    moved[0].x = 100; // off the view: no longer in bin 0
    assert!(matches!(
        pack(&moved, &bins, &case.frames, &atlas.slots, &case.maps, 1),
        Err(GpuError::BinsMismatch)
    ));
    // An item the CPU rejects.
    let mut flipped = case.items.clone();
    flipped[0].flip_x = true;
    assert!(matches!(
        pack(&flipped, &bins, &case.frames, &atlas.slots, &case.maps, 1),
        Err(GpuError::Scene(scene::SceneError::Item { index: 0, .. }))
    ));
    // Pages given at dispatch must be the packed count.
    let p = ok(&atlas.slots, 1).unwrap();
    assert!(matches!(
        emulate(&p, &[]),
        Err(GpuError::PageCount {
            pages: 0,
            packed: 1
        })
    ));
}

/// The 16:9 frame composes all 1068 columns: the packing sizes its bins
/// and buffers from the view (34 bin columns, the last 12 px wide), and the
/// shader's algorithm fills every pixel exactly as the CPU reference does.
#[test]
fn wide_frame_fills_every_column() {
    let case = harness::wide_case();
    let reference = cpu(&case);
    assert_eq!(reference.len(), 1068 * 600);
    let (atlas, packed) = prepare(&case).unwrap();
    assert_eq!((packed.params.width, packed.params.height), (1068, 600));
    assert_eq!((packed.params.cols, packed.params.rows), (34, 19));
    let out = emulate(&packed, atlas.pages()).unwrap();
    assert_eq!(diff(&reference, &out, 1068, 1).differing, 0);
    for (y, row) in out.chunks(1068).enumerate() {
        for (x, &v) in row.iter().enumerate() {
            let want = if (1050..1068).contains(&x) && (290..310).contains(&y) {
                251
            } else {
                (x % 250 + 1) as u8
            };
            assert_eq!(v, want, "pixel ({x}, {y})");
        }
    }
}

/// The player frame composes all 1280 x 720 pixels: 40 bin columns and
/// 23 bin rows (the last 16 px high), every pixel as the CPU reference.
#[test]
fn play_frame_fills_every_pixel() {
    let case = harness::play_case();
    let reference = cpu(&case);
    assert_eq!(reference.len(), 1280 * 720);
    let (atlas, packed) = prepare(&case).unwrap();
    assert_eq!((packed.params.width, packed.params.height), (1280, 720));
    assert_eq!((packed.params.cols, packed.params.rows), (40, 23));
    let out = emulate(&packed, atlas.pages()).unwrap();
    assert_eq!(diff(&reference, &out, 1280, 1).differing, 0);
    for (y, row) in out.chunks(1280).enumerate() {
        for (x, &v) in row.iter().enumerate() {
            let want = if (1262..1280).contains(&x) && (350..370).contains(&y) {
                251
            } else {
                (x % 250 + 1) as u8
            };
            assert_eq!(v, want, "pixel ({x}, {y})");
        }
    }
}

/// Local, needs a GPU: the player frame byte-identical on the GPU.
#[test]
#[ignore = "needs a GPU"]
fn gpu_play_frame_matches_cpu() {
    let report = harness::compare(&gpu(), &harness::play_case(), 0).unwrap();
    assert!(report.is_match(), "{report}");
}

/// Local, needs a GPU: the 16:9 frame byte-identical on the GPU.
#[test]
#[ignore = "needs a GPU"]
fn gpu_wide_frame_matches_cpu() {
    let report = harness::compare(&gpu(), &harness::wide_case(), 0).unwrap();
    assert!(report.is_match(), "{report}");
}

fn gpu() -> Gpu {
    let (gpu, info) = Gpu::headless().expect("a GPU adapter");
    println!(
        "adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );
    gpu
}

/// Local, needs a GPU: every case byte-identical on the GPU.
/// `cargo test -p d2-client --lib gpu_compositor::tests::gpu_matches_cpu -- --ignored --nocapture`
// Covers: specs/client/render-pipeline.md §a9-gpu-compute-compositor
#[test]
#[ignore = "needs a GPU"]
fn gpu_matches_cpu() {
    let gpu = gpu();
    for case in cases() {
        let report = harness::compare(&gpu, &case, 0).unwrap();
        println!("{report}");
        assert!(report.is_match(), "{report}");
    }
}

/// Local, needs a GPU: every case, the shading and light-gradient cases
/// included, byte-identical on every adapter that can run the compositor,
/// software and fallback adapters too (WARP, lavapipe, llvmpipe), on the
/// adapter's own limits as the game's device takes them. A low-end or
/// fallback adapter must light and shade exactly as the CPU reference.
/// `cargo test -p d2-client --lib gpu_compositor::tests::gpu_matches_cpu_on_every_adapter -- --ignored --nocapture`
#[test]
#[ignore = "needs a GPU"]
fn gpu_matches_cpu_on_every_adapter() {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapters = bevy::tasks::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let mut ran = 0;
    for adapter in adapters {
        let info = adapter.get_info();
        let name = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let compute = adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
        if !compute {
            println!("{name}: no compute shaders, skipped");
            continue;
        }
        let device = bevy::tasks::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("d2 compositor"),
            required_limits: adapter.limits(),
            ..Default::default()
        }));
        let Ok((device, queue)) = device else {
            println!("{name}: no device, skipped");
            continue;
        };
        let gpu = Gpu::from_device(device, queue);
        for case in cases() {
            let report = harness::compare(&gpu, &case, 0).unwrap();
            assert!(report.is_match(), "{name}: {report}");
        }
        println!("{name}: every case matches");
        ran += 1;
    }
    assert!(ran > 0, "no adapter ran the compositor");
}

/// Local, needs a GPU (M08): with 7 reference bytes changed, every case
/// reports exactly 7 differing bytes and 7 differing pixels.
// Covers: specs/client/render-pipeline.md §a10-verify-harness-extension
#[test]
#[ignore = "needs a GPU"]
fn gpu_perturb_reports_exactly_n() {
    let gpu = gpu();
    for case in cases() {
        let report = harness::compare(&gpu, &case, 7).unwrap();
        println!("{report}");
        assert_eq!(report.indices.differing, 7, "{report}");
        assert_eq!(report.rgba.differing, 7, "{report}");
    }
}

/// Local, needs a GPU: the presented image with the native UI pass on is
/// the emulated scene through the palette, and the frame is unchanged.
/// `cargo test -p d2-client --lib gpu_compositor::tests::gpu_scene_matches_emulation -- --ignored --nocapture`
#[test]
#[ignore = "needs a GPU"]
fn gpu_scene_matches_emulation() {
    let gpu = gpu();
    for case in cases() {
        let (atlas, mut packed) = prepare(&case).unwrap();
        packed.set_ui(|i| i % 2 == 1);
        packed.params.native_ui = 1;
        let (indices, rgba) = gpu
            .compose_rgba(&packed, atlas.pages(), &case.palette)
            .unwrap();
        let want = pack::emulate_scene(&packed, atlas.pages()).unwrap();
        let frame: Vec<u8> = want.iter().map(|p| p.index).collect();
        assert_eq!(indices, frame, "{}", case.name);
        let scene = want.iter().map(|p| p.scene);
        assert_eq!(rgba, colours(&case, scene), "{}", case.name);
    }
}

/// Indices as RGBA8 bytes through the case's palette.
fn colours(case: &Case, indices: impl Iterator<Item = u8>) -> Vec<u8> {
    indices
        .flat_map(|i| {
            let c = case.palette.colors[usize::from(i)];
            [c.r, c.g, c.b, 255]
        })
        .collect()
}

/// The case's items with every third one moved by `(3, -2)`, as the
/// display frames between ticks move a unit's items (`world_view::unit_motion`).
fn moved(case: &Case) -> Vec<DrawItem> {
    let mut items = case.items.clone();
    for it in items.iter_mut().step_by(3) {
        it.x += 3;
        it.y -= 2;
    }
    items
}

/// A draw list over a packed frame packs exactly as the frame of those
/// items would (items, bins, size, clears), without its map table and
/// base, which the compositor reads from the frame's own upload.
#[test]
fn a_draw_list_over_the_frame_packs_like_a_frame_of_its_items() {
    for case in cases() {
        let (atlas, frame) = prepare(&case).unwrap();
        let items = moved(&case);
        let bins = scene::bin(&items, &case.frames, &case.maps, case.view).unwrap();
        let list = frame
            .with_items(&items, &bins, &case.frames, &atlas.slots)
            .unwrap();
        let mut whole = case.clone();
        whole.items = items;
        let (_, want) = prepare(&whole).unwrap();
        assert_eq!(list.items, want.items, "{}", case.name);
        assert_eq!(list.bin_ranges, want.bin_ranges, "{}", case.name);
        assert_eq!(list.bin_items, want.bin_items, "{}", case.name);
        assert_eq!(list.params, want.params, "{}", case.name);
        assert!(list.maps.is_empty() && list.base.is_empty());
        // The frame itself is untouched.
        assert_eq!(frame, prepare(&case).unwrap().1, "{}", case.name);
    }
}

/// Bins over another view are refused.
#[test]
fn a_draw_list_over_another_view_is_refused() {
    let case = case_named("stress");
    let (atlas, frame) = prepare(&case).unwrap();
    let other = scene::Rect::new(0, 0, 64, 64);
    let bins = scene::bin(&case.items, &case.frames, &case.maps, other).unwrap();
    assert!(frame
        .with_items(&case.items, &bins, &case.frames, &atlas.slots)
        .is_err());
}

/// Local, needs a GPU: a moved draw list composed over the tick frame's
/// upload equals the emulation of a whole frame of those items over the
/// same base.
/// `cargo test -p d2-client --lib gpu_compositor::tests::gpu_list_over_a_frame_matches_emulation -- --ignored --nocapture`
#[test]
#[ignore = "needs a GPU"]
fn gpu_list_over_a_frame_matches_emulation() {
    let gpu = gpu();
    for case in cases() {
        let (atlas, frame) = prepare(&case).unwrap();
        let items = moved(&case);
        let bins = scene::bin(&items, &case.frames, &case.maps, case.view).unwrap();
        let list = frame
            .with_items(&items, &bins, &case.frames, &atlas.slots)
            .unwrap();
        let (rgba, _) = gpu
            .compose_over(&frame, &list, atlas.pages(), &case.palette)
            .unwrap();
        let mut whole = case.clone();
        whole.items = items;
        let (_, want) = prepare(&whole).unwrap();
        let want = emulate(&want, atlas.pages()).unwrap();
        assert_eq!(rgba, colours(&case, want.into_iter()), "{}", case.name);
    }
}

/// Local, needs a GPU: the next frame composed over the frame before's
/// index output still on the GPU (`encode_rgba_over`, live play's frame
/// chain, `world_view::node`) is byte-identical to the same frame composed
/// over that output read back and packed as its base, and to the CPU
/// emulation; the packed base is not read then (it is all wrong here).
/// `cargo test -p d2-client --lib gpu_compositor::tests::gpu_frame_over_the_gpu_base_matches_the_read_back_base -- --ignored --nocapture`
#[test]
#[ignore = "needs a GPU"]
fn gpu_frame_over_the_gpu_base_matches_the_read_back_base() {
    let gpu = gpu();
    for case in cases() {
        let (atlas, first) = prepare(&case).unwrap();
        let pages = atlas.pages();
        let texture = gpu.upload_atlas(pages);
        let n = pages.len() as u32;
        let size = first.pixel_count() as u64 * 4;
        let mut encoder = gpu.device().create_command_encoder(&Default::default());
        let one = gpu
            .encode_rgba(&mut encoder, &first, &texture, n, &case.palette)
            .unwrap()
            .expect("a view");
        gpu.queue().submit([encoder.finish()]);
        let words =
            |bytes: Vec<u8>| -> Vec<u8> { bytes.as_chunks::<4>().0.iter().map(|w| w[0]).collect() };
        let encoder = gpu.device().create_command_encoder(&Default::default());
        let back = words(gpu.read_back(encoder, &one.indices, size).unwrap());
        // The next frame: the items moved, over the first frame.
        let mut next_case = case.clone();
        next_case.items = moved(&case);
        let (_, next) = prepare(&next_case).unwrap();
        let plan = scene::FramePlan::NONE;
        let over_read_back = next.clone().with_frame(&back, plan).unwrap();
        let wrong_base = vec![77; back.len()];
        let over_gpu = next.with_frame(&wrong_base, plan).unwrap();
        let compose = |packed: &Packed, base: Option<&wgpu::Buffer>| {
            let mut encoder = gpu.device().create_command_encoder(&Default::default());
            let out = gpu
                .encode_rgba_over(&mut encoder, packed, &texture, n, &case.palette, base)
                .unwrap()
                .expect("a view");
            gpu.queue().submit([encoder.finish()]);
            let encoder = gpu.device().create_command_encoder(&Default::default());
            words(gpu.read_back(encoder, &out.indices, size).unwrap())
        };
        let want = compose(&over_read_back, None);
        let got = compose(&over_gpu, Some(&one.indices));
        assert_eq!(
            want,
            emulate(&over_read_back, pages).unwrap(),
            "{}",
            case.name
        );
        assert_eq!(got, want, "{}", case.name);
        // A base of another size is refused.
        let mut encoder = gpu.device().create_command_encoder(&Default::default());
        let small = gpu.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        assert!(gpu
            .encode_rgba_over(
                &mut encoder,
                &over_gpu,
                &texture,
                n,
                &case.palette,
                Some(&small)
            )
            .is_err());
    }
}

/// Local, needs a GPU: the cost of one display frame between ticks, on
/// every adapter, the software one included: a busy 16:9 game frame
/// (1068x600) of the items in view, and the same with the 64 px margin a
/// sliding camera needs. Each is moved and packed on the CPU and composed on
/// the GPU (submitted and waited for, so an upper bound). The compose is at
/// the game frame's size: the screen resolution does not enter it.
/// `cargo test -p d2-client --lib gpu_compositor::tests::gpu_motion_compose_cost -- --ignored --nocapture`
#[test]
#[ignore = "needs a GPU"]
fn gpu_motion_compose_cost() {
    use crate::world_view::unit_motion::moved;
    use std::time::{Duration, Instant};
    const MARGIN: i32 = crate::world_view::smooth::SNAP_PX;
    let view = scene::Rect::new(0, 0, 1068, 600);
    let around = scene::Rect::new(
        0,
        0,
        view.width + 2 * MARGIN as u32,
        view.height + 2 * MARGIN as u32,
    );
    let mut case = harness::stress("motion-cost", 11, 4200, around);
    (case.view, case.base, case.plan) = (view, None, scene::FramePlan::NONE);
    for it in &mut case.items {
        it.x -= MARGIN;
        it.y -= MARGIN;
        it.clip = view;
        it.shade = crate::scene::ShadeChain::new(it.shade.maps()).unwrap();
    }
    let (atlas, frame) = prepare(&case).unwrap();
    let in_view: Vec<DrawItem> = case
        .items
        .iter()
        .filter(|i| {
            let f = &case.frames[i.frame.0 as usize];
            scene::Rect::new(i.x, i.y, f.width, f.height)
                .intersect(&view)
                .is_some()
        })
        .copied()
        .collect();
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapters = bevy::tasks::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    for adapter in adapters {
        let info = adapter.get_info();
        let Ok((device, queue)) =
            bevy::tasks::block_on(adapter.request_device(&Default::default()))
        else {
            continue;
        };
        let gpu = Gpu::from_device(device, queue);
        for (name, list, slide) in [
            ("in view", &in_view, false),
            ("with margin", &case.items, true),
        ] {
            let (mut cpu, mut compose) = (Vec::new(), Vec::new());
            for n in 0..60 {
                let start = Instant::now();
                // The list with the margin slides: what stays off the frame drops out.
                let mut items: Vec<DrawItem> = if slide {
                    let d = bevy::math::IVec2::new(n % 7 - 3, n % 5 - 2);
                    let place = |i: &DrawItem| {
                        let f = &case.frames[i.frame.0 as usize];
                        moved(i, (f.width, f.height), d, view, view)
                    };
                    list.iter().filter_map(place).collect()
                } else {
                    list.clone()
                };
                for it in items.iter_mut().step_by(10) {
                    it.x += 1 + n % 5;
                }
                let bins = scene::bin(&items, &case.frames, &case.maps, case.view).unwrap();
                let list = frame
                    .with_items(&items, &bins, &case.frames, &atlas.slots)
                    .unwrap();
                cpu.push(start.elapsed());
                let (_, took) = gpu
                    .compose_over(&frame, &list, atlas.pages(), &case.palette)
                    .unwrap();
                compose.push(took);
            }
            let median = |mut v: Vec<Duration>| {
                v.sort();
                v[v.len() / 2].as_secs_f64() * 1000.0
            };
            println!(
                "{} ({:?}, {:?}), {} items {name}: CPU pack {:.3} ms, compose {:.3} ms",
                info.name,
                info.backend,
                info.device_type,
                list.len(),
                median(cpu),
                median(compose),
            );
        }
    }
}

#[test]
fn the_atlas_array_keeps_spare_layers_within_the_memory_budget() {
    assert_eq!(device::atlas_layers(0, 256), 0);
    assert_eq!(device::atlas_layers(1, 256), 5);
    assert_eq!(device::atlas_layers(20, 256), 30);
    // Spare capacity cannot push the game atlas beyond 256 MiB.
    assert_eq!(device::atlas_layers(60, 256), 64);
    assert_eq!(device::atlas_layers(64, 256), 64);
    // Within the device's limit, never fewer than the requested pages.
    assert_eq!(device::atlas_layers(60, 64), 64);
    assert_eq!(device::atlas_layers(70, 64), 70);
}

#[test]
fn only_changed_pages_are_written() {
    use std::sync::Arc;
    let page = |b: u8| {
        Arc::new(crate::frames::atlas::AtlasPage {
            pixels: vec![b],
            dirty: false,
            generation: 0,
        })
    };
    let held = vec![page(1), page(2)];
    // The same pages: nothing to write.
    assert!(device::changed_pages(&held, &held.clone()).is_empty());
    // A replaced page and a new one are written; a page with equal bytes
    // but not shared counts as changed.
    let next = vec![held[0].clone(), page(2), page(3)];
    assert_eq!(device::changed_pages(&held, &next), [1, 2]);
    // An empty array writes every page.
    assert_eq!(device::changed_pages(&[], &next), [0, 1, 2]);
}

fn make_patch(
    page: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    seed: u8,
) -> crate::frames::atlas::AtlasPatch {
    let pixels: Vec<u8> = (0..(w * h) as usize)
        .map(|i| (((i as u8).wrapping_add(seed)) % 254) + 1)
        .collect();
    crate::frames::atlas::AtlasPatch {
        slot: AtlasSlot { page, x, y, w, h },
        pixels: std::sync::Arc::from(pixels),
    }
}

fn apply_patch_cpu(page_pixels: &mut [u8], patch: &crate::frames::atlas::AtlasPatch) {
    let s = patch.slot;
    if s.is_empty() {
        return;
    }
    let page_size = crate::frames::PAGE_SIZE as usize;
    for row in 0..s.h as usize {
        let src = row * s.w as usize;
        let dst = (s.y as usize + row) * page_size + s.x as usize;
        page_pixels[dst..dst + s.w as usize]
            .copy_from_slice(&patch.pixels[src..src + s.w as usize]);
    }
}

fn read_atlas_layer(gpu: &Gpu, texture: &wgpu::Texture, layer: u32) -> Vec<u8> {
    let page_size = crate::frames::PAGE_SIZE;
    let size = u64::from(page_size) * u64::from(page_size);
    let staging = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("atlas readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(page_size),
                rows_per_image: Some(page_size),
            },
        },
        wgpu::Extent3d {
            width: page_size,
            height: page_size,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue().submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r);
    });
    gpu.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    rx.recv().expect("recv").expect("map");
    let bytes = staging.get_mapped_range(..).to_vec();
    staging.unmap();
    bytes
}

#[test]
fn patch_staging_packs_aligned_rows_and_skips_empty_and_old() {
    use crate::frames::atlas::{AtlasBatch, AtlasPatch};
    use std::sync::Arc;

    let old = AtlasBatch {
        version: 1,
        patches: Arc::from([make_patch(0, 1, 1, 3, 5, 10)]),
    };
    let p1 = make_patch(0, 1, 1, 1, 1, 1);
    let p2 = make_patch(0, 4, 1, 3, 5, 20);
    let p3 = make_patch(0, 10, 1, 17, 13, 40);
    let p4 = make_patch(1, 1, 1, 257, 3, 60);
    let empty = AtlasPatch {
        slot: AtlasSlot::EMPTY,
        pixels: Arc::from([]),
    };
    let next = AtlasBatch {
        version: 2,
        patches: Arc::from([p1.clone(), empty, p2.clone(), p3.clone(), p4.clone()]),
    };

    let (bytes, copies) = device::pack_patch_staging(&[old, next], 1);
    assert_eq!(copies.len(), 4);
    assert_eq!(
        copies.iter().map(|c| c.stride).collect::<Vec<_>>(),
        [256, 256, 256, 512]
    );
    assert_eq!(
        copies.iter().map(|c| c.offset).collect::<Vec<_>>(),
        [0, 256, 256 + 5 * 256, 256 + 5 * 256 + 13 * 256]
    );
    assert_eq!(bytes.len(), 256 + 5 * 256 + 13 * 256 + 3 * 512);

    for (copy, patch) in copies.iter().zip([p1, p2, p3, p4]) {
        assert_eq!(copy.slot, patch.slot);
        let w = patch.slot.w as usize;
        let h = patch.slot.h as usize;
        let stride = copy.stride as usize;
        for row in 0..h {
            let start = copy.offset as usize + row * stride;
            assert_eq!(
                &bytes[start..start + w],
                &patch.pixels[row * w..(row + 1) * w]
            );
            assert!(bytes[start + w..start + stride].iter().all(|&b| b == 0));
        }
    }
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_sync_atlas_patches_odd_widths_match_full_upload() {
    use crate::frames::atlas::{AtlasBatch, AtlasPage, AtlasPatch, AtlasSync};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    let gpu = gpu();
    let p1 = make_patch(0, 1, 1, 1, 1, 3);
    let p2 = make_patch(0, 4, 1, 3, 5, 17);
    let p3 = make_patch(0, 10, 1, 17, 13, 39);
    let p4 = make_patch(0, 30, 1, 257, 3, 81);
    let empty = AtlasPatch {
        slot: AtlasSlot::EMPTY,
        pixels: Arc::from([]),
    };

    let b1 = AtlasBatch {
        version: 1,
        patches: Arc::from([p1.clone(), empty, p2.clone()]),
    };
    let b2 = AtlasBatch {
        version: 2,
        patches: Arc::from([p3.clone(), p4.clone()]),
    };
    let acked = Arc::new(AtomicU64::new(0));
    let mut resident = None;

    let sync1 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 1,
        batches: Arc::from([b1.clone()]),
        acked: Arc::clone(&acked),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync1),
        2
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(acked.load(Ordering::Acquire), 1);

    let sync2 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 2,
        batches: Arc::from([b1, b2]),
        acked: Arc::clone(&acked),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync2),
        2
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(acked.load(Ordering::Acquire), 2);

    let page_bytes = (crate::frames::PAGE_SIZE * crate::frames::PAGE_SIZE) as usize;
    let mut cpu_page = AtlasPage {
        pixels: vec![0; page_bytes],
        dirty: false,
        generation: 0,
    };
    for patch in [&p1, &p2, &p3, &p4] {
        apply_patch_cpu(&mut cpu_page.pixels, patch);
    }

    let full_tex = gpu.upload_atlas(&[cpu_page.clone()]);
    let mut legacy = None;
    gpu.sync_atlas(&mut legacy, &[Arc::new(cpu_page.clone())]);

    let got_patches = read_atlas_layer(&gpu, resident.as_ref().unwrap().texture(), 0);
    let got_upload = read_atlas_layer(&gpu, &full_tex, 0);
    let got_legacy = read_atlas_layer(&gpu, legacy.as_ref().unwrap().texture(), 0);
    assert_eq!(got_patches, cpu_page.pixels);
    assert_eq!(got_upload, cpu_page.pixels);
    assert_eq!(got_legacy, cpu_page.pixels);
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_sync_atlas_patches_array_grow_preserves_old_and_applies_new() {
    use crate::frames::atlas::{AtlasBatch, AtlasSync};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    let gpu = gpu();
    let acked = Arc::new(AtomicU64::new(0));
    let mut resident = None;

    let old_a = make_patch(0, 1, 1, 17, 13, 5);
    let old_b = make_patch(0, 40, 20, 257, 3, 29);
    let b1 = AtlasBatch {
        version: 1,
        patches: Arc::from([old_a.clone(), old_b.clone()]),
    };
    let sync1 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 1,
        batches: Arc::from([b1.clone()]),
        acked: Arc::clone(&acked),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync1),
        2
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(resident.as_ref().unwrap().pages(), 1);

    // 6 pages exceeds atlas_layers(1, limit) == 5, forcing a texture array grow.
    let new_layer0 = make_patch(0, 100, 100, 3, 5, 73);
    let overwrite_layer0 = make_patch(0, 5, 5, 7, 4, 151);
    let new_layer5 = make_patch(5, 1, 1, 257, 3, 199);
    let b2 = AtlasBatch {
        version: 2,
        patches: Arc::from([
            new_layer0.clone(),
            overwrite_layer0.clone(),
            new_layer5.clone(),
        ]),
    };
    let sync2 = AtlasSync {
        epoch: 1,
        pages: 6,
        base_version: 0,
        version: 2,
        batches: Arc::from([b1, b2]),
        acked: Arc::clone(&acked),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync2),
        3
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(resident.as_ref().unwrap().pages(), 6);
    assert_eq!(acked.load(Ordering::Acquire), 2);

    let page_bytes = (crate::frames::PAGE_SIZE * crate::frames::PAGE_SIZE) as usize;
    let mut want_layer0 = vec![0u8; page_bytes];
    apply_patch_cpu(&mut want_layer0, &old_a);
    apply_patch_cpu(&mut want_layer0, &old_b);
    apply_patch_cpu(&mut want_layer0, &new_layer0);
    apply_patch_cpu(&mut want_layer0, &overwrite_layer0);
    let mut want_layer5 = vec![0u8; page_bytes];
    apply_patch_cpu(&mut want_layer5, &new_layer5);

    let tex = resident.as_ref().unwrap().texture();
    assert_eq!(read_atlas_layer(&gpu, tex, 0), want_layer0);
    assert_eq!(read_atlas_layer(&gpu, tex, 5), want_layer5);
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_sync_atlas_patches_resize_then_inplace_same_encoder_preserves_second_batch() {
    use crate::frames::atlas::{AtlasBatch, AtlasSync};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    let gpu = gpu();
    let acked = Arc::new(AtomicU64::new(0));
    let mut resident = None;

    let old_a = make_patch(0, 1, 1, 17, 13, 5);
    let old_b = make_patch(0, 40, 20, 257, 3, 29);
    let b1 = AtlasBatch {
        version: 1,
        patches: Arc::from([old_a.clone(), old_b.clone()]),
    };
    let sync1 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 1,
        batches: Arc::from([b1.clone()]),
        acked: Arc::clone(&acked),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync1),
        2
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(resident.as_ref().unwrap().pages(), 1);

    let v1_layer0 = make_patch(0, 100, 100, 3, 5, 73);
    let v1_overwrite = make_patch(0, 5, 5, 7, 4, 151);
    let v1_layer5 = make_patch(5, 1, 1, 257, 3, 199);
    let b2 = AtlasBatch {
        version: 2,
        patches: Arc::from([v1_layer0.clone(), v1_overwrite.clone(), v1_layer5.clone()]),
    };
    let sync2 = AtlasSync {
        epoch: 1,
        pages: 6,
        base_version: 0,
        version: 2,
        batches: Arc::from([b1.clone(), b2.clone()]),
        acked: Arc::clone(&acked),
    };

    let v2_layer0 = make_patch(0, 160, 120, 19, 7, 211);
    let v2_overwrite_old = make_patch(0, 42, 20, 11, 3, 233);
    let b3 = AtlasBatch {
        version: 3,
        patches: Arc::from([v2_layer0.clone(), v2_overwrite_old.clone()]),
    };
    let sync3 = AtlasSync {
        epoch: 1,
        pages: 6,
        base_version: 0,
        version: 3,
        batches: Arc::from([b1, b2, b3]),
        acked: Arc::clone(&acked),
    };

    // Case 4 (resize 1 -> 6) followed immediately by Case 3 (in-place on layer 0) on one encoder.
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync2),
        3
    );
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync3),
        2
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(resident.as_ref().unwrap().pages(), 6);
    assert_eq!(acked.load(Ordering::Acquire), 3);

    let page_bytes = (crate::frames::PAGE_SIZE * crate::frames::PAGE_SIZE) as usize;
    let mut want_layer0 = vec![0u8; page_bytes];
    apply_patch_cpu(&mut want_layer0, &old_a);
    apply_patch_cpu(&mut want_layer0, &old_b);
    apply_patch_cpu(&mut want_layer0, &v1_layer0);
    apply_patch_cpu(&mut want_layer0, &v1_overwrite);
    apply_patch_cpu(&mut want_layer0, &v2_layer0);
    apply_patch_cpu(&mut want_layer0, &v2_overwrite_old);
    let mut want_layer5 = vec![0u8; page_bytes];
    apply_patch_cpu(&mut want_layer5, &v1_layer5);

    let tex = resident.as_ref().unwrap().texture();
    assert_eq!(read_atlas_layer(&gpu, tex, 0), want_layer0);
    assert_eq!(read_atlas_layer(&gpu, tex, 5), want_layer5);
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_sync_atlas_patches_epoch_change_resets_gutters() {
    use crate::frames::atlas::{AtlasBatch, AtlasSync};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    let gpu = gpu();
    let mut resident = None;

    let stale_fill = make_patch(0, 0, 0, 64, 64, 11);
    let sync1 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 1,
        batches: Arc::from([AtlasBatch {
            version: 1,
            patches: Arc::from([stale_fill]),
        }]),
        acked: Arc::new(AtomicU64::new(0)),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync1),
        1
    );
    gpu.queue().submit([encoder.finish()]);

    let fresh_patch = make_patch(0, 10, 10, 3, 5, 97);
    let acked2 = Arc::new(AtomicU64::new(0));
    let sync2 = AtlasSync {
        epoch: 2,
        pages: 1,
        base_version: 0,
        version: 1,
        batches: Arc::from([AtlasBatch {
            version: 1,
            patches: Arc::from([fresh_patch.clone()]),
        }]),
        acked: Arc::clone(&acked2),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync2),
        1
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(acked2.load(Ordering::Acquire), 1);

    let page_bytes = (crate::frames::PAGE_SIZE * crate::frames::PAGE_SIZE) as usize;
    let mut want = vec![0u8; page_bytes];
    apply_patch_cpu(&mut want, &fresh_patch);
    assert_eq!(
        read_atlas_layer(&gpu, resident.as_ref().unwrap().texture(), 0),
        want
    );
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_sync_atlas_patches_duplicate_and_stale_are_noop() {
    use crate::frames::atlas::{AtlasBatch, AtlasSync};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    let gpu = gpu();
    let acked = Arc::new(AtomicU64::new(0));
    let mut resident = None;

    let p1 = make_patch(0, 1, 1, 3, 5, 7);
    let p2 = make_patch(0, 8, 1, 5, 3, 19);
    let b2 = AtlasBatch {
        version: 2,
        patches: Arc::from([p1.clone(), p2.clone()]),
    };
    let sync_v2 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 2,
        batches: Arc::from([b2.clone()]),
        acked: Arc::clone(&acked),
    };
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync_v2),
        2
    );
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync_v2),
        0
    );

    let sync_stale = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 1,
        batches: Arc::from([AtlasBatch {
            version: 1,
            patches: Arc::from([make_patch(0, 1, 1, 3, 5, 200)]),
        }]),
        acked: Arc::clone(&acked),
    };
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync_stale),
        0
    );

    let p3 = make_patch(0, 20, 1, 17, 13, 55);
    let sync_v3 = AtlasSync {
        epoch: 1,
        pages: 1,
        base_version: 0,
        version: 3,
        batches: Arc::from([
            b2,
            AtlasBatch {
                version: 3,
                patches: Arc::from([p3.clone()]),
            },
        ]),
        acked: Arc::clone(&acked),
    };
    assert_eq!(
        gpu.sync_atlas_patches(&mut resident, &mut encoder, &sync_v3),
        1
    );
    gpu.queue().submit([encoder.finish()]);
    assert_eq!(acked.load(Ordering::Acquire), 3);

    let page_bytes = (crate::frames::PAGE_SIZE * crate::frames::PAGE_SIZE) as usize;
    let mut want = vec![0u8; page_bytes];
    apply_patch_cpu(&mut want, &p1);
    apply_patch_cpu(&mut want, &p2);
    apply_patch_cpu(&mut want, &p3);
    assert_eq!(
        read_atlas_layer(&gpu, resident.as_ref().unwrap().texture(), 0),
        want
    );
}

#[test]
#[ignore = "needs a GPU"]
fn gpu_encode_indices_over_matches_encode_rgba_over() {
    use std::sync::Arc;

    let gpu = gpu();
    let words =
        |bytes: Vec<u8>| -> Vec<u8> { bytes.as_chunks::<4>().0.iter().map(|w| w[0]).collect() };

    for name in [
        "vector-key-order",
        "stress",
        "two-pages",
        "frame-no-clear",
        "empty",
    ] {
        let case = case_named(name);
        let (atlas, first) = prepare(&case).unwrap();
        let texture = gpu.upload_atlas(atlas.pages());
        let n = atlas.page_count();
        let size = first.pixel_count() as u64 * 4;

        let mut encoder = gpu.device().create_command_encoder(&Default::default());
        let want = gpu
            .encode_rgba_over(&mut encoder, &first, &texture, n, &case.palette, None)
            .unwrap()
            .expect("a view");
        gpu.queue().submit([encoder.finish()]);
        let want_indices = words(
            gpu.read_back(
                gpu.device().create_command_encoder(&Default::default()),
                &want.indices,
                size,
            )
            .unwrap(),
        );
        let want_rgba = gpu
            .read_back(
                gpu.device().create_command_encoder(&Default::default()),
                &want.rgba,
                size,
            )
            .unwrap();

        let mut encoder = gpu.device().create_command_encoder(&Default::default());
        let (got_buf, got_inputs) = gpu
            .encode_indices_over(&mut encoder, &first, &texture, n, &case.palette, None)
            .unwrap()
            .expect("a view");
        gpu.queue().submit([encoder.finish()]);
        assert!(got_inputs.palette().is_some(), "{name}");
        let got_indices = words(
            gpu.read_back(
                gpu.device().create_command_encoder(&Default::default()),
                &got_buf,
                size,
            )
            .unwrap(),
        );
        assert_eq!(got_indices, want_indices, "{name}");

        // FrameInputs built by encode_indices_over carries palette and maps for encode_over.
        let mut encoder = gpu.device().create_command_encoder(&Default::default());
        let over_rgba = gpu
            .encode_over(&mut encoder, &first, &texture, n, &got_inputs)
            .unwrap()
            .expect("rgba");
        gpu.queue().submit([encoder.finish()]);
        let got_rgba = gpu
            .read_back(
                gpu.device().create_command_encoder(&Default::default()),
                &over_rgba,
                size,
            )
            .unwrap();
        assert_eq!(got_rgba, want_rgba, "{name}");

        // Chain over GPU base.
        let mut next_case = case.clone();
        next_case.items = moved(&case);
        let (_, next) = prepare(&next_case).unwrap();
        let mut encoder = gpu.device().create_command_encoder(&Default::default());
        let want_next = gpu
            .encode_rgba_over(
                &mut encoder,
                &next,
                &texture,
                n,
                &case.palette,
                Some(&got_buf),
            )
            .unwrap()
            .expect("a view");
        let (got_next, _) = gpu
            .encode_indices_over(
                &mut encoder,
                &next,
                &texture,
                n,
                &case.palette,
                Some(&got_buf),
            )
            .unwrap()
            .expect("a view");
        gpu.queue().submit([encoder.finish()]);
        let want_next_indices = words(
            gpu.read_back(
                gpu.device().create_command_encoder(&Default::default()),
                &want_next.indices,
                size,
            )
            .unwrap(),
        );
        let got_next_indices = words(
            gpu.read_back(
                gpu.device().create_command_encoder(&Default::default()),
                &got_next,
                size,
            )
            .unwrap(),
        );
        assert_eq!(got_next_indices, want_next_indices, "{name}");

        if name == "stress" {
            // Exercise shared_maps cache, palette cache, scene cache, and empty-base zero buffer.
            assert!(first.base.iter().all(|&b| b == 0));
            let mut cached = first.clone();
            cached.shared_maps = Some(Arc::from(cached.maps.as_slice()));
            cached.maps.clear();
            cached.base.clear();
            for _ in 0..2 {
                let mut encoder = gpu.device().create_command_encoder(&Default::default());
                let (buf, _) = gpu
                    .encode_indices_over(&mut encoder, &cached, &texture, n, &case.palette, None)
                    .unwrap()
                    .expect("a view");
                gpu.queue().submit([encoder.finish()]);
                let out = words(
                    gpu.read_back(
                        gpu.device().create_command_encoder(&Default::default()),
                        &buf,
                        size,
                    )
                    .unwrap(),
                );
                assert_eq!(out, want_indices);
            }

            let mut encoder = gpu.device().create_command_encoder(&Default::default());
            assert!(matches!(
                gpu.encode_indices_over(&mut encoder, &first, &texture, n + 1, &case.palette, None),
                Err(GpuError::PageCount { .. })
            ));
            let small = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            assert!(gpu
                .encode_indices_over(
                    &mut encoder,
                    &first,
                    &texture,
                    n,
                    &case.palette,
                    Some(&small)
                )
                .is_err());

            let mut empty_view = first.clone();
            empty_view.params.width = 0;
            empty_view.params.height = 0;
            assert!(gpu
                .encode_indices_over(&mut encoder, &empty_view, &texture, n, &case.palette, None)
                .unwrap()
                .is_none());
        }
    }
}
