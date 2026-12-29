//! What the card must offer: the bindless features, the downlevel flag and
//! the limits the image buckets and the storage tables need. The
//! window's device, the headless one's and the tests' come from
//! [`open_device`].

use anyhow::Context;

/// Most image buckets (`texture_2d_array`s) the tables group binds.
pub(crate) const MAX_BUCKETS: u32 = 1024;
/// Most reflection probe cubes the world's probe array binds.
pub(crate) const MAX_PROBES: u32 = 256;
/// The samplers the tables group's images sample through (`TexSamplers::all`).
pub(crate) const MAX_SAMPLERS: u32 = 4 * crate::texture_settings::TexSamplers::ROWS as u32;
const MAX_ARRAY_ELEMENTS: u32 = MAX_BUCKETS + MAX_PROBES + MAX_SAMPLERS;
/// Storage buffers a shader stage reads: the tables' share of them.
pub(crate) const MIN_STORAGE_BUFFERS: u32 = 16;

pub(crate) fn required_features() -> wgpu::Features {
    wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::TEXTURE_BINDING_ARRAY
        | wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING
        | wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY
        | wgpu::Features::INDIRECT_FIRST_INSTANCE
}

/// The limits every renderer device asks for, the window's and the
/// headless one's alike: wgpu's defaults with the adapter's own where a
/// map or a window outgrows them.
pub(super) fn device_limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    let a = adapter.limits();
    wgpu::Limits {
        // One stage-params UBO must stay reachable through dynamic offsets,
        // past the default 64 KiB uniform binding window.
        max_uniform_buffer_binding_size: a.max_uniform_buffer_binding_size,
        // A CoD4 map's reflection probes, six layers each.
        max_texture_array_layers: a.max_texture_array_layers,
        // A CoD4 map's static models baked at every LOD: mp_creek's
        // vertices are 393 MB, past the default 256 MB.
        max_buffer_size: a.max_buffer_size,
        // A window over several screens.
        max_texture_dimension_2d: a.max_texture_dimension_2d,
        // The CoD4 lit world pass binds 17 images, past WebGPU's 16.
        max_sampled_textures_per_shader_stage: a.max_sampled_textures_per_shader_stage,
        // The image buckets, the probe cubes and the samplers, one binding array each.
        max_binding_array_elements_per_shader_stage: MAX_ARRAY_ELEMENTS,
        max_binding_array_sampler_elements_per_shader_stage: MAX_SAMPLERS,
        // The storage tables the multi-draw records read.
        max_storage_buffers_per_shader_stage: MIN_STORAGE_BUFFERS,
        ..Default::default()
    }
}

/// A device with what the renderer needs and what its timers and early depth
/// test take where the adapter has it.
pub(crate) fn open_device(
    adapter: &wgpu::Adapter,
    label: &str,
) -> anyhow::Result<(wgpu::Device, wgpu::Queue)> {
    let wanted = wgpu::Features::TIMESTAMP_QUERY
        | crate::frame_prof::extra_features()
        | crate::frame_prof::frag_features()
        | crate::frame_prof::group_features()
        | wgpu::Features::SHADER_EARLY_DEPTH_TEST;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_features: required_features() | (adapter.features() & wanted),
        required_limits: device_limits(adapter),
        ..Default::default()
    }))
    .context("failed to create the wgpu device")
}

/// `Ok` when `adapter` offers every required feature, the indirect
/// execution downlevel flag and the raised limits; otherwise an error that
/// names each miss with the GPU and its backend, and the other adapters.
pub(crate) fn check_adapter(
    instance: &wgpu::Instance,
    adapter: &wgpu::Adapter,
) -> Result<(), String> {
    let mut missing: Vec<String> = Vec::new();
    let lacks = required_features() - adapter.features();
    for (name, _) in lacks.iter_names() {
        missing.push(format!("feature {name}"));
    }
    let flags = adapter.get_downlevel_capabilities().flags;
    if !flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION) {
        missing.push("downlevel flag INDIRECT_EXECUTION".to_string());
    }
    let have = adapter.limits();
    let mut limit = |name: &str, have: u32, want: u32| {
        if have < want {
            missing.push(format!("limit {name} {want} (adapter: {have})"));
        }
    };
    limit(
        "max_binding_array_elements_per_shader_stage",
        have.max_binding_array_elements_per_shader_stage,
        MAX_ARRAY_ELEMENTS,
    );
    limit(
        "max_binding_array_sampler_elements_per_shader_stage",
        have.max_binding_array_sampler_elements_per_shader_stage,
        MAX_SAMPLERS,
    );
    limit(
        "max_storage_buffers_per_shader_stage",
        have.max_storage_buffers_per_shader_stage,
        MIN_STORAGE_BUFFERS,
    );
    if missing.is_empty() {
        return Ok(());
    }
    let name = |a: &wgpu::Adapter| {
        let info = a.get_info();
        format!("{} ({:?})", info.name, info.backend)
    };
    let used = name(adapter);
    let mut others: Vec<String> =
        pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
            .iter()
            .map(name)
            .filter(|n| *n != used)
            .collect();
    if others.is_empty() {
        others.push("none".into());
    }
    Err(format!(
        "Your graphics card {used} cannot run vcod: it lacks functions vcod needs. Update the \
         graphics driver, or set the environment variable WGPU_BACKEND to vulkan, dx12 or metal \
         to reach a card through another interface. If neither helps, the card is too old. \
         Other cards found: {}. Missing: {}",
        others.join(", "),
        missing.join(", ")
    ))
}
