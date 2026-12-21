//! The layout of the diagram of tables, as numbers. Painting and the mouse are in `diagram_view.rs`.
//!
//! A line goes from the table with the foreign key to the one it refers to, and the table referred to
//! stands at the right. [`around`] places one table and its neighbours, [`whole`] all tables: what belongs
//! together in columns, tables without a relation behind the others. The same tables always stand at the
//! same places.

/// Room between two columns, for the lines, and between two tables of a column.
pub const BETWEEN_COLUMNS: f32 = 96.;
pub const BETWEEN_TABLES: f32 = 24.;
/// A picture is about this much wider than high, as a window is.
const SHAPE: f32 = 1.6;
/// Least height at which a column of neighbours is split.
const COLUMN_HEIGHT: f32 = 640.;
/// How far a line goes straight out of a table before it turns.
const OUT: f32 = 36.;
/// Rounds of putting tables next to the ones they are tied to.
const ROUNDS: usize = 4;

/// A table: its size, and with it its place.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub fn size(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            ..Self::default()
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn holds(&self, x: f32, y: f32) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }

    pub fn meets(&self, other: &Area) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }
}

/// The room all of them take, from 0, 0.
pub fn extent(areas: &[Area]) -> (f32, f32) {
    let most = |of: fn(&Area) -> f32| areas.iter().map(of).fold(0., f32::max);
    (most(Area::right), most(Area::bottom))
}

/// `sizes` placed around the one at `middle`: those that refer to it at its left, those it refers to at its
/// right. The others keep 0, 0: the caller gives only neighbours.
pub fn around(middle: usize, sizes: &[Area], lines: &[(usize, usize)]) -> Vec<Area> {
    let right: Vec<usize> = (0..sizes.len())
        .filter(|ix| *ix != middle && lines.contains(&(middle, *ix)))
        .collect();
    let left: Vec<usize> = (0..sizes.len())
        .filter(|ix| *ix != middle && !right.contains(ix) && lines.contains(&(*ix, middle)))
        .collect();
    let height = COLUMN_HEIGHT.max(sizes[middle].height);
    let mut columns = split(&left, sizes, height);
    columns.push(vec![middle]);
    columns.extend(split(&right, sizes, height));
    let mut placed = sizes.to_vec();
    stand(&columns, &mut placed);
    placed
}

/// All of `sizes`: each group of tied tables on its own, the largest first, side by side in rows.
pub fn whole(sizes: &[Area], lines: &[(usize, usize)]) -> Vec<Area> {
    let mut placed = sizes.to_vec();
    let mut groups: Vec<(Vec<usize>, (f32, f32))> = groups(sizes.len(), lines)
        .into_iter()
        .map(|group| {
            let size = in_columns(&group, lines, &mut placed);
            (group, size)
        })
        .collect();
    let room = |(width, height): (f32, f32)| (width + BETWEEN_COLUMNS) * (height + BETWEEN_TABLES);
    groups.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0[0].cmp(&b.0[0])));
    let area: f32 = groups.iter().map(|g| room(g.1)).sum();
    let widest = groups.iter().map(|g| g.1.0).fold(0., f32::max);
    let width = widest.max((area * SHAPE).sqrt());
    let (mut x, mut y, mut row) = (0., 0., 0_f32);
    for (group, size) in groups {
        if x > 0. && x + size.0 > width {
            x = 0.;
            y += row + BETWEEN_TABLES * 2.;
            row = 0.;
        }
        for ix in group {
            placed[ix].x += x;
            placed[ix].y += y;
        }
        x += size.0 + BETWEEN_COLUMNS / 2.;
        row = row.max(size.1);
    }
    placed
}

/// Tables that are tied to each other, by the first one of each group.
fn groups(count: usize, lines: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut first: Vec<usize> = (0..count).collect();
    fn of(first: &mut [usize], mut ix: usize) -> usize {
        while first[ix] != ix {
            first[ix] = first[first[ix]];
            ix = first[ix];
        }
        ix
    }
    for &(from, to) in lines {
        let (a, b) = (of(&mut first, from), of(&mut first, to));
        let (low, high) = (a.min(b), a.max(b));
        first[high] = low;
    }
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); count];
    for ix in 0..count {
        groups[of(&mut first, ix)].push(ix);
    }
    groups.retain(|group| !group.is_empty());
    groups
}

/// Places one group from 0, 0 and gives the room it takes.
fn in_columns(group: &[usize], lines: &[(usize, usize)], placed: &mut [Area]) -> (f32, f32) {
    let lines: Vec<(usize, usize)> = lines
        .iter()
        .copied()
        .filter(|(from, to)| from != to && group.contains(from))
        .collect();
    // The column of a table, counted from the right: one further left than all it refers to. In a circle of
    // tables the one with the fewest open relations goes first.
    let mut column: Vec<Option<usize>> = vec![None; placed.len()];
    let mut left: Vec<usize> = group.to_vec();
    while !left.is_empty() {
        let refers = |ix: usize| lines.iter().filter(move |(from, _)| *from == ix).map(|(_, to)| *to);
        let open = |ix: &usize| refers(*ix).filter(|to| column[*to].is_none()).count();
        let next = left
            .iter()
            .copied()
            .min_by_key(|ix| (open(ix), *ix))
            .expect("some are left");
        column[next] = Some(refers(next).filter_map(|to| column[to]).max().map_or(0, |c| c + 1));
        left.retain(|ix| *ix != next);
    }
    let of = |ix: usize| column[ix].expect("every table of the group has a column");
    let last = group.iter().map(|ix| of(*ix)).max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); last + 1];
    for ix in group {
        layers[last - of(*ix)].push(*ix);
    }
    let area: f32 = group
        .iter()
        .map(|ix| (placed[*ix].width + BETWEEN_COLUMNS) * (placed[*ix].height + BETWEEN_TABLES))
        .sum();
    let height = (area / SHAPE).sqrt();
    let columns = |layers: &[Vec<usize>], placed: &[Area]| -> Vec<Vec<usize>> {
        layers.iter().flat_map(|layer| split(layer, placed, height)).collect()
    };
    stand(&columns(&layers, placed), placed);
    for _ in 0..ROUNDS {
        for layer in &mut layers {
            let middle = |ix: usize| placed[ix].y + placed[ix].height / 2.;
            let wanted = |ix: usize| {
                let tied = lines.iter().filter_map(|(from, to)| match ix {
                    _ if *from == ix => Some(middle(*to)),
                    _ if *to == ix => Some(middle(*from)),
                    _ => None,
                });
                let (sum, count) = tied.fold((0., 0_u32), |(sum, count), y| (sum + y, count + 1));
                if count == 0 { middle(ix) } else { sum / count as f32 }
            };
            let mut order: Vec<(f32, usize)> = layer.iter().map(|ix| (wanted(*ix), *ix)).collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            *layer = order.into_iter().map(|(_, ix)| ix).collect();
        }
        stand(&columns(&layers, placed), placed);
    }
    let of_group: Vec<Area> = group.iter().map(|ix| placed[*ix]).collect();
    extent(&of_group)
}

/// `tables` in columns no higher than `height`, one table at least in each.
fn split(tables: &[usize], sizes: &[Area], height: f32) -> Vec<Vec<usize>> {
    let mut columns: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.;
    for &ix in tables {
        let more = sizes[ix].height + BETWEEN_TABLES;
        if columns.is_empty() || used + more > height + BETWEEN_TABLES {
            columns.push(Vec::new());
            used = 0.;
        }
        used += more;
        columns.last_mut().expect("a column was pushed").push(ix);
    }
    columns
}

/// Gives the tables of `columns` their places: columns from the left, each in the middle of the height.
fn stand(columns: &[Vec<usize>], placed: &mut [Area]) {
    let height = |column: &Vec<usize>, placed: &[Area]| -> f32 {
        let tables: f32 = column.iter().map(|ix| placed[*ix].height).sum();
        tables + BETWEEN_TABLES * column.len().saturating_sub(1) as f32
    };
    let highest = columns.iter().map(|c| height(c, placed)).fold(0., f32::max);
    let mut x = 0.;
    for column in columns {
        let mut y = ((highest - height(column, placed)) / 2.).floor();
        let mut width = 0_f32;
        for &ix in column {
            placed[ix].x = x;
            placed[ix].y = y;
            y += placed[ix].height + BETWEEN_TABLES;
            width = width.max(placed[ix].width);
        }
        x += width + BETWEEN_COLUMNS;
    }
}

/// A line between two tables: where it starts, its two bends and where it ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    pub points: [(f32, f32); 4],
    /// It goes into the table it ends at to the right (1) or to the left (-1).
    pub into: f32,
}

/// From the row at `out` of one table to the row at `into` of another, or of the same one.
pub fn curve(from: &Area, out: f32, to: &Area, into: f32) -> Curve {
    if to.x >= from.right() {
        let bend = ((to.x - from.right()) / 2.).max(OUT);
        return Curve {
            points: [
                (from.right(), out),
                (from.right() + bend, out),
                (to.x - bend, into),
                (to.x, into),
            ],
            into: 1.,
        };
    }
    if to.right() <= from.x {
        let bend = ((from.x - to.right()) / 2.).max(OUT);
        return Curve {
            points: [
                (from.x, out),
                (from.x - bend, out),
                (to.right() + bend, into),
                (to.right(), into),
            ],
            into: -1.,
        };
    }
    // One over the other, or the same table: around at the right.
    let outside = from.right().max(to.right()) + OUT;
    Curve {
        points: [(from.right(), out), (outside, out), (outside, into), (to.right(), into)],
        into: -1.,
    }
}

/// A line drawn as one curve or more, each from its first point to its last.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub parts: Vec<[(f32, f32); 4]>,
    /// It goes into the table it ends at to the right (1) or to the left (-1).
    pub into: f32,
}

impl Route {
    /// Every point of its curves, the bends included.
    pub fn points(&self) -> impl Iterator<Item = (f32, f32)> + '_ {
        self.parts.iter().flatten().copied()
    }
}

/// Points along a curve, its ends included.
fn along(points: &[(f32, f32); 4], steps: usize) -> impl Iterator<Item = (f32, f32)> + '_ {
    (0..=steps).map(move |step| {
        let t = step as f32 / steps as f32;
        let u = 1. - t;
        let weights = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
        points
            .iter()
            .zip(weights)
            .fold((0., 0.), |(x, y), ((px, py), w)| (x + px * w, y + py * w))
    })
}

/// [`curve`], unless that line would cross a table that stands in a column between the two: then the
/// line goes through those columns on a free lane, above, below or between their tables, the one
/// nearest to where it starts and ends.
pub fn route(from: &Area, out: f32, to: &Area, into: f32, areas: &[Area]) -> Route {
    let one = curve(from, out, to, into);
    let simple = Route {
        parts: vec![one.points],
        into: one.into,
    };
    let (near, far, way) = if to.x >= from.right() {
        (from.right(), to.x, 1.)
    } else if to.right() <= from.x {
        (from.x, to.right(), -1.)
    } else {
        return simple;
    };
    // The tables of the columns between: they stand neither in the column of one end nor of the other.
    let (low, high) = (from.x.min(to.x), from.x.max(to.x));
    let between: Vec<&Area> = areas.iter().filter(|a| a.x > low && a.x < high).collect();
    let hits = |a: &&Area| {
        let wider = Area {
            y: a.y - 4.,
            height: a.height + 8.,
            ..**a
        };
        along(&one.points, 32).any(|(x, y)| wider.holds(x, y))
    };
    if !between.iter().any(hits) {
        return simple;
    }
    let mut spans: Vec<(f32, f32)> = between.iter().map(|a| (a.y, a.bottom())).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut lanes = vec![spans[0].0 - BETWEEN_TABLES / 2.];
    let mut reach = spans[0].1;
    for &(top, bottom) in &spans[1..] {
        if top - reach >= BETWEEN_TABLES / 2. {
            lanes.push((reach + top) / 2.);
        }
        reach = reach.max(bottom);
    }
    lanes.push(reach + BETWEEN_TABLES / 2.);
    let cost = |lane: &f32| (lane - out).abs() + (lane - into).abs();
    let lane = lanes
        .into_iter()
        .min_by(|a, b| cost(a).total_cmp(&cost(b)))
        .expect("above and below are lanes");
    let edges = between.iter().flat_map(|a| [a.x, a.right()]);
    let (first, last) = if way > 0. {
        (edges.clone().fold(f32::MAX, f32::min), edges.fold(f32::MIN, f32::max))
    } else {
        (edges.clone().fold(f32::MIN, f32::max), edges.fold(f32::MAX, f32::min))
    };
    let (bend_in, bend_out, third) = ((first - near).abs() / 2., (far - last).abs() / 2., (last - first) / 3.);
    Route {
        parts: vec![
            [
                (near, out),
                (near + way * bend_in, out),
                (first - way * bend_in, lane),
                (first, lane),
            ],
            [(first, lane), (first + third, lane), (last - third, lane), (last, lane)],
            [
                (last, lane),
                (last + way * bend_out, lane),
                (far - way * bend_out, into),
                (far, into),
            ],
        ],
        into: way,
    }
}

/// Least and most the diagram is made smaller and larger.
const SCALES: (f32, f32) = (0.1, 2.5);

/// Which part of the diagram is seen, and how large.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Where 0, 0 of the diagram is, in pixels from the corner of the view.
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

impl Look {
    /// All of `extent` in the middle of a view, at most as large as it was drawn.
    pub fn fit(extent: (f32, f32), view: (f32, f32), margin: f32) -> Self {
        let room = |view: f32, size: f32| (view - margin * 2.).max(1.) / size.max(1.);
        let scale = room(view.0, extent.0).min(room(view.1, extent.1)).clamp(SCALES.0, 1.);
        Self {
            x: (view.0 - extent.0 * scale) / 2.,
            y: (view.1 - extent.1 * scale) / 2.,
            scale,
        }
    }

    /// Larger or smaller; the point of the diagram at `at` stays under the mouse.
    pub fn zoomed(self, by: f32, at: (f32, f32)) -> Self {
        let scale = (self.scale * by).clamp(SCALES.0, SCALES.1);
        let by = scale / self.scale;
        Self {
            x: at.0 - (at.0 - self.x) * by,
            y: at.1 - (at.1 - self.y) * by,
            scale,
        }
    }

    pub fn moved(self, x: f32, y: f32) -> Self {
        Self {
            x: self.x + x,
            y: self.y + y,
            ..self
        }
    }

    /// A place of the diagram in the view.
    pub fn show(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.scale, self.y + y * self.scale)
    }

    /// What of the diagram is at a place of the view.
    pub fn under(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.x) / self.scale, (y - self.y) / self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` tables of 100 x 50.
    fn tables(count: usize) -> Vec<Area> {
        vec![Area::size(100., 50.); count]
    }

    fn at(areas: &[Area]) -> Vec<(f32, f32)> {
        areas.iter().map(|a| (a.x, a.y)).collect()
    }

    fn apart(areas: &[Area]) -> bool {
        areas
            .iter()
            .enumerate()
            .all(|(ix, a)| areas[ix + 1..].iter().all(|b| !a.meets(b)))
    }

    #[test]
    fn neighbours_stand_left_and_right_of_the_table() {
        // 1 and 3 refer to 0; 0 refers to 2 and to itself.
        let placed = around(0, &tables(4), &[(1, 0), (0, 2), (3, 0), (0, 0)]);
        assert_eq!(at(&placed), [(196., 37.), (0., 0.), (392., 37.), (0., 74.)]);
        assert_eq!(extent(&placed), (492., 124.));
        // Two that refer to each other: the other stands once, at the right.
        assert_eq!(at(&around(0, &tables(2), &[(0, 1), (1, 0)])), [(0., 0.), (196., 0.)]);
        assert_eq!(at(&around(0, &tables(1), &[])), [(0., 0.)]);
    }

    #[test]
    fn many_neighbours_stand_in_more_than_one_column() {
        let lines: Vec<(usize, usize)> = (1..31).map(|ix| (ix, 0)).collect();
        let placed = around(0, &tables(31), &lines);
        assert!(apart(&placed) && extent(&placed).1 <= COLUMN_HEIGHT);
        assert!(placed[1..].iter().all(|a| a.right() < placed[0].x));
    }

    #[test]
    fn what_is_referred_to_stands_at_the_right() {
        // order_lines -> orders -> customers, order_lines -> products; notes on its own.
        let placed = whole(&tables(5), &[(0, 1), (1, 2), (0, 3)]);
        assert!(placed[0].x < placed[1].x && placed[1].x < placed[2].x);
        assert_eq!(placed[3].x, placed[2].x, "nothing it refers to: in the last column");
        assert!(apart(&placed));
        assert!(placed[4].y > placed[0].bottom() || placed[4].x > placed[2].right());
    }

    #[test]
    fn a_circle_of_tables_is_placed_too() {
        let placed = whole(&tables(3), &[(0, 1), (1, 2), (2, 0)]);
        assert!(apart(&placed));
        assert_eq!(placed, whole(&tables(3), &[(0, 1), (1, 2), (2, 0)]));
        assert_eq!(at(&whole(&tables(1), &[(0, 0)])), [(0., 0.)]);
        assert!(whole(&[], &[]).is_empty());
    }

    #[test]
    fn eighty_tables_take_a_room_like_a_window() {
        // Eight groups of nine around one table, and eight tables without a relation.
        let lines: Vec<(usize, usize)> = (0..72).filter(|ix| ix % 9 != 0).map(|ix| (ix, ix / 9 * 9)).collect();
        let placed = whole(&vec![Area::size(200., 44.); 80], &lines);
        assert!(apart(&placed));
        let (width, height) = extent(&placed);
        assert!((1.0..2.6).contains(&(width / height)), "{width} x {height}");
        assert!(width < 3_000. && height < 1_600., "{width} x {height}");
    }

    #[test]
    fn a_line_leaves_towards_the_table_it_goes_to() {
        let (a, b) = (
            Area::size(100., 50.),
            Area {
                x: 300.,
                ..Area::size(100., 50.)
            },
        );
        let right = curve(&a, 40., &b, 10.);
        assert_eq!(right.points, [(100., 40.), (200., 40.), (200., 10.), (300., 10.)]);
        let left = curve(&b, 40., &a, 10.);
        assert_eq!(left.points, [(300., 40.), (200., 40.), (200., 10.), (100., 10.)]);
        assert_eq!((right.into, left.into), (1., -1.));
        let own = curve(&a, 40., &a, 10.);
        assert_eq!(own.points, [(100., 40.), (136., 40.), (136., 10.), (100., 10.)]);
    }

    /// No point of the line is in a table other than the two it ties.
    fn clear_of_others(route: &Route, ends: (usize, usize), areas: &[Area]) -> bool {
        route.parts.iter().all(|part| {
            along(part, 32).all(|(x, y)| {
                areas
                    .iter()
                    .enumerate()
                    .all(|(ix, a)| ix == ends.0 || ix == ends.1 || !a.holds(x, y))
            })
        })
    }

    #[test]
    fn a_line_with_room_keeps_its_one_curve() {
        let areas = [
            Area::size(100., 50.),
            Area {
                x: 196.,
                y: 200.,
                ..Area::size(100., 50.)
            },
            Area {
                x: 392.,
                ..Area::size(100., 50.)
            },
        ];
        let line = route(&areas[0], 40., &areas[2], 10., &areas);
        assert_eq!(line.parts, [curve(&areas[0], 40., &areas[2], 10.).points]);
        assert_eq!(line.into, 1.);
    }

    #[test]
    fn a_line_that_skips_a_column_goes_around_the_table_in_it() {
        // 0 refers to 2; 1 stands between them, in the way of the line.
        let areas = [
            Area::size(100., 50.),
            Area {
                x: 196.,
                ..Area::size(100., 50.)
            },
            Area {
                x: 392.,
                ..Area::size(100., 50.)
            },
        ];
        assert!(!clear_of_others(
            &Route {
                parts: vec![curve(&areas[0], 25., &areas[2], 10.).points],
                into: 1.
            },
            (0, 2),
            &areas
        ));
        let right = route(&areas[0], 25., &areas[2], 10., &areas);
        assert_eq!(right.parts.len(), 3);
        assert_eq!(
            (right.parts[0][0], right.parts[2][3], right.into),
            ((100., 25.), (392., 10.), 1.)
        );
        assert!(clear_of_others(&right, (0, 2), &areas));
        // The same the other way, as in a circle of tables.
        let left = route(&areas[2], 25., &areas[0], 10., &areas);
        assert_eq!(
            (left.parts[0][0], left.parts[2][3], left.into),
            ((392., 25.), (100., 10.), -1.)
        );
        assert!(clear_of_others(&left, (2, 0), &areas));
    }

    #[test]
    fn no_line_of_a_whole_diagram_crosses_a_table() {
        // The tables of a payments database: what each refers to.
        let lines = [
            (0, 1),
            (0, 2),
            (3, 4),
            (5, 0),
            (5, 4),
            (4, 0),
            (4, 1),
            (7, 4),
            (8, 9),
            (8, 4),
            (9, 2),
        ];
        let sizes: Vec<Area> = (0..10)
            .map(|ix| Area::size(160., 40. + 17. * (ix % 4) as f32))
            .collect();
        let placed = whole(&sizes, &lines);
        let mut around_a_table = 0;
        for (from, to) in lines {
            let line = route(
                &placed[from],
                placed[from].y + 20.,
                &placed[to],
                placed[to].y + 12.,
                &placed,
            );
            assert!(clear_of_others(&line, (from, to), &placed), "{from} -> {to}");
            around_a_table += usize::from(line.parts.len() > 1);
        }
        assert!(around_a_table > 0, "a line of this diagram has a table in its way");
        // Many neighbours in two columns: the far ones go past the near ones.
        let lines: Vec<(usize, usize)> = (1..31).map(|ix| (ix, 0)).collect();
        let placed = around(0, &tables(31), &lines);
        let mut around_a_table = 0;
        for (from, to) in lines {
            let line = route(
                &placed[from],
                placed[from].y + 25.,
                &placed[to],
                placed[to].y + 12.,
                &placed,
            );
            assert!(clear_of_others(&line, (from, to), &placed), "{from} -> {to}");
            around_a_table += usize::from(line.parts.len() > 1);
        }
        assert!(around_a_table > 0, "a far neighbour has a near one in its way");
    }

    #[test]
    fn the_point_under_the_mouse_stays_there() {
        let look = Look {
            x: 10.,
            y: 20.,
            scale: 1.,
        };
        let before = look.under(110., 70.);
        let larger = look.zoomed(2., (110., 70.));
        assert_eq!((before, larger.under(110., 70.)), ((100., 50.), (100., 50.)));
        assert_eq!(larger.show(100., 50.), (110., 70.));
        assert_eq!(look.zoomed(100., (0., 0.)).scale, SCALES.1);
        assert_eq!(look.zoomed(0.001, (0., 0.)).scale, SCALES.0);
    }

    #[test]
    fn a_diagram_is_fitted_into_its_view_and_never_made_larger() {
        let half = Look::fit((2_000., 500.), (1_040., 600.), 20.);
        assert_eq!((half.scale, half.x, half.y), (0.5, 20., 175.));
        let small = Look::fit((100., 100.), (1_000., 600.), 20.);
        assert_eq!((small.scale, small.x, small.y), (1., 450., 250.));
    }
}
