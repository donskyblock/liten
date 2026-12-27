//! What the numbers in a picture mean as light, and how to turn one meaning into another.
//!
//! Frames are put together in the space ordinary programs draw in: sRGB colours with a gamma of
//! 2.2, where 1 is plain white. For a display in HDR mode the same space simply goes on, above 1
//! for what is brighter than white and below 0 for stronger colours than sRGB has. So ordinary
//! windows and their shadows look the same as ever, and one last step turns the frame into what the
//! display wants.

/// Red, green, blue and white, as positions on the chromaticity chart.
pub type Primaries = [(f32, f32); 4];

const D65: (f32, f32) = (0.3127, 0.329);
pub const SRGB: Primaries = [(0.64, 0.33), (0.3, 0.6), (0.15, 0.06), D65];
pub const BT2020: Primaries = [(0.708, 0.292), (0.17, 0.797), (0.131, 0.046), D65];
pub const DISPLAY_P3: Primaries = [(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), D65];

/// How a number becomes an amount of light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transfer {
    Gamma(f32),
    /// SMPTE ST 2084, where 1 is 10 000 candela per square metre.
    Pq,
    Linear,
}

/// What a program says about its picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colour {
    pub transfer: Transfer,
    pub primaries: Primaries,
    /// In candela per square metre: what 1 stands for, plain white, and the brightest there is in
    /// the picture. The first does not count for PQ, which has its own.
    pub full: f32,
    pub white: f32,
    pub peak: f32,
}

impl Colour {
    /// What everyone means who does not say anything.
    pub const PLAIN: Self = Self { transfer: Transfer::Gamma(2.2), primaries: SRGB, full: 80.0, white: 80.0, peak: 80.0 };

    /// Whether it can be drawn as it is.
    pub fn is_plain(&self) -> bool {
        let same = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.002 && (a.1 - b.1).abs() < 0.002;
        self.transfer == Transfer::Gamma(2.2)
            && self.full == self.white
            && self.primaries.iter().zip(SRGB).all(|(a, b)| same(*a, b))
    }

    /// Values for the shader: how to decode, and what the result is multiplied with to get
    /// multiples of plain white.
    pub fn decoding(&self) -> (f32, f32) {
        let white = self.white.max(1.0);
        match self.transfer {
            Transfer::Pq => (-1.0, 10_000.0 / white),
            Transfer::Linear => (1.0, self.full / white),
            Transfer::Gamma(power) => (power, self.full / white),
        }
    }
}

/// Rows of a matrix.
pub type Matrix = [[f32; 3]; 3];

fn times(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

pub fn apply(m: &Matrix, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| (0..3).map(|k| m[i][k] * v[k]).sum())
}

fn inverse(m: &Matrix) -> Option<Matrix> {
    // Cofactors: leaves out one row and one column.
    let c = |i: usize, j: usize| {
        let (a, b, x, y) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        m[a][x] * m[b][y] - m[a][y] * m[b][x]
    };
    let size: f32 = (0..3).map(|j| m[0][j] * c(0, j)).sum();
    (size.abs() > 1e-9).then(|| std::array::from_fn(|i| std::array::from_fn(|j| c(j, i) / size)))
}

fn diagonal(v: [f32; 3]) -> Matrix {
    [[v[0], 0.0, 0.0], [0.0, v[1], 0.0], [0.0, 0.0, v[2]]]
}

fn xyz((x, y): (f32, f32)) -> [f32; 3] {
    let y = y.max(1e-4);
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// From colours made of `p` to amounts of light, adapted so that white is always D65.
fn to_light(p: &Primaries) -> Option<Matrix> {
    let columns = [xyz(p[0]), xyz(p[1]), xyz(p[2])];
    let m: Matrix = std::array::from_fn(|i| std::array::from_fn(|j| columns[j][i]));
    let white = xyz(p[3]);
    let m = times(&m, &diagonal(apply(&inverse(&m)?, white)));
    // Bradford's cone responses.
    const CONES: Matrix = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (from, to) = (apply(&CONES, white), apply(&CONES, xyz(D65)));
    let adapt = times(&inverse(&CONES)?, &times(&diagonal(std::array::from_fn(|i| to[i] / from[i])), &CONES));
    Some(times(&adapt, &m))
}

/// Turns linear colours made of one set of primaries into another. White stays white.
pub fn between(from: &Primaries, to: &Primaries) -> Matrix {
    let made = || Some(times(&inverse(&to_light(to)?)?, &to_light(from)?));
    made().unwrap_or(diagonal([1.0; 3]))
}

/// Where highlights start to be squeezed, as a part of the brightest a display can show.
pub const KNEE: f32 = 0.7;

/// The functions both shaders use. Kept in step with the ones in the tests below.
pub const FUNCTIONS: &str = r#"
const float M1 = 0.1593017578125;
const float M2 = 78.84375;
const float C1 = 0.8359375;
const float C2 = 18.8515625;
const float C3 = 18.6875;

vec3 from_pq(vec3 v) {
    vec3 p = pow(max(v, 0.0), vec3(1.0 / M2));
    return pow(max(p - C1, 0.0) / (C2 - C3 * p), vec3(1.0 / M1));
}

vec3 to_pq(vec3 v) {
    vec3 p = pow(clamp(v, 0.0, 1.0), vec3(M1));
    return pow((C1 + C2 * p) / (1.0 + C3 * p), vec3(M2));
}

// A gamma that also works below zero.
vec3 bend(vec3 v, float power) {
    return sign(v) * pow(abs(v), vec3(power));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.0015)
    }

    #[test]
    fn matrices_match_the_published_ones() {
        // ITU-R BT.2087: from BT.709 to BT.2020.
        let m = between(&SRGB, &BT2020);
        let known = [[0.6274, 0.3293, 0.0433], [0.0691, 0.9195, 0.0114], [0.0164, 0.0880, 0.8956]];
        assert!(m.iter().zip(known).all(|(a, b)| near(*a, b)), "{m:?}");
        let back = times(&between(&BT2020, &SRGB), &m);
        assert!(back.iter().zip(diagonal([1.0; 3])).all(|(a, b)| near(*a, b)));
    }

    #[test]
    fn white_stays_white() {
        let dci = [(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), (0.314, 0.351)];
        for p in [SRGB, BT2020, DISPLAY_P3, dci] {
            assert!(near(apply(&between(&p, &SRGB), [1.0; 3]), [1.0; 3]));
        }
        // Nonsense must not make a frame fail.
        assert_eq!(between(&[(0.0, 0.0); 4], &SRGB), diagonal([1.0; 3]));
    }

    #[test]
    fn knows_what_needs_no_work() {
        assert!(Colour::PLAIN.is_plain());
        assert!(!Colour { primaries: BT2020, ..Colour::PLAIN }.is_plain());
        let film = Colour { transfer: Transfer::Pq, primaries: BT2020, full: 10_000.0, white: 203.0, peak: 1000.0 };
        assert!(!film.is_plain());
        assert_eq!(film.decoding(), (-1.0, 10_000.0 / 203.0));
    }
}
