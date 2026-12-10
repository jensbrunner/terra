//! Basin discovery for [`super::build`]: saddle scan, catchment assignment and
//! significant-basin selection over an already filled surface.
//!
//! A closed depression becomes a basin only when it spans at least
//! `MIN_BASIN_CELLS` cells and is at least `MIN_DEPTH_M` below its spill saddle.
//! Saddles are ordered deterministically and catchments are merged with a
//! union-find, so receiver reassignment does not depend on hash or traversal
//! order — the hydrology and legacy-fixture tests depend on that. Private to
//! `hydrology`; the public contract lives on the parent module.

use std::{cmp::Ordering, collections::VecDeque};

use crate::mesh::Icosphere;

use super::Basin;

const MIN_BASIN_CELLS: usize = 4;
const MIN_DEPTH_M: f64 = 150.0;

#[derive(Clone, Copy)]
struct Saddle {
    saddle_m: f64,
    from: u32,
    to: u32,
}

pub(super) fn find(
    mesh: &Icosphere,
    bed: &[f64],
    filled: &[f64],
    receiver: &mut [Option<u32>],
) -> Vec<Basin> {
    let mut result = Vec::new();
    let mut grouped = vec![usize::MAX; bed.len()];
    let mut owner = vec![usize::MAX; bed.len()];
    let mut path_cache = vec![(usize::MAX, false); bed.len()];
    let mut path = Vec::new();
    for start in 0..bed.len() {
        if filled[start] <= bed[start] || grouped[start] != usize::MAX {
            continue;
        }
        let mut cells = vec![start as u32];
        grouped[start] = start;
        let spill_m = filled[start];
        let mut bottom_m = bed[start];
        let mut head = 0;
        while head < cells.len() {
            let i = cells[head] as usize;
            head += 1;
            bottom_m = bottom_m.min(bed[i]);
            for &j in mesh.cells()[i].neighbors() {
                let target = j as usize;
                if grouped[target] == usize::MAX
                    && filled[target] == spill_m
                    && filled[target] > bed[target]
                {
                    grouped[target] = start;
                    cells.push(j);
                }
            }
        }
        if cells.len() < MIN_BASIN_CELLS || spill_m - bottom_m < MIN_DEPTH_M {
            continue;
        }
        let mut exit = None;
        for &i in &cells {
            for &j in mesh.cells()[i as usize].neighbors() {
                let target = j as usize;
                if grouped[target] == start {
                    continue;
                }
                let saddle = Saddle {
                    from: i,
                    to: j,
                    saddle_m: bed[i as usize].max(bed[target]),
                };
                if exit.is_some_and(|old| !saddle_order(&saddle, &old).is_lt()) {
                    continue;
                }
                let reaches_basin = drains_to(
                    target,
                    start,
                    &grouped,
                    &mut path_cache,
                    receiver,
                    &mut path,
                );
                if !reaches_basin {
                    exit = Some(saddle);
                }
            }
        }
        if let Some(exit) = exit {
            let mut catchments = Catchments {
                mesh,
                bed,
                owner: &mut owner,
                grouped: &grouped,
                group: start,
            };
            catchments.assign(cells, exit, receiver, &mut result);
        }
    }
    result
}

fn saddle_order(a: &Saddle, b: &Saddle) -> Ordering {
    a.saddle_m
        .total_cmp(&b.saddle_m)
        .then(a.from.cmp(&b.from))
        .then(a.to.cmp(&b.to))
}

fn drains_to(
    start: usize,
    group: usize,
    grouped: &[usize],
    cache: &mut [(usize, bool)],
    receiver: &[Option<u32>],
    path: &mut Vec<usize>,
) -> bool {
    path.clear();
    let mut cursor = Some(start as u32);
    let mut reaches = false;
    while let Some(tile) = cursor {
        let i = tile as usize;
        if grouped[i] == group {
            reaches = true;
            break;
        }
        if cache[i].0 == group {
            reaches = cache[i].1;
            break;
        }
        if path.len() >= receiver.len() {
            reaches = true;
            break;
        }
        path.push(i);
        cursor = receiver[i];
    }
    for &i in &*path {
        cache[i] = (group, reaches);
    }
    reaches
}

struct Catchments<'a> {
    mesh: &'a Icosphere,
    bed: &'a [f64],
    owner: &'a mut [usize],
    grouped: &'a [usize],
    group: usize,
}

impl Catchments<'_> {
    fn assign(
        &mut self,
        mut cells: Vec<u32>,
        exit: Saddle,
        receiver: &mut [Option<u32>],
        basins: &mut Vec<Basin>,
    ) {
        let order = |a: &u32, b: &u32| {
            self.bed[*a as usize]
                .total_cmp(&self.bed[*b as usize])
                .then(a.cmp(b))
        };
        cells.sort_by(order);
        let mut members = Vec::<Vec<u32>>::new();
        for tile in cells {
            let i = tile as usize;
            let lower = self.mesh.cells()[i]
                .neighbors()
                .iter()
                .copied()
                .filter(|&next| {
                    self.grouped[next as usize] == self.group && order(&next, &tile).is_lt()
                })
                .min_by(order);
            let basin = if let Some(lower) = lower {
                self.owner[lower as usize]
            } else {
                members.push(Vec::new());
                members.len() - 1
            };
            self.owner[i] = basin;
            members[basin].push(tile);
        }

        // Identify the minimum spanning tree of inter-basin spill saddles.
        let mut saddles = Vec::new();
        for tile in members.iter().flatten().copied() {
            let i = tile as usize;
            for &next in self.mesh.cells()[i].neighbors() {
                let j = next as usize;
                if next > tile && self.grouped[j] == self.group && self.owner[i] != self.owner[j] {
                    saddles.push(Saddle {
                        from: tile,
                        to: next,
                        saddle_m: self.bed[i].max(self.bed[j]),
                    });
                }
            }
        }
        let owner_pair = |s: &Saddle| {
            let a = self.owner[s.from as usize];
            let b = self.owner[s.to as usize];
            (a.min(b), a.max(b))
        };
        saddles.sort_by(|a, b| {
            a.saddle_m
                .total_cmp(&b.saddle_m)
                .then_with(|| owner_pair(a).cmp(&owner_pair(b)))
                .then_with(|| saddle_order(a, b))
        });
        let mut trees: Vec<_> = (0..members.len()).collect();
        let mut choices = vec![Vec::<Saddle>::new(); members.len()];
        for saddle in saddles {
            let a = self.owner[saddle.from as usize];
            let b = self.owner[saddle.to as usize];
            let root_a = find_root(&mut trees, a);
            let root_b = find_root(&mut trees, b);
            if root_a != root_b {
                trees[root_a] = root_b;
                choices[a].push(saddle);
                choices[b].push(Saddle {
                    from: saddle.to,
                    to: saddle.from,
                    ..saddle
                });
            }
        }
        let root = self.owner[exit.from as usize];
        let mut queue = VecDeque::from([root]);
        let mut exits = vec![None; members.len()];
        exits[root] = Some(exit);
        while let Some(parent) = queue.pop_front() {
            for &saddle in &choices[parent] {
                let child = self.owner[saddle.to as usize];
                if exits[child].is_none() {
                    exits[child] = Some(Saddle {
                        from: saddle.to,
                        to: saddle.from,
                        ..saddle
                    });
                    queue.push_back(child);
                }
            }
        }
        for (basin, tiles) in members.into_iter().enumerate() {
            let Some(exit) = exits[basin] else { continue };
            let bottom_m = self.bed[tiles[0] as usize];
            self.route(basin, exit, receiver);
            if tiles.len() >= MIN_BASIN_CELLS && exit.saddle_m - bottom_m >= MIN_DEPTH_M {
                basins.push(Basin {
                    members: tiles,
                    outlet: exit.from,
                    spill_m: exit.saddle_m,
                });
            }
        }
    }

    fn route(&mut self, basin: usize, exit: Saddle, receiver: &mut [Option<u32>]) {
        let visited = usize::MAX;
        let mut queue = VecDeque::from([exit.from]);
        self.owner[exit.from as usize] = visited;
        receiver[exit.from as usize] = Some(exit.to);
        while let Some(tile) = queue.pop_front() {
            for &next in self.mesh.cells()[tile as usize].neighbors() {
                let i = next as usize;
                if self.grouped[i] == self.group && self.owner[i] == basin {
                    self.owner[i] = visited;
                    receiver[i] = Some(tile);
                    queue.push_back(next);
                }
            }
        }
    }
}

fn find_root(tree: &mut [usize], mut i: usize) -> usize {
    while i != tree[i] {
        tree[i] = tree[tree[i]];
        i = tree[i];
    }
    i
}
