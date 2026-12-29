//! Encodes the world's draws: the draw groups and lit sets, one world draw into
//! a pass (the lit ones as multi-draw runs), the depth prepass and the dlight
//! pass.

use super::*;

/// Which draws one depth prepass pass takes ([`Renderer::encode_depth_prepass`]):
/// the world's, the entities', `floatZ` too, and whether it keeps the
/// depth an earlier part left.
#[derive(Clone, Copy)]
pub(super) struct PrepassParts {
    pub(super) world: bool,
    pub(super) ents: bool,
    pub(super) floatz: bool,
    pub(super) load: bool,
}

/// The frame's point lights and what they draw over ([`Renderer::encode_points`]).
pub(super) struct PointPass<'a> {
    world_list: &'a [WorldItem],
    ent_draws: &'a [EntDraw],
    /// Per instance, whether a light reaches it.
    ents: Vec<bool>,
    gun: bool,
    /// The item the pass draws before, past the last that sorts up to decal.
    pub(super) at: usize,
}

/// Farther along an axis than any stock view model ends from the eye, in units.
const GUN_REACH: f32 = 100.0;

/// Whether world draw `kind` takes the depth prepass
/// ([`cod2::LitBind::prepass`]): only the lit family's opaque ones.
pub(super) fn takes_prepass(world: &WorldGpu, kind: DrawRef) -> bool {
    let DrawRef::Stage(i) = kind else {
        return false;
    };
    let sb = &world.stage_batches[i as usize];
    sb.cod2.is_some_and(|lit| lit.prepass)
}

/// Whether world draw `kind` writes `floatZ` in the depth prepass of a
/// CoD4 frame a feather reads, and whether it alpha tests there
/// ([`cod2::LitBind::floatz`]).
pub(super) fn takes_floatz(world: &WorldGpu, kind: DrawRef) -> Option<bool> {
    let DrawRef::Stage(i) = kind else {
        return None;
    };
    world.stage_batches[i as usize].cod2?.floatz
}

/// Whether world draw `kind` reads its record through the tables group
/// alone ([`Renderer::emit_world_draw`]'s lit draws): a lit stage batch
/// that is neither CoD2's water nor a `cod4_worldfx` stage.
pub(super) fn reads_records(world: &WorldGpu, kind: DrawRef) -> bool {
    let DrawRef::Stage(i) = kind else {
        return false;
    };
    let sb = &world.stage_batches[i as usize];
    !sb.draws_by_groups(world.cod2.is_some()) && sb.cod2.is_some_and(|l| !l.water)
}

/// Whether an entity surface on `skin` takes the depth prepass: its
/// first stage is opaque, depth written and not alpha tested.
pub(super) fn ent_takes_prepass(skin: &EntSkin) -> bool {
    skin.stages.first().is_some_and(|st| st.prepass)
}

impl WorldGpu {
    /// The world's vertices and gathered indices, for [`RunEncoder`].
    pub(super) fn geometry(&self) -> GeometryBufs<'_> {
        GeometryBufs {
            world: Some(GeomBuf {
                vertices: &self.vertex_buf,
                indices: &self.index_buf,
                format: wgpu::IndexFormat::Uint32,
            }),
            pool: None,
        }
    }

    pub(super) fn stage_offset(&self, slot: u32) -> u32 {
        u32::try_from(u64::from(slot) * self.stage_params_stride)
            .expect("stage params slot offset fits a dynamic offset")
    }
}

impl Renderer {
    /// The profile's GPU group of the main pass's `item`; `soft` says whether
    /// an fx run reads the depth copy.
    pub(super) fn draw_group(
        &self,
        item: SortedItem,
        world_list: &[WorldItem],
        ent_draws: &[EntDraw],
        soft: impl Fn(usize) -> bool,
    ) -> crate::frame_prof::Group {
        use crate::frame_prof::Group;
        match item {
            SortedItem::World(wi) => {
                let WorldItem { set, draw: i, .. } = world_list[wi];
                let smodel = self.world.as_ref().is_some_and(|world| {
                    self.world_sets(world).nth(set).is_some_and(|(_, fds, _)| {
                        match fds[i as usize].kind {
                            DrawRef::Stage(si) => {
                                world.stage_batches[si as usize].cod2.is_some_and(|b| {
                                    matches!(
                                        b.entry,
                                        cod2::LitEntry::Cod4Model | cod2::LitEntry::Smodel
                                    )
                                })
                            }
                            DrawRef::Legacy(_) => false,
                        }
                    })
                });
                if smodel { Group::Smodel } else { Group::World }
            }
            SortedItem::Model(mi) if ent_draws[mi].gun => Group::Gun,
            SortedItem::Model(_) => Group::Ents,
            SortedItem::Mark(_) => Group::Marks,
            SortedItem::Fx(fi) if soft(fi) => Group::FxSoft,
            SortedItem::Fx(_) => Group::Fx,
        }
    }

    /// Whether `item` is a CoD1 static model draw (`Pass::Prop`), which the
    /// fragment counts keep apart.
    pub(super) fn is_prop_draw(&self, item: SortedItem, world_list: &[WorldItem]) -> bool {
        let SortedItem::World(wi) = item else {
            return false;
        };
        let WorldItem { set, draw: i, .. } = world_list[wi];
        self.world.as_ref().is_some_and(|world| {
            self.world_sets(world).nth(set).is_some_and(|(_, fds, _)| {
                matches!(fds[i as usize].kind, DrawRef::Legacy(Pass::Prop { .. }))
            })
        })
    }

    /// The world's draw sets: the world under the shared camera, then each
    /// moved brush model under its own.
    pub(super) fn world_sets<'a>(
        &'a self,
        world: &'a WorldGpu,
    ) -> impl Iterator<Item = (&'a Vec<DrawRange>, &'a Vec<FrameDraw>, &'a wgpu::BindGroup)> {
        std::iter::once((&world.draws, &world.frame_draws, &self.camera_bg)).chain(
            world
                .moved_draws
                .iter()
                .zip(&self.moved_cams)
                .map(|((d, o), (_, bg))| (d, o, bg)),
        )
    }

    /// Which `cod4_worldfx` stages the frame's gathered world draws hold:
    /// (feathered, distortion).
    pub(super) fn world_fx_drawn(&self, world: &WorldGpu) -> (bool, bool) {
        use cod4_worldfx::WorldFx;
        let mut out = (false, false);
        if self.world_fx.is_none() {
            return out;
        }
        for (_, frame_draws, _) in self.world_sets(world) {
            for fd in frame_draws {
                if let DrawRef::Stage(sb) = fd.kind {
                    match world.stage_batches[sb as usize].fx {
                        WorldFx::Feather => out.0 = true,
                        WorldFx::Distort => out.1 = true,
                        WorldFx::None => {}
                    }
                }
            }
        }
        out
    }

    /// One world draw. A lit one joins `enc`'s run (`lit`: so did the last, its bindings stand) under
    /// EQUAL with `equal`, the prepass's depth; any other binds all it reads. Without its copy in
    /// `fx_ready` a feathered stage draws as its plain one, a distortion stage not at all.
    pub(super) fn emit_world_draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (enc, draws): (&mut RunEncoder, &mut FrameDraws),
        world: &WorldGpu,
        set: usize,
        draw: &DrawRange,
        kind: DrawRef,
        lit: &mut bool,
        time: ShaderClock,
        fx_ready: (bool, bool),
        equal: bool,
    ) {
        if let DrawRef::Stage(sb_idx) = kind
            && world.stage_batches[sb_idx as usize].fx != cod4_worldfx::WorldFx::None
        {
            use cod4_worldfx::WorldFx;
            let sb = &world.stage_batches[sb_idx as usize];
            let ready = match sb.fx {
                WorldFx::Feather => fx_ready.0,
                _ => fx_ready.1,
            };
            let tangents = world.cod2.as_ref().map(|c| &c.tangent_buf);
            let pipe = self
                .world_fx
                .as_ref()
                .filter(|_| ready && (sb.fx == WorldFx::Feather || tangents.is_some()))
                .and_then(|p| p.pipeline(sb.fx, sb.state));
            match pipe {
                Some(p) => {
                    enc.break_run(pass, draws);
                    *lit = false;
                    pass.set_pipeline(p);
                    pass.set_bind_group(3, self.scene_copy.world_bind_group(), &[]);
                    if let (WorldFx::Distort, Some(t)) = (sb.fx, tangents) {
                        pass.set_vertex_buffer(1, t.slice(..));
                    }
                    let (mat, stage) = sb.groups();
                    pass.set_bind_group(1, mat.bind_group(time), &[]);
                    pass.set_bind_group(2, stage.bind_group(time), &[world.stage_offset(sb.slot)]);
                    pass.draw_indexed(draw.first..draw.first + draw.count, 0, 0..1);
                    tally(&self.census, |c| {
                        c.pipelines += 1;
                        c.bind_groups += 3;
                        c.world += 1;
                    });
                    return;
                }
                None if sb.fx == WorldFx::Distort => return,
                None => {}
            }
        }
        let groups = match kind {
            DrawRef::Legacy(want) => {
                enc.break_run(pass, draws);
                pass.set_pipeline(match want {
                    Pass::Opaque => &self.pipeline,
                    Pass::Solid => &self.solid_pipeline,
                    Pass::Prop { culled, solid } => {
                        &self.prop_pipelines[usize::from(culled)][usize::from(solid)]
                    }
                    Pass::Layer => &self.layer_pipeline,
                    Pass::Overlay => &self.overlay_pipeline,
                    Pass::Stage => return,
                });
                let call = &world.batch_draws[draw.batch as usize];
                pass.set_bind_group(1, &world.bind_groups[call.bind_group], &[]);
                1
            }
            DrawRef::Stage(sb_idx)
                if let (Some(bind), Some(c2)) =
                    (world.stage_batches[sb_idx as usize].cod2, &world.cod2) =>
            {
                let sb = &world.stage_batches[sb_idx as usize];
                if let Some(w) = c2.water.as_ref().filter(|_| bind.water) {
                    enc.break_run(pass, draws);
                    pass.set_pipeline(w.pipeline(sb.state));
                    pass.set_vertex_buffer(1, c2.tangent_buf.slice(..));
                    pass.set_bind_group(1, &w.material_bgs[bind.material as usize], &[]);
                    pass.set_bind_group(2, &w.sims[bind.lightmap as usize].bg, &[]);
                    2
                } else {
                    // only a lit draw leaves a run open, so none is here
                    if !*lit {
                        pass.set_bind_group(1, &self.tables.group, &[]);
                        pass.set_vertex_buffer(1, c2.tangent_buf.slice(..));
                        tally(&self.census, |c| c.bind_groups += 1);
                        *lit = true;
                    }
                    let key = RunKey {
                        pipeline: c2.pipeline(&bind, equal).clone(),
                        geometry: Geometry::World,
                    };
                    let args = Args {
                        index_count: draw.count,
                        instance_count: 1,
                        first_index: draw.first,
                        base_vertex: 0,
                        first_instance: world.record(set, sb_idx),
                    };
                    enc.draw(
                        pass,
                        draws,
                        &world.geometry(),
                        (&key, DrawKind::World),
                        args,
                    );
                    return;
                }
            }
            DrawRef::Stage(sb_idx) => {
                enc.break_run(pass, draws);
                let sb = &world.stage_batches[sb_idx as usize];
                if let Some(w) = sb.water {
                    let pipe = self.water_stages.get(sb.key());
                    pass.set_pipeline(
                        pipe.expect("load_world builds the water pipelines it takes"),
                    );
                    pass.set_bind_group(3, world.waters.group(w), &[]);
                } else {
                    pass.set_pipeline(self.stage_pipeline(sb.key()));
                }
                // animMap stages pick their frame per draw
                let (mat, stage) = sb.groups();
                pass.set_bind_group(1, mat.bind_group(time), &[]);
                pass.set_bind_group(2, stage.bind_group(time), &[world.stage_offset(sb.slot)]);
                2
            }
        };
        *lit = false;
        pass.draw_indexed(draw.first..draw.first + draw.count, 0, 0..1);
        tally(&self.census, |c| {
            c.pipelines += 1;
            c.bind_groups += groups;
            c.world += 1;
        });
    }

    /// The lit items go into `enc`'s runs, from what `at` left bound; without
    /// it the open run ends first. Returns what the last draw left bound; the
    /// last run stays open. `equal` picks the draws the prepass laid down.
    pub(super) fn encode_world_items(
        &self,
        sink: &mut wgpu::RenderPass<'_>,
        (enc, draws): (&mut RunEncoder, &mut FrameDraws),
        world: &WorldGpu,
        world_list: &[WorldItem],
        items: &[SortedItem],
        at: Option<WorldRunState>,
        time: ShaderClock,
        fx_ready: (bool, bool),
        equal: impl Fn(&WorldGpu, DrawRef) -> bool,
        dlights: bool,
    ) -> WorldRunState {
        let mut at = at.unwrap_or_else(|| {
            enc.flush(sink, draws);
            enc.bind(sink, &world.geometry(), Geometry::World);
            WorldRunState::default()
        });
        for item in items {
            let SortedItem::World(wi) = *item else {
                unreachable!("a world run holds world items")
            };
            let WorldItem { set, draw: i, .. } = world_list[wi];
            let (ranges, frame_draws, cam) = self
                .world_sets(world)
                .nth(set)
                .expect("collected from these sets");
            let fd = &frame_draws[i as usize];
            // a direct draw reads its set's camera; a lit draw takes its pose
            // from its record, so any set's camera serves it
            let bind_cam = |sink: &mut wgpu::RenderPass<'_>,
                            enc: &mut RunEncoder,
                            draws: &FrameDraws,
                            at: &mut WorldRunState| {
                if at.set != Some(set) {
                    enc.flush(sink, draws);
                    sink.set_bind_group(0, cam, &[]);
                    tally(&self.census, |c| c.bind_groups += 1);
                    at.set = Some(set);
                }
            };
            if at.set.is_none() || !reads_records(world, fd.kind) {
                bind_cam(sink, enc, draws, &mut at);
            }
            self.emit_world_draw(
                sink,
                (&mut *enc, &mut *draws),
                world,
                set,
                &ranges[fd.src as usize],
                fd.kind,
                &mut at.lit,
                time,
                fx_ready,
                equal(world, fd.kind),
            );
            // a batch's stages are back to back in its set's frame draws
            let last_stage = frame_draws
                .get(i as usize + 1)
                .is_none_or(|n| n.src != fd.src);
            let batch = ranges[fd.src as usize].batch;
            // CoD1's: the runs of CoD2 and CoD4 are `encode_points`'
            let lit = !world.dlights_of_batch[batch as usize].is_empty();
            if dlights && last_stage && lit && !Self::dlight_runs_of(world, set, batch).is_empty() {
                // direct draws that put the world's indices back after
                // them, so the world stays bound
                enc.flush(sink, draws);
                bind_cam(sink, enc, draws, &mut at);
                let n = self.emit_batch_dlights(sink, world, set, batch, time);
                enc.note_dlights(batch, n);
                sink.set_index_buffer(world.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                at.lit = false;
            }
        }
        at
    }

    /// The dlight runs of `set`'s `batch` (`WorldGpu::dlight_runs`, sorted
    /// by set, batch and light), drawn right after the batch's base stages
    /// as retail's stage iterator does (cod11-shader-scripts.md 3.1.2).
    pub(super) fn dlight_runs_of(world: &WorldGpu, set: usize, batch: u32) -> &[DlightRun] {
        let key = |r: &DlightRun| (r.moved.map_or(0, |m| m + 1), r.draw.batch);
        let runs = &world.dlight_runs;
        let lo = runs.partition_point(|r| key(r) < (set, batch));
        let hi = lo + runs[lo..].partition_point(|r| key(r) == (set, batch));
        &runs[lo..hi]
    }

    /// The prepass's world draws: ranges that touch and share a set, sidedness,
    /// wave and, with `floatz`, a cut material draw as one, in index order.
    /// LessEqual depth alone does not depend on the order. Returns the draws.
    pub(super) fn encode_prepass_world_joined(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (enc, draws): (&mut RunEncoder, &mut FrameDraws),
        world: &WorldGpu,
        world_list: &[WorldItem],
        floatz: bool,
    ) -> usize {
        let Some(c2) = &world.cod2 else {
            return 0;
        };
        // (set, two-sided, waves, the material when alpha tested), first,
        // count, record
        type Range = ((usize, bool, bool, Option<u32>), u32, u32, u32);
        let mut ranges: Vec<Range> = Vec::new();
        for &WorldItem { set, draw: i, .. } in world_list {
            let (draws, frame_draws, _) = self
                .world_sets(world)
                .nth(set)
                .expect("collected from these sets");
            let fd = &frame_draws[i as usize];
            let atest = match floatz {
                true => match takes_floatz(world, fd.kind) {
                    Some(atest) => atest,
                    None => continue,
                },
                false if takes_prepass(world, fd.kind) => false,
                false => continue,
            };
            let DrawRef::Stage(sb_idx) = fd.kind else {
                continue;
            };
            let sb = &world.stage_batches[sb_idx as usize];
            let Some(lit) = sb.cod2 else {
                continue;
            };
            let d = &draws[fd.src as usize];
            ranges.push((
                (
                    set,
                    sb.state.two_sided,
                    lit.waves,
                    atest.then_some(lit.material),
                ),
                d.first,
                d.count,
                world.record(set, sb_idx),
            ));
        }
        ranges.sort_unstable_by_key(|r| (r.0, r.1));
        // a batch's stages share its range
        ranges.dedup_by_key(|r| (r.0, r.1));
        if ranges.is_empty() {
            return 0;
        }
        pass.set_bind_group(0, &self.camera_bg, &[]);
        pass.set_bind_group(1, &self.tables.group, &[]);
        pass.set_vertex_buffer(1, c2.tangent_buf.slice(..));
        tally(&self.census, |c| c.bind_groups += 2);
        let geo = world.geometry();
        let mut n = 0;
        let mut k = 0;
        while k < ranges.len() {
            // a join draws with its first range's record: every range of a
            // key shares what `vs_main`'s position and `fs_floatz` read
            let (group, first, mut count, rec) = ranges[k];
            let (_, two_sided, _, atest) = group;
            k += 1;
            while let Some(&(g2, f2, c, ..)) = ranges.get(k)
                && g2 == group
                && f2 == first + count
            {
                count += c;
                k += 1;
            }
            let pipeline = match floatz {
                true => c2.floatz_pipeline(two_sided, atest.is_some()),
                false => c2.prepass_pipeline(two_sided),
            };
            let key = RunKey {
                pipeline: pipeline.clone(),
                geometry: Geometry::World,
            };
            let args = Args {
                index_count: count,
                instance_count: 1,
                first_index: first,
                base_vertex: 0,
                first_instance: rec,
            };
            enc.draw(pass, draws, &geo, (&key, DrawKind::PrepassWorld), args);
            n += 1;
        }
        n
    }

    /// `r_vc_depthprepass` (cod4-client-perf.md 12). With `floatz` it takes 1.7's set
    /// ([`takes_floatz`]) and writes the view depth too, as `R_DepthPrepassCallback`
    /// (iw3mp.exe 0x658f40; cod4-client-perf.md 35). Returns the draws.
    pub(super) fn encode_depth_prepass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        world_list: &[WorldItem],
        ent_draws: &[EntDraw],
        PrepassParts {
            world: world_draws,
            ents,
            floatz,
            load,
        }: PrepassParts,
    ) -> usize {
        let Some(world) = &self.world else {
            return 0;
        };
        // the cleared far plane reads as the copy's `far`
        let floatz_target = floatz.then(|| wgpu::RenderPassColorAttachment {
            view: self.soft.linz(),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: match load {
                    true => wgpu::LoadOp::Load,
                    false => wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(crate::camera::Z_FAR),
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }),
                },
                store: wgpu::StoreOp::Store,
            },
        });
        let depth = match floatz {
            true => Depth::FloatZ,
            false => Depth::Prepass,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("depth prepass"),
            color_attachments: match &floatz_target {
                Some(_) => std::slice::from_ref(&floatz_target),
                None => &[],
            },
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: match load {
                        true => wgpu::LoadOp::Load,
                        false => wgpu::LoadOp::Clear(1.0),
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let pass = &mut pass;
        let mut n = 0;
        let mut enc = RunEncoder::default();
        let draws = &mut *self.frame_draws.borrow_mut();
        if world_draws {
            n += self.encode_prepass_world_joined(
                pass,
                (&mut enc, draws),
                world,
                world_list,
                floatz,
            );
        }
        if ents {
            n += self.encode_prepass_ents(pass, (&mut enc, draws), ent_draws, floatz, depth);
        }
        enc.break_run(pass, draws);
        tally(&self.census, |c| *c += enc.census);
        n
    }

    /// The depth prepass's entity surfaces ([`Renderer::encode_depth_prepass`])
    /// as `enc`'s runs, binding the groups they read once the open run
    /// ends. Returns the draws.
    pub(super) fn encode_prepass_ents(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (enc, draws): (&mut RunEncoder, &mut FrameDraws),
        ent_draws: &[EntDraw],
        floatz: bool,
        depth: Depth,
    ) -> usize {
        let mut n = 0;
        let dynamic = &self.dynamic;
        enc.flush(pass, draws);
        pass.set_bind_group(0, &self.camera_bg, &[]);
        pass.set_bind_group(1, &self.tables.group, &[]);
        pass.set_bind_group(2, &dynamic.bone_bg, &[]);
        tally(&self.census, |c| c.bind_groups += 3);
        let geo = dynamic.pool.geometry();
        // (instance, surface) of every entity surface the prepass takes
        let mut surfs: Vec<(u32, u32)> = ent_draws
            .iter()
            .filter(|d| !d.gun)
            .filter(|d| {
                let model = &dynamic.models[dynamic.instances[d.inst as usize].0];
                let skin = &model.skins[d.surf as usize];
                match floatz {
                    true => skin.stages.first().is_some_and(|st| st.floatz),
                    false => ent_takes_prepass(skin),
                }
            })
            .map(|d| (d.inst, d.surf))
            .collect();
        // the nearest depth wins in any order, so an instance's rigid
        // surfaces go in surface order and the touching ones join
        surfs.sort_unstable();
        let mut k = 0;
        while k < surfs.len() {
            let (i, s) = surfs[k];
            let model = &dynamic.models[dynamic.instances[i as usize].0];
            let vm = &model.vm;
            let surf = &vm.surfaces[s as usize];
            let join = prepass_join(
                &surfs,
                k,
                (&vm.surfaces, &model.skins),
                |i| dynamic.instances[i as usize].0,
                |s| {
                    let image = vm.skin_images[vm.surfaces[s as usize].skin];
                    let cull_of = |p: usize| dynamic.materials.pipelines[p].0.3;
                    prepass_reads(&model.skins[s as usize], image, cull_of, depth)
                },
            );
            draw_ent_stages(
                pass,
                (&mut *enc, &mut *draws),
                &geo,
                &dynamic.materials,
                &self.tables.ent_records,
                (
                    vm.skin_images[surf.skin],
                    &model.skins[s as usize],
                    surf.base_vertex,
                ),
                &join,
                depth,
            );
            k += join.items;
            n += 1;
        }
        n
    }

    /// The entity surface items `items[from..end]` (no gun) as `enc`'s runs, each
    /// [`ent_join`] one draw. Unless `bound`, the open run ends and the camera, tables
    /// and bone groups bind first. Returns the item after the last drawn.
    pub(super) fn encode_ent_items(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (enc, draws): (&mut RunEncoder, &mut FrameDraws),
        items: &[SortedItem],
        (from, end): (usize, usize),
        ent_draws: &[EntDraw],
        stops: &[Option<usize>],
        bound: bool,
        equal: impl Fn(&EntSkin) -> bool,
    ) -> usize {
        let dynamic = &self.dynamic;
        if !bound {
            enc.flush(pass, draws);
            pass.set_bind_group(0, &self.camera_bg, &[]);
            pass.set_bind_group(1, &self.tables.group, &[]);
            pass.set_bind_group(2, &dynamic.bone_bg, &[]);
            tally(&self.census, |c| c.bind_groups += 3);
        }
        let geo = dynamic.pool.geometry();
        let mut j = from;
        while j < end {
            let SortedItem::Model(mi) = items[j] else {
                unreachable!("an entity run holds entity items")
            };
            let d = &ent_draws[mi];
            let model = &dynamic.models[dynamic.instances[d.inst as usize].0];
            let vm = &model.vm;
            let surf = &vm.surfaces[d.surf as usize];
            let join = ent_join(
                items,
                j,
                ent_draws,
                (&vm.surfaces, &model.skins),
                |i| dynamic.instances[i as usize].0,
                stops,
            );
            let skin = &model.skins[d.surf as usize];
            // a run is one skin, so one answer for all of it
            let depth = match equal(skin) {
                true => Depth::Equal,
                false => Depth::Plain,
            };
            draw_ent_stages(
                pass,
                (&mut *enc, &mut *draws),
                &geo,
                &dynamic.materials,
                &self.tables.ent_records,
                (vm.skin_images[surf.skin], skin, surf.base_vertex),
                &join,
                depth,
            );
            crate::frame_prof::count(crate::frame_prof::Count::EntDraws, 1);
            j += join.items;
        }
        j
    }

    /// The dlight runs `vc_shadows` holds back for its mask, after the items'
    /// batches and in their order. Returns the mark light draws.
    pub(super) fn emit_held_dlights(
        &self,
        sink: &mut wgpu::RenderPass<'_>,
        world: &WorldGpu,
        world_list: &[WorldItem],
        items: &[SortedItem],
        time: ShaderClock,
    ) -> u32 {
        let mut mark_draws = 0;
        for item in items {
            match *item {
                SortedItem::World(wi) => {
                    let WorldItem { set, draw: i, .. } = world_list[wi];
                    let (draws, frame_draws, cam) = self
                        .world_sets(world)
                        .nth(set)
                        .expect("collected from these sets");
                    let fd = &frame_draws[i as usize];
                    let batch = draws[fd.src as usize].batch;
                    let last_stage = frame_draws
                        .get(i as usize + 1)
                        .is_none_or(|n| n.src != fd.src);
                    if last_stage && !Self::dlight_runs_of(world, set, batch).is_empty() {
                        // a mark's lights bind their own vertices
                        sink.set_vertex_buffer(0, world.vertex_buf.slice(..));
                        sink.set_bind_group(0, cam, &[]);
                        self.emit_batch_dlights(sink, world, set, batch, time);
                    }
                }
                SortedItem::Mark(ri) => {
                    sink.set_bind_group(0, &self.camera_bg, &[]);
                    mark_draws += self.marks.draw_dlights(
                        sink,
                        ri,
                        time,
                        &self.level.frame_dlights,
                        &self.dlight,
                    );
                }
                SortedItem::Model(_) | SortedItem::Fx(_) => {}
            }
        }
        sink.set_bind_group(0, &self.camera_bg, &[]);
        mark_draws
    }

    /// Surface `d` of the view model. `bound` is the part whose draws came last; none binds the gun's
    /// depth range, groups and buffers first.
    pub(super) fn encode_gun_item(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        d: &EntDraw,
        bound: Option<u32>,
        depth: Depth,
    ) {
        let vmp = &self.vm_pass;
        let (part, surf) = (d.inst as usize, d.surf as usize);
        let model = &vmp.models[part];
        if bound.is_none() {
            let (w, h) = (self.config.width as f32, self.config.height as f32);
            pass.set_viewport(0.0, 0.0, w, h, 0.0, self.dynamic.gun_depth_range());
            pass.set_bind_group(0, &vmp.uniform_bg, &[]);
            pass.set_bind_group(1, &self.tables.group, &[]);
            tally(&self.census, |c| c.bind_groups += 2);
            let pool = &self.dynamic.pool;
            pass.set_vertex_buffer(0, pool.vertex().slice(..));
            pass.set_index_buffer(pool.index().slice(..), wgpu::IndexFormat::Uint16);
        }
        if bound != Some(d.inst) {
            let bones = model.bones.as_ref().expect("view model bones");
            pass.set_bind_group(2, &bones.bg, &[]);
            tally(&self.census, |c| c.bind_groups += 1);
        }
        draw_vm_stages(
            pass,
            &self.dynamic.materials,
            &self.tables.ent_records,
            vmp.images[part][surf],
            &vmp.skins[part][surf],
            &model.surfaces[surf],
            depth,
            &self.census,
        );
    }

    /// What the frame's point lights reach of its draws; `None` without a light or with nothing to
    /// light. `at` gives [`PointPass::at`].
    pub(super) fn point_pass<'a>(
        &self,
        eye: glam::Vec3,
        world_list: &'a [WorldItem],
        ent_draws: &'a [EntDraw],
        at: impl FnOnce() -> usize,
    ) -> Option<PointPass<'a>> {
        let lights = dlight::of_points(&self.point_lights());
        let world = self.world.as_ref().filter(|_| !lights.is_empty())?;
        let d = &self.dynamic;
        let cod4 = d.cod4_light.is_some();
        let ents: Vec<bool> = (0..d.instances.len())
            .map(|k| cod4 && instance_reached(d, k, &lights))
            .collect();
        let gun = cod4
            && ent_draws.iter().any(|e| e.gun)
            && lights
                .iter()
                .any(|l| dlight::reaches_box(l, l.origin, eye - GUN_REACH, eye + GUN_REACH));
        let any = gun || ents.contains(&true) || !world.dlight_runs.is_empty();
        any.then(|| PointPass {
            world_list,
            ent_draws,
            ents,
            gun,
            at: at(),
        })
    }

    /// The frame's point lights over `items`, all that is drawn up to the decals: on CoD2 every
    /// layer adds its own (cod2-materials.md 9.15), on CoD4 what the target's alpha says the layers
    /// over it left (cod4-world.md 3.7).
    pub(super) fn encode_points(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        points: &PointPass,
        items: &[SortedItem],
    ) {
        let world = self.world.as_ref().expect("a light reaches its draws");
        let c2 = world.cod2.as_ref().expect("a CoD2 or CoD4 map");
        let &PointPass {
            world_list,
            ent_draws,
            ..
        } = points;
        let d = &self.dynamic;
        pass.set_bind_group(0, &self.camera_bg, &[]);
        pass.set_bind_group(1, &self.tables.group, &[]);
        if let Some(clear) = &c2.clear_alpha {
            pass.set_pipeline(clear);
            pass.draw(0..3, 0..1);
        }
        // the gun is before all else
        let mut part = None;
        for item in items.iter().rev().filter(|_| points.gun) {
            if let SortedItem::Model(mi) = *item
                && ent_draws[mi].gun
            {
                self.encode_gun_item(pass, &ent_draws[mi], part, Depth::Points);
                part = Some(ent_draws[mi].inst);
            }
        }
        if part.is_some() {
            let (w, h) = (self.config.width as f32, self.config.height as f32);
            pass.set_viewport(0.0, 0.0, w, h, 0.0, 1.0);
            pass.set_bind_group(0, &self.camera_bg, &[]);
        }
        pass.set_bind_group(2, &d.bone_bg, &[]);
        pass.set_vertex_buffer(1, c2.tangent_buf.slice(..));
        let geo = GeometryBufs {
            world: world.geometry().world.map(|w| GeomBuf {
                indices: &world.dlight_index_buf,
                ..w
            }),
            ..d.pool.geometry()
        };
        let mut enc = RunEncoder::default();
        let args = &mut *self.frame_draws.borrow_mut();
        // the world's base hides nothing of itself, so its draws go last and by pipeline
        let mut base: Vec<(RunKey, Vec<Args>)> = Vec::new();
        for item in items.iter().rev() {
            let wi = match *item {
                SortedItem::World(wi) => wi,
                SortedItem::Model(mi) if !ent_draws[mi].gun => {
                    let e = &ent_draws[mi];
                    let model = &d.models[d.instances[e.inst as usize].0];
                    let skin = &model.skins[e.surf as usize];
                    let lit = skin.stages.first().is_some_and(|st| st.points.is_some());
                    if lit && points.ents[e.inst as usize] {
                        let surf = &model.vm.surfaces[e.surf as usize];
                        draw_ent_stages(
                            pass,
                            (&mut enc, args),
                            &geo,
                            &d.materials,
                            &self.tables.ent_records,
                            (model.vm.skin_images[surf.skin], skin, surf.base_vertex),
                            &EntJoin {
                                items: 1,
                                indices: surf.first_index..surf.first_index + surf.index_count,
                                instances: e.inst..e.inst + 1,
                            },
                            Depth::Points,
                        );
                    }
                    continue;
                }
                _ => continue,
            };
            let WorldItem {
                set, draw: i, sort, ..
            } = world_list[wi];
            let (ranges, frame_draws, _) = self
                .world_sets(world)
                .nth(set)
                .expect("collected from these sets");
            let fd = &frame_draws[i as usize];
            let DrawRef::Stage(sb_idx) = fd.kind else {
                continue;
            };
            let lit = world.stage_batches[sb_idx as usize].cod2;
            let Some(pipeline) = lit.as_ref().and_then(|l| c2.points_pipeline(l)) else {
                continue;
            };
            let batch = ranges[fd.src as usize].batch;
            let key = RunKey {
                pipeline: pipeline.clone(),
                geometry: Geometry::World,
            };
            for run in Self::dlight_runs_of(world, set, batch) {
                let a = Args {
                    index_count: run.draw.count,
                    instance_count: 1,
                    first_index: run.draw.first,
                    base_vertex: 0,
                    first_instance: world.record(set, sb_idx),
                };
                if sort > SORT_OPAQUE {
                    enc.draw(pass, args, &geo, (&key, DrawKind::World), a);
                    continue;
                }
                match base.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, draws)) => draws.push(a),
                    None => base.push((key.clone(), vec![a])),
                }
            }
        }
        for (key, draws) in base {
            for a in draws {
                enc.draw(pass, args, &geo, (&key, DrawKind::World), a);
            }
        }
        enc.break_run(pass, args);
        tally(&self.census, |c| {
            c.bind_groups += 3;
            *c += enc.census;
        });
    }

    /// The dlight runs of `set`'s `batch`, under the set's camera, which the
    /// caller has bound. Leaves the dlight pipelines, groups 1 to 3, vertex
    /// slot 1 and the dlight indices bound; returns its draws.
    pub(super) fn emit_batch_dlights(
        &self,
        sink: &mut wgpu::RenderPass<'_>,
        world: &WorldGpu,
        set: usize,
        batch: u32,
        time: ShaderClock,
    ) -> u32 {
        let runs = Self::dlight_runs_of(world, set, batch);
        if runs.is_empty() {
            return 0;
        }
        let mut n = 0;
        sink.set_vertex_buffer(1, world.s_axis_buf.slice(..));
        sink.set_index_buffer(world.dlight_index_buf.slice(..), wgpu::IndexFormat::Uint32);
        for run in runs {
            sink.set_bind_group(
                3,
                &self.dlight.bg,
                &[(u64::from(run.light) * self.dlight.stride) as u32],
            );
            tally(&self.census, |c| c.bind_groups += 1);
            for &db in &world.dlights_of_batch[batch as usize] {
                let d = &world.dlight_batches[db as usize];
                sink.set_pipeline(self.dlight.pipeline(d.blend, d.two_sided, d.bias));
                tally(&self.census, |c| {
                    c.pipelines += 1;
                    c.bind_groups += 2;
                    c.dlights += 1;
                });
                sink.set_bind_group(1, d.mat.bind_group(time), &[]);
                sink.set_bind_group(2, d.stage.bind_group(time), &[world.stage_offset(d.slot)]);
                sink.draw_indexed(run.draw.first..run.draw.first + run.draw.count, 0, 0..1);
                n += 1;
            }
        }
        n
    }
}
