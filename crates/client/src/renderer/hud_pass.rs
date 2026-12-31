//! The 2D layer: the HUD and debug text passes, HUD quad upload and HUD texture
//! resolution as retail registers 2D images.

use super::*;
use crate::entity_material::wgpu_blend_factor;
use crate::renderer::gpu_util;
use std::collections::BTreeSet;
use vcod_common::game::Game;
use vcod_common::material::{Blend2d, TexFilter};

/// Debug-HUD glyph budget per frame; lines past it are cut.
pub(super) const MAX_HUD_GLYPHS: usize = 1024;

pub(super) const MAX_HUD_QUADS: usize = 16384;

/// Debug-HUD text over an embedded font atlas; drawn last, ignoring depth.
pub(super) struct HudTextPass {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) pipeline_1x: wgpu::RenderPipeline,
    pub(super) vertex_buf: wgpu::Buffer,
    pub(super) index_buf: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
}

/// On-screen HUD (chat, killfeed, scoreboard, status). Same lazy texture
/// cache and run pattern as [`FxPass`]; no depth test.
pub(super) struct HudPass {
    /// Straight alpha and additive, then a script stage's or a material's own on its first draw.
    pub(super) pipelines: Vec<HudPipelines>,
    pub(super) shader: wgpu::ShaderModule,
    pub(super) layout: wgpu::PipelineLayout,
    pub(super) format: wgpu::TextureFormat,
    pub(super) samples: u32,
    pub(super) vertex_buf: wgpu::Buffer,
    pub(super) index_buf: wgpu::Buffer,
    pub(super) texture_layout: wgpu::BindGroupLayout,
    /// image name -> texture; `None` = failed to resolve, warned already.
    pub(super) textures: HashMap<String, Option<HudTexture>>,
    /// Implicit images the cgame registers mipmapped ([`hud_mip_names`]);
    /// empty without a gamestate, where no cgame runs.
    pub(super) mip_names: HashSet<String>,
    /// (texture, quad count, index into `pipelines`) runs in draw order.
    pub(super) runs: Vec<(Arc<str>, usize, usize)>,
    /// For the F3 overlay.
    pub(super) quad_count: usize,
}

pub(super) struct HudPipelines {
    blend: Blend2d,
    /// For the map pass, which carries the depth target.
    map: wgpu::RenderPipeline,
    /// For the single-sample pass after the bloom.
    after: wgpu::RenderPipeline,
}

impl HudPass {
    /// The pipelines that blend as `blend`, built on the first ask.
    fn blend(&mut self, device: &wgpu::Device, blend: Blend2d) -> usize {
        if let Some(i) = self.pipelines.iter().position(|p| p.blend == blend) {
            return i;
        }
        let (src, dst) = (blend.factors.as_ref()).unwrap_or(&(BlendFactor::One, BlendFactor::Zero));
        let state = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu_blend_factor(src),
                dst_factor: wgpu_blend_factor(dst),
                operation: wgpu::BlendOperation::Add,
            },
            // the target's alpha is no part of the picture
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let made = self.pipelines_of(device, blend, state);
        self.pipelines.push(made);
        self.pipelines.len() - 1
    }

    fn pipelines_of(
        &self,
        device: &wgpu::Device,
        blend: Blend2d,
        state: wgpu::BlendState,
    ) -> HudPipelines {
        HudPipelines {
            blend,
            map: self.pipeline(device, self.samples, true, blend.cutout, state),
            after: self.pipeline(device, 1, false, blend.cutout, state),
        }
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        samples: u32,
        depth: bool,
        cutout: bool,
        blend: wgpu::BlendState,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hud pipeline"),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HudVert>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, // pos (clip space)
                        1 => Float32x2, // uv
                        2 => Float32x4, // color
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some(if cutout { "fs_cutout" } else { "fs_main" }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: depth.then(|| wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                // depth ignored, draws over everything
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        })
    }

    /// The runs into `pass`, the single-sample pipelines when `single`.
    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, single: bool) -> usize {
        let mut draws = 0;
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint16);
        let mut first = 0usize;
        for (texture, count, pipelines) in &self.runs {
            if let Some(Some(tex)) = self.textures.get(&**texture) {
                let p = &self.pipelines[*pipelines];
                pass.set_pipeline(if single { &p.after } else { &p.map });
                pass.set_bind_group(0, &tex.bg, &[]);
                pass.draw_indexed((first * 6) as u32..((first + count) * 6) as u32, 0, 0..1);
                draws += 1;
            }
            first += count;
        }
        draws
    }
}

/// A HUD image and its bind group, which holds the samplers `how` asks for and
/// is rebuilt when `r_textureMode` changes.
pub(super) struct HudTexture {
    pub(super) view: wgpu::TextureView,
    pub(super) how: HudImage,
    pub(super) bg: wgpu::BindGroup,
    /// Retail's default shader, which draws whatever the quad's colour.
    pub(super) default: bool,
    /// The name's 2D type, when it does not draw [`plain`].
    pub(super) typed: Option<Arc<Material>>,
}

impl Renderer {
    /// Quads in draw order, pixel coords with origin top-left; `time` in seconds
    /// ([`ShaderClock`]). Textures resolve lazily by name; an unresolvable one warns
    /// once and is cached as `None`.
    pub fn set_hud_quads(&mut self, fs: &dyn AssetSource, quads: Vec<HudQuad>, time: f64) {
        let (up, pass, cap_warned) = self.hud_upload();
        up.upload(pass, fs, &quads, ShaderClock(time), cap_warned);
    }

    /// Uploads the images of `names`, each as a quad's `texture` spells it, before a frame draws
    /// them. A name with no image is left to the quad that asks for it.
    pub fn prewarm_hud(&mut self, fs: &dyn AssetSource, names: &BTreeSet<String>) {
        let (up, pass, _) = self.hud_upload();
        for name in names {
            if up.has_image(fs, name) {
                up.texture(pass, fs, name);
            }
        }
    }

    fn hud_upload(&mut self) -> (HudUpload<'_>, &mut HudPass, &mut bool) {
        let up = HudUpload {
            device: &self.device,
            queue: &self.queue,
            samplers: &self.tex_samplers,
            image_map: self.shader_lib.image_map(),
            lib: &self.shader_lib,
            textures: &self.textures,
            image_gamma: self.image_gamma.as_ref(),
            identity_light: self.identity_light,
            size: (self.config.width as f32, self.config.height as f32),
        };
        (up, &mut self.hud_pass, &mut self.hud_quad_cap_warned)
    }

    /// Images the HUD pass holds, loaded or not found.
    #[cfg(test)]
    pub(crate) fn hud_images(&self) -> usize {
        self.hud_pass.textures.len()
    }

    /// Quads drawn last frame, for the F3 overlay.
    pub fn hud_quad_count(&self) -> usize {
        self.hud_pass.quad_count
    }

    /// The weapons a gamestate's cgame registers, configstring 7's table
    /// (`None` without a gamestate): their icons go up mipmapped. A changed
    /// set reloads the HUD images.
    pub fn set_hud_weapons(&mut self, weapons: Option<&[Option<vcod_common::weapon::WeaponDef>]>) {
        let names = weapons.map(hud_mip_names).unwrap_or_default();
        if names != self.hud_pass.mip_names {
            self.hud_pass.textures.clear();
            self.hud_pass.mip_names = names;
        }
    }
}

/// A HUD colour is a display value; `scale` (`colour_scale`) takes it into
/// the framebuffer, and the ramp's overbright doubling brings a lit gen back
/// on display. Alpha is a coverage weight.
pub(super) fn hud_colour([r, g, b, a]: [f32; 4], scale: f32) -> [f32; 4] {
    [r * scale, g * scale, b * scale, a]
}

pub(super) fn create_hud_text_pass(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    samples: u32,
) -> HudTextPass {
    // Nearest sampling: glyphs draw at integer scales, filtering would blur them.
    let atlas = hud_text::build_atlas();
    let texture = gpu_util::plain_texture(
        device,
        Some("hud font atlas"),
        (hud_text::ATLAS_W as u32, hud_text::ATLAS_H as u32),
        wgpu::TextureFormat::R8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    write_level(queue, &texture, 0, 0, &atlas);
    let view = texture.create_view(&Default::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("hud font sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    });

    let bg_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("hud text layout"),
        entries: &[gpu_util::texture_2d(0), gpu_util::filtering_sampler(1)],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hud text"),
        layout: &bg_layout,
        entries: &gpu_util::entries([
            wgpu::BindingResource::TextureView(&view),
            wgpu::BindingResource::Sampler(&sampler),
        ]),
    });

    // Two quads per glyph (shadow + text); quad n spans vertices 4n..4n+4.
    const MAX_QUADS: usize = MAX_HUD_GLYPHS * 2;
    let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("hud text vertices"),
        size: (MAX_QUADS * 4 * std::mem::size_of::<HudVert>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indices: Vec<u16> = (0..MAX_QUADS)
        .flat_map(|q| {
            let b = (q * 4) as u16;
            [b, b + 1, b + 2, b, b + 2, b + 3]
        })
        .collect();
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("hud text indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let shader = device.create_shader_module(wgpu::include_wgsl!("../hud_text.wgsl"));
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("hud text pipeline layout"),
        bind_group_layouts: &[Some(&bg_layout)],
        immediate_size: 0,
    });
    // The map pass (MSAA or not) carries the depth target; the pass after
    // the bloom draws single-sample with no depth into the resolved scene.
    let make = |samples: u32, depth: bool| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hud text pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HudVert>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, // pos (clip space)
                        1 => Float32x2, // uv
                        2 => Float32x4, // color
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: depth.then(|| wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                // depth ignored, draws over everything
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        })
    };
    let (pipeline, pipeline_1x) = (make(samples, true), make(1, false));

    HudTextPass {
        pipeline,
        pipeline_1x,
        vertex_buf,
        index_buf,
        bind_group,
    }
}

/// OpenGL's window leaves out the row whose centre is on a box's top edge and draws the one on its
/// bottom edge, wgpu the reverse (cod11-hud-protocol.md 8.4.1): the corners of such an edge go
/// down by 1/256 px, the step a GPU rounds a vertex to. An upright box's texture stays in place.
fn gl_rows(quad: &HudQuad) -> ([[f32; 2]; 4], [[f32; 2]; 4]) {
    let (mut verts, mut uvs) = (quad.verts, quad.uvs);
    for i in 0..4 {
        let [x, y] = quad.verts[i];
        let step = (y * 256.0).round();
        if step.rem_euclid(256.0) != 128.0 {
            continue;
        }
        verts[i][1] = (step + 1.0) / 256.0;
        let [other_x, other_y] = quad.verts[3 - i];
        if other_x == x && other_y != y {
            let k = (verts[i][1] - y) / (other_y - y);
            uvs[i] = std::array::from_fn(|n| {
                let from = quad.uvs[i][n];
                from + (quad.uvs[3 - i][n] - from) * k
            });
        }
    }
    (verts, uvs)
}

/// Whether `sh` is one image in straight alpha under the quad's own colour.
fn plain(sh: &Material) -> bool {
    matches!(sh.stages.as_slice(), [st]
        if st.blend == Some((BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha))
            && st.rgb_gen == RgbGen::Vertex
            && st.alpha_gen == AlphaGen::Vertex
            && matches!(&st.bundles[0], b if b.anim.is_none() && b.tcmods.is_empty()))
}

/// [`Renderer::set_hud_quads`]'s inputs, apart from the renderer for the
/// offscreen tests.
pub(super) struct HudUpload<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) samplers: &'a TexSamplers,
    pub(super) image_map: &'a HashMap<String, String>,
    pub(super) lib: &'a MaterialLib,
    pub(super) textures: &'a texture_settings::TextureSettings,
    pub(super) image_gamma: Option<&'a [u8; 256]>,
    pub(super) identity_light: f32,
    /// The target's size in px.
    pub(super) size: (f32, f32),
}

impl HudUpload<'_> {
    fn has_image(&self, fs: &dyn AssetSource, key: &str) -> bool {
        let key = unfiltered(key);
        hud_texture_path(key, self.image_map, fs) != HudTex::Missing
            || cod2_hud_image(fs, self.lib, key).is_some()
    }

    /// `key`'s texture out of `pass`'s cache, read and uploaded into it on the first ask.
    fn texture<'p>(
        &self,
        pass: &'p mut HudPass,
        fs: &dyn AssetSource,
        key: &str,
    ) -> Option<&'p HudTexture> {
        if !pass.textures.contains_key(key) {
            // A default-if-missing quad that resolves draws as its own name.
            let name = default_shader_fallback(key).unwrap_or(key);
            let typed = super::world_load::image_type(fs, "2d", name);
            let typed = typed.map(|sh| Material::from_shader(&sh));
            let sh = typed.as_ref().or_else(|| self.lib.get(name));
            let how = hud_image(name, sh, &pass.mip_names);
            let material_image = cod2_hud_image(fs, self.lib, name);
            let key_image = (unfiltered(key), material_image);
            let mut tex = self.load(pass, fs, key_image, self.image_map, how);
            if let Some(tex) = tex.as_mut().filter(|t| !t.default) {
                tex.typed = typed.filter(|sh| !plain(sh)).map(Arc::new);
            }
            pass.textures.insert(key.to_string(), tex);
        }
        pass.textures.get(key)?.as_ref()
    }

    fn load(
        &self,
        pass: &HudPass,
        fs: &dyn AssetSource,
        (name, material_image): (&str, Option<&str>),
        image_map: &HashMap<String, String>,
        how: HudImage,
    ) -> Option<HudTexture> {
        resolve_hud_texture(
            self.device,
            self.queue,
            &pass.texture_layout,
            self.samplers,
            fs,
            image_map,
            material_image,
            name,
            how,
            self.textures.world_picmip(!how.picmip),
            self.image_gamma,
            self.textures.store(),
        )
    }

    /// The CoD1 script of `texture` when it does not draw [`plain`]: it draws stage by stage, as
    /// retail's 2D quads do.
    fn stage_script(&self, fs: &dyn AssetSource, texture: &str) -> Option<&Material> {
        if fs.game() != Game::Cod1 || matches!(texture, "white" | "black") {
            return None;
        }
        let name = default_shader_fallback(texture).unwrap_or(texture);
        // `R_FindShader` cuts the name at its first `.` (0x4fc5c0)
        let name = name.split('.').next()?;
        let sh = self.lib.get(name).filter(|sh| !sh.stages.is_empty())?;
        (!plain(sh)).then_some(sh)
    }

    /// The key in `pass`'s cache of the image stage `i` of `sh` draws at `time`, loaded on the first
    /// ask; `None` when no pak ships it.
    fn stage_texture(
        &self,
        pass: &mut HudPass,
        fs: &dyn AssetSource,
        sh: &Material,
        i: usize,
        time: ShaderClock,
    ) -> Option<Arc<str>> {
        let b0 = &sh.stages[i].bundles[0];
        let image = match (&b0.anim, &b0.image) {
            (Some(anim), _) if !anim.paths.is_empty() => {
                anim.paths[anim_frame_index(anim.fps, anim.paths.len(), time)].as_str()
            }
            (_, ImageRef::Path(p)) => p,
            _ => "$whiteimage",
        };
        // no image name holds a line break
        let key: Arc<str> = format!("{}\n{i}\n{image}", sh.name).into();
        if !pass.textures.contains_key(&*key) {
            let how = HudImage {
                clamp: b0.clamp,
                ..hud_image(&sh.name, Some(sh), &pass.mip_names)
            };
            let tex = self.load(pass, fs, (image, None), &HashMap::new(), how);
            pass.textures.insert(key.to_string(), tex);
        }
        pass.textures.get(&*key)?.as_ref().map(|_| key)
    }

    fn quad_verts(
        &self,
        quad: &HudQuad,
        color: [f32; 4],
        [a, b, c, d, tx, ty]: [f32; 6],
        gl: bool,
    ) -> [HudVert; 4] {
        let (w, h) = self.size;
        let (verts, uvs) = if gl {
            gl_rows(quad)
        } else {
            (quad.verts, quad.uvs)
        };
        std::array::from_fn(|i| {
            let [px, py] = verts[i];
            let [s, t] = uvs[i];
            HudVert {
                // pixel coords, origin top-left -> clip space
                pos: [px / w * 2.0 - 1.0, 1.0 - py / h * 2.0],
                uv: [a * s + c * t + tx, b * s + d * t + ty],
                color,
            }
        })
    }

    /// Resolves each quad's texture into `pass`'s cache, writes the vertex
    /// buffer and the draw runs. Past [`MAX_HUD_QUADS`] the rest are dropped
    /// with one warning, `cap_warned` keeping it.
    pub(super) fn upload(
        &self,
        pass: &mut HudPass,
        fs: &dyn AssetSource,
        quads: &[HudQuad],
        time: ShaderClock,
        cap_warned: &mut bool,
    ) {
        let quads = if quads.len() > MAX_HUD_QUADS {
            if !*cap_warned {
                *cap_warned = true;
                log::warn!(
                    "hud: {} quads exceeds the {MAX_HUD_QUADS} cap, truncating",
                    quads.len()
                );
            }
            &quads[..MAX_HUD_QUADS]
        } else {
            quads
        };

        let gl = fs.game() == Game::Cod1;
        let mut verts: Vec<HudVert> = Vec::with_capacity(quads.len() * 4);
        let mut runs: Vec<(Arc<str>, usize, usize)> = Vec::new();
        // A run of glyphs on one font page asks the same of every quad.
        let same = |a: &HudQuad, b: &HudQuad| {
            Arc::ptr_eq(&a.texture, &b.texture) || a.texture == b.texture
        };
        for group in quads.chunk_by(same) {
            let texture = &group[0].texture;
            let (key, blend) = match hud::split_blend(texture) {
                (Blend2d::ALPHA, _) => (texture.clone(), Blend2d::ALPHA),
                (own, k) => (Arc::from(k), own),
            };
            let script = self.stage_script(fs, texture);
            let (default, typed) = match script {
                Some(_) => (false, None),
                None => (self.texture(pass, fs, &key))
                    .map_or((false, None), |t| (t.default, t.typed.clone())),
            };
            if let Some(sh) = script.or(typed.as_deref()) {
                for (i, st) in sh.stages.iter().enumerate() {
                    if verts.len() / 4 + group.len() > MAX_HUD_QUADS {
                        break;
                    }
                    // a type's `$texturename` is the image `key` holds
                    let own = matches!(&st.bundles[0].image, ImageRef::Path(p) if *p == sh.name);
                    let key = match typed.is_some() && own {
                        true => Some(key.clone()),
                        false => self.stage_texture(pass, fs, sh, i, time),
                    };
                    let Some(key) = key else {
                        continue;
                    };
                    let uv = bundle_affine(&st.bundles[0].tcmods, time);
                    for quad in group {
                        let rgba = fx_stage_rgba(Some(st), quad.rgba, self.identity_light, time);
                        verts.extend(self.quad_verts(quad, rgba, uv, gl));
                    }
                    let blend = Blend2d {
                        factors: st.blend,
                        cutout: false,
                    };
                    let blend = pass.blend(self.device, blend);
                    runs.push((key, group.len(), blend));
                }
                continue;
            }
            let blend = pass.blend(self.device, blend);
            let name = default_shader_fallback(&key).unwrap_or(&key);
            let scale = colour_scale(self.lib.get(name), self.identity_light);
            for quad in group {
                // `black` shares `white`'s 1x1 texture; force the rgb here so it
                // draws black regardless of the element colour, alpha untouched.
                let rgba = if &*key == "black" {
                    [0.0, 0.0, 0.0, quad.rgba[3]]
                } else if default {
                    [1.0; 4]
                } else {
                    hud_colour(quad.rgba, scale)
                };
                verts.extend(self.quad_verts(quad, rgba, UV_AFFINE_IDENTITY, gl));
            }
            runs.push((key, group.len(), blend));
        }

        self.queue
            .write_buffer(&pass.vertex_buf, 0, bytemuck::cast_slice(&verts));
        pass.quad_count = quads.len();
        pass.runs = runs;
    }
}

/// `hud.wgsl` samples an image with mipmaps through [`TexSamplers::hud`], one
/// without through `GL_LINEAR` or by the nearest texel.
pub(super) fn create_hud_pass(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    samples: u32,
) -> HudPass {
    let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("hud texture layout"),
        entries: &[
            gpu_util::texture_2d(0),
            gpu_util::filtering_sampler(1),
            gpu_util::filtering_sampler(2),
        ],
    });

    // Quad n spans vertices 4n..4n+4.
    let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("hud vertices"),
        size: (MAX_HUD_QUADS * 4 * std::mem::size_of::<HudVert>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indices: Vec<u16> = (0..MAX_HUD_QUADS)
        .flat_map(|q| {
            let b = (q * 4) as u16;
            [b, b + 1, b + 2, b, b + 2, b + 3]
        })
        .collect();
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("hud indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let shader = device.create_shader_module(wgpu::include_wgsl!("../hud.wgsl"));
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("hud pipeline layout"),
        bind_group_layouts: &[Some(&texture_layout)],
        immediate_size: 0,
    });
    let add = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let add = wgpu::BlendState {
        color: add,
        alpha: add,
    };
    let mut pass = HudPass {
        pipelines: Vec::new(),
        shader,
        layout,
        format,
        samples,
        vertex_buf,
        index_buf,
        texture_layout,
        textures: HashMap::new(),
        mip_names: HashSet::new(),
        runs: Vec::new(),
        quad_count: 0,
    };
    for (blend, state) in [
        (Blend2d::ALPHA, wgpu::BlendState::ALPHA_BLENDING),
        (Blend2d::of(BlendFactor::SrcAlpha, BlendFactor::One), add),
    ] {
        let made = pass.pipelines_of(device, blend, state);
        pass.pipelines.push(made);
    }
    pass
}

/// `black` (pak4 `scripts/hud.shader`: `map $whiteimage`, `rgbGen const 0`)
/// shares the white texture, and `set_hud_quads` forces its quads black.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum HudTex {
    White,
    Black,
    /// [`crate::hud::DEFAULT_SHADER`], or a [`crate::hud::default_if_missing`]
    /// name with no image.
    Default,
    Path(String),
    Missing,
}

/// A material name resolves through the shader scripts' image map, as fx;
/// anything else is a bare pk3 path. `ShaderLib::load` folds material names to
/// lowercase, so the lookup does too.
pub(super) fn hud_texture_path(
    name: &str,
    image_map: &HashMap<String, String>,
    fs: &dyn AssetSource,
) -> HudTex {
    match name {
        "white" | "$whiteimage" => return HudTex::White,
        "black" => return HudTex::Black,
        hud::DEFAULT_SHADER => return HudTex::Default,
        _ => {}
    }
    if let Some(rest) = default_shader_fallback(name) {
        return match hud_texture_path(rest, image_map, fs) {
            HudTex::Missing => HudTex::Default,
            found => found,
        };
    }
    let path = image_map
        .get(name)
        .or_else(|| image_map.get(&name.to_ascii_lowercase()))
        .map(String::as_str)
        .unwrap_or(name);
    match resolve_fx_path(&HashMap::new(), fs, path) {
        Some(p) => HudTex::Path(p),
        None => HudTex::Missing,
    }
}

/// A CoD2 HUD name that is a material (`fonts/gamefonts`): its colour map,
/// ahead of any loose image of the same name.
pub(super) fn cod2_hud_image<'a>(
    fs: &dyn AssetSource,
    lib: &'a MaterialLib,
    name: &str,
) -> Option<&'a str> {
    if !fs.game().uses_iwds() {
        return None;
    }
    match lib.get(name)?.texture(TexSemantic::Color)? {
        ImageRef::Path(p) => Some(p),
        _ => None,
    }
}

/// `img` with every texel's alpha at 255.
pub(super) fn opaque(mut img: Image) -> Image {
    if let ImageData::Rgba8(px) = &mut img.data {
        px.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|t| t[3] = 255);
    }
    img
}

/// The name a [`crate::hud::default_if_missing`] quad asks for.
pub(super) fn default_shader_fallback(name: &str) -> Option<&str> {
    name.strip_prefix(hud::DEFAULT_SHADER)?.strip_prefix(':')
}

/// How retail uploads a HUD or menu image: flag 1, flag 2 (`r_picmip`), flags
/// 0x10 and 0x20 (docs/research/cod11-front-end.md, section 14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HudImage {
    pub(super) mip: bool,
    pub(super) picmip: bool,
    pub(super) clamp: Clamp,
    /// CoD4's materials of filter 1 (cod4-world.md 9.11).
    pub(super) nearest: bool,
}

/// A script's or a `.stype`'s keywords, else 3 (mipmapped, picmipped, repeating) from
/// `RE_RegisterShader`, for the names in `mip_names`, and 0x30 (clamped) from
/// `RE_RegisterShaderNoMip`. A CoD4 name says its filter in front.
pub(super) fn hud_image(
    name: &str,
    sh: Option<&Material>,
    mip_names: &HashSet<String>,
) -> HudImage {
    if let Some(sh) = sh.filter(|sh| !sh.stages.is_empty()) {
        let clamp = sh
            .stages
            .iter()
            .flat_map(|st| st.bundles.first())
            .next()
            .map_or(Clamp::NONE, |b| b.clamp);
        return HudImage {
            mip: !sh.nomipmaps,
            picmip: !sh.nopicmip,
            clamp,
            nearest: false,
        };
    }
    let mip = mip_names.contains(&hud_image_key(name));
    HudImage {
        mip: mip || name.starts_with(hud::MIPMAPPED),
        picmip: mip,
        clamp: if mip { Clamp::NONE } else { Clamp::BOTH },
        nearest: name.starts_with(hud::NEAREST),
    }
}

/// `name` without the filter in front.
fn unfiltered(name: &str) -> &str {
    let mipmapped = name.strip_prefix(hud::MIPMAPPED);
    mipmapped
        .or_else(|| name.strip_prefix(hud::NEAREST))
        .unwrap_or(name)
}

/// A 2D image name as `hud_mip_names` stores it: lowercase, no extension.
pub(super) fn hud_image_key(name: &str) -> String {
    let lower = name.to_ascii_lowercase().replace('\\', "/");
    match lower.rsplit_once('.') {
        Some((stem, "tga" | "jpg" | "dds")) => stem.to_string(),
        _ => lower,
    }
}

/// The implicit 2D images the cgame registers mipmapped, through trap 0x30, not
/// 0x58 (`NoMip`): each weapon's four icons (`CG_RegisterWeapon`, cgame
/// 0x30034cf0) and `CG_RegisterGraphics`' names (0x30020da0).
pub(super) fn hud_mip_names(weapons: &[Option<vcod_common::weapon::WeaponDef>]) -> HashSet<String> {
    const GRAPHICS: [&str; 3] = ["gfx/2d/net", "gfx/2d/backtile", "gfx/2d/select"];
    let mut names: HashSet<String> = GRAPHICS.iter().map(|n| n.to_string()).collect();
    for def in weapons.iter().flatten() {
        names.extend(hud::weapon_icons(def).map(|icon| hud_image_key(icon)));
    }
    names
}

/// The bind group for a HUD texture: the image, the sampler of one with mipmaps
/// and of one without, both of the image's address mode.
pub(super) fn hud_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    tex: &TexSamplers,
    view: &wgpu::TextureView,
    HudImage { clamp, nearest, .. }: HudImage,
) -> wgpu::BindGroup {
    let unmipped = match nearest {
        true => TexSamplers::row(TexFilter::Point),
        false => TexSamplers::UNMIPPED,
    };
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hud texture"),
        layout,
        entries: &gpu_util::entries([
            wgpu::BindingResource::TextureView(view),
            wgpu::BindingResource::Sampler(tex.hud(clamp)),
            wgpu::BindingResource::Sampler(tex.get(unmipped, clamp)),
        ]),
    })
}

/// A name that does not resolve warns once; the caller caches the `None`.
pub(super) fn resolve_hud_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture_layout: &wgpu::BindGroupLayout,
    tex: &TexSamplers,
    fs: &dyn AssetSource,
    image_map: &HashMap<String, String>,
    material_image: Option<&str>,
    name: &str,
    how: HudImage,
    picmip: u32,
    gamma: Option<&[u8; 256]>,
    store: texture_settings::Store,
) -> Option<HudTexture> {
    let found = match (hud_texture_path(name, image_map, fs), material_image) {
        // A CoD2 material's colour map wins, a default-if-missing name's too.
        (HudTex::Path(_) | HudTex::Missing | HudTex::Default, Some(p)) => {
            HudTex::Path(p.to_string())
        }
        (found, _) => found,
    };
    let default = found == HudTex::Default;
    let (mut img, path) = match found {
        HudTex::White | HudTex::Black => (assets::white_1x1(), None),
        // The default shader's one stage blends nothing (0x4fd780), so its
        // image's alpha of 32 never shows.
        HudTex::Default => (opaque(assets::default_image()), None),
        HudTex::Path(path) => (assets::load_path_image(fs, &path), Some(path)),
        HudTex::Missing => {
            log::warn!("hud: no texture found for {name:?}, dropping its quads");
            return None;
        }
    };
    let load = texture_settings::path_levels(fs);
    let level_name = path.as_deref().unwrap_or(name);
    let mips = if how.mip {
        texture_settings::Mips::chain(level_name, &load)
    } else {
        texture_settings::Mips::single(level_name, &load)
    };
    let levels = texture_settings::prepare(&mut img, picmip, gamma, store, mips);
    let view = upload_levels(device, queue, name, &img, &levels);
    let bg = hud_bind_group(device, texture_layout, tex, &view, how);
    Some(HudTexture {
        view,
        how,
        bg,
        default,
        typed: None,
    })
}
