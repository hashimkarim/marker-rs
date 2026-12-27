//! Boxes: `[left, top, right, bottom]`.

pub type Box4 = [f64; 4];

pub fn width(b: &Box4) -> f64 {
    b[2] - b[0]
}

pub fn height(b: &Box4) -> f64 {
    b[3] - b[1]
}

pub fn area(b: &Box4) -> f64 {
    width(b).max(0.0) * height(b).max(0.0)
}

pub fn union(a: &Box4, b: &Box4) -> Box4 {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

pub fn hull<'a>(boxes: impl IntoIterator<Item = &'a Box4>) -> Option<Box4> {
    boxes.into_iter().copied().reduce(|a, b| union(&a, &b))
}

pub fn shared(a: &Box4, b: &Box4) -> f64 {
    let (w, h) = (a[2].min(b[2]) - a[0].max(b[0]), a[3].min(b[3]) - a[1].max(b[1]));
    if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
}

/// The share of `a` that is inside `b`.
pub fn inside(a: &Box4, b: &Box4) -> f64 {
    let thick = [a[0], a[1], a[2].max(a[0] + 0.1), a[3].max(a[1] + 0.1)];
    shared(&thick, b) / area(&thick)
}

pub fn grow(b: &Box4, by: f64) -> Box4 {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

pub fn touches(a: &Box4, b: &Box4) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The length that two spans have in common.
pub fn common(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.1.min(b.1) - a.0.max(b.0)).max(0.0)
}

pub fn gap(a: &Box4, b: &Box4) -> f64 {
    let dx = (b[0] - a[2]).max(a[0] - b[2]).max(0.0);
    let dy = (b[1] - a[3]).max(a[1] - b[3]).max(0.0);
    dx.max(dy)
}
