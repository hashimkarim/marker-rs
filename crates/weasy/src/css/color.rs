//! CSS colours, as tinycss2 reads and converts them.

use super::token::{Token, tokenize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Srgb,
    SrgbLinear,
    DisplayP3,
    A98Rgb,
    ProphotoRgb,
    Rec2020,
    XyzD50,
    XyzD65,
    Hsl,
    Hwb,
    Lab,
    Lch,
    Oklab,
    Oklch,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub space: Space,
    /// Missing coordinates are zero.
    pub coordinates: [f64; 3],
    pub alpha: f64,
}

/// A colour in a style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Paint {
    Current,
    Color(Color),
}

pub const D50: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
pub const D65: [f64; 3] = [0.3127 / 0.3290, 1.0, (1.0 - 0.3127 - 0.3290) / 0.3290];

impl Color {
    pub const BLACK: Color = Color::rgb([0.0; 3], 1.0);
    pub const TRANSPARENT: Color = Color::rgb([0.0; 3], 0.0);

    pub const fn rgb(coordinates: [f64; 3], alpha: f64) -> Color {
        Color { space: Space::Srgb, coordinates, alpha }
    }

    fn new(space: Space, coordinates: [Option<f64>; 3], alpha: f64) -> Color {
        Color { space, coordinates: coordinates.map(|c| c.unwrap_or(0.0)), alpha: alpha.clamp(0.0, 1.0) }
    }

    /// The colour in another space. `None` for conversions that tinycss2 does
    /// not have.
    pub fn to(self, space: Space) -> Option<Color> {
        let [x, y, z] = self.coordinates;
        let polar = || (y * z.to_radians().cos(), y * z.to_radians().sin());
        let coordinates = match (self.space, space) {
            (from, to) if from == to => self.coordinates,
            (Space::Hsl, Space::Srgb) => hls_to_rgb(x / 360.0, z / 100.0, y / 100.0),
            (Space::Hwb, Space::Srgb) if y + z >= 100.0 => [y / (y + z); 3],
            (Space::Hwb, Space::Srgb) => {
                hls_to_rgb(x / 360.0, 0.5, 1.0).map(|channel| ((channel * (100.0 - y - z)) + y) / 100.0)
            }
            (Space::Lab, Space::XyzD50) => lab_to_xyz(self.coordinates),
            (Space::Lch, Space::XyzD50) => {
                let (a, b) = polar();
                lab_to_xyz([x, a, b])
            }
            (Space::Oklab, Space::XyzD65) => oklab_to_xyz(self.coordinates),
            (Space::Oklch, Space::XyzD65) => {
                let (a, b) = polar();
                oklab_to_xyz([x, a, b])
            }
            (Space::XyzD50, Space::Lab) => xyz_to_lab(self.coordinates, D50),
            (Space::XyzD65, Space::Lab) => xyz_to_lab(self.coordinates, D65),
            (Space::Lch, Space::Lab) => {
                let (a, b) = polar();
                [x, a, b]
            }
            (Space::Oklab, Space::Lab) => xyz_to_lab(oklab_to_xyz(self.coordinates), D65),
            (Space::Oklch, Space::Lab) => {
                let (a, b) = polar();
                xyz_to_lab(oklab_to_xyz([x, a, b]), D65)
            }
            _ => return None,
        };
        Some(Color { space, coordinates, alpha: self.alpha })
    }
}

/// `colorsys.hls_to_rgb`
fn hls_to_rgb(h: f64, l: f64, s: f64) -> [f64; 3] {
    if s == 0.0 {
        return [l; 3];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - (l * s) };
    let m1 = 2.0 * l - m2;
    [h + 1.0 / 3.0, h, h - 1.0 / 3.0].map(|hue| {
        let hue = hue.rem_euclid(1.0);
        if hue < 1.0 / 6.0 {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
        } else {
            m1
        }
    })
}

const KAPPA: f64 = 24389.0 / 27.0;
const EPSILON: f64 = 216.0 / 24389.0;

fn xyz_to_lab(xyz: [f64; 3], white: [f64; 3]) -> [f64; 3] {
    let f = |i: usize| {
        let v = xyz[i] / white[i];
        if v > EPSILON { v.powf(1.0 / 3.0) } else { (KAPPA * v + 16.0) / 116.0 }
    };
    let (f0, f1, f2) = (f(0), f(1), f(2));
    [(116.0 * f1) - 16.0, 500.0 * (f0 - f1), 200.0 * (f1 - f2)]
}

fn lab_to_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    let f1 = (l + 16.0) / 116.0;
    let f = |f: f64| if f.powi(3) > EPSILON { f.powi(3) } else { (116.0 * f - 16.0) / KAPPA };
    let y = if l > KAPPA * EPSILON { f1.powi(3) } else { l / KAPPA };
    [f(a / 500.0 + f1) * D50[0], y * D50[1], f(f1 - b / 200.0) * D50[2]]
}

/// The numbers are as in the reference.
#[allow(clippy::excessive_precision)]
fn oklab_to_xyz(lab: [f64; 3]) -> [f64; 3] {
    const TO_XYZ: [[f64; 3]; 3] = [
        [1.2268798733741557, -0.5578149965554813, 0.28139105017721583],
        [-0.04057576262431372, 1.1122868293970594, -0.07171106666151701],
        [-0.07637294974672142, -0.4214933239627914, 1.5869240244272418],
    ];
    const TO_LMS: [[f64; 3]; 3] = [
        [0.99999999845051981432, 0.39633779217376785678, 0.21580375806075880339],
        [1.0000000088817607767, -0.1055613423236563494, -0.063854174771705903402],
        [1.0000000546724109177, -0.089484182094965759684, -1.2914855378640917399],
    ];
    let times = |m: [[f64; 3]; 3], v: [f64; 3]| m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2]);
    times(TO_XYZ, times(TO_LMS, lab).map(|v| v.powi(3)))
}

/// The colour in a text, as in an attribute.
pub fn parse_text(text: &str) -> Option<Paint> {
    let tokens = tokenize(text);
    let mut tokens = tokens.iter().filter(|t| !t.is_blank());
    let token = tokens.next()?;
    if tokens.next().is_some() { None } else { parse(token) }
}

pub fn parse(token: &Token) -> Option<Paint> {
    let color = match token {
        Token::Ident(_, name) => match &**name {
            "currentcolor" => return Some(Paint::Current),
            "transparent" => Color::TRANSPARENT,
            name => {
                let at = KEYWORDS.binary_search_by_key(&name, |k| k.0).ok()?;
                let [_, r, g, b] = KEYWORDS[at].1.to_be_bytes();
                Color::rgb([r, g, b].map(|c| f64::from(c) / 255.0), 1.0)
            }
        },
        Token::Hash(digits, _) => {
            if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let digit = |i: usize| u32::from_str_radix(&digits[i..=i], 16).unwrap_or(0);
            let channel = |i: usize| match digits.len() {
                3 | 4 => f64::from(digit(i) * 17) / 255.0,
                _ => f64::from(digit(2 * i) * 16 + digit(2 * i + 1)) / 255.0,
            };
            let alpha = match digits.len() {
                3 | 6 => 1.0,
                4 | 8 => channel(3),
                _ => return None,
            };
            Color::rgb([channel(0), channel(1), channel(2)], alpha)
        }
        Token::Function(f) => parse_function(&f.lower_name, &f.arguments)?,
        _ => return None,
    };
    Some(Paint::Color(color))
}

/// A coordinate: a number, a percentage, or nothing.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Number(f64),
    Percent(f64),
    Missing,
}

impl Part {
    fn scaled(self, percent: f64) -> Option<f64> {
        match self {
            Part::Number(v) => Some(v),
            Part::Percent(v) => Some(v * percent),
            Part::Missing => None,
        }
    }
}

fn part(token: &Token) -> Option<Part> {
    match token {
        Token::Number(n) => Some(Part::Number(n.value)),
        Token::Percentage(n) => Some(Part::Percent(n.value)),
        Token::Ident(_, name) if &**name == "none" => Some(Part::Missing),
        _ => None,
    }
}

fn hue(token: &Token) -> Option<Option<f64>> {
    let degrees = match token {
        Token::Number(n) => n.value,
        Token::Dimension(n, unit) => match &**unit {
            "deg" => n.value,
            "grad" => n.value / 400.0 * 360.0,
            "rad" => n.value.to_degrees(),
            "turn" => n.value * 360.0,
            _ => return None,
        },
        token => return part(token).filter(|p| *p == Part::Missing).map(|_| None),
    };
    Some(Some(degrees.rem_euclid(360.0)))
}

fn parse_function(name: &str, arguments: &[Token]) -> Option<Color> {
    let mut tokens: Vec<&Token> = arguments.iter().filter(|t| !t.is_blank()).collect();
    let space = if name == "color" && !tokens.is_empty() { Some(tokens.remove(0)) } else { None };
    let has_commas = matches!(tokens.len(), 5 | 7) && tokens.iter().skip(1).step_by(2).all(|t| t.is(","));
    if has_commas {
        tokens = tokens.into_iter().step_by(2).collect();
    } else if tokens.len() == 5 && tokens[3].is("/") {
        tokens.remove(3);
    } else if tokens.len() != 3 {
        return None;
    }
    let alpha = match tokens.get(3) {
        None => 1.0,
        Some(Token::Number(n)) => n.value,
        Some(Token::Percentage(n)) => n.value / 100.0,
        Some(_) => return None,
    };
    let args = [tokens[0], tokens[1], tokens[2]];
    let parts = || Some([part(args[0])?, part(args[1])?, part(args[2])?]);
    // Numbers and percentages may not be mixed.
    let is_uniform = |parts: &[Part]| {
        let has = |f: fn(&Part) -> bool| parts.iter().any(f);
        !(has(|p| matches!(p, Part::Number(_))) && has(|p| matches!(p, Part::Percent(_))))
    };
    let (space, coordinates) = match name {
        "rgb" | "rgba" => {
            let parts = parts().filter(|p| is_uniform(p))?;
            let channel = |p: Part| match p {
                Part::Number(v) => Some(v / 255.0),
                p => p.scaled(1.0).map(|v| v / 100.0),
            };
            (Space::Srgb, parts.map(channel))
        }
        "hsl" | "hsla" | "hwb" => {
            let (a, b) = (part(args[1])?, part(args[2])?);
            if name != "hwb" && !is_uniform(&[a, b]) {
                return None;
            }
            let space = if name == "hwb" { Space::Hwb } else { Space::Hsl };
            (space, [hue(args[0])?, a.scaled(1.0), b.scaled(1.0)])
        }
        _ if has_commas => return None,
        "lab" => {
            let [l, a, b] = parts()?;
            (Space::Lab, [l.scaled(1.0), a.scaled(1.25), b.scaled(1.25)])
        }
        "oklab" => {
            let [l, a, b] = parts()?;
            (Space::Oklab, [l.scaled(0.01), a.scaled(0.004), b.scaled(0.004)])
        }
        "lch" | "oklch" => {
            let (l, c) = (part(args[0])?, part(args[1])?);
            let hue = hue(args[2])?.filter(|_| l != Part::Missing);
            match name {
                "lch" => (Space::Lch, [l.scaled(1.0), c.scaled(1.5), hue]),
                _ => (Space::Oklch, [l.scaled(0.01), c.scaled(0.004), hue]),
            }
        }
        "color" => {
            let space = match space?.keyword()? {
                "srgb" => Space::Srgb,
                "srgb-linear" => Space::SrgbLinear,
                "display-p3" => Space::DisplayP3,
                "a98-rgb" => Space::A98Rgb,
                "prophoto-rgb" => Space::ProphotoRgb,
                "rec2020" => Space::Rec2020,
                "xyz" | "xyz-d65" => Space::XyzD65,
                "xyz-d50" => Space::XyzD50,
                _ => return None,
            };
            let channel = |p: Part| match p {
                Part::Percent(v) => Some(v / 100.0),
                p => p.scaled(1.0),
            };
            (space, parts()?.map(channel))
        }
        _ => return None,
    };
    Some(Color::new(space, coordinates, alpha))
}

const KEYWORDS: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];
