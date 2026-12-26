//! Transformations of points.

use pyext::pysum;

/// `[[a, b, 0], [c, d, 0], [e, f, 1]]`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    pub rows: [[f64; 3]; 3],
}

impl Default for Matrix {
    fn default() -> Matrix {
        Matrix::scale(1.0, 1.0)
    }
}

impl Matrix {
    pub fn new([a, b, c, d, e, f]: [f64; 6]) -> Matrix {
        Matrix { rows: [[a, b, 0.0], [c, d, 0.0], [e, f, 1.0]] }
    }

    pub fn scale(x: f64, y: f64) -> Matrix {
        Matrix::new([x, 0.0, 0.0, y, 0.0, 0.0])
    }

    pub fn translation(x: f64, y: f64) -> Matrix {
        Matrix::new([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn rotation(angle: f64) -> Matrix {
        let (sin, cos) = angle.sin_cos();
        Matrix::new([cos, sin, -sin, cos, 0.0, 0.0])
    }

    pub fn values(&self) -> [f64; 6] {
        let [[a, b, _], [c, d, _], [e, f, _]] = self.rows;
        [a, b, c, d, e, f]
    }

    /// This transformation, and then the other one.
    pub fn then(&self, other: &Matrix) -> Matrix {
        Matrix { rows: self.rows.map(|row| other.apply(row)) }
    }

    fn apply(&self, row: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|j| pysum((0..3).map(|k| row[k] * self.rows[k][j])))
    }

    pub fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let [x, y, _] = self.apply([x, y, 1.0]);
        (x, y)
    }

    pub fn determinant(&self) -> f64 {
        let [a, b, c] = self.rows;
        a[0] * (b[1] * c[2] - b[2] * c[1]) - b[0] * (a[1] * c[2] - a[2] * c[1]) + c[0] * (a[1] * b[2] - a[2] * b[1])
    }

    pub fn invert(&self) -> Matrix {
        let d = self.determinant();
        let [a, b, c] = self.rows;
        Matrix {
            rows: [
                [
                    (b[1] * c[2] - b[2] * c[1]) / d,
                    (a[1] * c[2] - a[2] * c[1]) / -d,
                    (a[1] * b[2] - a[2] * b[1]) / d,
                ],
                [
                    (b[0] * c[2] - b[2] * c[0]) / -d,
                    (a[0] * c[2] - a[2] * c[0]) / d,
                    (a[0] * b[2] - a[2] * b[0]) / -d,
                ],
                [
                    (b[0] * c[1] - b[1] * c[0]) / d,
                    (a[0] * c[1] - a[1] * c[0]) / -d,
                    (a[0] * b[1] - a[1] * b[0]) / d,
                ],
            ],
        }
    }
}
