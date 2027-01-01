//! The rules every user of a [`MapWorld`] relies on, held once for the loaders of all games: each
//! index and each run stays in its array, a tree is one, and no records list one stretch of data
//! over and over. `WorldVis`, `CollisionWorld`, the meshes, `StaticLighting` and `props` index
//! without a check of their own. A loader keeps what only its file format needs.

use anyhow::{Context, Result, ensure};

use crate::mapworld::{MapWorld, Partition};
use crate::treecheck::{
    MAX_TERRAIN_TRIS, NESTED_RUN_FOLD as NESTED, RUN_FOLD as ONCE, check_area, check_bsp,
    check_runs,
};

/// Refuses a run `(first, count)` of `list` past its `len`, and runs that together list it more
/// than `fold` times. `what` names the records the runs are in.
fn runs(
    what: &str,
    list: &str,
    of: impl Iterator<Item = (u32, u32)> + Clone,
    len: usize,
    fold: u64,
) -> Result<()> {
    for (i, (first, count)) in of.clone().enumerate() {
        ensure!(
            u64::from(first) + u64::from(count) <= len as u64,
            "{what} {i}: {list} {first}+{count} of {len}"
        );
    }
    let counts = of.map(|(_, count)| count.into());
    check_runs(&format!("{what} {list}"), counts, len, fold)
}

/// Refuses an entry of `list` that names `to` past its `len`.
fn indices<N: Into<u64>>(
    what: &str,
    to: &str,
    of: impl Iterator<Item = N>,
    len: usize,
) -> Result<()> {
    for (i, at) in of.map(Into::into).enumerate() {
        ensure!(at < len as u64, "{what} {i}: {to} {at} of {len}");
    }
    Ok(())
}

impl MapWorld {
    /// The world, or what breaks a rule.
    pub fn checked(self) -> Result<MapWorld> {
        self.check_over(self.verts.len(), &self.indices)?;
        Ok(self)
    }

    /// [`Self::checked`] of a world whose `verts` draw vertices and draw `indices` its loader still
    /// holds.
    pub fn check_over(&self, verts: usize, indices: &[u16]) -> Result<()> {
        self.check_counts()?;
        self.check_drawn(verts, indices)?;
        self.check_cells()?;
        self.check_occluders()?;
        self.check_solid()?;
        self.check_partitions()
    }

    /// Each count past which a load or a frame that goes through two of them no longer ends soon.
    /// The largest of 434 maps of the five games, the single-player ones too, in the comments
    /// (bsp-ibsp59-format.md, "How large a map is").
    fn check_counts(&self) -> Result<()> {
        for (what, n, max) in [
            ("materials", self.materials.len(), 1 << 13),     // 675
            ("surfaces", self.soups.len(), 1 << 19),          // 49,882
            ("cull groups", self.cull_groups.len(), 1 << 18), // 22,311
            ("cells", self.cells.len(), 1 << 10),             // 147
            ("portals", self.portals.len(), 1 << 13),         // 868
            ("occluders", self.occluders.len(), 1 << 9),      // 49
            ("brushes", self.brushes.len(), 1 << 18),         // 22,700
            ("models", self.models.len(), 1 << 12),           // 497
            ("entity bytes", self.entities.len(), 24 << 20),  // 3.2 MB
        ] {
            ensure!(n <= max, "{n} {what}, past {max}");
        }
        Ok(())
    }

    fn check_drawn(&self, verts: usize, idx: &[u16]) -> Result<()> {
        let (soups, materials) = (&self.soups, self.materials.len());
        indices(
            "soup",
            "material",
            soups.iter().map(|s| s.material),
            materials,
        )?;
        // A CoD2 surface has its whole batch's vertex run, and nothing copies it.
        let run = soups
            .iter()
            .map(|s| (s.first_vertex, s.vertex_count.into()));
        runs("soup", "vertices", run, verts, u64::MAX)?;
        let run = soups.iter().map(|s| (s.first_index, s.index_count.into()));
        runs("soup", "indices", run, idx.len(), ONCE)?;
        for (i, s) in soups.iter().enumerate() {
            let idx = &idx[s.first_index as usize..][..s.index_count.into()];
            let max = idx.iter().fold(0, |m, &x| x.max(m));
            ensure!(
                idx.is_empty() || max < s.vertex_count,
                "soup {i}: index past its {} vertices",
                s.vertex_count
            );
        }
        ensure!(!self.models.is_empty(), "the map has no models");
        let run = self.models.iter().map(|m| (m.first_soup, m.num_soups));
        runs("model", "soups", run, soups.len(), ONCE)?;
        let run = (self.cull_groups.iter()).map(|g| (g.first_soup, g.soup_count));
        runs("cull group", "soups", run, soups.len(), NESTED)?;
        let run = (self.aabb_nodes.iter()).map(|n| (n.first_soup, n.soup_count));
        runs("aabb node", "soups", run, soups.len(), NESTED)
    }

    fn check_cells(&self) -> Result<()> {
        // Preorder: a node's children are the subtrees that follow it.
        let nodes = &self.aabb_nodes;
        let mut end = vec![0; nodes.len()];
        for (i, n) in nodes.iter().enumerate().rev() {
            let mut at = i + 1;
            for _ in 0..n.child_count {
                at = *(end.get(at)).with_context(|| {
                    format!(
                        "aabb node {i}: its {} children leave the tree",
                        n.child_count
                    )
                })?;
            }
            end[i] = at;
        }
        let groups = self.cull_groups.len();
        let listed = self.cull_indices.iter().copied();
        indices("cull group index", "cull group", listed, groups)?;

        let (cells, portals) = (&self.cells, &self.portals);
        indices(
            "cell",
            "aabb node",
            cells.iter().map(|c| c.first_aabb),
            nodes.len(),
        )?;
        let run = cells.iter().map(|c| (c.first_portal, c.portal_count));
        runs("cell", "portals", run, portals.len(), ONCE)?;
        let run = cells.iter().map(|c| (c.first_cull_index, c.cull_count));
        runs("cell", "cull groups", run, self.cull_indices.len(), ONCE)?;
        let run = cells.iter().map(|c| (c.first_occluder, c.occluder_count));
        runs("cell", "occluders", run, self.occluder_indices.len(), ONCE)?;

        let planes = self.planes.len();
        indices("portal", "plane", portals.iter().map(|p| p.plane), planes)?;
        indices(
            "portal",
            "cell",
            portals.iter().map(|p| p.cell),
            cells.len(),
        )?;
        let run = portals.iter().map(|p| (p.first_vert, p.vert_count));
        runs("portal", "vertices", run, self.portal_verts.len(), ONCE)
    }

    fn check_occluders(&self) -> Result<()> {
        let of = &self.occluders;
        let run = of.iter().map(|o| (o.first_plane, o.num_planes.into()));
        runs(
            "occluder",
            "planes",
            run,
            self.occluder_plane_indices.len(),
            ONCE,
        )?;
        let run = of.iter().map(|o| (o.first_edge, o.num_edges.into()));
        runs("occluder", "edges", run, self.occluder_edges.len(), ONCE)?;
        let run = of.iter().map(|o| (o.first_vert, o.vert_count.into()));
        runs("occluder", "vertices", run, self.portal_verts.len(), ONCE)?;
        let listed = self.occluder_plane_indices.iter().copied();
        indices("occluder plane", "plane", listed, self.planes.len())?;
        let listed = self.occluder_indices.iter().copied();
        indices("occluder index", "occluder", listed, of.len())?;
        for (i, o) in of.iter().enumerate() {
            // A byte: a plane counts from the occluder's first, a vertex is
            // its `portal_verts` slot modulo 256.
            let plane = |p: u8| u16::from(p) < o.num_planes;
            let vert = |v: u8| u16::from(v.wrapping_sub(o.first_vert as u8)) < o.vert_count;
            for e in &self.occluder_edges[o.first_edge as usize..][..o.num_edges.into()] {
                ensure!(
                    plane(e[0]) && plane(e[1]) && vert(e[2]) && vert(e[3]),
                    "occluder {i}: edge past its planes or vertices: {e:?}"
                );
            }
        }
        Ok(())
    }

    /// The brushes, the BSP tree and its leafs.
    fn check_solid(&self) -> Result<()> {
        let (brushes, planes) = (&self.brushes, self.planes.len());
        let materials = self.materials.len();
        indices(
            "brush",
            "material",
            brushes.iter().map(|b| b.material),
            materials,
        )?;
        let run = brushes.iter().map(|b| (b.first_side, b.num_sides.into()));
        runs("brush", "sides", run, self.brush_sides.len(), ONCE)?;
        for (i, b) in brushes.iter().enumerate() {
            ensure!(b.num_sides >= 6, "brush {i}: {} sides", b.num_sides);
            let sides = &self.brush_sides[b.first_side as usize..][..b.num_sides.into()];
            for (k, s) in sides.iter().enumerate().skip(6) {
                let plane = s.plane_or_dist;
                ensure!(
                    (plane as usize) < planes,
                    "brush {i} side {k}: plane {plane} of {planes}"
                );
            }
        }
        let run = self.models.iter().map(|m| (m.first_brush, m.num_brushes));
        runs("model", "brushes", run, brushes.len(), ONCE)?;

        let (nodes, leafs) = (&self.nodes, self.leafs.len());
        indices("node", "plane", nodes.iter().map(|n| n.plane), planes)?;
        for (i, n) in nodes.iter().enumerate() {
            for c in n.children {
                let ok = match usize::try_from(c) {
                    Ok(node) => node < nodes.len(),
                    Err(_) => !c < leafs as i32,
                };
                ensure!(
                    ok,
                    "node {i}: child {c} of {} nodes, {leafs} leafs",
                    nodes.len()
                );
            }
        }
        check_bsp(nodes.len(), leafs, |n| nodes[n].children).context("bsp nodes")?;
        for (i, l) in self.leafs.iter().enumerate() {
            let cells = self.cells.len();
            ensure!(
                l.cell == -1 || usize::try_from(l.cell).is_ok_and(|c| c < cells),
                "leaf {i}: cell {} of {cells}",
                l.cell
            );
            check_area(i, l.area)?;
        }
        let run = self.leaf_lists.iter().map(|l| l.brushes);
        runs("leaf", "brushes", run, self.leaf_brushes.len(), ONCE)?;
        let listed = self.leaf_brushes.iter().copied();
        indices("leaf brush", "brush", listed, brushes.len())
    }

    /// The terrain and the patches, and who lists them.
    fn check_partitions(&self) -> Result<()> {
        let (terrain, patches) = (&self.terrain, &self.patches);
        let (verts, idx) = (self.collision_verts.len(), &self.collision_indices);
        let materials = self.materials.len();
        indices(
            "terrain",
            "material",
            terrain.iter().map(|t| t.material),
            materials,
        )?;
        indices(
            "patch",
            "material",
            patches.iter().map(|p| p.material),
            materials,
        )?;
        let corners = terrain.iter().map(|t| (t.first_vert, t.vert_count.into()));
        runs("terrain", "vertices", corners.clone(), verts, u64::MAX)?;
        let points = patches
            .iter()
            .map(|p| (p.first_vert, u32::from(p.width) * u32::from(p.height)));
        runs("patch", "points", points.clone(), verts, u64::MAX)?;
        let counts = corners.chain(points).map(|r| r.1.into());
        check_runs("partition points", counts, verts, ONCE)?;
        let run = terrain
            .iter()
            .map(|t| (t.first_index, t.index_count.into()));
        runs("terrain", "indices", run, idx.len(), ONCE)?;
        for (i, t) in terrain.iter().enumerate() {
            let idx = &idx[t.first_index as usize..][..t.index_count.into()];
            ensure!(
                t.index_count % 3 == 0 && idx.iter().all(|&x| x < t.vert_count),
                "terrain {i}: an index past its {} vertices or a part of a triangle",
                t.vert_count
            );
        }
        let tris = terrain
            .iter()
            .map(|t| u64::from(t.index_count))
            .sum::<u64>()
            / 3;
        ensure!(tris <= MAX_TERRAIN_TRIS, "{tris} terrain triangles");

        let listed = &self.leaf_partitions;
        for (i, p) in listed.iter().enumerate() {
            let ok = match *p {
                Partition::Terrain(t) => (t as usize) < terrain.len(),
                Partition::Patch(p) => (p as usize) < patches.len(),
            };
            ensure!(ok, "leaf partition {i}: {p:?} past the map's");
        }
        let run = self.leaf_lists.iter().map(|l| l.partitions);
        runs("leaf", "partitions", run, listed.len(), ONCE)?;
        let run = self.models.iter().map(|m| m.partitions);
        runs("model", "partitions", run, listed.len(), ONCE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapworld::Material;

    #[test]
    fn a_map_of_too_many_materials_is_refused() {
        let material = Material {
            name: "a".into(),
            surface_flags: 0,
            content_flags: 0,
        };
        let map = |n| MapWorld {
            materials: vec![material.clone(); n],
            ..MapWorld::default()
        };
        assert!(map(1 << 13).check_counts().is_ok());
        let e = map((1 << 13) + 1).check_counts().unwrap_err();
        assert!(e.to_string().contains("materials, past"), "{e}");
    }
}
