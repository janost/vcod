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

/// Whether world draw `kind` takes the depth prepass
/// ([`cod2::Cod2World::takes_prepass`]): only the lit family's opaque ones.
pub(super) fn takes_prepass(world: &WorldGpu, kind: DrawRef) -> bool {
    let DrawRef::Stage(i) = kind else {
        return false;
    };
    let sb = &world.stage_batches[i as usize];
    match (sb.cod2, &world.cod2) {
        (Some(lit), Some(c2)) => c2.takes_prepass(sb.variant, sb.two_sided, sb.bias, &lit),
        _ => false,
    }
}

/// Whether world draw `kind` writes `floatZ` in the depth prepass of a
/// CoD4 frame a feather reads, and whether it alpha tests there
/// ([`cod2::Cod2World::takes_floatz`]).
pub(super) fn takes_floatz(world: &WorldGpu, kind: DrawRef) -> Option<bool> {
    let DrawRef::Stage(i) = kind else {
        return None;
    };
    let sb = &world.stage_batches[i as usize];
    match (sb.cod2, &world.cod2) {
        (Some(lit), Some(c2)) => c2.takes_floatz(sb.variant, &lit),
        _ => None,
    }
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

    /// Stage params slot `slot`'s dynamic offset into `stage_params_buf`.
    pub(super) fn stage_offset(&self, slot: u32) -> u32 {
        u32::try_from(u64::from(slot) * self.stage_params_stride)
            .expect("stage params slot offset fits a dynamic offset")
    }
}

impl Renderer {
    /// The profile's GPU group of the main pass's `item` (`frame_prof::Group`):
    /// a world draw on a static model's lit set is `Smodel`; `soft` says
    /// whether an fx run reads the depth copy. A CoD4 stretch of world items
    /// stamps only its first item's (cod4-client-perf.md 25.3).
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

    /// One world draw of world set `set` on its pipeline; `bound` tracks
    /// the bound pipeline. A lit draw reads its record
    /// ([`WorldGpu::record`]) through the tables group, which it binds at
    /// group 1 when a direct draw left another there, and joins `enc`'s
    /// run as one [`Args`] in `draws`; every other draw is direct and
    /// breaks the run first. `fx_ready` says whether this frame's depth
    /// and colour copies are taken for a `cod4_worldfx` stage: without its
    /// copy a feathered one draws as its plain stage, a distortion one not
    /// at all.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn emit_world_draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (enc, draws): (&mut RunEncoder, &mut FrameDraws),
        world: &WorldGpu,
        set: usize,
        draw: &DrawRange,
        kind: DrawRef,
        bound: &mut Option<Bound>,
        groups: &mut WorldGroups,
        time: ShaderClock,
        fx_ready: (bool, bool),
        depth: Depth,
    ) {
        if !self.draw_joins {
            *groups = WorldGroups::default();
        }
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
                .and_then(|p| p.pipeline(sb.fx, sb.variant, sb.two_sided, sb.bias));
            match pipe {
                Some(p) => {
                    enc.break_run(pass, draws);
                    let key = Bound::Fx(sb.fx, sb.variant, sb.two_sided, sb.bias);
                    if *bound != Some(key) {
                        pass.set_pipeline(p);
                        pass.set_bind_group(3, self.scene_copy.world_bind_group(), &[]);
                        if let (WorldFx::Distort, Some(t)) = (sb.fx, tangents) {
                            pass.set_vertex_buffer(1, t.slice(..));
                        }
                        *bound = Some(key);
                        *groups = WorldGroups::default();
                        tally(&self.census, |c| {
                            c.pipelines += 1;
                            c.bind_groups += 1;
                        });
                    }
                    let (mat, stage) = sb.groups();
                    groups.bind(pass, 1, mat.bind_group(time), None, &self.census);
                    groups.bind(
                        pass,
                        2,
                        stage.bind_group(time),
                        Some(world.stage_offset(sb.slot)),
                        &self.census,
                    );
                    pass.draw_indexed(draw.first..draw.first + draw.count, 0, 0..1);
                    tally(&self.census, |c| c.world += 1);
                    return;
                }
                None if sb.fx == WorldFx::Distort => return,
                None => {}
            }
        }
        match kind {
            DrawRef::Legacy(want) => {
                enc.break_run(pass, draws);
                if *bound != Some(Bound::Legacy(want)) {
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
                    *bound = Some(Bound::Legacy(want));
                    *groups = WorldGroups::default();
                    tally(&self.census, |c| c.pipelines += 1);
                }
                let call = &world.batch_draws[draw.batch as usize];
                groups.bind(
                    pass,
                    1,
                    &world.bind_groups[call.bind_group],
                    None,
                    &self.census,
                );
            }
            DrawRef::Stage(sb_idx)
                if let (Some(lit), Some(c2)) =
                    (world.stage_batches[sb_idx as usize].cod2, &world.cod2) =>
            {
                let sb = &world.stage_batches[sb_idx as usize];
                let key = Bound::Lit(
                    sb.variant,
                    sb.two_sided,
                    lit.offset,
                    c2.fs_key(&lit),
                    lit.water,
                    depth,
                );
                let water = c2.water.as_ref().filter(|_| lit.water);
                let pipeline = match (water, depth) {
                    (Some(w), _) => w.pipeline(sb.variant, sb.two_sided, lit.offset),
                    (None, Depth::Plain) => c2.pipeline(sb.variant, sb.two_sided, &lit),
                    (None, Depth::Prepass) => c2.prepass_pipeline(sb.two_sided, None),
                    (None, Depth::FloatZ) => c2.floatz_pipeline(
                        sb.two_sided,
                        c2.takes_floatz(sb.variant, &lit) == Some(true),
                    ),
                    (None, Depth::Equal) => c2.prepass_pipeline(sb.two_sided, Some(&lit)),
                };
                if water.is_some() {
                    enc.break_run(pass, draws);
                }
                if *bound != Some(key) {
                    // one lit pipeline after another (a split CoD4 path's,
                    // cod4-client-perf.md 29) shares its layout and buffers:
                    // the groups and tangents bound stay. Only a lit draw
                    // leaves a run open, so a draw that is not kept finds
                    // none to change the state under.
                    let kept = !lit.water && matches!(*bound, Some(Bound::Lit(.., false, _)));
                    // a run sets and counts its own pipeline
                    if water.is_some() {
                        pass.set_pipeline(pipeline);
                        tally(&self.census, |c| c.pipelines += 1);
                    }
                    if !kept {
                        pass.set_vertex_buffer(1, c2.tangent_buf.slice(..));
                        *groups = WorldGroups::default();
                    }
                    *bound = Some(key);
                }
                if let Some(w) = water {
                    let mat = &w.material_bgs[lit.material as usize];
                    groups.bind(pass, 1, mat, None, &self.census);
                    groups.bind(
                        pass,
                        2,
                        &w.sims[lit.lightmap as usize].bg,
                        None,
                        &self.census,
                    );
                } else {
                    groups.bind(pass, 1, &self.tables.group, None, &self.census);
                    let key = RunKey {
                        pipeline: pipeline.clone(),
                        geometry: Geometry::World,
                    };
                    let args = Args {
                        index_count: draw.count,
                        instance_count: 1,
                        first_index: draw.first,
                        base_vertex: 0,
                        first_instance: world.record(set, sb_idx),
                    };
                    let kind = match depth {
                        Depth::Prepass | Depth::FloatZ => DrawKind::PrepassWorld,
                        _ => DrawKind::World,
                    };
                    enc.draw(pass, draws, &world.geometry(), (&key, kind), args);
                    return;
                }
            }
            DrawRef::Stage(sb_idx) => {
                enc.break_run(pass, draws);
                let sb = &world.stage_batches[sb_idx as usize];
                let key = Bound::Stage(sb.variant, sb.two_sided, sb.offset());
                if *bound != Some(key) {
                    pass.set_pipeline(self.stage_pipeline(sb.variant, sb.two_sided, sb.offset()));
                    *bound = Some(key);
                    *groups = WorldGroups::default();
                    tally(&self.census, |c| c.pipelines += 1);
                }
                // animMap stages pick their frame per draw
                let (mat, stage) = sb.groups();
                groups.bind(pass, 1, mat.bind_group(time), None, &self.census);
                groups.bind(
                    pass,
                    2,
                    stage.bind_group(time),
                    Some(world.stage_offset(sb.slot)),
                    &self.census,
                );
            }
        }
        pass.draw_indexed(draw.first..draw.first + draw.count, 0, 0..1);
        tally(&self.census, |c| match depth {
            Depth::Prepass | Depth::FloatZ => c.prepass_world += 1,
            _ => c.world += 1,
        });
    }

    /// The scene pass's world items `items` (each a `SortedItem::World`)
    /// into `sink`, the lit ones into `enc`'s runs, from what `at` left
    /// bound, or from nothing: then the open run (an entity one) ends and
    /// the world's buffers bind first. Returns
    /// what the last draw left bound; the last run stays open. `fx_ready`
    /// is [`Self::emit_world_draw`]'s; `equal` picks the draws the depth
    /// prepass laid down, whose colour draws under EQUAL.
    #[expect(clippy::too_many_arguments)]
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
            // a direct draw reads its set's camera; a lit draw reads its
            // pose from its record, so any set's camera serves it and a
            // moved model ends no run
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
            let depth = match equal(world, fd.kind) {
                true => Depth::Equal,
                false => Depth::Plain,
            };
            self.emit_world_draw(
                sink,
                (&mut *enc, &mut *draws),
                world,
                set,
                &ranges[fd.src as usize],
                fd.kind,
                &mut at.bound,
                &mut at.groups,
                time,
                fx_ready,
                depth,
            );
            // a batch's stages are back to back in its set's frame draws
            let last_stage = frame_draws
                .get(i as usize + 1)
                .is_none_or(|n| n.src != fd.src);
            let batch = ranges[fd.src as usize].batch;
            if dlights && last_stage && !Self::dlight_runs_of(world, set, batch).is_empty() {
                // direct draws that put the world's indices back after
                // them, so the world stays bound
                enc.flush(sink, draws);
                bind_cam(sink, enc, draws, &mut at);
                let n = self.emit_batch_dlights(sink, world, set, batch, time);
                enc.note_dlights(batch, n);
                sink.set_index_buffer(world.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                at.bound = None;
                at.groups = WorldGroups::default();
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

    /// The depth prepass's world draws joined. A pass that only writes the
    /// nearest depth (LessEqual, no colour) leaves every sample at its
    /// nearest fragment whatever the draw order, so per set, sidedness and
    /// flag wave (the one material switch `vs_main`'s position reads) the
    /// gathered ranges go in index order and ranges that touch draw as
    /// one; batches of one material sit side by side in the gathered
    /// buffer. With `floatz` the draws [`takes_floatz`] accepts write
    /// `floatZ` too; an alpha-tested one reads its material's colour map,
    /// so its ranges join only within the material. Each join is one
    /// [`Args`] of `enc`'s runs, which split only where the pipeline does;
    /// a lit draw's pose is its record's, so one camera serves every set.
    /// Returns the draws.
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
                    sb.two_sided,
                    c2.waves(lit.material),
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
                false => c2.prepass_pipeline(two_sided, None),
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

    /// `r_vc_depthprepass`' depth-only draws: every world draw
    /// [`takes_prepass`] accepts across the world's sets and, with `ents`,
    /// every non-gun entity surface whose skin [`ent_takes_prepass`].
    /// Its own pass, with no colour target; the scene's first pass loads
    /// the depth it leaves. With `floatz` (a CoD4 frame a feather reads,
    /// cod4-client-perf.md 35) it takes 1.7's set instead, the draws whose
    /// material has a `build floatz` technique and prepass key 0 to 2
    /// ([`takes_floatz`], alpha-tested ones among them), and every draw
    /// writes the view depth into the feather's R32F target, as 1.7's
    /// prepass writes `floatZ` (`R_DepthPrepassCallback`, iw3mp.exe
    /// 0x658f40). The world's and the entities' draws go as multi-draw
    /// runs.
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
        time: ShaderClock,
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
        if world_draws && self.draw_joins {
            n += self.encode_prepass_world_joined(
                pass,
                (&mut enc, draws),
                world,
                world_list,
                floatz,
            );
        } else if world_draws {
            enc.bind(pass, &world.geometry(), Geometry::World);
            let mut bound = None;
            let mut cam_set = None;
            for &WorldItem { set, draw: i, .. } in world_list {
                let (ranges, frame_draws, cam) = self
                    .world_sets(world)
                    .nth(set)
                    .expect("collected from these sets");
                let fd = &frame_draws[i as usize];
                let takes = match floatz {
                    true => takes_floatz(world, fd.kind).is_some(),
                    false => takes_prepass(world, fd.kind),
                };
                if !takes {
                    continue;
                }
                if cam_set != Some(set) {
                    enc.flush(pass, draws);
                    pass.set_bind_group(0, cam, &[]);
                    cam_set = Some(set);
                    tally(&self.census, |c| c.bind_groups += 1);
                }
                self.emit_world_draw(
                    pass,
                    (&mut enc, draws),
                    world,
                    set,
                    &ranges[fd.src as usize],
                    fd.kind,
                    &mut bound,
                    &mut WorldGroups::default(),
                    time,
                    (false, false),
                    depth,
                );
                n += 1;
            }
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
        if self.draw_joins {
            surfs.sort_unstable();
        }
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
                self.draw_joins,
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

    /// The scene pass's entity surface items `items[from..end]` (no gun) as
    /// `enc`'s runs, each [`ent_join`] one draw (never across `stops`).
    /// Unless `bound`, the open run (a world one) ends and the camera,
    /// tables and bone groups bind first; the runs bind the geometry pool.
    /// `equal` picks the skins whose first stage the depth prepass laid
    /// down, drawn under EQUAL. Returns the item after the last drawn.
    #[expect(clippy::too_many_arguments)]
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
                self.draw_joins,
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

    /// The dlight runs of the batches and the lights of the mark runs
    /// `items` drew, after them in their order: the lights `vc_shadows`
    /// holds back for its mask (a vcod extra). Returns the mark light
    /// draws.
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

    /// The dlight runs of `set`'s `batch`: per light, each of its
    /// material's dlight stages over the triangles the light reaches
    /// (`dlight.rs`), under the set's camera, which the caller has bound.
    /// Leaves the dlight pipelines, groups 1 to 3, vertex slot 1 and the
    /// dlight indices bound; returns its draws.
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
        let mut bound = None;
        for run in runs {
            sink.set_bind_group(
                3,
                &self.dlight.bg,
                &[(u64::from(run.light) * self.dlight.stride) as u32],
            );
            tally(&self.census, |c| c.bind_groups += 1);
            for &db in &world.dlights_of_batch[batch as usize] {
                let d = &world.dlight_batches[db as usize];
                let key = (d.blend, d.two_sided, d.bias);
                if bound != Some(key) {
                    sink.set_pipeline(self.dlight.pipeline(d.blend, d.two_sided, d.bias));
                    bound = Some(key);
                    tally(&self.census, |c| c.pipelines += 1);
                }
                tally(&self.census, |c| {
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
