//! Squarified treemap layout (Bruls, Huizing and van Wijk).

use crate::scan::Scan;

/// Stands in for a node index on the "Free space" tile.
pub const FREE_SPACE: u32 = u32::MAX;

const HEADER_H: f32 = 16.;
const MIN_TILE_AREA: f64 = 4.;
const MAX_DEPTH: u8 = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TileKind {
    /// A folder drawn as a frame around its children.
    Group { depth: u8, header: bool },
    /// A file, or a folder too small to open up.
    Leaf,
    /// What is left of a folder once every file large enough to draw has
    /// been drawn: its many small files, as one block.
    Rest,
}

#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub node: u32,
    pub rect: Rect,
    pub kind: TileKind,
}

/// Lays out `sizes` (largest first) inside `rect`, calling `emit` with the
/// index and rectangle of each item. Items that would cover less than a few
/// pixels are left out; since the input is sorted they are all at the end.
/// Returns the part of `rect` they would have covered, if any.
pub fn squarify(sizes: &[f64], rect: Rect, mut emit: impl FnMut(usize, Rect)) -> Option<Rect> {
    let total: f64 = sizes.iter().sum();
    if total <= 0. || rect.w <= 0. || rect.h <= 0. {
        return None;
    }
    let scale = rect.w as f64 * rect.h as f64 / total;
    let (mut x, mut y, mut w, mut h) = (rect.x as f64, rect.y as f64, rect.w as f64, rect.h as f64);
    let mut start = 0;

    while start < sizes.len() && w > 0.5 && h > 0.5 {
        let short = w.min(h);
        let mut row_sum = 0.;
        let mut row_max = 0f64;
        let mut best = f64::INFINITY;
        let mut end = start;
        while end < sizes.len() {
            let area = sizes[end] * scale;
            if area < MIN_TILE_AREA {
                break;
            }
            let sum = row_sum + area;
            let max = row_max.max(area);
            let worst = (short * short * max / (sum * sum)).max(sum * sum / (short * short * area));
            if end > start && worst > best {
                break;
            }
            best = worst;
            row_sum = sum;
            row_max = max;
            end += 1;
        }
        if end == start {
            break;
        }

        let thickness = row_sum / short;
        let mut offset = 0.;
        for (index, size) in sizes.iter().enumerate().take(end).skip(start) {
            let length = size * scale / thickness;
            let tile = if w >= h {
                Rect {
                    x: x as f32,
                    y: (y + offset) as f32,
                    w: thickness as f32,
                    h: length as f32,
                }
            } else {
                Rect {
                    x: (x + offset) as f32,
                    y: y as f32,
                    w: length as f32,
                    h: thickness as f32,
                }
            };
            emit(index, tile);
            offset += length;
        }
        if w >= h {
            x += thickness;
            w -= thickness;
        } else {
            y += thickness;
            h -= thickness;
        }
        start = end;
    }

    (start < sizes.len() && w >= 1. && h >= 1.).then_some(Rect {
        x: x as f32,
        y: y as f32,
        w: w as f32,
        h: h as f32,
    })
}

/// Tiles in paint order: every group comes before what is inside it.
/// `text` is how much larger than drawn the names are, 1.0 unless the user
/// chose a larger text: the strip with a folder's name grows with it.
pub fn layout(scan: &Scan, root: u32, bounds: Rect, free_bytes: u64, text: f32) -> Vec<Tile> {
    let mut tiles = Vec::new();
    let children = &scan.node(root).children;
    let mut items: Vec<(u32, f64)> = children
        .iter()
        .map(|&child| (child, scan.node(child).size as f64))
        .filter(|&(_, size)| size > 0.)
        .collect();
    if free_bytes > 0 {
        items.push((FREE_SPACE, free_bytes as f64));
        items.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    let sizes: Vec<f64> = items.iter().map(|&(_, size)| size).collect();
    let mut placed = Vec::new();
    let rest = squarify(&sizes, bounds, |index, rect| {
        placed.push((items[index].0, rect))
    });
    if let Some(rect) = rest {
        tiles.push(Tile {
            node: root,
            rect,
            kind: TileKind::Rest,
        });
    }
    for (node, rect) in placed {
        place(scan, node, rect, 1, text, &mut tiles);
    }
    tiles
}

fn place(scan: &Scan, node: u32, rect: Rect, depth: u8, text: f32, tiles: &mut Vec<Tile>) {
    let opens = node != FREE_SPACE
        && scan.node(node).is_dir
        && !scan.node(node).children.is_empty()
        && rect.w >= 6.
        && rect.h >= 6.
        && depth < MAX_DEPTH;
    if !opens {
        tiles.push(Tile {
            node,
            rect,
            kind: TileKind::Leaf,
        });
        return;
    }

    let header = rect.w >= 70. * text && rect.h >= 40. * text;
    tiles.push(Tile {
        node,
        rect,
        kind: TileKind::Group { depth, header },
    });
    let top = if header { HEADER_H * text } else { 1. };
    let inner = Rect {
        x: rect.x + 1.,
        y: rect.y + top,
        w: rect.w - 2.,
        h: rect.h - top - 1.,
    };
    if inner.w < 2. || inner.h < 2. {
        return;
    }

    let children = &scan.node(node).children;
    let sizes: Vec<f64> = children
        .iter()
        .map(|&child| scan.node(child).size as f64)
        .take_while(|&size| size > 0.)
        .collect();
    let mut placed = Vec::new();
    let rest = squarify(&sizes, inner, |index, rect| {
        placed.push((children[index], rect))
    });
    if let Some(rect) = rest {
        tiles.push(Tile {
            node,
            rect,
            kind: TileKind::Rest,
        });
    }
    for (child, rect) in placed {
        place(scan, child, rect, depth + 1, text, tiles);
    }
}

/// The innermost tile under a point: the last one in paint order.
pub fn hit(tiles: &[Tile], x: f32, y: f32) -> Option<&Tile> {
    tiles.iter().rev().find(|tile| tile.rect.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rect = Rect {
        x: 10.,
        y: 20.,
        w: 600.,
        h: 400.,
    };

    fn collect(sizes: &[f64]) -> Vec<(usize, Rect)> {
        let mut out = Vec::new();
        squarify(sizes, BOUNDS, |index, rect| out.push((index, rect)));
        out
    }

    #[test]
    fn fills_the_rectangle() {
        let sizes = [6., 6., 4., 3., 2., 2., 1.];
        let tiles = collect(&sizes);
        assert_eq!(tiles.len(), sizes.len());
        let area: f32 = tiles.iter().map(|(_, rect)| rect.w * rect.h).sum();
        assert!((area - BOUNDS.w * BOUNDS.h).abs() < 1.);
        for (_, rect) in &tiles {
            assert!(rect.x >= BOUNDS.x - 0.01 && rect.y >= BOUNDS.y - 0.01);
            assert!(rect.x + rect.w <= BOUNDS.x + BOUNDS.w + 0.01);
            assert!(rect.y + rect.h <= BOUNDS.y + BOUNDS.h + 0.01);
        }
    }

    #[test]
    fn areas_are_proportional() {
        let tiles = collect(&[3., 1.]);
        let first = tiles[0].1.w * tiles[0].1.h;
        let second = tiles[1].1.w * tiles[1].1.h;
        assert!((first / second - 3.).abs() < 0.01);
    }

    #[test]
    fn tiles_stay_reasonably_square() {
        let tiles = collect(&[1.; 24]);
        for (_, rect) in tiles {
            let ratio = (rect.w / rect.h).max(rect.h / rect.w);
            assert!(ratio < 2.5, "ratio {ratio}");
        }
    }

    #[test]
    fn specks_are_dropped() {
        let tiles = collect(&[1_000_000., 1.]);
        assert_eq!(tiles.len(), 1);
    }

    #[test]
    fn many_specks_leave_one_rest_block() {
        let mut sizes = vec![500_000.];
        sizes.extend(std::iter::repeat_n(1., 500_000));
        let mut drawn = 0;
        let rest = squarify(&sizes, BOUNDS, |_, _| drawn += 1).unwrap();
        assert_eq!(drawn, 1);
        let share = rest.w * rest.h / (BOUNDS.w * BOUNDS.h);
        assert!((share - 0.5).abs() < 0.01, "share {share}");
    }

    #[test]
    fn nothing_is_left_when_everything_fits() {
        assert!(squarify(&[3., 2., 1.], BOUNDS, |_, _| {}).is_none());
    }

    #[test]
    fn empty_input() {
        assert!(collect(&[]).is_empty());
        assert!(collect(&[0., 0.]).is_empty());
    }
}
