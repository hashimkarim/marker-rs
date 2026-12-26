/// Four corners, clockwise from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Polygon(pub [[f64; 2]; 4]);

impl Polygon {
    pub fn from_bbox([x0, y0, x1, y1]: [f64; 4]) -> Self {
        Polygon([[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
    }

    /// `from_bbox(..., ensure_nonzero_area=True)`.
    pub fn from_bbox_nonzero([x0, y0, x1, y1]: [f64; 4]) -> Self {
        Self::from_bbox([x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0)])
    }

    pub fn bbox(&self) -> [f64; 4] {
        let p = &self.0;
        let fold = |i: usize, f: fn(f64, f64) -> f64| p[1..].iter().fold(p[0][i], |a, c| f(a, c[i]));
        [fold(0, f64::min), fold(1, f64::min), fold(0, f64::max), fold(1, f64::max)]
    }

    pub fn width(&self) -> f64 {
        let b = self.bbox();
        b[2] - b[0]
    }

    pub fn height(&self) -> f64 {
        let b = self.bbox();
        b[3] - b[1]
    }

    pub fn size(&self) -> [f64; 2] {
        [self.width(), self.height()]
    }

    pub fn area(&self) -> f64 {
        self.width() * self.height()
    }

    pub fn center(&self) -> [f64; 2] {
        let b = self.bbox();
        [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]
    }

    /// Grows by a fraction of the size on every side.
    pub fn expand(&self, x: f64, y: f64) -> Self {
        let (x, y) = (x * self.width(), y * self.height());
        let p = &self.0;
        Polygon([
            [p[0][0] - x, p[0][1] - y],
            [p[1][0] + x, p[1][1] - y],
            [p[2][0] + x, p[2][1] + y],
            [p[3][0] - x, p[3][1] + y],
        ])
    }

    pub fn rescale(&self, old: [f64; 2], new: [f64; 2]) -> Self {
        let (x, y) = (new[0] / old[0], new[1] / old[1]);
        Polygon(self.0.map(|c| [c[0] * x, c[1] * y]))
    }

    /// Clamps to `0, 0, width, height`.
    pub fn fit_to(&self, [w, h]: [f64; 2]) -> Self {
        Polygon(self.0.map(|c| [c[0].min(w).max(0.0), c[1].min(h).max(0.0)]))
    }

    pub fn minimum_gap(&self, other: &Self) -> f64 {
        if self.intersection_pct(other) > 0.0 {
            return 0.0;
        }
        let (a, b) = (self.bbox(), other.bbox());
        // Python's `** 0.5` and `** 2` go through `pow`.
        let dist = |p: [f64; 2], q: [f64; 2]| ((p[0] - q[0]).powf(2.0) + (p[1] - q[1]).powf(2.0)).powf(0.5);
        let (left, right) = (b[2] < a[0], a[2] < b[0]);
        let (bottom, top) = (b[3] < a[1], a[3] < b[1]);
        if top && left {
            dist([a[0], a[3]], [b[2], b[1]])
        } else if left && bottom {
            dist([a[0], a[1]], [b[2], b[3]])
        } else if bottom && right {
            dist([a[2], a[1]], [b[0], b[3]])
        } else if right && top {
            dist([a[2], a[3]], [b[0], b[1]])
        } else if left {
            a[0] - b[2]
        } else if right {
            b[0] - a[2]
        } else if bottom {
            a[1] - b[3]
        } else if top {
            b[1] - a[3]
        } else {
            0.0
        }
    }

    /// The distance between centres, with the horizontal part weighted.
    pub fn center_distance(&self, other: &Self, x_weight: f64) -> f64 {
        let (a, b) = (self.center(), other.center());
        ((a[0] - b[0]).powf(2.0) * x_weight + (a[1] - b[1]).powf(2.0)).powf(0.5)
    }

    /// `center_distance(..., absolute=True)`.
    pub fn center_distance_absolute(&self, other: &Self, x_weight: f64) -> f64 {
        let (a, b) = (self.center(), other.center());
        (a[0] - b[0]).abs() * x_weight + (a[1] - b[1]).abs()
    }

    pub fn overlap_x(&self, other: &Self) -> f64 {
        let (a, b) = (self.bbox(), other.bbox());
        (a[2].min(b[2]) - a[0].max(b[0])).max(0.0)
    }

    pub fn overlap_y(&self, other: &Self) -> f64 {
        let (a, b) = (self.bbox(), other.bbox());
        (a[3].min(b[3]) - a[1].max(b[1])).max(0.0)
    }

    pub fn intersection_area(&self, other: &Self) -> f64 {
        self.overlap_x(other) * self.overlap_y(other)
    }

    /// How much of this polygon the other one covers.
    pub fn intersection_pct(&self, other: &Self) -> f64 {
        let area = self.area();
        if area == 0.0 { 0.0 } else { self.intersection_area(other) / area }
    }

    /// The outline of this polygon and the others.
    pub fn merge<'a>(&self, others: impl IntoIterator<Item = &'a Polygon>) -> Self {
        let mut out = *self;
        for other in others {
            for (i, (a, b)) in out.0.iter_mut().zip(&other.0).enumerate() {
                a[0] = if matches!(i, 1 | 2) { a[0].max(b[0]) } else { a[0].min(b[0]) };
                a[1] = if i >= 2 { a[1].max(b[1]) } else { a[1].min(b[1]) };
            }
        }
        out
    }
}
