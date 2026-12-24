//! What the card must offer: the bindless features, the downlevel flag and
//! the limits the image buckets and the storage tables need. Every device
//! builder (the window's, the headless one's, the test devices) asks for
//! the same set through [`required_features`] and `renderer::device_limits`.

/// Most image buckets (`texture_2d_array`s) the tables group binds.
pub(crate) const MAX_BUCKETS: u32 = 1024;
/// Most reflection probe cubes the world's probe array binds.
pub(crate) const MAX_PROBES: u32 = 256;
/// Storage buffers a shader stage reads: the tables' share of them.
pub(crate) const MIN_STORAGE_BUFFERS: u32 = 16;

/// The device features every renderer device requires.
pub(crate) fn required_features() -> wgpu::Features {
    wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::TEXTURE_BINDING_ARRAY
        | wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING
        | wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY
        | wgpu::Features::INDIRECT_FIRST_INSTANCE
}

/// `Ok` when `adapter` offers every required feature, the indirect
/// execution downlevel flag and the raised limits; otherwise an error that
/// names each miss with the GPU and its backend.
pub(crate) fn check_adapter(adapter: &wgpu::Adapter) -> Result<(), String> {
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
        MAX_BUCKETS + MAX_PROBES,
    );
    limit(
        "max_storage_buffers_per_shader_stage",
        have.max_storage_buffers_per_shader_stage,
        MIN_STORAGE_BUFFERS,
    );
    if missing.is_empty() {
        return Ok(());
    }
    let info = adapter.get_info();
    Err(format!(
        "Your graphics card {} cannot run vcod: it lacks functions vcod needs. Update the \
         graphics driver; if that does not help, the card is too old. Details: {:?}, {}",
        info.name,
        info.backend,
        missing.join(", ")
    ))
}
