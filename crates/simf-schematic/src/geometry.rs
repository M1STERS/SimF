//! Points on the schematic's grid and how a part is turned.

use std::fmt;

/// How far from the origin a point of a schematic may be, in grid units, either way:
/// far beyond any sheet, and far enough from `i32`'s limits that turning and comparing
/// points cannot overflow.
pub const MAX_COORDINATE: i32 = 1_000_000;

/// A point on the grid, in grid units. `x` grows to the right and `y` downward, as on
/// the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Point {
    /// Column.
    pub x: i32,
    /// Row.
    pub y: i32,
}

impl Point {
    /// The point `(x, y)`.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// The key that orders points row by row, then column by column: the order in which
    /// nets are named.
    pub fn reading_order(self) -> (i32, i32) {
        (self.y, self.x)
    }
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, other: Point) -> Point {
        Point::new(self.x + other.x, self.y + other.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, other: Point) -> Point {
        Point::new(self.x - other.x, self.y - other.y)
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

/// How far a part is turned, clockwise on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Rotation {
    /// As drawn.
    #[default]
    R0,
    /// A quarter turn clockwise.
    R90,
    /// Half a turn.
    R180,
    /// Three quarters of a turn clockwise (a quarter counterclockwise).
    R270,
}

impl Rotation {
    /// The rotation of `degrees` (0, 90, 180 or 270); `None` for any other angle.
    pub fn from_degrees(degrees: i64) -> Option<Self> {
        match degrees {
            0 => Some(Self::R0),
            90 => Some(Self::R90),
            180 => Some(Self::R180),
            270 => Some(Self::R270),
            _ => None,
        }
    }

    /// The angle in degrees.
    pub fn degrees(self) -> i64 {
        match self {
            Self::R0 => 0,
            Self::R90 => 90,
            Self::R180 => 180,
            Self::R270 => 270,
        }
    }

    /// The turn that undoes it: a quarter turn clockwise becomes one anticlockwise.
    pub fn reversed(self) -> Self {
        match self {
            Self::R0 => Self::R0,
            Self::R90 => Self::R270,
            Self::R180 => Self::R180,
            Self::R270 => Self::R90,
        }
    }

    /// A quarter turn further clockwise.
    pub fn next(self) -> Self {
        match self {
            Self::R0 => Self::R90,
            Self::R90 => Self::R180,
            Self::R180 => Self::R270,
            Self::R270 => Self::R0,
        }
    }
}

/// Where a point of a symbol (in the symbol's own grid, its origin at the part's
/// position) lands on the sheet for a part at `at`, turned by `rotation` and mirrored
/// first if `mirror` (left and right swapped).
pub fn place(local: Point, at: Point, rotation: Rotation, mirror: bool) -> Point {
    let p = if mirror {
        Point::new(-local.x, local.y)
    } else {
        local
    };
    // Clockwise on the screen, whose y axis points down: right becomes down.
    let turned = match rotation {
        Rotation::R0 => p,
        Rotation::R90 => Point::new(-p.y, p.x),
        Rotation::R180 => Point::new(-p.x, -p.y),
        Rotation::R270 => Point::new(p.y, -p.x),
    };
    at + turned
}

/// [`place`] for a point of a drawing, whose coordinates may be fractions: where the
/// symbol's point `(x, y)` lands on the sheet, in grid units.
pub fn place_f(local: [f32; 2], at: Point, rotation: Rotation, mirror: bool) -> [f32; 2] {
    let [x, y] = local;
    let x = if mirror { -x } else { x };
    let (tx, ty) = match rotation {
        Rotation::R0 => (x, y),
        Rotation::R90 => (-y, x),
        Rotation::R180 => (-x, -y),
        Rotation::R270 => (y, -x),
    };
    [at.x as f32 + tx, at.y as f32 + ty]
}

/// Whether `p` lies on the segment from `a` to `b` without being one of its ends.
pub fn strictly_inside(p: Point, a: Point, b: Point) -> bool {
    if p == a || p == b {
        return false;
    }
    // In i64: no overflow for any i32 points.
    let (abx, aby) = (
        i64::from(b.x) - i64::from(a.x),
        i64::from(b.y) - i64::from(a.y),
    );
    let (apx, apy) = (
        i64::from(p.x) - i64::from(a.x),
        i64::from(p.y) - i64::from(a.y),
    );
    let cross = abx as i128 * apy as i128 - aby as i128 * apx as i128;
    if cross != 0 {
        return false;
    }
    let dot = abx as i128 * apx as i128 + aby as i128 * apy as i128;
    let length = abx as i128 * abx as i128 + aby as i128 * aby as i128;
    dot > 0 && dot < length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_turn_takes_right_to_down() {
        let right = Point::new(2, 0);
        let o = Point::new(10, 10);
        assert_eq!(place(right, o, Rotation::R0, false), Point::new(12, 10));
        assert_eq!(place(right, o, Rotation::R90, false), Point::new(10, 12));
        assert_eq!(place(right, o, Rotation::R180, false), Point::new(8, 10));
        assert_eq!(place(right, o, Rotation::R270, false), Point::new(10, 8));
        // Mirrored first, then turned.
        assert_eq!(place(right, o, Rotation::R0, true), Point::new(8, 10));
        assert_eq!(place(right, o, Rotation::R90, true), Point::new(10, 8));
        let down = Point::new(0, 3);
        assert_eq!(place(down, o, Rotation::R90, false), Point::new(7, 10));
        assert_eq!(place(down, o, Rotation::R270, true), Point::new(13, 10));
    }

    #[test]
    fn inside_excludes_the_ends_and_points_off_the_line() {
        let (a, b) = (Point::new(0, 0), Point::new(4, 0));
        assert!(strictly_inside(Point::new(1, 0), a, b));
        assert!(strictly_inside(Point::new(3, 0), a, b));
        assert!(!strictly_inside(a, a, b));
        assert!(!strictly_inside(b, a, b));
        assert!(!strictly_inside(Point::new(5, 0), a, b));
        assert!(!strictly_inside(Point::new(-1, 0), a, b));
        assert!(!strictly_inside(Point::new(2, 1), a, b));
        // Diagonal.
        assert!(strictly_inside(
            Point::new(2, 2),
            Point::new(0, 0),
            Point::new(4, 4)
        ));
        assert!(!strictly_inside(
            Point::new(2, 3),
            Point::new(0, 0),
            Point::new(4, 4)
        ));
        // A wire of no length has no inside.
        assert!(!strictly_inside(a, a, a));
        // The whole range of i32, without overflow.
        let (far_left, far_right) = (
            Point::new(i32::MIN, i32::MIN),
            Point::new(i32::MAX, i32::MAX),
        );
        assert!(strictly_inside(Point::new(0, 0), far_left, far_right));
        assert!(!strictly_inside(Point::new(0, 1), far_left, far_right));
    }

    #[test]
    fn fractional_points_turn_as_grid_points_do() {
        let at = Point::new(7, -3);
        for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
            for mirror in [false, true] {
                for (x, y) in [(0, 0), (2, 0), (0, 3), (-1, 2), (4, -5)] {
                    let p = place(Point::new(x, y), at, rotation, mirror);
                    assert_eq!(
                        place_f([x as f32, y as f32], at, rotation, mirror),
                        [p.x as f32, p.y as f32],
                        "{rotation:?} {mirror} ({x}, {y})"
                    );
                }
            }
        }
        // A fraction keeps its place between the grid points around it.
        assert_eq!(place_f([0.5, 0.0], at, Rotation::R90, false), [7.0, -2.5]);
        assert_eq!(place_f([0.5, 0.25], at, Rotation::R0, true), [6.5, -2.75]);
    }

    #[test]
    fn rotations_go_round() {
        for d in [0, 90, 180, 270] {
            let r = Rotation::from_degrees(d).unwrap();
            assert_eq!(r.degrees(), d);
            assert_eq!(r.next().next().next().next(), r);
        }
        assert_eq!(Rotation::from_degrees(45), None);
        assert_eq!(Rotation::from_degrees(360), None);
    }
}
